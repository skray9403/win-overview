#![cfg(windows)]

use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::time::Instant;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_HWND_RENDER_TARGET_PROPERTIES,
    D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING,
};
use windows::Win32::Graphics::Dwm::{
    DwmFlush, DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
    DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
    DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::InvalidateRect;
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_BACK, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN, VK_RIGHT, VK_TAB, VK_UP,
};
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    LoadCursorW, PeekMessageW, RegisterClassW, SetForegroundWindow, SetWindowPos, ShowWindow,
    TranslateMessage, CS_HREDRAW, CS_VREDRAW, HWND_TOPMOST, IDC_ARROW, MSG, PM_REMOVE,
    SWP_SHOWWINDOW, SW_SHOWNORMAL, WM_CHAR, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN,
    WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_PAINT, WNDCLASSW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::config::Config;
use crate::layout::{compute_best_layout, LayoutRect, LayoutWindow, WindowSlot};
use crate::search::{search_all, AppEntry, SearchResult, SearchResultKind};
use crate::windows_enum::{
    active_monitor_rect, close_window, create_new_desktop, enumerate_visible_windows, focus_window,
    switch_desktop_left, switch_desktop_right, EnumeratedWindow,
};

const OVERLAY_CLASS: PCWSTR = w!("WinOverviewOverlayClass");

struct ThumbSlot {
    win: EnumeratedWindow,
    slot: WindowSlot,
    thumb: isize,
    start_rect: (f64, f64, f64, f64),
}

struct HitRect {
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
}

impl HitRect {
    fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }
}

struct OverlayState {
    hwnd: HWND,
    mon_rect: (i32, i32, i32, i32),
    width: f32,
    height: f32,
    config: Config,
    accent: (f32, f32, f32),
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    rt: ID2D1HwndRenderTarget,
    font_search: IDWriteTextFormat,
    font_title: IDWriteTextFormat,
    font_small: IDWriteTextFormat,
    font_bold: IDWriteTextFormat,
    thumbs: Vec<ThumbSlot>,
    apps: Vec<AppEntry>,
    query: String,
    search_results: Vec<SearchResult>,
    hovered_idx: Option<usize>,
    hovered_close: Option<usize>,
    selected_idx: usize,
    anim_start: Instant,
    anim_progress: f64,
    should_close: bool,
    pending_focus: Option<isize>,
    // Interactive UI hit regions
    ws_prev_btn: HitRect,
    ws_next_btn: HitRect,
    ws_add_btn: HitRect,
    dock_items: Vec<(HitRect, isize, String)>,
}

thread_local! {
    static ACTIVE_OVERLAY: RefCell<Option<OverlayState>> = const { RefCell::new(None) };
    static CLASS_REGISTERED: RefCell<bool> = const { RefCell::new(false) };
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

fn to_wide_no_nul(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().collect()
}

fn ease_out_cubic(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

fn rgba(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

pub fn is_overview_open() -> bool {
    ACTIVE_OVERLAY.with(|cell| cell.borrow().is_some())
}

pub fn request_close_overview() {
    ACTIVE_OVERLAY.with(|cell| {
        if let Some(st) = cell.borrow_mut().as_mut() {
            st.should_close = true;
        }
    });
}

pub fn run_overview_session(config: &Config, apps: &[AppEntry]) {
    if is_overview_open() {
        request_close_overview();
        return;
    }

    let mon_rect = active_monitor_rect();
    let mon_w = (mon_rect.2 - mon_rect.0).max(640);
    let mon_h = (mon_rect.3 - mon_rect.1).max(480);

    unsafe {
        register_overlay_class();
        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let Ok(hwnd) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            OVERLAY_CLASS,
            w!("WinOverview"),
            WS_POPUP,
            mon_rect.0,
            mon_rect.1,
            mon_w,
            mon_h,
            None,
            None,
            hinstance,
            None,
        ) else {
            return;
        };

        let Ok(d2d_factory) = D2D1CreateFactory::<ID2D1Factory>(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) else {
            let _ = DestroyWindow(hwnd);
            return;
        };
        let Ok(dwrite_factory) = DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) else {
            let _ = DestroyWindow(hwnd);
            return;
        };

        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U {
                width: mon_w as u32,
                height: mon_h as u32,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let Ok(rt) = d2d_factory.CreateHwndRenderTarget(&rt_props, &hwnd_props) else {
            let _ = DestroyWindow(hwnd);
            return;
        };

        let font_search = make_font(&dwrite_factory, 15.0, DWRITE_FONT_WEIGHT_NORMAL, false);
        let font_title = make_font(&dwrite_factory, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD, true);
        let font_small = make_font(&dwrite_factory, 12.0, DWRITE_FONT_WEIGHT_NORMAL, true);
        let font_bold = make_font(&dwrite_factory, 15.0, DWRITE_FONT_WEIGHT_BOLD, false);

        let windows_list = enumerate_visible_windows(hwnd, mon_rect);
        let thumbs = build_thumbnails(hwnd, &windows_list, mon_rect, mon_w as f32, mon_h as f32);

        let w = mon_w as f32;
        let h = mon_h as f32;
        let cx = w * 0.5;

        let ws_prev_btn = HitRect {
            left: cx - 108.0,
            top: 14.0,
            right: cx - 72.0,
            bottom: 42.0,
        };
        let ws_next_btn = HitRect {
            left: cx + 36.0,
            top: 14.0,
            right: cx + 72.0,
            bottom: 42.0,
        };
        let ws_add_btn = HitRect {
            left: cx + 80.0,
            top: 14.0,
            right: cx + 114.0,
            bottom: 42.0,
        };

        let state = OverlayState {
            hwnd,
            mon_rect,
            width: w,
            height: h,
            config: config.clone(),
            accent: config.accent_rgb(),
            d2d_factory,
            dwrite_factory,
            rt,
            font_search,
            font_title,
            font_small,
            font_bold,
            thumbs,
            apps: apps.to_vec(),
            query: String::new(),
            search_results: Vec::new(),
            hovered_idx: None,
            hovered_close: None,
            selected_idx: 0,
            anim_start: Instant::now(),
            anim_progress: 0.0,
            should_close: false,
            pending_focus: None,
            ws_prev_btn,
            ws_next_btn,
            ws_add_btn,
            dock_items: Vec::new(),
        };

        ACTIVE_OVERLAY.with(|cell| {
            *cell.borrow_mut() = Some(state);
        });

        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, mon_rect.0, mon_rect.1, mon_w, mon_h, SWP_SHOWWINDOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(hwnd);

        // VSync-locked modal overview loop
        let mut msg = MSG::default();
        loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }

            let done = ACTIVE_OVERLAY.with(|cell| {
                let mut borrow = cell.borrow_mut();
                let Some(st) = borrow.as_mut() else {
                    return true;
                };
                if st.should_close {
                    return true;
                }
                if st.anim_progress < 1.0 {
                    let dur = st.config.animation_duration_ms.max(1) as f64 / 1000.0;
                    let t = (st.anim_start.elapsed().as_secs_f64() / dur).min(1.0);
                    st.anim_progress = t;
                    update_thumbnail_positions(st, ease_out_cubic(t));
                    let _ = InvalidateRect(st.hwnd, None, false);
                }
                false
            });

            if done {
                break;
            }

            let _ = DwmFlush();
        }

        // Cleanup thumbnails, destroy overlay, and focus chosen window
        let pending_focus = ACTIVE_OVERLAY.with(|cell| {
            let mut borrow = cell.borrow_mut();
            if let Some(st) = borrow.take() {
                for t in &st.thumbs {
                    let _ = DwmUnregisterThumbnail(t.thumb);
                }
                let _ = DestroyWindow(st.hwnd);
                return st.pending_focus;
            }
            None
        });

        if let Some(target) = pending_focus {
            focus_window(target);
        }
    }
}

unsafe fn make_font(
    dwrite: &IDWriteFactory,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    centered: bool,
) -> IDWriteTextFormat {
    let fmt = dwrite
        .CreateTextFormat(
            w!("Segoe UI Variable"),
            None,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            w!("en-us"),
        )
        .or_else(|_| {
            dwrite.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                w!("en-us"),
            )
        })
        .expect("DirectWrite text format");
    let _ = fmt.SetTextAlignment(if centered {
        DWRITE_TEXT_ALIGNMENT_CENTER
    } else {
        DWRITE_TEXT_ALIGNMENT_LEADING
    });
    let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    fmt
}

unsafe fn build_thumbnails(
    overlay_hwnd: HWND,
    windows_list: &[EnumeratedWindow],
    mon_rect: (i32, i32, i32, i32),
    width: f32,
    height: f32,
) -> Vec<ThumbSlot> {
    // GNOME 48 workspace card area: below top workspace strip + search pill, above bottom dash
    let area = LayoutRect::new(
        (width * 0.08) as f64,
        150.0,
        (width * 0.92) as f64,
        (height - 128.0).max(260.0) as f64,
    );

    let layout_input: Vec<LayoutWindow> = windows_list
        .iter()
        .enumerate()
        .map(|(idx, w)| LayoutWindow {
            id: idx,
            rect: LayoutRect::new(
                (w.rect.0 - mon_rect.0) as f64,
                (w.rect.1 - mon_rect.1) as f64,
                (w.rect.2 - mon_rect.0) as f64,
                (w.rect.3 - mon_rect.1) as f64,
            ),
        })
        .collect();

    let slots = compute_best_layout(&layout_input, area);
    let mut out = Vec::new();

    for slot in slots {
        let win = windows_list[slot.id].clone();
        let src_hwnd = HWND(win.hwnd_raw as *mut _);
        if let Ok(thumb) = DwmRegisterThumbnail(overlay_hwnd, src_hwnd) {
            let start_rect = (
                (win.rect.0 - mon_rect.0) as f64,
                (win.rect.1 - mon_rect.1) as f64,
                (win.rect.2 - mon_rect.0) as f64,
                (win.rect.3 - mon_rect.1) as f64,
            );
            out.push(ThumbSlot {
                win,
                slot,
                thumb,
                start_rect,
            });
        }
    }
    out
}

unsafe fn update_thumbnail_positions(st: &OverlayState, eased_t: f64) {
    let hide_for_search = !st.query.trim().is_empty();
    for t in &st.thumbs {
        let x1 = t.start_rect.0 + (t.slot.x - t.start_rect.0) * eased_t;
        let y1 = t.start_rect.1 + (t.slot.y - t.start_rect.1) * eased_t;
        let x2 = t.start_rect.2 + (t.slot.x + t.slot.width - t.start_rect.2) * eased_t;
        let y2 = t.start_rect.3 + (t.slot.y + t.slot.height - t.start_rect.3) * eased_t;

        let props = DWM_THUMBNAIL_PROPERTIES {
            dwFlags: DWM_TNP_RECTDESTINATION
                | DWM_TNP_VISIBLE
                | DWM_TNP_OPACITY
                | DWM_TNP_SOURCECLIENTAREAONLY,
            rcDestination: RECT {
                left: x1 as i32,
                top: y1 as i32,
                right: x2 as i32,
                bottom: y2 as i32,
            },
            fVisible: (!hide_for_search).into(),
            opacity: if hide_for_search { 0 } else { 255 },
            fSourceClientAreaOnly: false.into(),
            ..Default::default()
        };
        let _ = DwmUpdateThumbnailProperties(t.thumb, &props);
    }
}

unsafe fn relayout_after_close(st: &mut OverlayState, closed_idx: usize) {
    if closed_idx < st.thumbs.len() {
        let removed = st.thumbs.remove(closed_idx);
        let _ = DwmUnregisterThumbnail(removed.thumb);
    }
    let remaining: Vec<EnumeratedWindow> = st.thumbs.iter().map(|t| t.win.clone()).collect();
    for t in &st.thumbs {
        let _ = DwmUnregisterThumbnail(t.thumb);
    }
    st.thumbs = build_thumbnails(st.hwnd, &remaining, st.mon_rect, st.width, st.height);
    st.anim_start = Instant::now();
    st.anim_progress = 0.0;
    st.hovered_idx = None;
    st.hovered_close = None;
}

unsafe fn render_overlay(st: &mut OverlayState) {
    let rt = &st.rt;
    rt.BeginDraw();

    // 1. GNOME 48 deep charcoal overview backdrop (#1E1E1E)
    rt.Clear(Some(&rgba(0.118, 0.118, 0.118, 1.0)));

    let w = st.width;
    let h = st.height;
    let cx = w * 0.5;

    let Ok(brush_surface) = rt.CreateSolidColorBrush(&rgba(0.169, 0.169, 0.169, 1.0), None) else {
        let _ = rt.EndDraw(None, None);
        return;
    };
    let Ok(brush_pill) = rt.CreateSolidColorBrush(&rgba(0.215, 0.215, 0.215, 1.0), None) else {
        let _ = rt.EndDraw(None, None);
        return;
    };
    let Ok(brush_pill_hover) = rt.CreateSolidColorBrush(&rgba(0.275, 0.275, 0.275, 1.0), None) else {
        let _ = rt.EndDraw(None, None);
        return;
    };
    let Ok(brush_border) = rt.CreateSolidColorBrush(&rgba(1.0, 1.0, 1.0, 0.10), None) else {
        let _ = rt.EndDraw(None, None);
        return;
    };
    let Ok(brush_text) = rt.CreateSolidColorBrush(&rgba(0.95, 0.95, 0.95, 1.0), None) else {
        let _ = rt.EndDraw(None, None);
        return;
    };
    let Ok(brush_muted) = rt.CreateSolidColorBrush(&rgba(0.65, 0.65, 0.65, 1.0), None) else {
        let _ = rt.EndDraw(None, None);
        return;
    };
    let Ok(brush_accent) = rt.CreateSolidColorBrush(&rgba(st.accent.0, st.accent.1, st.accent.2, 1.0), None) else {
        let _ = rt.EndDraw(None, None);
        return;
    };
    let Ok(brush_close_bg) = rt.CreateSolidColorBrush(&rgba(0.15, 0.15, 0.15, 0.95), None) else {
        let _ = rt.EndDraw(None, None);
        return;
    };

    // 2. Top GNOME Workspace Switcher Pill Strip
    if st.config.show_workspace_strip {
        let ws_bar = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cx - 116.0,
                top: 12.0,
                right: cx + 118.0,
                bottom: 44.0,
            },
            radiusX: 16.0,
            radiusY: 16.0,
        };
        rt.FillRoundedRectangle(&ws_bar, &brush_surface);
        rt.DrawRoundedRectangle(&ws_bar, &brush_border, 1.0, None);

        draw_text_centered(rt, "<", &st.font_small, &brush_text, st.ws_prev_btn.left, st.ws_prev_btn.top, st.ws_prev_btn.right, st.ws_prev_btn.bottom);
        draw_text_centered(rt, "Workspaces", &st.font_small, &brush_muted, cx - 68.0, 14.0, cx + 32.0, 42.0);
        draw_text_centered(rt, ">", &st.font_small, &brush_text, st.ws_next_btn.left, st.ws_next_btn.top, st.ws_next_btn.right, st.ws_next_btn.bottom);
        draw_text_centered(rt, "+", &st.font_title, &brush_accent, st.ws_add_btn.left, st.ws_add_btn.top, st.ws_add_btn.right, st.ws_add_btn.bottom);
    }

    // 3. GNOME 48 Centered Search Pill
    let search_w = 380.0_f32.min(w * 0.6);
    let search_rect = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: cx - search_w * 0.5,
            top: 64.0,
            right: cx + search_w * 0.5,
            bottom: 104.0,
        },
        radiusX: 20.0,
        radiusY: 20.0,
    };
    rt.FillRoundedRectangle(&search_rect, &brush_pill);
    let search_border = if !st.query.is_empty() { &brush_accent } else { &brush_border };
    let search_stroke = if !st.query.is_empty() { 2.0 } else { 1.0 };
    rt.DrawRoundedRectangle(&search_rect, search_border, search_stroke, None);

    let search_display = if st.query.is_empty() {
        "Type to search".to_string()
    } else {
        format!("{}|", st.query)
    };
    let search_brush = if st.query.is_empty() { &brush_muted } else { &brush_text };
    let wide_search = to_wide_no_nul(&search_display);
    let text_box = D2D_RECT_F {
        left: search_rect.rect.left + 20.0,
        top: search_rect.rect.top,
        right: search_rect.rect.right - 20.0,
        bottom: search_rect.rect.bottom,
    };
    rt.DrawText(
        &wide_search,
        &st.font_search,
        &text_box,
        search_brush,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );

    // 4. Main Content Area: Search Results OR GNOME Workspace Card + Window Overlays
    if !st.query.trim().is_empty() {
        let panel_w = 560.0_f32.min(w * 0.78);
        let start_y = 132.0_f32;
        let row_h = 58.0_f32;

        if st.search_results.is_empty() {
            draw_text_centered(rt, "No matching windows or apps", &st.font_search, &brush_muted, cx - 200.0, start_y + 20.0, cx + 200.0, start_y + 60.0);
        } else {
            for (idx, res) in st.search_results.iter().enumerate() {
                let top = start_y + idx as f32 * (row_h + 8.0);
                let card = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: cx - panel_w * 0.5,
                        top,
                        right: cx + panel_w * 0.5,
                        bottom: top + row_h,
                    },
                    radiusX: 14.0,
                    radiusY: 14.0,
                };
                let selected = idx == st.selected_idx;
                rt.FillRoundedRectangle(&card, if selected { &brush_pill_hover } else { &brush_surface });
                if selected {
                    rt.DrawRoundedRectangle(&card, &brush_accent, 2.0, None);
                } else {
                    rt.DrawRoundedRectangle(&card, &brush_border, 1.0, None);
                }

                let subtitle = match &res.kind {
                    SearchResultKind::Window { subtitle, .. } => subtitle.clone(),
                    SearchResultKind::App { .. } => "Application • Press Enter to launch".to_string(),
                    SearchResultKind::Calculator { expression, .. } => {
                        format!("Calculator ({}) • Enter to copy", expression)
                    }
                };

                let title_w = to_wide_no_nul(&res.title);
                let sub_w = to_wide_no_nul(&subtitle);
                let r_title = D2D_RECT_F {
                    left: card.rect.left + 18.0,
                    top: top + 6.0,
                    right: card.rect.right - 18.0,
                    bottom: top + 30.0,
                };
                let r_sub = D2D_RECT_F {
                    left: card.rect.left + 18.0,
                    top: top + 30.0,
                    right: card.rect.right - 18.0,
                    bottom: top + 52.0,
                };
                rt.DrawText(&title_w, &st.font_bold, &r_title, &brush_text, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                rt.DrawText(&sub_w, &st.font_search, &r_sub, &brush_muted, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
            }
        }
    } else {
        // Rounded GNOME 48 workspace card framing the live DWM thumbnails
        let ws_card = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: w * 0.06,
                top: 126.0,
                right: w * 0.94,
                bottom: (h - 104.0).max(280.0),
            },
            radiusX: 24.0,
            radiusY: 24.0,
        };
        rt.FillRoundedRectangle(&ws_card, &brush_surface);
        rt.DrawRoundedRectangle(&ws_card, &brush_border, 1.0, None);

        if st.thumbs.is_empty() {
            draw_text_centered(
                rt,
                "No open windows on this workspace — start typing to search apps",
                &st.font_search,
                &brush_muted,
                ws_card.rect.left,
                ws_card.rect.top,
                ws_card.rect.right,
                ws_card.rect.bottom,
            );
        }

        // Hover / selection highlight ring, floating title pill, and close badge
        let active_idx = st.hovered_idx.or_else(|| {
            if !st.thumbs.is_empty() && st.selected_idx < st.thumbs.len() {
                Some(st.selected_idx)
            } else {
                None
            }
        });

        if let Some(idx) = active_idx {
            if let Some(t) = st.thumbs.get(idx) {
                let frame = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: t.slot.x as f32 - 4.0,
                        top: t.slot.y as f32 - 4.0,
                        right: (t.slot.x + t.slot.width) as f32 + 4.0,
                        bottom: (t.slot.y + t.slot.height) as f32 + 4.0,
                    },
                    radiusX: 12.0,
                    radiusY: 12.0,
                };
                rt.DrawRoundedRectangle(&frame, &brush_accent, 3.0, None);

                // Floating GNOME title pill below thumbnail
                let pill_w = (t.slot.width as f32).clamp(140.0, 320.0);
                let mid_x = (t.slot.x + t.slot.width * 0.5) as f32;
                let pill_top = (t.slot.y + t.slot.height) as f32 + 6.0;
                let title_pill = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: mid_x - pill_w * 0.5,
                        top: pill_top,
                        right: mid_x + pill_w * 0.5,
                        bottom: pill_top + 26.0,
                    },
                    radiusX: 13.0,
                    radiusY: 13.0,
                };
                rt.FillRoundedRectangle(&title_pill, &brush_pill);
                draw_text_centered(
                    rt,
                    &t.win.title,
                    &st.font_title,
                    &brush_text,
                    title_pill.rect.left + 10.0,
                    title_pill.rect.top,
                    title_pill.rect.right - 10.0,
                    title_pill.rect.bottom,
                );

                // Top-right circular close (×) button
                let close_cx = (t.slot.x + t.slot.width) as f32 - 6.0;
                let close_cy = t.slot.y as f32 + 6.0;
                let close_circle = D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: close_cx, y: close_cy },
                    radiusX: 13.0,
                    radiusY: 13.0,
                };
                let c_bg = if st.hovered_close == Some(idx) { &brush_accent } else { &brush_close_bg };
                rt.FillEllipse(&close_circle, c_bg);
                rt.DrawEllipse(&close_circle, &brush_border, 1.0, None);
                draw_text_centered(rt, "×", &st.font_title, &brush_text, close_cx - 12.0, close_cy - 12.0, close_cx + 12.0, close_cy + 12.0);
            }
        }
    }

    // 5. Bottom Floating GNOME Dash (running apps with Adwaita indicator dots)
    st.dock_items.clear();
    if st.config.show_dock && !st.thumbs.is_empty() {
        let count = st.thumbs.len().min(10);
        let item_w = 108.0_f32;
        let gap = 8.0_f32;
        let dock_w = count as f32 * item_w + (count.saturating_sub(1)) as f32 * gap + 24.0;
        let dock_top = h - 78.0;
        let dock_rect = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cx - dock_w * 0.5,
                top: dock_top,
                right: cx + dock_w * 0.5,
                bottom: dock_top + 56.0,
            },
            radiusX: 22.0,
            radiusY: 22.0,
        };
        rt.FillRoundedRectangle(&dock_rect, &brush_surface);
        rt.DrawRoundedRectangle(&dock_rect, &brush_border, 1.0, None);

        let mut x = dock_rect.rect.left + 12.0;
        for t in st.thumbs.iter().take(count) {
            let item_rect = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: dock_top + 8.0,
                    right: x + item_w,
                    bottom: dock_top + 44.0,
                },
                radiusX: 12.0,
                radiusY: 12.0,
            };
            rt.FillRoundedRectangle(&item_rect, &brush_pill);
            draw_text_centered(
                rt,
                &t.win.process_name,
                &st.font_small,
                &brush_text,
                item_rect.rect.left + 6.0,
                item_rect.rect.top,
                item_rect.rect.right - 6.0,
                item_rect.rect.bottom,
            );
            // GNOME active app indicator dot
            let dot = D2D1_ELLIPSE {
                point: D2D_POINT_2F {
                    x: x + item_w * 0.5,
                    y: dock_top + 50.0,
                },
                radiusX: 2.5,
                radiusY: 2.5,
            };
            rt.FillEllipse(&dot, &brush_accent);

            st.dock_items.push((
                HitRect {
                    left: item_rect.rect.left,
                    top: item_rect.rect.top,
                    right: item_rect.rect.right,
                    bottom: item_rect.rect.bottom,
                },
                t.win.hwnd_raw,
                t.win.process_name.clone(),
            ));
            x += item_w + gap;
        }
    }

    let _ = rt.EndDraw(None, None);
}

unsafe fn draw_text_centered(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    font: &IDWriteTextFormat,
    brush: &windows::Win32::Graphics::Direct2D::ID2D1SolidColorBrush,
    left: f32,
    top: f32,
    right: f32,
    bottom: f32,
) {
    let wide = to_wide_no_nul(text);
    let r = D2D_RECT_F {
        left,
        top,
        right,
        bottom,
    };
    rt.DrawText(
        &wide,
        font,
        &r,
        brush,
        D2D1_DRAW_TEXT_OPTIONS_CLIP,
        DWRITE_MEASURING_MODE_NATURAL,
    );
}

fn update_search(st: &mut OverlayState) {
    let win_tuples: Vec<(isize, String, String)> = st
        .thumbs
        .iter()
        .map(|t| (t.win.hwnd_raw, t.win.title.clone(), t.win.process_name.clone()))
        .collect();
    st.search_results = search_all(&st.query, &win_tuples, &st.apps);
    st.selected_idx = 0;
    unsafe {
        update_thumbnail_positions(st, ease_out_cubic(st.anim_progress));
        let _ = InvalidateRect(st.hwnd, None, false);
    }
}

fn activate_selected_search(st: &mut OverlayState) {
    let Some(res) = st.search_results.get(st.selected_idx).cloned() else {
        st.should_close = true;
        return;
    };
    match res.kind {
        SearchResultKind::Window { hwnd_raw, .. } => {
            st.pending_focus = Some(hwnd_raw);
            st.should_close = true;
        }
        SearchResultKind::App { path } => {
            let wide_path = to_wide(&path.to_string_lossy());
            unsafe {
                let _ = ShellExecuteW(
                    None,
                    w!("open"),
                    PCWSTR(wide_path.as_ptr()),
                    None,
                    None,
                    SW_SHOWNORMAL,
                );
            }
            st.should_close = true;
        }
        SearchResultKind::Calculator { result, .. } => {
            copy_to_clipboard(&result);
            st.should_close = true;
        }
    }
}

fn copy_to_clipboard(text: &str) {
    let wide = to_wide(text);
    let bytes = wide.len() * std::mem::size_of::<u16>();
    unsafe {
        if OpenClipboard(None).is_ok() {
            let _ = EmptyClipboard();
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                let ptr = GlobalLock(hmem) as *mut u16;
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                    let _ = GlobalUnlock(hmem);
                    let _ = SetClipboardData(13, windows::Win32::Foundation::HANDLE(hmem.0));
                }
            }
            let _ = CloseClipboard();
        }
    }
}

unsafe fn register_overlay_class() {
    let already = CLASS_REGISTERED.with(|c| *c.borrow());
    if already {
        return;
    }
    let hinstance = GetModuleHandleW(None).unwrap_or_default();
    let wc = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(overlay_wnd_proc),
        hInstance: hinstance.into(),
        hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
        lpszClassName: OVERLAY_CLASS,
        ..Default::default()
    };
    let _ = RegisterClassW(&wc);
    CLASS_REGISTERED.with(|c| *c.borrow_mut() = true);
}

unsafe extern "system" fn overlay_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            ACTIVE_OVERLAY.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    render_overlay(st);
                }
            });
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            ACTIVE_OVERLAY.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    let mut new_hover = None;
                    let mut new_close = None;
                    if st.query.trim().is_empty() {
                        for (i, t) in st.thumbs.iter().enumerate() {
                            let ccx = (t.slot.x + t.slot.width) as f32 - 6.0;
                            let ccy = t.slot.y as f32 + 6.0;
                            let dist2 = (x - ccx).powi(2) + (y - ccy).powi(2);
                            if dist2 <= 16.0 * 16.0 {
                                new_hover = Some(i);
                                new_close = Some(i);
                                break;
                            }
                            if x >= t.slot.x as f32
                                && x <= (t.slot.x + t.slot.width) as f32
                                && y >= t.slot.y as f32
                                && y <= (t.slot.y + t.slot.height) as f32
                            {
                                new_hover = Some(i);
                                break;
                            }
                        }
                    }
                    if new_hover != st.hovered_idx || new_close != st.hovered_close {
                        st.hovered_idx = new_hover;
                        st.hovered_close = new_close;
                        let _ = InvalidateRect(hwnd, None, false);
                    }
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            ACTIVE_OVERLAY.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    // Workspace buttons
                    if st.config.show_workspace_strip {
                        if st.ws_prev_btn.contains(x, y) {
                            st.should_close = true;
                            switch_desktop_left();
                            return;
                        }
                        if st.ws_next_btn.contains(x, y) {
                            st.should_close = true;
                            switch_desktop_right();
                            return;
                        }
                        if st.ws_add_btn.contains(x, y) {
                            st.should_close = true;
                            create_new_desktop();
                            return;
                        }
                    }

                    // Bottom Dash items
                    for (hr, target_hwnd, _) in &st.dock_items {
                        if hr.contains(x, y) {
                            st.pending_focus = Some(*target_hwnd);
                            st.should_close = true;
                            return;
                        }
                    }

                    // Search result clicks
                    if !st.query.trim().is_empty() {
                        let panel_w = 560.0_f32.min(st.width * 0.78);
                        let cx = st.width * 0.5;
                        let start_y = 132.0_f32;
                        let row_h = 58.0_f32;
                        for idx in 0..st.search_results.len() {
                            let top = start_y + idx as f32 * (row_h + 8.0);
                            if x >= cx - panel_w * 0.5
                                && x <= cx + panel_w * 0.5
                                && y >= top
                                && y <= top + row_h
                            {
                                st.selected_idx = idx;
                                activate_selected_search(st);
                                return;
                            }
                        }
                        st.should_close = true;
                        return;
                    }

                    // Close button on hovered window
                    if let Some(cidx) = st.hovered_close {
                        if let Some(t) = st.thumbs.get(cidx) {
                            close_window(t.win.hwnd_raw);
                            relayout_after_close(st, cidx);
                            let _ = InvalidateRect(hwnd, None, false);
                            return;
                        }
                    }

                    // Click thumbnail to focus
                    if let Some(hidx) = st.hovered_idx {
                        if let Some(t) = st.thumbs.get(hidx) {
                            st.pending_focus = Some(t.win.hwnd_raw);
                            st.should_close = true;
                            return;
                        }
                    }

                    // Click empty backdrop to dismiss
                    st.should_close = true;
                }
            });
            LRESULT(0)
        }
        WM_MBUTTONDOWN => {
            ACTIVE_OVERLAY.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if let Some(hidx) = st.hovered_idx {
                        if let Some(t) = st.thumbs.get(hidx) {
                            close_window(t.win.hwnd_raw);
                            relayout_after_close(st, hidx);
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            ACTIVE_OVERLAY.with(|cell| {
                if let Some(st) = cell.borrow_mut().as_mut() {
                    if vk == VK_ESCAPE.0 {
                        if !st.query.is_empty() {
                            st.query.clear();
                            update_search(st);
                        } else {
                            st.should_close = true;
                        }
                    } else if vk == VK_BACK.0 {
                        if !st.query.is_empty() {
                            st.query.pop();
                            update_search(st);
                        }
                    } else if vk == VK_RETURN.0 {
                        if !st.query.trim().is_empty() {
                            activate_selected_search(st);
                        } else if let Some(t) = st.thumbs.get(st.selected_idx) {
                            st.pending_focus = Some(t.win.hwnd_raw);
                            st.should_close = true;
                        } else {
                            st.should_close = true;
                        }
                    } else if vk == VK_DOWN.0 || vk == VK_RIGHT.0 || vk == VK_TAB.0 {
                        let len = if !st.query.trim().is_empty() {
                            st.search_results.len()
                        } else {
                            st.thumbs.len()
                        };
                        if len > 0 {
                            st.selected_idx = (st.selected_idx + 1) % len;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    } else if vk == VK_UP.0 || vk == VK_LEFT.0 {
                        let len = if !st.query.trim().is_empty() {
                            st.search_results.len()
                        } else {
                            st.thumbs.len()
                        };
                        if len > 0 {
                            st.selected_idx = (st.selected_idx + len - 1) % len;
                            let _ = InvalidateRect(hwnd, None, false);
                        }
                    }
                }
            });
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if !ch.is_control() {
                    ACTIVE_OVERLAY.with(|cell| {
                        if let Some(st) = cell.borrow_mut().as_mut() {
                            st.query.push(ch);
                            update_search(st);
                        }
                    });
                }
            }
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

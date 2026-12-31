#![cfg_attr(windows, windows_subsystem = "windows")]

mod config;
mod layout;
mod search;
mod windows_enum;
#[cfg(windows)]
mod overlay;

#[cfg(not(windows))]
fn main() {
    println!("WinOverview is a Windows 11 application. Run `cargo test` for cross-platform unit tests.");
}

#[cfg(windows)]
fn main() {
    win_main();
}

#[cfg(windows)]
fn win_main() {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
    use std::time::{Duration, Instant};

    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, SendInput, UnregisterHotKey, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
        KEYEVENTF_KEYUP, MOD_ALT, MOD_CONTROL, VK_F24, VK_LWIN, VK_RWIN, VK_SPACE,
    };
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CallNextHookEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyMenu, DispatchMessageW, GetCursorPos, GetMessageW, LoadIconW, PostMessageW,
        PostQuitMessage, RegisterClassW, SetForegroundWindow, SetTimer, SetWindowsHookExW,
        TrackPopupMenu, TranslateMessage, UnhookWindowsHookEx, HHOOK, IDI_APPLICATION,
        KBDLLHOOKSTRUCT, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED, MSG, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, WH_KEYBOARD_LL, WM_COMMAND, WM_HOTKEY, WM_KEYDOWN, WM_KEYUP, WM_RBUTTONUP,
        WM_SYSKEYDOWN, WM_TIMER, WM_USER, WNDCLASSW,
    };

    use crate::config::Config;
    use crate::overlay::{is_overview_open, request_close_overview, run_overview_session};
    use crate::search::{index_start_menu_apps, AppEntry};
    use crate::windows_enum::{active_monitor_rect, is_foreground_fullscreen};

    const CONTROLLER_CLASS: PCWSTR = w!("WinOverviewControllerClass");
    const WM_TRAY: u32 = WM_USER + 10;
    const WM_TOGGLE_OVERVIEW: u32 = WM_USER + 11;
    const HOTKEY_ID: i32 = 1;
    const TIMER_HOT_CORNER: usize = 1;

    const CMD_OPEN: usize = 1001;
    const CMD_TOGGLE_SUPER: usize = 1002;
    const CMD_TOGGLE_CORNER: usize = 1003;
    const CMD_RELOAD: usize = 1004;
    const CMD_EXIT: usize = 1005;

    static CONTROLLER_HWND: AtomicIsize = AtomicIsize::new(0);
    static SUPER_ENABLED: AtomicBool = AtomicBool::new(true);
    static WIN_KEY_DOWN: AtomicBool = AtomicBool::new(false);
    static WIN_COMBO_USED: AtomicBool = AtomicBool::new(false);

    struct ControllerState {
        config: Config,
        apps: Vec<AppEntry>,
        last_corner_trigger: Instant,
        in_corner: bool,
    }

    thread_local! {
        static CTRL_STATE: RefCell<Option<ControllerState>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn ll_keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code >= 0 && SUPER_ENABLED.load(Ordering::Relaxed) {
            let kb = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            let vk = kb.vkCode as u16;
            let msg = wparam.0 as u32;

            if msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN {
                if vk == VK_LWIN.0 || vk == VK_RWIN.0 {
                    if !WIN_KEY_DOWN.swap(true, Ordering::Relaxed) {
                        WIN_COMBO_USED.store(false, Ordering::Relaxed);
                    }
                } else if WIN_KEY_DOWN.load(Ordering::Relaxed) && vk != VK_F24.0 {
                    // User pressed a Win+* combo (e.g. Win+E, Win+R, Win+Tab) -> let Windows handle it
                    WIN_COMBO_USED.store(true, Ordering::Relaxed);
                }
            } else if msg == WM_KEYUP && (vk == VK_LWIN.0 || vk == VK_RWIN.0) {
                let was_down = WIN_KEY_DOWN.swap(false, Ordering::Relaxed);
                let combo = WIN_COMBO_USED.swap(false, Ordering::Relaxed);
                if was_down && !combo {
                    // Suppress Windows Start Menu via harmless dummy keystroke while Win is releasing
                    let dummy = [
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VK_F24,
                                    ..Default::default()
                                },
                            },
                        },
                        INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 {
                                ki: KEYBDINPUT {
                                    wVk: VK_F24,
                                    dwFlags: KEYEVENTF_KEYUP,
                                    ..Default::default()
                                },
                            },
                        },
                    ];
                    SendInput(&dummy, std::mem::size_of::<INPUT>() as i32);

                    let raw = CONTROLLER_HWND.load(Ordering::Relaxed);
                    if raw != 0 {
                        let _ = PostMessageW(HWND(raw as *mut _), WM_TOGGLE_OVERVIEW, WPARAM(0), LPARAM(0));
                    }
                }
            }
        }
        CallNextHookEx(HHOOK::default(), code, wparam, lparam)
    }

    unsafe extern "system" fn controller_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => {
                let _ = PostMessageW(hwnd, WM_TOGGLE_OVERVIEW, WPARAM(0), LPARAM(0));
                LRESULT(0)
            }
            WM_TOGGLE_OVERVIEW => {
                if is_overview_open() {
                    request_close_overview();
                } else {
                    let snapshot = CTRL_STATE.with(|c| {
                        c.borrow()
                            .as_ref()
                            .map(|s| (s.config.clone(), s.apps.clone()))
                    });
                    if let Some((cfg, apps)) = snapshot {
                        run_overview_session(&cfg, &apps);
                    }
                }
                LRESULT(0)
            }
            WM_TIMER if wparam.0 == TIMER_HOT_CORNER => {
                let should_trigger = CTRL_STATE.with(|c| {
                    let mut borrow = c.borrow_mut();
                    let Some(st) = borrow.as_mut() else {
                        return false;
                    };
                    if !st.config.enable_hot_corner || is_overview_open() {
                        return false;
                    }
                    let mut pt = POINT::default();
                    if GetCursorPos(&mut pt).is_err() {
                        return false;
                    }
                    let (ml, mt, _, _) = active_monitor_rect();
                    let sz = st.config.hot_corner_size_px.max(2);
                    let at_corner = pt.x >= ml && pt.x <= ml + sz && pt.y >= mt && pt.y <= mt + sz;

                    if at_corner && !st.in_corner {
                        st.in_corner = true;
                        if st.last_corner_trigger.elapsed() >= Duration::from_millis(600) {
                            if !st.config.ignore_fullscreen_hot_corner || !is_foreground_fullscreen() {
                                st.last_corner_trigger = Instant::now();
                                return true;
                            }
                        }
                    } else if !at_corner {
                        st.in_corner = false;
                    }
                    false
                });
                if should_trigger {
                    let _ = PostMessageW(hwnd, WM_TOGGLE_OVERVIEW, WPARAM(0), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_TRAY => {
                if lparam.0 as u32 == WM_RBUTTONUP {
                    show_tray_menu(hwnd);
                } else if lparam.0 as u32 == windows::Win32::UI::WindowsAndMessaging::WM_LBUTTONUP {
                    let _ = PostMessageW(hwnd, WM_TOGGLE_OVERVIEW, WPARAM(0), LPARAM(0));
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let cmd = wparam.0 & 0xFFFF;
                match cmd {
                    CMD_OPEN => {
                        let _ = PostMessageW(hwnd, WM_TOGGLE_OVERVIEW, WPARAM(0), LPARAM(0));
                    }
                    CMD_TOGGLE_SUPER => {
                        CTRL_STATE.with(|c| {
                            if let Some(st) = c.borrow_mut().as_mut() {
                                st.config.enable_super_key = !st.config.enable_super_key;
                                SUPER_ENABLED.store(st.config.enable_super_key, Ordering::Relaxed);
                                let _ = st.config.save();
                            }
                        });
                    }
                    CMD_TOGGLE_CORNER => {
                        CTRL_STATE.with(|c| {
                            if let Some(st) = c.borrow_mut().as_mut() {
                                st.config.enable_hot_corner = !st.config.enable_hot_corner;
                                let _ = st.config.save();
                            }
                        });
                    }
                    CMD_RELOAD => {
                        let cfg = Config::load_or_create();
                        let apps = index_start_menu_apps();
                        SUPER_ENABLED.store(cfg.enable_super_key, Ordering::Relaxed);
                        CTRL_STATE.with(|c| {
                            if let Some(st) = c.borrow_mut().as_mut() {
                                st.config = cfg;
                                st.apps = apps;
                            }
                        });
                    }
                    CMD_EXIT => {
                        PostQuitMessage(0);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    unsafe fn show_tray_menu(hwnd: HWND) {
        let (super_on, corner_on) = CTRL_STATE.with(|c| {
            c.borrow()
                .as_ref()
                .map(|s| (s.config.enable_super_key, s.config.enable_hot_corner))
                .unwrap_or((true, true))
        });

        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, CMD_OPEN, w!("Open Activities Overview"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(
            menu,
            MF_STRING | if super_on { MF_CHECKED } else { MF_UNCHECKED },
            CMD_TOGGLE_SUPER,
            w!("Super (Win) Key Opens Overview"),
        );
        let _ = AppendMenuW(
            menu,
            MF_STRING | if corner_on { MF_CHECKED } else { MF_UNCHECKED },
            CMD_TOGGLE_CORNER,
            w!("Top-Left Hot Corner"),
        );
        let _ = AppendMenuW(menu, MF_STRING, CMD_RELOAD, w!("Reload Config & App Index"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
        let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("Exit WinOverview"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(menu, TPM_LEFTALIGN | TPM_BOTTOMALIGN, pt.x, pt.y, 0, hwnd, None);
        let _ = DestroyMenu(menu);
    }

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);

        // Ensure single instance
        let _mutex = CreateMutexW(None, true, w!("Global\\WinOverviewRustSingleInstance"));
        if windows::Win32::Foundation::GetLastError()
            == windows::Win32::Foundation::ERROR_ALREADY_EXISTS
        {
            return;
        }

        let cfg = Config::load_or_create();
        SUPER_ENABLED.store(cfg.enable_super_key, Ordering::Relaxed);
        let apps = index_start_menu_apps();

        CTRL_STATE.with(|c| {
            *c.borrow_mut() = Some(ControllerState {
                config: cfg,
                apps,
                last_corner_trigger: Instant::now() - Duration::from_secs(5),
                in_corner: false,
            });
        });

        let hinstance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(controller_wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: CONTROLLER_CLASS,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);

        let Ok(hwnd) = CreateWindowExW(
            Default::default(),
            CONTROLLER_CLASS,
            w!("WinOverviewController"),
            Default::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            hinstance,
            None,
        ) else {
            return;
        };

        CONTROLLER_HWND.store(hwnd.0 as isize, Ordering::Relaxed);

        // System tray icon
        let mut tip = [0u16; 128];
        let tip_str = "WinOverview — GNOME Activities for Windows 11";
        for (i, u) in tip_str.encode_utf16().take(127).enumerate() {
            tip[i] = u;
        }
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_TRAY,
            hIcon: LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
            szTip: tip,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);

        // Fallback hotkey: Ctrl + Alt + Space
        let _ = RegisterHotKey(hwnd, HOTKEY_ID, MOD_CONTROL | MOD_ALT, VK_SPACE.0 as u32);

        // Top-left hot corner poll timer (40ms)
        let _ = SetTimer(hwnd, TIMER_HOT_CORNER, 40, None);

        // Low-level keyboard hook for single-tap Super (Win) key
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), None, 0).ok();

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        if let Some(h) = hook {
            let _ = UnhookWindowsHookEx(h);
        }
        let _ = UnregisterHotKey(hwnd, HOTKEY_ID);
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

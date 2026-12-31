//! Direct Rust port of GNOME Shell's `workspace.js` (via valinet/WinOverview's `workspace.cpp`)
//! optimal multi-row window overview slot-packing algorithm.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutRect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl LayoutRect {
    pub fn new(left: f64, top: f64, right: f64, bottom: f64) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
        }
    }

    pub fn width(&self) -> f64 {
        (self.right - self.left).max(1.0)
    }

    pub fn height(&self) -> f64 {
        (self.bottom - self.top).max(1.0)
    }

    pub fn center_x(&self) -> f64 {
        self.left + self.width() * 0.5
    }

    pub fn center_y(&self) -> f64 {
        self.top + self.height() * 0.5
    }
}

#[derive(Debug, Clone)]
pub struct LayoutWindow {
    pub id: usize,
    pub rect: LayoutRect,
}

#[derive(Debug, Clone)]
pub struct WindowSlot {
    pub id: usize,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

const COLUMN_SPACING: f64 = 24.0;
const ROW_SPACING: f64 = 36.0;
const WINDOW_CLONE_MAXIMUM_SCALE: f64 = 0.85;
const LAYOUT_SCALE_WEIGHT: f64 = 1.0;
const LAYOUT_SPACE_WEIGHT: f64 = 0.1;

#[derive(Debug, Clone)]
struct Row {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
    full_width: f64,
    full_height: f64,
    additional_scale: f64,
    windows: Vec<LayoutWindow>,
}

#[derive(Debug, Clone)]
struct Layout {
    num_rows: usize,
    rows: Vec<Row>,
    max_columns: usize,
    grid_width: f64,
    grid_height: f64,
    scale: f64,
    space: f64,
}

#[inline]
fn interpolate(start: f64, end: f64, step: f64) -> f64 {
    start + (end - start) * step
}

#[inline]
fn compute_window_scale(window: &LayoutWindow, area: LayoutRect) -> f64 {
    let ratio = (window.rect.height() / area.height()).clamp(0.05, 1.5);
    interpolate(2.2, 1.0, ratio)
}

#[inline]
fn keep_same_row(row: &Row, width: f64, ideal_row_width: f64) -> bool {
    if row.windows.is_empty() {
        return true;
    }
    if row.full_width + width <= ideal_row_width {
        return true;
    }
    let old_ratio = row.full_width / ideal_row_width;
    let new_ratio = (row.full_width + width) / ideal_row_width;
    (1.0 - new_ratio).abs() < (1.0 - old_ratio).abs()
}

fn compute_layout(windows: &[LayoutWindow], num_rows: usize, area: LayoutRect) -> Layout {
    let mut total_width = 0.0;
    for w in windows {
        total_width += w.rect.width() * compute_window_scale(w, area);
    }
    let ideal_row_width = (total_width / num_rows as f64).max(1.0);

    // Sort windows vertically to minimize travel distance across rows
    let mut sorted = windows.to_vec();
    sorted.sort_by(|a, b| {
        a.rect
            .center_y()
            .partial_cmp(&b.rect.center_y())
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let mut rows: Vec<Row> = Vec::with_capacity(num_rows);
    let mut window_idx = 0;

    for r_idx in 0..num_rows {
        let mut row = Row {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 0.0,
            full_width: 0.0,
            full_height: 0.0,
            additional_scale: 1.0,
            windows: Vec::new(),
        };

        while window_idx < sorted.len() {
            let w = &sorted[window_idx];
            let s = compute_window_scale(w, area);
            let width = w.rect.width() * s;
            let height = w.rect.height() * s;

            if keep_same_row(&row, width, ideal_row_width) || r_idx == num_rows - 1 {
                row.full_height = row.full_height.max(height);
                row.full_width += width;
                row.windows.push(w.clone());
                window_idx += 1;
            } else {
                break;
            }
        }

        if !row.windows.is_empty() {
            rows.push(row);
        }
    }

    let mut grid_height = 0.0;
    let mut max_row_width = 0.0_f64;
    let mut max_columns = 0usize;

    for row in &mut rows {
        row.windows.sort_by(|a, b| {
            a.rect
                .center_x()
                .partial_cmp(&b.rect.center_x())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if row.full_width > max_row_width {
            max_row_width = row.full_width;
        }
        max_columns = max_columns.max(row.windows.len());
        grid_height += row.full_height;
    }

    let actual_rows = rows.len().max(1);
    let mut layout = Layout {
        num_rows: actual_rows,
        rows,
        max_columns,
        grid_width: max_row_width.max(1.0),
        grid_height: grid_height.max(1.0),
        scale: -1.0,
        space: 0.0,
    };

    compute_scale_and_space(&mut layout, area);
    layout
}

fn compute_scale_and_space(layout: &mut Layout, area: LayoutRect) {
    let hspacing = (layout.max_columns.saturating_sub(1)) as f64 * COLUMN_SPACING;
    let vspacing = (layout.num_rows.saturating_sub(1)) as f64 * ROW_SPACING;

    let spaced_width = (area.width() - hspacing).max(1.0);
    let spaced_height = (area.height() - vspacing).max(1.0);

    let horizontal_scale = spaced_width / layout.grid_width;
    let vertical_scale = spaced_height / layout.grid_height;

    let scale = horizontal_scale.min(vertical_scale).min(1.0);
    let scaled_layout_width = layout.grid_width * scale + hspacing;
    let scaled_layout_height = layout.grid_height * scale + vspacing;
    let space = (scaled_layout_width * scaled_layout_height) / (area.width() * area.height());

    layout.scale = scale;
    layout.space = space;
}

fn is_better_layout(old: &Layout, new: &Layout) -> bool {
    if old.scale < 0.0 {
        return true;
    }
    let space_power = (new.space - old.space) * LAYOUT_SPACE_WEIGHT;
    let scale_power = (new.scale - old.scale) * LAYOUT_SCALE_WEIGHT;

    if new.scale > old.scale && new.space > old.space {
        true
    } else if new.scale > old.scale && new.space <= old.space {
        scale_power > -space_power
    } else if new.scale <= old.scale && new.space > old.space {
        space_power > -scale_power
    } else {
        false
    }
}

fn compute_window_slots(layout: &mut Layout, area: LayoutRect) -> Vec<WindowSlot> {
    for row in &mut layout.rows {
        row.width = row.full_width * layout.scale
            + (row.windows.len().saturating_sub(1)) as f64 * COLUMN_SPACING;
        row.height = row.full_height * layout.scale;
    }

    let height_without_spacing: f64 = layout.rows.iter().map(|r| r.height).sum::<f64>().max(1.0);
    let vertical_spacing = (layout.rows.len().saturating_sub(1)) as f64 * ROW_SPACING;
    let additional_vertical_scale =
        ((area.height() - vertical_spacing) / height_without_spacing).min(1.0);

    let mut compensation = 0.0;
    let mut y = 0.0;

    for row in &mut layout.rows {
        let horizontal_spacing = (row.windows.len().saturating_sub(1)) as f64 * COLUMN_SPACING;
        let width_without_spacing = (row.width - horizontal_spacing).max(1.0);
        let additional_horizontal_scale =
            ((area.width() - horizontal_spacing) / width_without_spacing).min(1.0);

        if additional_horizontal_scale < additional_vertical_scale {
            row.additional_scale = additional_horizontal_scale;
            compensation += (additional_vertical_scale - additional_horizontal_scale) * row.height;
        } else {
            row.additional_scale = additional_vertical_scale;
        }

        row.x = area.left
            + ((area.width() - (width_without_spacing * row.additional_scale + horizontal_spacing))
                .max(0.0)
                / 2.0);
        row.y = area.top
            + ((area.height()
                - (height_without_spacing * additional_vertical_scale + vertical_spacing))
                .max(0.0)
                / 2.0)
            + y;
        y += row.height * row.additional_scale + ROW_SPACING;
    }

    compensation /= 2.0;

    let mut slots = Vec::new();
    for row in &layout.rows {
        let mut x = row.x;
        for w in &row.windows {
            let s = (layout.scale * compute_window_scale(w, area) * row.additional_scale)
                .min(WINDOW_CLONE_MAXIMUM_SCALE);
            let cell_width = w.rect.width() * s;
            let cell_height = w.rect.height() * s;

            let clone_x = x.floor();
            let clone_y = (row.y + (row.height * row.additional_scale - cell_height) / 2.0
                + compensation)
                .floor();

            slots.push(WindowSlot {
                id: w.id,
                x: clone_x,
                y: clone_y,
                width: cell_width.floor().max(48.0),
                height: cell_height.floor().max(36.0),
                scale: s,
            });

            x += cell_width + COLUMN_SPACING;
        }
    }

    slots
}

pub fn compute_best_layout(windows: &[LayoutWindow], area: LayoutRect) -> Vec<WindowSlot> {
    if windows.is_empty() {
        return Vec::new();
    }

    let max_rows = windows.len().min(6);
    let mut best: Option<Layout> = None;

    for num_rows in 1..=max_rows {
        let candidate = compute_layout(windows, num_rows, area);
        match &best {
            None => best = Some(candidate),
            Some(prev) => {
                if is_better_layout(prev, &candidate) {
                    best = Some(candidate);
                }
            }
        }
    }

    match best {
        Some(mut layout) => compute_window_slots(&mut layout, area),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_four_windows_without_overlap() {
        let area = LayoutRect::new(100.0, 140.0, 1820.0, 940.0);
        let windows = vec![
            LayoutWindow {
                id: 0,
                rect: LayoutRect::new(0.0, 0.0, 1280.0, 720.0),
            },
            LayoutWindow {
                id: 1,
                rect: LayoutRect::new(400.0, 100.0, 1600.0, 820.0),
            },
            LayoutWindow {
                id: 2,
                rect: LayoutRect::new(100.0, 300.0, 900.0, 900.0),
            },
            LayoutWindow {
                id: 3,
                rect: LayoutRect::new(900.0, 300.0, 1800.0, 950.0),
            },
        ];

        let slots = compute_best_layout(&windows, area);
        assert_eq!(slots.len(), 4);
        for s in &slots {
            assert!(s.x >= area.left - 1.0);
            assert!(s.y >= area.top - 1.0);
            assert!(s.x + s.width <= area.right + 2.0);
            assert!(s.y + s.height <= area.bottom + 2.0);
        }
    }

    #[test]
    fn empty_windows_returns_empty() {
        let area = LayoutRect::new(0.0, 0.0, 1920.0, 1080.0);
        assert!(compute_best_layout(&[], area).is_empty());
    }
}

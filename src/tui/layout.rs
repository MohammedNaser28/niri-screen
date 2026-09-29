use ratatui::layout::{Constraint, Direction, Layout, Rect};

/// How panes are arranged for the current terminal size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayoutKind {
    /// outputs | layout | settings
    Wide,
    /// outputs | layout, then settings below
    Medium,
    /// stacked: outputs, settings (layout omitted if too short)
    Compact,
}

/// World-to-canvas transform.
///
/// Terminal cell coordinates:
/// `cell = inner_origin + (world - origin) * scale`
/// Inverse:
/// `world = origin + (cell - inner_origin) / scale`
///
/// `scale` is cells per Niri logical pixel. It is applied once for render,
/// hit-testing, and dragging.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub origin_x: f64,
    pub origin_y: f64,
    pub scale: f64,
}

impl Fit {
    /// Logical pixels represented by one terminal cell.
    pub fn world_per_cell(self) -> f64 {
        1.0 / self.scale.max(1e-6)
    }
}

/// Lower bound: a 1920-wide panel stays at least 12 cells wide.
/// Prevents `fit_world` from packing a 10k-pixel gap into one cell.
pub const SCALE_MIN: f64 = 12.0 / 1920.0;
/// Upper bound: a 1920-wide panel is at most 48 cells (avoids filling the
/// pane with a single display).
pub const SCALE_MAX: f64 = 48.0 / 1920.0;

/// World-space rectangle from domain logical geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Axis-aligned bounds in Niri logical coordinates.
///
/// Always includes the world origin `(0, 0)` so a pair of monitors that both
/// sit far from origin (e.g. `7011` and `9126`) is not packed against the
/// canvas origin as if they were a normal side-by-side layout at `x = 0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldBounds {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl WorldBounds {
    pub fn from_rects(rects: &[WorldRect]) -> Self {
        let mut min_x: f64 = 0.0;
        let mut min_y: f64 = 0.0;
        let mut max_x: f64 = 0.0;
        let mut max_y: f64 = 0.0;
        for r in rects {
            min_x = min_x.min(f64::from(r.x));
            min_y = min_y.min(f64::from(r.y));
            max_x = max_x.max(f64::from(r.x.saturating_add(r.w.max(1))));
            max_y = max_y.max(f64::from(r.y.saturating_add(r.h.max(1))));
        }
        Self {
            min_x,
            min_y,
            max_x,
            max_y,
        }
    }

    pub fn width(self) -> f64 {
        (self.max_x - self.min_x).max(1.0)
    }

    pub fn height(self) -> f64 {
        (self.max_y - self.min_y).max(1.0)
    }
}

pub fn classify(area: Rect) -> LayoutKind {
    if area.width >= 140 && area.height >= 28 {
        LayoutKind::Wide
    } else if area.width >= 80 && area.height >= 22 {
        LayoutKind::Medium
    } else {
        LayoutKind::Compact
    }
}

/// Split the body (`area` below header, above footer) into pane rects.
/// `layout` may be zero-sized when the canvas would be unusable.
pub fn split_body(area: Rect, kind: LayoutKind) -> BodyPanes {
    if area.width == 0 || area.height == 0 {
        return BodyPanes {
            outputs: Rect::new(area.x, area.y, 0, 0),
            layout: Rect::new(area.x, area.y, 0, 0),
            settings: Rect::new(area.x, area.y, 0, 0),
        };
    }
    match kind {
        LayoutKind::Wide => {
            let cols = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Length(28),
                    Constraint::Min(24),
                    Constraint::Length(42),
                ])
                .split(area);
            BodyPanes {
                outputs: cols[0],
                layout: cols[1],
                settings: cols[2],
            }
        }
        LayoutKind::Medium => {
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([Constraint::Percentage(55), Constraint::Percentage(45)])
                .split(area);
            let top = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([Constraint::Length(26), Constraint::Min(20)])
                .split(rows[0]);
            BodyPanes {
                outputs: top[0],
                layout: top[1],
                settings: rows[1],
            }
        }
        LayoutKind::Compact => {
            let show_layout = area.height >= 18 && area.width >= 40;
            if show_layout {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([
                        Constraint::Length(6),
                        Constraint::Min(6),
                        Constraint::Min(8),
                    ])
                    .split(area);
                BodyPanes {
                    outputs: rows[0],
                    layout: rows[1],
                    settings: rows[2],
                }
            } else {
                let rows = Layout::default()
                    .direction(Direction::Vertical)
                    .constraints([Constraint::Length(5), Constraint::Min(6)])
                    .split(area);
                BodyPanes {
                    outputs: rows[0],
                    layout: Rect::new(area.x, area.y, 0, 0),
                    settings: rows[1],
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct BodyPanes {
    pub outputs: Rect,
    pub layout: Rect,
    pub settings: Rect,
}

/// Fit world rectangles into a terminal inner size (cells).
///
/// This only chooses a shared [`Fit`] (origin + uniform scale). Relative
/// world geometry is never rewritten per monitor.
///
/// Scale is cells-per-logical-pixel, clamped to [`SCALE_MIN`]..=[`SCALE_MAX`].
pub fn fit_world(rects: &[WorldRect], cols: u16, rows: u16) -> Fit {
    if cols == 0 || rows == 0 {
        return Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: SCALE_MIN,
        };
    }
    let bounds = WorldBounds::from_rects(rects);
    let scale = (f64::from(cols) / bounds.width())
        .min(f64::from(rows) / bounds.height())
        .clamp(SCALE_MIN, SCALE_MAX);
    Fit {
        origin_x: bounds.min_x,
        origin_y: bounds.min_y,
        scale,
    }
}

/// Horizontal cell distance between two world X coordinates at `fit.scale`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn world_dx_cells(a_x: i32, b_x: i32, fit: Fit) -> f64 {
    (f64::from(b_x) - f64::from(a_x)) * fit.scale
}

/// Map a world point to terminal cells (absolute, unrounded).
pub fn world_point_to_cell(x: i32, y: i32, fit: Fit, inner: Rect) -> (f64, f64) {
    (
        f64::from(inner.x) + (f64::from(x) - fit.origin_x) * fit.scale,
        f64::from(inner.y) + (f64::from(y) - fit.origin_y) * fit.scale,
    )
}

/// Inverse of [`world_point_to_cell`].
#[cfg_attr(not(test), allow(dead_code))]
pub fn cell_to_world_point(col: f64, row: f64, fit: Fit, inner: Rect) -> (f64, f64) {
    let s = fit.scale.max(1e-6);
    (
        fit.origin_x + (col - f64::from(inner.x)) / s,
        fit.origin_y + (row - f64::from(inner.y)) / s,
    )
}

fn intersect_i32(x0: i32, y0: i32, x1: i32, y1: i32, inner: Rect) -> Option<Rect> {
    let ix0 = i32::from(inner.x);
    let iy0 = i32::from(inner.y);
    let ix1 = i32::from(inner.x.saturating_add(inner.width));
    let iy1 = i32::from(inner.y.saturating_add(inner.height));
    let x = x0.max(ix0);
    let y = y0.max(iy0);
    let r = x1.min(ix1);
    let b = y1.min(iy1);
    if r > x && b > y {
        Some(Rect {
            x: x as u16,
            y: y as u16,
            width: (r - x) as u16,
            height: (b - y) as u16,
        })
    } else {
        None
    }
}

/// Map a world rect into terminal cells inside `inner`.
///
/// Positions are not clamped onto the pane edge: if the monitor is off-canvas
/// the result is empty. Visible overlap is clipped to `inner`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn world_to_term(rect: WorldRect, fit: Fit, inner: Rect) -> Rect {
    world_to_term_clipped(rect, fit, inner).unwrap_or(Rect {
        x: inner.x,
        y: inner.y,
        width: 0,
        height: 0,
    })
}

pub fn world_to_term_clipped(rect: WorldRect, fit: Fit, inner: Rect) -> Option<Rect> {
    if inner.width == 0 || inner.height == 0 {
        return None;
    }
    let (sx, sy) = world_point_to_cell(rect.x, rect.y, fit, inner);
    let sw = (f64::from(rect.w.max(1)) * fit.scale).max(1.0);
    let sh = (f64::from(rect.h.max(1)) * fit.scale).max(1.0);
    let x0 = sx.round() as i32;
    let y0 = sy.round() as i32;
    let x1 = (sx + sw).round() as i32;
    let y1 = (sy + sh).round() as i32;
    let x1 = x1.max(x0 + 1);
    let y1 = y1.max(y0 + 1);
    intersect_i32(x0, y0, x1, y1, inner)
}

/// Topmost (later) named rect that contains the cell.
pub fn hit_test(
    items: &[(&str, WorldRect)],
    col: u16,
    row: u16,
    fit: Fit,
    inner: Rect,
) -> Option<String> {
    for (name, world) in items.iter().rev() {
        if let Some(r) = world_to_term_clipped(*world, fit, inner) {
            if contains(r, col, row) {
                return Some((*name).to_string());
            }
        }
    }
    None
}

pub fn contains(area: Rect, col: u16, row: u16) -> bool {
    col >= area.x
        && col < area.x.saturating_add(area.width)
        && row >= area.y
        && row < area.y.saturating_add(area.height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wr(x: i32, y: i32, w: i32, h: i32) -> WorldRect {
        WorldRect { x, y, w, h }
    }

    #[test]
    fn classify_breakpoints() {
        assert_eq!(classify(Rect::new(0, 0, 160, 50)), LayoutKind::Wide);
        assert_eq!(classify(Rect::new(0, 0, 100, 30)), LayoutKind::Medium);
        assert_eq!(classify(Rect::new(0, 0, 80, 24)), LayoutKind::Medium);
        assert_eq!(classify(Rect::new(0, 0, 60, 20)), LayoutKind::Compact);
        assert_eq!(classify(Rect::new(0, 0, 40, 12)), LayoutKind::Compact);
    }

    #[test]
    fn split_never_panics_on_tiny_area() {
        let p = split_body(Rect::new(0, 0, 0, 0), LayoutKind::Wide);
        assert_eq!(p.outputs.width, 0);
        let p = split_body(Rect::new(0, 0, 10, 8), LayoutKind::Compact);
        assert!(p.settings.height > 0 || p.outputs.height > 0);
    }

    #[test]
    fn fit_two_side_by_side_1920() {
        let rects = [wr(0, 0, 1920, 1080), wr(1920, 0, 1920, 1080)];
        let fit = fit_world(&rects, 40, 10);
        assert!(fit.scale < 1.0);
        assert_eq!(fit.origin_x, 0.0);
        let a = world_to_term(rects[0], fit, Rect::new(0, 0, 40, 10));
        let b = world_to_term(rects[1], fit, Rect::new(0, 0, 40, 10));
        assert!(
            a.x < b.x,
            "left display should be left of right: {a:?} {b:?}"
        );
        assert!(a.width >= 3 && b.width >= 3);
    }

    #[test]
    fn fit_negative_coordinates() {
        let rects = [wr(-200, -50, 1920, 1080), wr(1720, -50, 800, 600)];
        let fit = fit_world(&rects, 50, 20);
        assert_eq!(fit.origin_x, -200.0);
        let a = world_to_term(rects[0], fit, Rect::new(2, 2, 50, 20));
        assert!(a.x >= 2);
    }

    #[test]
    fn fit_large_gap_does_not_collapse_to_adjacent() {
        let adjacent = [wr(0, 0, 1920, 1080), wr(1920, 0, 1920, 1080)];
        let far = [wr(0, 0, 1920, 1080), wr(11463, -181, 2560, 1440)];
        let fit_adj = fit_world(&adjacent, 40, 12);
        let fit_far = fit_world(&far, 40, 12);
        assert!(fit_far.scale >= SCALE_MIN - 1e-9);
        let gap_adj = world_dx_cells(0, 1920, fit_adj);
        let gap_far = world_dx_cells(0, 11463, fit_far);
        assert!(
            gap_far > gap_adj * 2.0,
            "11463px gap ({gap_far}) must not look like 1920px ({gap_adj})"
        );
        let inner = Rect::new(0, 0, 40, 12);
        let b = world_to_term(far[1], fit_far, inner);
        assert_eq!(b.width, 0, "far monitor must not be packed on-canvas");
    }

    #[test]
    fn reported_9126_1247_keeps_world_and_screen_delta() {
        let edp = wr(0, 0, 1920, 1080);
        let hdmi = wr(9126, 1247, 2560, 1440);
        assert_eq!(hdmi.x - edp.x, 9126);
        assert_eq!(hdmi.y - edp.y, 1247);
        let inner = Rect::new(0, 0, 80, 24);
        let fit = fit_world(&[edp, hdmi], inner.width, inner.height);
        let (ax, ay) = world_point_to_cell(edp.x, edp.y, fit, inner);
        let (bx, by) = world_point_to_cell(hdmi.x, hdmi.y, fit, inner);
        assert!((bx - ax - 9126.0 * fit.scale).abs() < 1e-6);
        assert!((by - ay - 1247.0 * fit.scale).abs() < 1e-6);
        let a = world_to_term(edp, fit, inner);
        let b = world_to_term(hdmi, fit, inner);
        assert!(a.width > 0);
        assert!(b.width > 0);
        assert!(
            i32::from(b.x) >= i32::from(a.x) + i32::from(a.width) + 20,
            "9126px gap must not look adjacent: a={a:?} b={b:?}"
        );
    }

    #[test]
    fn side_by_side_and_centered_below_preserve_delta() {
        let inner = Rect::new(0, 0, 80, 24);
        let a = wr(0, 0, 1920, 1080);
        let beside = wr(1920, 0, 2560, 1440);
        let fit = fit_world(&[a, beside], inner.width, inner.height);
        let (ax, _) = world_point_to_cell(a.x, a.y, fit, inner);
        let (bx, _) = world_point_to_cell(beside.x, beside.y, fit, inner);
        assert!((bx - ax - 1920.0 * fit.scale).abs() < 1e-6);
        let below = wr(-320, 1080, 2560, 1440);
        let fit_b = fit_world(&[a, below], inner.width, inner.height);
        let (ax, ay) = world_point_to_cell(a.x, a.y, fit_b, inner);
        let (cx, cy) = world_point_to_cell(below.x, below.y, fit_b, inner);
        assert!((cx - ax - (-320.0) * fit_b.scale).abs() < 1e-6);
        assert!((cy - ay - 1080.0 * fit_b.scale).abs() < 1e-6);
    }

    #[test]
    fn far_from_origin_pair_is_not_packed_as_side_by_side() {
        let edp = wr(7011, 1373, 1920, 1080);
        let hdmi = wr(9126, 1247, 2560, 1440);
        let inner = Rect::new(0, 0, 50, 20);
        let fit = fit_world(&[edp, hdmi], inner.width, inner.height);
        assert_eq!(fit.origin_x, 0.0);
        assert_eq!(fit.origin_y, 0.0);
        let (ex, _) = world_point_to_cell(edp.x, edp.y, fit, inner);
        let (hx, _) = world_point_to_cell(hdmi.x, hdmi.y, fit, inner);
        assert!(
            ex > 10.0,
            "eDP at x=7011 must not sit on the canvas origin: ex={ex} scale={}",
            fit.scale
        );
        assert!((hx - ex - 2115.0 * fit.scale).abs() < 1e-6);
        let adjacent = [wr(0, 0, 1920, 1080), wr(1920, 0, 2560, 1440)];
        let fit_adj = fit_world(&adjacent, inner.width, inner.height);
        let (ax, _) = world_point_to_cell(0, 0, fit_adj, inner);
        assert!(
            ex > ax + 5.0,
            "absolute 7011 layout must not match a 0/1920 packing (ex={ex} ax={ax})"
        );
    }

    #[test]
    fn relative_geometry_doubles_with_same_scale() {
        let fit = Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 0.01,
        };
        let d1 = world_dx_cells(0, 1920, fit);
        let d2 = world_dx_cells(0, 3840, fit);
        assert!((d2 - 2.0 * d1).abs() < 1e-9);
    }

    #[test]
    fn world_canvas_roundtrip_samples() {
        let inner = Rect::new(3, 2, 50, 18);
        let fit = Fit {
            origin_x: -200.0,
            origin_y: 10.0,
            scale: 0.0125,
        };
        for (x, y) in [
            (0, 0),
            (1920, 1080),
            (-200, -50),
            (11463, -181),
            (10_000, 0),
        ] {
            let (c, r) = world_point_to_cell(x, y, fit, inner);
            let (wx, wy) = cell_to_world_point(c, r, fit, inner);
            assert!((wx - f64::from(x)).abs() < 1e-6, "{wx} vs {x}");
            assert!((wy - f64::from(y)).abs() < 1e-6, "{wy} vs {y}");
        }
    }

    #[test]
    fn rotated_portrait_is_taller_than_landscape() {
        let land = wr(0, 0, 1920, 1080);
        let port = wr(2000, 0, 1080, 1920);
        let fit = fit_world(&[land, port], 80, 24);
        let inner = Rect::new(0, 0, 80, 24);
        let a = world_to_term(land, fit, inner);
        let b = world_to_term(port, fit, inner);
        assert!(b.height >= a.height, "portrait {b:?} vs landscape {a:?}");
    }

    #[test]
    fn single_display_fits() {
        let fit = fit_world(&[wr(0, 0, 1920, 1080)], 20, 8);
        let r = world_to_term(wr(0, 0, 1920, 1080), fit, Rect::new(0, 0, 20, 8));
        assert!(r.width >= 3 && r.height >= 2);
        assert!(r.x + r.width <= 20);
        assert!(r.y + r.height <= 8);
    }

    #[test]
    fn requested_terminal_sizes_split_safely() {
        for (w, h) in [(80, 24), (100, 30), (120, 40), (160, 50)] {
            let kind = classify(Rect::new(0, 0, w, h));
            let p = split_body(Rect::new(0, 0, w, h), kind);
            let used = p.outputs.area() + p.layout.area() + p.settings.area();
            assert!(used > 0, "{w}x{h} produced empty panes");
        }
    }

    #[test]
    fn wide_layout_has_three_panes() {
        let p = split_body(Rect::new(0, 0, 160, 40), LayoutKind::Wide);
        assert!(p.outputs.width > 0 && p.layout.width > 0 && p.settings.width > 0);
        assert_eq!(p.outputs.y, p.layout.y);
    }

    #[test]
    fn off_canvas_is_clipped_not_stuck_to_edge() {
        let fit = Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 1.0,
        };
        let r = world_to_term(wr(-400, 0, 10, 10), fit, Rect::new(0, 0, 40, 10));
        assert_eq!(r.width, 0);
        assert_eq!(r.height, 0);
    }

    #[test]
    fn world_cell_inverse_zero_origin() {
        let inner = Rect::new(0, 0, 80, 24);
        let fit = Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 0.02,
        };
        let (c, r) = world_point_to_cell(1920, 1080, fit, inner);
        let (x, y) = cell_to_world_point(c, r, fit, inner);
        assert!((x - 1920.0).abs() < 1e-6);
        assert!((y - 1080.0).abs() < 1e-6);
    }
}

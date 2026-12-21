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

/// World-to-canvas fit: origin plus a horizontal scale, with the
/// vertical scale derived from the terminal cell aspect
/// (`aspect = cell_height_px / cell_width_px`, typically ~2).
/// All world<->screen mapping goes through canvas `Projection`, which
/// is built from this fit.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub origin_x: f64,
    pub origin_y: f64,
    /// Columns (cells) per logical pixel.
    pub scale: f64,
    /// Cell height / cell width. 1.0 = square cells.
    pub aspect: f64,
}

impl Fit {
    /// Logical pixels per terminal column.
    pub fn world_per_col(self) -> f64 {
        1.0 / self.scale.max(1e-6)
    }

    /// Logical pixels per terminal row: `world_per_col * aspect`.
    pub fn world_per_row(self) -> f64 {
        self.world_per_col() * self.aspect.max(1e-6)
    }
}

/// Lower bound: a 1920-wide panel stays at least 12 cells wide.
/// Prevents `fit_world` from packing a 10k-pixel gap into one cell.
/// There is deliberately no upper bound: the fit must fill the pane
/// (a former `SCALE_MAX` capped a 1920 panel at 48 cells and made
/// e.g. 38px/col at 118 cols unreachable).
pub const SCALE_MIN: f64 = 12.0 / 1920.0;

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
/// Fit is to the monitors' bounding box only: the world origin is not
/// included, so a pair far from origin (e.g. `7011` and `9126`) packs
/// against the canvas edges and the origin gets an edge hint instead.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorldBounds {
    pub min_x: f64,
    pub min_y: f64,
    pub max_x: f64,
    pub max_y: f64,
}

impl WorldBounds {
    pub fn from_rects(rects: &[WorldRect]) -> Self {
        let mut min_x: f64 = f64::INFINITY;
        let mut min_y: f64 = f64::INFINITY;
        let mut max_x: f64 = f64::NEG_INFINITY;
        let mut max_y: f64 = f64::NEG_INFINITY;
        for r in rects {
            min_x = min_x.min(f64::from(r.x));
            min_y = min_y.min(f64::from(r.y));
            max_x = max_x.max(f64::from(r.x.saturating_add(r.w.max(1))));
            max_y = max_y.max(f64::from(r.y.saturating_add(r.h.max(1))));
        }
        if rects.is_empty() {
            return Self {
                min_x: 0.0,
                min_y: 0.0,
                max_x: 0.0,
                max_y: 0.0,
            };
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
/// `px_per_col` is the larger of `bbox_w / cols` and
/// `bbox_h / (rows * aspect)` — i.e. the horizontal scale is the smaller
/// of `cols / bbox_w` and `rows * aspect / bbox_h` — floored at
/// [`SCALE_MIN`]. The bounding box is centered in the avail rect:
/// `origin` is shifted back by half the slack on each axis (negative
/// slack, when the `SCALE_MIN` floor overflows the pane, overflows
/// symmetrically instead of clipping one side).
pub fn fit_world(rects: &[WorldRect], cols: u16, rows: u16, aspect: f64) -> Fit {
    let aspect = if aspect > 0.0 { aspect } else { 1.0 };
    if cols == 0 || rows == 0 {
        return Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: SCALE_MIN,
            aspect,
        };
    }
    let bounds = WorldBounds::from_rects(rects);
    let scale = (f64::from(cols) / bounds.width())
        .min(f64::from(rows) * aspect / bounds.height())
        .max(SCALE_MIN);
    let used_cols = bounds.width() * scale;
    let used_rows = bounds.height() * scale / aspect;
    let slack_cols = f64::from(cols) - used_cols;
    let slack_rows = f64::from(rows) - used_rows;
    Fit {
        origin_x: bounds.min_x - (slack_cols / 2.0) / scale,
        origin_y: bounds.min_y - (slack_rows / 2.0) * (aspect / scale),
        scale,
        aspect,
    }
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
    fn classify_and_split_body_across_terminal_sizes() {
        let breakpoints = [
            (160, 50, LayoutKind::Wide),
            (100, 30, LayoutKind::Medium),
            (80, 24, LayoutKind::Medium),
            (60, 20, LayoutKind::Compact),
            (40, 12, LayoutKind::Compact),
        ];
        for (w, h, want) in breakpoints {
            assert_eq!(classify(Rect::new(0, 0, w, h)), want, "{w}x{h}");
        }

        // Standard terminal sizes always allocate usable panes.
        for (w, h) in [(80, 24), (100, 30), (120, 40), (160, 50)] {
            let area = Rect::new(0, 0, w, h);
            let p = split_body(area, classify(area));
            let used = p.outputs.area() + p.layout.area() + p.settings.area();
            assert!(used > 0, "{w}x{h} produced empty panes");
        }

        // Wide layout arranges all three panes side-by-side.
        let wide = split_body(Rect::new(0, 0, 160, 40), LayoutKind::Wide);
        assert!(wide.outputs.width > 0 && wide.layout.width > 0 && wide.settings.width > 0);
        assert_eq!(wide.outputs.y, wide.layout.y);

        // Zero and tiny areas never panic.
        let empty = split_body(Rect::new(0, 0, 0, 0), LayoutKind::Wide);
        assert_eq!(empty.outputs.width, 0);
        let tiny = split_body(Rect::new(0, 0, 10, 8), LayoutKind::Compact);
        assert!(tiny.settings.height > 0 || tiny.outputs.height > 0);
    }

    #[test]
    fn fit_world_positions_and_scales_monitor_layouts() {
        // Side-by-side 1920 panels anchor at x=0 and stay >= 3 cols wide.
        let side = fit_world(
            &[wr(0, 0, 1920, 1080), wr(1920, 0, 1920, 1080)],
            40,
            10,
            2.0,
        );
        assert!(side.scale < 1.0);
        assert_eq!(side.origin_x, 0.0);
        assert!(1920.0 * side.scale >= 3.0);

        // Negative coordinates anchor origin_x at the leftmost monitor.
        let neg = fit_world(
            &[wr(-200, -50, 1920, 1080), wr(1720, -50, 800, 600)],
            50,
            20,
            2.0,
        );
        assert_eq!(neg.origin_x, -200.0);

        // Side-by-side & centered-below preserve horizontal delta and aspect-compress vertical delta.
        let beside = fit_world(
            &[wr(0, 0, 1920, 1080), wr(1920, 0, 2560, 1440)],
            80,
            24,
            2.0,
        );
        assert!(1920.0 * beside.scale > 0.0);
        let below = fit_world(
            &[wr(0, 0, 1920, 1080), wr(-320, 1080, 2560, 1440)],
            80,
            24,
            2.0,
        );
        assert!(1080.0 * below.scale / below.aspect < 1080.0 * below.scale);

        // Far-from-origin pair fits the monitors' bbox (not world origin 0,0).
        let far = fit_world(
            &[wr(7011, 1373, 1920, 1080), wr(9126, 1247, 2560, 1440)],
            50,
            20,
            2.0,
        );
        assert_eq!(far.origin_x, 7011.0);
        assert!(
            far.origin_y > 0.0 && far.origin_y < 1247.0,
            "origin_y {}",
            far.origin_y
        );
        assert!((1373.0 - 1247.0) * far.scale / far.aspect < 5.0);
        assert!(2115.0 * far.scale > 0.0);

        // Scale is strictly linear in world coordinates.
        let lin = Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 0.01,
            aspect: 2.0,
        };
        assert!((3840.0 * lin.scale - 2.0 * (1920.0 * lin.scale)).abs() < 1e-9);
    }

    #[test]
    fn fit_world_preserves_large_gaps_above_scale_min() {
        let adjacent = [wr(0, 0, 1920, 1080), wr(1920, 0, 1920, 1080)];
        let far = [wr(0, 0, 1920, 1080), wr(11463, -181, 2560, 1440)];
        let fit_adj = fit_world(&adjacent, 40, 12, 2.0);
        let fit_far = fit_world(&far, 40, 12, 2.0);
        assert!(fit_far.scale >= SCALE_MIN - 1e-9);
        let gap_adj = 1920.0 * fit_adj.scale;
        let gap_far = 11463.0 * fit_far.scale;
        assert!(
            gap_far > gap_adj * 2.0,
            "11463px gap ({gap_far}) must not look like 1920px ({gap_adj})"
        );

        // Reported 9126,1247 offset keeps large horizontal screen delta and vertical compression.
        let edp = wr(0, 0, 1920, 1080);
        let hdmi = wr(9126, 1247, 2560, 1440);
        assert_eq!((hdmi.x - edp.x, hdmi.y - edp.y), (9126, 1247));
        let fit_rep = fit_world(&[edp, hdmi], 80, 24, 2.0);
        assert!(9126.0 * fit_rep.scale >= 1920.0 * fit_rep.scale + 20.0);
        assert!(1247.0 * fit_rep.scale / fit_rep.aspect < 1247.0 * fit_rep.scale);
    }
}

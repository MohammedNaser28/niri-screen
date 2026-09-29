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

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fit {
    pub origin_x: f64,
    pub origin_y: f64,
    pub scale: f64,
}

/// World-space rectangle from domain logical geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorldRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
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
/// Scale is cells-per-world-pixel, never greater than 1.0 so a 10px box
/// does not explode on a large canvas; small canvases shrink the layout.
pub fn fit_world(rects: &[WorldRect], cols: u16, rows: u16) -> Fit {
    if rects.is_empty() || cols == 0 || rows == 0 {
        return Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 1.0,
        };
    }
    let min_x = rects.iter().map(|r| r.x).min().unwrap_or(0);
    let min_y = rects.iter().map(|r| r.y).min().unwrap_or(0);
    let max_x = rects
        .iter()
        .map(|r| r.x.saturating_add(r.w.max(1)))
        .max()
        .unwrap_or(1);
    let max_y = rects
        .iter()
        .map(|r| r.y.saturating_add(r.h.max(1)))
        .max()
        .unwrap_or(1);
    let virt_w = (max_x - min_x).max(1) as f64;
    let virt_h = (max_y - min_y).max(1) as f64;
    let scale = (f64::from(cols) / virt_w)
        .min(f64::from(rows) / virt_h)
        .clamp(1e-6, 1.0);
    Fit {
        origin_x: f64::from(min_x),
        origin_y: f64::from(min_y),
        scale,
    }
}

/// Map a world rect into terminal cells inside `inner`, with a minimum size.
pub fn world_to_term(rect: WorldRect, fit: Fit, inner: Rect) -> Rect {
    let sx = f64::from(inner.x) + (f64::from(rect.x) - fit.origin_x) * fit.scale;
    let sy = f64::from(inner.y) + (f64::from(rect.y) - fit.origin_y) * fit.scale;
    let sw = (f64::from(rect.w.max(1)) * fit.scale).max(3.0);
    let sh = (f64::from(rect.h.max(1)) * fit.scale).max(2.0);
    let x = sx.round().clamp(
        f64::from(inner.x),
        f64::from(inner.right().saturating_sub(1)),
    ) as u16;
    let y = sy.round().clamp(
        f64::from(inner.y),
        f64::from(inner.bottom().saturating_sub(1)),
    ) as u16;
    let mut w = sw.round().max(1.0) as u16;
    let mut h = sh.round().max(1.0) as u16;
    w = w.min(inner.right().saturating_sub(x));
    h = h.min(inner.bottom().saturating_sub(y));
    Rect {
        x,
        y,
        width: w,
        height: h,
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
    fn fit_large_gap_shrinks_both() {
        let rects = [wr(0, 0, 100, 100), wr(10000, 0, 100, 100)];
        let fit = fit_world(&rects, 40, 10);
        let a = world_to_term(rects[0], fit, Rect::new(0, 0, 40, 10));
        let b = world_to_term(rects[1], fit, Rect::new(0, 0, 40, 10));
        assert!(a.x + a.width <= 40);
        assert!(b.x + b.width <= 40);
        assert!(b.x > a.x);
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
}

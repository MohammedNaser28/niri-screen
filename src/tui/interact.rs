//! Layout-editor interaction: move sessions and drag math live here.
//! Rendering stays in `canvas`; Core still owns the draft.

use super::layout::Fit;

/// Fine / coarse / large world-unit steps for keyboard movement.
pub const MOVE_STEP_FINE: i32 = 1;
pub const MOVE_STEP_COARSE: i32 = 10;
pub const MOVE_STEP_LARGE: i32 = 100;

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Interaction {
    #[default]
    Idle,
    Moving(MoveSession),
    /// Mirror picking: source is the output being cloned from,
    /// `target_idx` the index (into Core outputs) currently picked.
    Mirror(MirrorSession),
}

impl Interaction {
    pub fn is_moving(&self) -> bool {
        matches!(self, Self::Moving(_))
    }

    pub fn moving(&self) -> Option<&MoveSession> {
        match self {
            Self::Moving(s) => Some(s),
            Self::Idle | Self::Mirror(_) => None,
        }
    }

    pub fn mirror(&self) -> Option<&MirrorSession> {
        match self {
            Self::Mirror(s) => Some(s),
            _ => None,
        }
    }

    pub fn mirror_mut(&mut self) -> Option<&mut MirrorSession> {
        match self {
            Self::Mirror(s) => Some(s),
            _ => None,
        }
    }

    pub fn is_mirroring(&self) -> bool {
        matches!(self, Self::Mirror(_))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MirrorSession {
    pub source: String,
    pub target_idx: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MoveSession {
    pub output_name: String,
    /// Draft position when the session started (Esc restores this).
    pub start_x: i32,
    pub start_y: i32,
    /// Frozen canvas fit for the whole session.
    pub fit: Fit,
    /// Pointer cell when a mouse drag started.
    pub mouse: Option<(u16, u16)>,
}

impl MoveSession {
    /// World position from the original pointer cell to `col,row`.
    pub fn position_for_mouse(&self, col: u16, row: u16) -> (i32, i32) {
        drag_world_position(
            self.start_x,
            self.start_y,
            self.mouse.map(|(c, _)| c).unwrap_or(col),
            self.mouse.map(|(_, r)| r).unwrap_or(row),
            col,
            row,
            &self.fit,
        )
    }
}

pub fn move_step(shift: bool, ctrl: bool) -> i32 {
    if ctrl {
        MOVE_STEP_LARGE
    } else if shift {
        MOVE_STEP_COARSE
    } else {
        MOVE_STEP_FINE
    }
}

/// Convert a terminal-cell delta into world pixels, through the
/// canvas `Projection` (the single world<->screen mapping): columns
/// use `fit.scale`, rows use `fit.scale / fit.aspect`.
pub fn world_delta_from_cell_delta(dcol: f64, drow: f64, fit: &Fit) -> (f64, f64) {
    let projection = super::canvas::Projection::new(fit, ratatui::layout::Rect::new(0, 0, 1, 1));
    let (x1, y1) = projection.to_world(dcol, drow);
    let (x0, y0) = projection.to_world(0.0, 0.0);
    (x1 - x0, y1 - y0)
}

/// Relative drag: `initial_position + world_delta(initial_mouse → current)`.
///
/// Rounding happens once on the total delta, not per event.
pub fn drag_world_position(
    origin_x: i32,
    origin_y: i32,
    start_col: u16,
    start_row: u16,
    col: u16,
    row: u16,
    fit: &Fit,
) -> (i32, i32) {
    let (dx, dy) = world_delta_from_cell_delta(
        f64::from(col) - f64::from(start_col),
        f64::from(row) - f64::from(start_row),
        fit,
    );
    (
        origin_x.saturating_add(dx.round() as i32),
        origin_y.saturating_add(dy.round() as i32),
    )
}

pub fn nudge_position(x: i32, y: i32, dx: i32, dy: i32, step: i32) -> (i32, i32) {
    (
        x.saturating_add(dx.saturating_mul(step)),
        y.saturating_add(dy.saturating_mul(step)),
    )
}

#[cfg(test)]
mod tests {
    use super::super::canvas::Projection;
    use super::super::layout::{contains, fit_world, WorldRect};
    use super::*;
    use ratatui::layout::Rect;

    fn fit_1() -> Fit {
        Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 1.0,
            aspect: 1.0,
        }
    }

    #[test]
    fn cell_delta_inverts_at_unit_scale() {
        let (dx, dy) = world_delta_from_cell_delta(10.0, -4.0, &fit_1());
        assert_eq!(dx, 10.0);
        assert_eq!(dy, -4.0);
    }

    #[test]
    fn canvas_delta_inverts_half_scale() {
        let fit = Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 0.5,
            aspect: 1.0,
        };
        let (dx, dy) = world_delta_from_cell_delta(10.0, 0.0, &fit);
        assert!((dx - 20.0).abs() < 1e-9);
        assert_eq!(dy, 0.0);
        let (dx, dy) = world_delta_from_cell_delta(0.0, -4.0, &fit);
        assert_eq!(dx, 0.0);
        assert!((dy - -8.0).abs() < 1e-9);
        let (dx, _dy) = world_delta_from_cell_delta(
            10.0,
            0.0,
            &Fit {
                origin_x: 0.0,
                origin_y: 0.0,
                scale: 1.0,
                aspect: 1.0,
            },
        );
        assert!((dx - 10.0).abs() < 1e-9);
        let (dx, _dy) = world_delta_from_cell_delta(
            10.0,
            0.0,
            &Fit {
                origin_x: 0.0,
                origin_y: 0.0,
                scale: 2.0,
                aspect: 1.0,
            },
        );
        assert!((dx - 5.0).abs() < 1e-9);
    }

    #[test]
    fn drag_from_nonzero_origin_is_relative() {
        let fit = Fit {
            origin_x: 7011.0,
            origin_y: 1373.0,
            scale: 0.01,
            aspect: 1.0,
        };
        // 100 cells right at 0.01 → 10000 world, added to initial 500,-200
        assert_eq!(
            drag_world_position(500, -200, 10, 10, 110, 10, &fit),
            (10500, -200)
        );
        assert_eq!(
            drag_world_position(500, -200, 10, 10, 0, 12, &fit),
            (-500, 0)
        );
    }

    #[test]
    fn drag_right_left_up_down_diagonal() {
        let fit = fit_1();
        assert_eq!(
            drag_world_position(100, 50, 10, 10, 15, 10, &fit),
            (105, 50)
        );
        assert_eq!(drag_world_position(100, 50, 10, 10, 5, 10, &fit), (95, 50));
        assert_eq!(drag_world_position(100, 50, 10, 10, 10, 6, &fit), (100, 46));
        assert_eq!(
            drag_world_position(100, 50, 10, 10, 10, 14, &fit),
            (100, 54)
        );
        assert_eq!(drag_world_position(100, 50, 10, 10, 12, 8, &fit), (102, 48));
    }

    #[test]
    fn drag_fractional_scale_rounds_total_delta() {
        let fit = Fit {
            origin_x: 0.0,
            origin_y: 0.0,
            scale: 0.1,
            aspect: 1.0,
        };
        // 3 cells / 0.1 = 30 world
        assert_eq!(drag_world_position(0, 0, 0, 0, 3, 0, &fit), (30, 0));
    }

    #[test]
    fn drag_can_go_negative() {
        let fit = fit_1();
        assert_eq!(drag_world_position(5, 5, 10, 10, 0, 0, &fit), (-5, -5));
    }

    #[test]
    fn nudge_fine_coarse_and_repeat() {
        let mut p = (0, 0);
        p = nudge_position(p.0, p.1, 1, 0, MOVE_STEP_FINE);
        assert_eq!(p, (1, 0));
        p = nudge_position(p.0, p.1, 0, 1, MOVE_STEP_COARSE);
        assert_eq!(p, (1, 10));
        p = nudge_position(p.0, p.1, 1, 0, MOVE_STEP_LARGE);
        assert_eq!(p, (101, 10));
        p = nudge_position(p.0, p.1, 1, 0, MOVE_STEP_FINE);
        p = nudge_position(p.0, p.1, 1, 0, MOVE_STEP_FINE);
        assert_eq!(p, (103, 10));
    }

    #[test]
    fn cancel_keeps_session_start_not_current() {
        let session = MoveSession {
            output_name: "eDP-1".into(),
            start_x: 10,
            start_y: 20,
            fit: fit_1(),
            mouse: None,
        };
        let current = (99, 98);
        let restored = (session.start_x, session.start_y);
        assert_ne!(current, restored);
        assert_eq!(restored, (10, 20));
    }

    #[test]
    fn world_cell_roundtrip_positive_and_negative() {
        let inner = Rect::new(5, 5, 40, 20);
        let fit = Fit {
            origin_x: -200.0,
            origin_y: -50.0,
            scale: 0.05,
            aspect: 1.0,
        };
        let projection = Projection::new(&fit, inner);
        for (x, y) in [(0, 0), (-200, -50), (1720, 100), (10_000, 0)] {
            let (c, r) = projection.to_screen(x, y);
            let (wx, wy) = projection.to_world(c, r);
            assert!((wx - f64::from(x)).abs() < 1e-6, "{wx} vs {x}");
            assert!((wy - f64::from(y)).abs() < 1e-6, "{wy} vs {y}");
        }
    }

    #[test]
    fn frozen_fit_does_not_follow_moved_rect() {
        let a = WorldRect {
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        };
        let b = WorldRect {
            x: 200,
            y: 0,
            w: 100,
            h: 100,
        };
        let fit0 = fit_world(&[a, b], 40, 10, 1.0);
        let moved = WorldRect {
            x: 5000,
            y: 0,
            w: 100,
            h: 100,
        };
        let fit1 = fit_world(&[moved, b], 40, 10, 1.0);
        assert_ne!(fit0.scale, fit1.scale);
        // Session keeps fit0 even though the live layout would refit.
        let session = MoveSession {
            output_name: "A".into(),
            start_x: 0,
            start_y: 0,
            fit: fit0,
            mouse: None,
        };
        assert_eq!(session.fit, fit0);
        assert_ne!(session.fit, fit1);
    }

    #[test]
    fn hit_inside_border_outside_and_overlap() {
        let inner = Rect::new(0, 0, 40, 20);
        let fit = fit_1();
        let items = [
            (
                "A",
                WorldRect {
                    x: 0,
                    y: 0,
                    w: 10,
                    h: 8,
                },
            ),
            (
                "B",
                WorldRect {
                    x: 5,
                    y: 0,
                    w: 10,
                    h: 8,
                },
            ),
        ];
        let projection = Projection::new(&fit, inner);
        assert_eq!(projection.hit_test(&items, 1, 1).as_deref(), Some("A"));
        assert_eq!(projection.hit_test(&items, 12, 1).as_deref(), Some("B"));
        // Overlap: later item wins (drawn on top).
        assert_eq!(projection.hit_test(&items, 7, 1).as_deref(), Some("B"));
        assert!(projection.hit_test(&items, 39, 19).is_none());
        let ra = projection.rect_clipped(items[0].1).unwrap();
        assert!(contains(ra, ra.x, ra.y), "border is hittable");
    }

    #[test]
    fn hit_negative_world_and_rotated_rect() {
        let inner = Rect::new(0, 0, 40, 20);
        let fit = Fit {
            origin_x: -100.0,
            origin_y: -50.0,
            scale: 1.0,
            aspect: 1.0,
        };
        let items = [(
            "A",
            WorldRect {
                x: -100,
                y: -50,
                w: 10,
                h: 8,
            },
        )];
        let projection = Projection::new(&fit, inner);
        assert_eq!(projection.hit_test(&items, 1, 1).as_deref(), Some("A"));
        assert!(projection.hit_test(&items, 30, 1).is_none());
        let rot = [(
            "P",
            WorldRect {
                x: 0,
                y: 0,
                w: 8,
                h: 16,
            },
        )];
        let fit0 = fit_1();
        let projection = Projection::new(&fit0, inner);
        let land = projection
            .rect_clipped(WorldRect {
                x: 0,
                y: 0,
                w: 16,
                h: 8,
            })
            .unwrap();
        let port = projection.rect_clipped(rot[0].1).unwrap();
        assert!(port.height > land.height);
        assert_eq!(projection.hit_test(&rot, 2, 10).as_deref(), Some("P"));
    }
}

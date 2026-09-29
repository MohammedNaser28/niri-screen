use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;

use super::layout::{fit_world, world_point_to_cell, world_to_term_clipped, WorldRect};
use super::theme::Theme;
use super::App;

pub struct CanvasItem {
    pub name: String,
    pub world: WorldRect,
    pub selected: bool,
    pub niri_focused: bool,
    pub hovered: bool,
    pub moving: bool,
}

impl App {
    pub(super) fn ensure_viewport(&mut self) {
        if self.interaction.is_moving() {
            return;
        }
        let inner = self.hits.layout_inner;
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        if self.viewport.is_none() {
            self.refit_viewport();
        }
    }

    pub(super) fn refit_viewport(&mut self) {
        let inner = self.hits.layout_inner;
        if inner.width == 0 || inner.height == 0 {
            return;
        }
        let worlds: Vec<WorldRect> = self.canvas_items().iter().map(|i| i.world).collect();
        self.viewport = Some(fit_world(&worlds, inner.width, inner.height));
    }

    pub(super) fn canvas_fit(&self) -> super::layout::Fit {
        if let Some(m) = self.interaction.moving() {
            return m.fit;
        }
        if let Some(fit) = self.viewport {
            return fit;
        }
        let inner = self.hits.layout_inner;
        let worlds: Vec<WorldRect> = self.canvas_items().iter().map(|i| i.world).collect();
        fit_world(&worlds, inner.width, inner.height)
    }

    pub(super) fn draw_canvas(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        if area.width < 4 || area.height < 3 {
            return;
        }
        let moving = self.interaction.is_moving();
        let active = self.focus == super::focus::Focus::Layout || moving;
        let items = self.canvas_items();
        let fit = self.canvas_fit();
        let inner_guess = if area.width > 2 && area.height > 2 {
            Rect {
                x: area.x.saturating_add(1),
                y: area.y.saturating_add(1),
                width: area.width.saturating_sub(2),
                height: area.height.saturating_sub(2),
            }
        } else {
            area
        };
        let off = items
            .iter()
            .filter(|i| world_to_term_clipped(i.world, fit, inner_guess).is_none())
            .count();
        let px = fit.world_per_cell().round() as i32;
        let title = if let Some(m) = self.interaction.moving() {
            let pos = self
                .core
                .draft()
                .map(|d| format!("{},{}", d.position.x, d.position.y))
                .unwrap_or_default();
            format!(" Layout  moving {}  {} ", m.output_name, pos)
        } else if off > 0 {
            format!(
                " Layout  origin {},{}  1c~{px}px  {off} off-canvas ",
                fit.origin_x.round() as i32,
                fit.origin_y.round() as i32
            )
        } else {
            format!(
                " Layout  origin {},{}  1c~{px}px ",
                fit.origin_x.round() as i32,
                fit.origin_y.round() as i32
            )
        };
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_type(if moving {
                BorderType::Double
            } else {
                BorderType::Rounded
            })
            .border_style(if moving {
                theme.warning
            } else {
                theme.border(active)
            });
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width < 6 || inner.height < 3 {
            return;
        }

        if items.is_empty() {
            f.render_widget(
                Paragraph::new("No enabled outputs").style(theme.muted),
                inner,
            );
            return;
        }

        let buf = f.buffer_mut();
        draw_world_origin(buf, fit, inner, theme);
        // Outputs in overlapping draft pairs, for the restrained warning
        // border below. Geometry is untouched; only the border color
        // changes, and never while a drag is in progress.
        let overlapping: std::collections::HashSet<String> = self
            .core
            .layout_overlaps()
            .iter()
            .flat_map(|o| [o.first.clone(), o.second.clone()])
            .collect();
        let mut off_row = inner.y;
        for item in &items {
            let Some(r) = canvas_rect(item, fit, inner) else {
                let hint = format!("{} {},{}  off", item.name, item.world.x, item.world.y);
                buf.set_stringn(inner.x, off_row, &hint, inner.width as usize, theme.muted);
                off_row = off_row.saturating_add(1);
                if off_row >= inner.bottom() {
                    break;
                }
                continue;
            };
            if r.width == 0 || r.height == 0 {
                continue;
            }
            // State changes styling only: the rectangle comes from
            // `canvas_rect` (world geometry + fit) and is identical for
            // normal, selected, focused, hovered, and moving monitors.
            // Exactly one border is drawn per monitor. Selected and moving
            // use the double border (in accent vs. warning); all other
            // states share the single border with semantic colors. The
            // interior is never filled: monitors keep the canvas
            // background so the canvas reads as a diagram, not cards.
            // An overlapping draft pair is shown with the semantic
            // warning border (same rectangle, no fill, no extra box).
            let mut style = item_style(item, theme);
            if !item.moving && overlapping.contains(&item.name) {
                style = theme.warning.add_modifier(Modifier::BOLD);
            }
            let strong = item.selected || item.moving;
            let x1 = r.x;
            let y1 = r.y;
            let x2 = r.x.saturating_add(r.width.saturating_sub(1));
            let y2 = r.y.saturating_add(r.height.saturating_sub(1));
            let hch = if strong { '═' } else { '─' };
            let vch = if strong { '║' } else { '│' };
            for cx in x1..=x2 {
                if cx < area.right() && y1 < area.bottom() {
                    let c = &mut buf[(cx, y1)];
                    c.set_char(hch);
                    c.set_style(style);
                }
                if y2 < area.bottom() && y2 != y1 {
                    let c = &mut buf[(cx, y2)];
                    c.set_char(hch);
                    c.set_style(style);
                }
            }
            for cy in y1..=y2 {
                if x1 < area.right() && cy < area.bottom() {
                    let c = &mut buf[(x1, cy)];
                    c.set_char(vch);
                    c.set_style(style);
                }
                if x2 < area.right() && x2 != x1 && cy < area.bottom() {
                    let c = &mut buf[(x2, cy)];
                    c.set_char(vch);
                    c.set_style(style);
                }
            }
            let corners = if strong {
                [(x1, y1, '╔'), (x2, y1, '╗'), (x1, y2, '╚'), (x2, y2, '╝')]
            } else {
                [(x1, y1, '┌'), (x2, y1, '┐'), (x1, y2, '└'), (x2, y2, '┘')]
            };
            for &(cx, cy, ch) in &corners {
                if cx < area.right() && cy < area.bottom() {
                    let c = &mut buf[(cx, cy)];
                    c.set_char(ch);
                    c.set_style(style);
                }
            }
            // No state prefix: the label starts at the same cell for every
            // state. Moving/hovered are already visible via border style;
            // the ` *` focused suffix is a fixed trailing marker.
            let label = canvas_label(&item.name, item.niri_focused);
            let label_x = x1.saturating_add(1);
            let label_y = if r.height > 2 {
                y1.saturating_add(1)
            } else {
                y1
            };
            let maxw = r.width.saturating_sub(2) as usize;
            buf.set_stringn(label_x, label_y, &label, maxw, style);
            if r.height > 3 && maxw > 0 {
                let coords = format!("{},{}", item.world.x, item.world.y);
                buf.set_stringn(
                    label_x,
                    label_y.saturating_add(1),
                    &coords,
                    maxw,
                    theme.muted,
                );
            }
        }
    }

    pub(super) fn canvas_items(&self) -> Vec<CanvasItem> {
        let selected = self.core.selected_name().map(str::to_string);
        let niri_focus = self.core.focused().map(str::to_string);
        let moving = self
            .interaction
            .moving()
            .map(|m| m.output_name.as_str().to_string());
        let hovered = self.hovered.as_deref();
        self.core
            .outputs()
            .iter()
            .filter_map(|output| {
                let name = output.name.as_str();
                let draft = self.core.draft_for(name);
                let (crate::domain::Position { x, y }, size) =
                    crate::domain::preview_rect(output, draft)?;
                Some(CanvasItem {
                    name: name.to_string(),
                    world: WorldRect {
                        x,
                        y,
                        w: size.width as i32,
                        h: size.height as i32,
                    },
                    selected: selected.as_deref() == Some(name),
                    niri_focused: niri_focus.as_deref() == Some(name),
                    hovered: hovered == Some(name) && moving.as_deref() != Some(name),
                    moving: moving.as_deref() == Some(name),
                })
            })
            .collect()
    }
}

fn draw_world_origin(buf: &mut Buffer, fit: super::layout::Fit, inner: Rect, theme: &Theme) {
    let (cx, cy) = world_point_to_cell(0, 0, fit, inner);
    let x = cx.round() as i32;
    let y = cy.round() as i32;
    if x < i32::from(inner.x)
        || y < i32::from(inner.y)
        || x >= i32::from(inner.x.saturating_add(inner.width))
        || y >= i32::from(inner.y.saturating_add(inner.height))
    {
        return;
    }
    let ux = x as u16;
    let uy = y as u16;
    let cell = &mut buf[(ux, uy)];
    cell.set_char('+');
    cell.set_style(theme.muted);
    if ux + 1 < inner.x.saturating_add(inner.width) {
        buf.set_stringn(ux.saturating_add(1), uy, "0,0", 3, theme.muted);
    }
}

fn item_style(item: &CanvasItem, theme: &Theme) -> Style {
    theme.canvas_style(item.selected, item.niri_focused, item.moving, item.hovered)
}

/// Canvas monitor label. Pure: state changes styling only, so there is no
/// `>`/`~` prefix and the label x-offset never moves. The ` *` focused
/// suffix is a fixed trailing marker clipped inside the rectangle.
fn canvas_label(name: &str, niri_focused: bool) -> String {
    if niri_focused {
        format!("{name} *")
    } else {
        name.to_string()
    }
}

/// Terminal rectangle for a monitor. Pure function of world geometry, fit,
/// and pane inner area — selection/focus/hover/moving state must never
/// change it. The draw path routes through here so regressions fail tests.
fn canvas_rect(item: &CanvasItem, fit: super::layout::Fit, inner: Rect) -> Option<Rect> {
    world_to_term_clipped(item.world, fit, inner)
}

#[cfg(test)]
mod tests {
    use super::super::layout::{fit_world, WorldRect};
    use super::{canvas_label, canvas_rect, CanvasItem};
    use ratatui::layout::Rect;

    fn item_with_flags(selected: bool, focused: bool, hovered: bool, moving: bool) -> CanvasItem {
        CanvasItem {
            name: "eDP-1".into(),
            world: WorldRect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            },
            selected,
            niri_focused: focused,
            hovered,
            moving,
        }
    }

    #[test]
    fn label_has_no_state_prefix() {
        for flags in [
            (false, false, false, false),
            (true, false, false, false),
            (false, true, false, false),
            (true, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let (sel, foc, hov, mov) = flags;
            let item = item_with_flags(sel, foc, hov, mov);
            let label = canvas_label(&item.name, item.niri_focused);
            assert!(!label.starts_with('>'), "{flags:?}: {label:?}");
            assert!(!label.starts_with('~'), "{flags:?}: {label:?}");
            assert!(label.starts_with("eDP-1"), "{flags:?}: {label:?}");
        }
        assert_eq!(canvas_label("eDP-1", false), "eDP-1");
        assert_eq!(canvas_label("eDP-1", true), "eDP-1 *");
    }

    #[test]
    fn rectangle_geometry_ignores_state() {
        let inner = Rect::new(0, 0, 80, 24);
        let fit = fit_world(
            &[WorldRect {
                x: 0,
                y: 0,
                w: 1920,
                h: 1080,
            }],
            inner.width,
            inner.height,
        );
        let baseline = canvas_rect(&item_with_flags(false, false, false, false), fit, inner);
        for flags in [
            (true, false, false, false),
            (false, true, false, false),
            (true, true, false, false),
            (false, false, true, false),
            (false, false, false, true),
        ] {
            let (sel, foc, hov, mov) = flags;
            assert_eq!(
                canvas_rect(&item_with_flags(sel, foc, hov, mov), fit, inner),
                baseline,
                "{flags:?}"
            );
        }
    }
}

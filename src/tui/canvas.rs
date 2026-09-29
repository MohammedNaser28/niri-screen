use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, BorderType, Borders, Paragraph};
use ratatui::Frame;

use super::layout::{fit_world, world_to_term, WorldRect};
use super::theme::Theme;
use super::App;

pub struct CanvasItem {
    pub name: String,
    pub world: WorldRect,
    pub selected: bool,
    pub niri_focused: bool,
}

impl App {
    pub(super) fn draw_canvas(&self, f: &mut Frame, area: Rect, theme: &Theme) {
        if area.width < 4 || area.height < 3 {
            return;
        }
        let active = self.focus == super::focus::Focus::Layout;
        let block = Block::default()
            .title(" Layout ")
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(theme.border(active));
        let inner = block.inner(area);
        f.render_widget(block, area);
        if inner.width < 6 || inner.height < 3 {
            return;
        }

        let items = self.canvas_items();
        if items.is_empty() {
            f.render_widget(
                Paragraph::new("No enabled outputs").style(theme.muted),
                inner,
            );
            return;
        }

        let worlds: Vec<WorldRect> = items.iter().map(|i| i.world).collect();
        let fit = if let Some(ref drag) = self.drag_state {
            super::layout::Fit {
                origin_x: drag.origin_x,
                origin_y: drag.origin_y,
                scale: drag.scale,
            }
        } else {
            fit_world(&worlds, inner.width, inner.height)
        };

        let buf = f.buffer_mut();
        for item in &items {
            let r = world_to_term(item.world, fit, inner);
            if r.width == 0 || r.height == 0 {
                continue;
            }
            let fg = if item.selected {
                Color::Cyan
            } else if item.niri_focused {
                Color::White
            } else {
                Color::Gray
            };
            let bg = if item.selected {
                Color::DarkGray
            } else {
                Color::Reset
            };
            let x1 = r.x;
            let y1 = r.y;
            let x2 = r.x.saturating_add(r.width.saturating_sub(1));
            let y2 = r.y.saturating_add(r.height.saturating_sub(1));
            for cx in x1..=x2 {
                if cx < area.right() && y1 < area.bottom() {
                    let c = &mut buf[(cx, y1)];
                    c.set_char('─');
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
                if y2 < area.bottom() && y2 != y1 {
                    let c = &mut buf[(cx, y2)];
                    c.set_char('─');
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
            }
            for cy in y1..=y2 {
                if x1 < area.right() && cy < area.bottom() {
                    let c = &mut buf[(x1, cy)];
                    c.set_char('│');
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
                if x2 < area.right() && x2 != x1 && cy < area.bottom() {
                    let c = &mut buf[(x2, cy)];
                    c.set_char('│');
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
            }
            let corners = [(x1, y1, '┌'), (x2, y1, '┐'), (x1, y2, '└'), (x2, y2, '┘')];
            for &(cx, cy, ch) in &corners {
                if cx < area.right() && cy < area.bottom() {
                    let c = &mut buf[(cx, cy)];
                    c.set_char(ch);
                    c.set_fg(fg);
                    c.set_bg(bg);
                }
            }
            if item.selected && y2 > y1 + 1 && x2 > x1 + 1 {
                for cy in (y1 + 1)..y2 {
                    for cx in (x1 + 1)..x2 {
                        if cx < area.right() && cy < area.bottom() {
                            let c = &mut buf[(cx, cy)];
                            c.set_char(' ');
                            c.set_fg(fg);
                            c.set_bg(bg);
                        }
                    }
                }
            }
            let mut label = item.name.clone();
            if item.niri_focused {
                label.push_str(" *");
            }
            let label_x = x1.saturating_add(1);
            let label_y = if r.height > 2 {
                y1.saturating_add(1)
            } else {
                y1
            };
            let maxw = r.width.saturating_sub(2) as usize;
            buf.set_stringn(
                label_x,
                label_y,
                &label,
                maxw,
                Style::default().fg(fg).bg(bg),
            );
        }
    }

    pub(super) fn canvas_items(&self) -> Vec<CanvasItem> {
        let selected = self.core.selected_name().map(str::to_string);
        let niri_focus = self.core.focused().map(str::to_string);
        self.core
            .outputs()
            .iter()
            .filter_map(|output| {
                let draft = if selected.as_deref() == Some(output.name.as_str()) {
                    self.core.draft()
                } else {
                    None
                };
                let (crate::domain::Position { x, y }, size) =
                    crate::domain::preview_rect(output, draft)?;
                Some(CanvasItem {
                    name: output.name.as_str().to_string(),
                    world: WorldRect {
                        x,
                        y,
                        w: size.width as i32,
                        h: size.height as i32,
                    },
                    selected: selected.as_deref() == Some(output.name.as_str()),
                    niri_focused: niri_focus.as_deref() == Some(output.name.as_str()),
                })
            })
            .collect()
    }
}

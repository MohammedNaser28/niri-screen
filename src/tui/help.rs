use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use super::theme::Palette;

pub fn help_lines() -> Vec<Line<'static>> {
    vec![
        Line::from("Navigation"),
        Line::from("  Up/Down  k/j       Select output / Settings row"),
        Line::from("  Enter (Outputs)    Jump to Settings"),
        Line::from("  Space / e (Outputs) Toggle output enabled"),
        Line::from("  Tab / BackTab      Next / previous focus"),
        Line::from(""),
        Line::from("Layout"),
        Line::from("  Click / drag       Grab a monitor and move it"),
        Line::from("  m / Enter          Start moving selected monitor"),
        Line::from("  Arrows / hjkl      Move (Shift ×10, Ctrl ×100)"),
        Line::from("  Enter / Esc        Finish / cancel move"),
        Line::from("  f                  Fit layout to monitors"),
        Line::from(""),
        Line::from("Settings & Editing"),
        Line::from("  Left/Right  h/l    Adjust or cycle field value"),
        Line::from("  Shift+Left/Right   Coarse scale step (±0.25)"),
        Line::from("  Mouse wheel        Adjust hovered Settings field"),
        Line::from("  Enter on Scale/Pos Inline edit Scale or X then Y"),
        Line::from("  Esc on a field     Revert that field"),
        Line::from("  u / U              Revert selected / all outputs"),
        Line::from(""),
        Line::from("Mirror"),
        Line::from("  c                  Mirror selected output"),
        Line::from("  Up/Down or j/k     Pick mirror target"),
        Line::from("  L / S / B          Apply mirror live / save / both"),
        Line::from("  Esc or q           Cancel mirror"),
        Line::from(""),
        Line::from("Actions"),
        Line::from("  L / S / B          Live / Save / Both (uppercase)"),
        Line::from("  Ctrl+S / Ctrl+Sh+S Save / Live + save"),
        Line::from("  r                  Refresh Niri state"),
        Line::from("  ? / q              This help / Quit (confirms if dirty)"),
    ]
}

pub fn draw_help(f: &mut Frame, area: Rect, theme: &Palette) {
    let width = 60u16.min(area.width.saturating_sub(4)).max(20);
    let height = 36u16.min(area.height.saturating_sub(2)).max(8);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let rect = Rect {
        x,
        y,
        width,
        height,
    };
    f.render_widget(Clear, rect);
    let block = theme.pane_block(" niri-screen Help ", true);
    f.render_widget(
        Paragraph::new(help_lines())
            .block(block)
            .style(ratatui::style::Style::default()),
        rect,
    );
}

pub fn draw_quit(f: &mut Frame, area: Rect, theme: &Palette) {
    let width = 40u16.min(area.width.saturating_sub(4)).max(20);
    let height = 7u16.min(area.height.saturating_sub(2)).max(5);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let rect = Rect {
        x,
        y,
        width,
        height,
    };
    f.render_widget(Clear, rect);
    let text = vec![
        Line::from("Unsaved changes"),
        Line::from(""),
        Line::from("Quit without applying?"),
        Line::from("[Y] Yes    [N] No"),
    ];
    f.render_widget(
        Paragraph::new(text).block(theme.pane_block(" Quit ", false)),
        rect,
    );
}

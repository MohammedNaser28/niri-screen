use ratatui::layout::Rect;
use ratatui::text::Line;
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use super::theme::Palette;

pub fn help_lines() -> Vec<Line<'static>> {
    vec![
        Line::from("Navigation"),
        Line::from("  Up/Down  k/j     Select output"),
        Line::from("  Tab / BackTab    Next / previous field"),
        Line::from(""),
        Line::from("Layout"),
        Line::from("  Click / drag     Grab a monitor and move it"),
        Line::from("  m / Enter        Start moving selected monitor"),
        Line::from("  Arrows / hjkl    Move (while moving)"),
        Line::from("  Shift+direction  10 px"),
        Line::from("  Ctrl+direction   100 px"),
        Line::from("  Enter            Finish move"),
        Line::from("  Esc              Cancel move (position only)"),
        Line::from("  f                Fit layout to monitors"),
        Line::from(""),
        Line::from("Editing"),
        Line::from("  Enter on Position  Edit X then Y"),
        Line::from("  Enter on Scale     Type a scale value"),
        Line::from("  Esc on a field     Revert that field"),
        Line::from(""),
        Line::from("Mirror"),
        Line::from("  c                Mirror selected output (pick target)"),
        Line::from("  Up/Down or j/k   Pick mirror target"),
        Line::from("  L / S / B        Apply mirror live / save / both"),
        Line::from("  Esc or q         Cancel mirror"),
        Line::from(""),
        Line::from("Actions"),
        Line::from("  L                Apply live (runtime only)"),
        Line::from("  S                Save config and reload"),
        Line::from("  B                Live then save"),
        Line::from("  Ctrl+S           Save"),
        Line::from("  Ctrl+Shift+S     Live + save"),
        Line::from("  r                Refresh Niri state"),
        Line::from("  ?                This help"),
        Line::from("  q                Quit (confirms if dirty)"),
        Line::from("  Esc              Quit if not moving"),
    ]
}

pub fn draw_help(f: &mut Frame, area: Rect, theme: &Palette) {
    let width = 56u16.min(area.width.saturating_sub(4)).max(20);
    let height = 28u16.min(area.height.saturating_sub(2)).max(8);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    let rect = Rect {
        x,
        y,
        width,
        height,
    };
    f.render_widget(Clear, rect);
    let block = theme.pane_block(" Help ", true);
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

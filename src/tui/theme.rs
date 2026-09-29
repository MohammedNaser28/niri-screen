use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy)]
pub struct Theme {
    pub selected: Style,
    pub focused_output: Style,
    pub muted: Style,
    pub success: Style,
    pub warning: Style,
    pub error: Style,
    pub accent: Style,
    pub header: Style,
    pub dirty: Style,
}

impl Theme {
    pub fn default_theme() -> Self {
        Self {
            selected: Style::default()
                .bg(Color::Cyan)
                .fg(Color::Black)
                .add_modifier(Modifier::BOLD),
            focused_output: Style::default().fg(Color::Cyan),
            muted: Style::default().fg(Color::DarkGray),
            success: Style::default().fg(Color::Green),
            warning: Style::default().fg(Color::Yellow),
            error: Style::default().fg(Color::Red),
            accent: Style::default().fg(Color::Cyan),
            header: Style::default()
                .fg(Color::Black)
                .bg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            dirty: Style::default().fg(Color::Yellow),
        }
    }

    pub fn border(&self, active: bool) -> Style {
        if active {
            self.accent
        } else {
            Style::default()
        }
    }

    pub fn field(&self, active: bool) -> Style {
        if active {
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
        }
    }
}

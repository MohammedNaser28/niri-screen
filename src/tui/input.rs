use anyhow::Result;
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use super::focus::Focus;
use super::interact::{move_step, nudge_position, Interaction, MoveSession};
use super::layout::{contains, hit_test};
use super::App;
use super::InputMode;
use super::Overlay;
use crate::core::{ApplyMode, StatusKind};
use crate::domain::{modes_for_resolution, select_mode, unique_resolutions, validate_scale};

impl App {
    pub(super) fn handle_key(&mut self, key: KeyEvent) -> Result<()> {
        if key.kind != KeyEventKind::Press {
            return Ok(());
        }

        match self.overlay {
            Overlay::Help => {
                self.overlay = Overlay::None;
                return Ok(());
            }
            Overlay::QuitConfirm => {
                match key.code {
                    KeyCode::Char('y') | KeyCode::Char('Y') => self.quit = true,
                    KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                        self.overlay = Overlay::None;
                    }
                    _ => {}
                }
                return Ok(());
            }
            Overlay::None => {}
        }

        if matches!(
            self.input_mode,
            InputMode::EditingScale | InputMode::EditingX | InputMode::EditingY
        ) {
            return self.handle_editing_key(key);
        }

        if self.interaction.is_moving() {
            return self.handle_move_key(key);
        }

        match key.code {
            KeyCode::Char('q') => {
                if self.core.is_dirty() {
                    self.overlay = Overlay::QuitConfirm;
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Esc => {
                if self.core.is_dirty() {
                    self.overlay = Overlay::QuitConfirm;
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Char('?') => self.overlay = Overlay::Help,
            KeyCode::Char('f') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.refit_viewport();
            }
            KeyCode::Char('r') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                match self.core.reload_observed() {
                    Ok(()) => self
                        .core
                        .set_status_kind("Niri state refreshed", StatusKind::Info),
                    Err(e) => self
                        .core
                        .set_status_kind(format!("Refresh failed: {e:#}"), StatusKind::Error),
                }
            }
            KeyCode::Tab => self.focus = self.focus.next(),
            KeyCode::BackTab => self.focus = self.focus.prev(),
            KeyCode::Char('m') => {
                self.begin_move(None);
            }
            KeyCode::Char('l') | KeyCode::Char('L')
                if !key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.apply(ApplyMode::Live);
            }
            KeyCode::Char('b') | KeyCode::Char('B') => self.apply(ApplyMode::LiveAndPersistent),
            KeyCode::Char('s') | KeyCode::Char('S')
                if key.modifiers.contains(KeyModifiers::CONTROL)
                    && key.modifiers.contains(KeyModifiers::SHIFT) =>
            {
                self.apply(ApplyMode::LiveAndPersistent);
            }
            KeyCode::Char('s') | KeyCode::Char('S')
                if key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                self.apply(ApplyMode::Persistent);
            }
            KeyCode::Char('s') | KeyCode::Char('S') => self.apply(ApplyMode::Persistent),
            KeyCode::Up | KeyCode::Char('k') => self.nudge(0, -1, key.modifiers),
            KeyCode::Down | KeyCode::Char('j') => self.nudge(0, 1, key.modifiers),
            KeyCode::Left | KeyCode::Char('h') => self.adjust(-1, key.modifiers),
            KeyCode::Right => self.adjust(1, key.modifiers),
            KeyCode::Enter => self.activate()?,
            _ => {}
        }
        Ok(())
    }

    fn handle_move_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Esc => self.cancel_move(),
            KeyCode::Enter => self.complete_move(),
            KeyCode::Char('q') => {
                self.cancel_move();
                if self.core.is_dirty() {
                    self.overlay = Overlay::QuitConfirm;
                } else {
                    self.quit = true;
                }
            }
            KeyCode::Char('?') => self.overlay = Overlay::Help,
            KeyCode::Up | KeyCode::Char('k') => self.nudge_while_moving(0, -1, key.modifiers),
            KeyCode::Down | KeyCode::Char('j') => self.nudge_while_moving(0, 1, key.modifiers),
            KeyCode::Left | KeyCode::Char('h') => self.nudge_while_moving(-1, 0, key.modifiers),
            KeyCode::Right | KeyCode::Char('l') => self.nudge_while_moving(1, 0, key.modifiers),
            _ => {}
        }
        Ok(())
    }

    fn begin_move(&mut self, mouse: Option<(u16, u16)>) {
        if self.interaction.is_moving() {
            return;
        }
        let Some(name) = self.core.selected_name().map(str::to_string) else {
            return;
        };
        let enabled = self
            .core
            .selected()
            .is_some_and(|o| self.core.draft().map(|d| d.enabled).unwrap_or(o.enabled));
        if !enabled {
            return;
        }
        let Some(pos) = self.core.draft().map(|d| (d.position.x, d.position.y)) else {
            return;
        };
        self.ensure_viewport();
        let fit = self.canvas_fit();
        self.interaction = Interaction::Moving(MoveSession {
            output_name: name,
            start_x: pos.0,
            start_y: pos.1,
            fit,
            mouse,
        });
        self.focus = Focus::Layout;
    }

    fn complete_move(&mut self) {
        if !self.interaction.is_moving() {
            return;
        }
        self.interaction = Interaction::Idle;
        self.core.recompute_dirty();
    }

    fn cancel_move(&mut self) {
        let Some(session) = self.interaction.moving().cloned() else {
            return;
        };
        if let Some(d) = self.core.draft_mut() {
            d.position.x = session.start_x;
            d.position.y = session.start_y;
        }
        self.interaction = Interaction::Idle;
        self.core.recompute_dirty();
    }

    fn nudge_while_moving(&mut self, dx: i32, dy: i32, modifiers: KeyModifiers) {
        if self.interaction.moving().is_some_and(|m| m.mouse.is_some()) {
            return;
        }
        let step = move_step(
            modifiers.contains(KeyModifiers::SHIFT),
            modifiers.contains(KeyModifiers::CONTROL),
        );
        if let Some(d) = self.core.draft_mut() {
            let (x, y) = nudge_position(d.position.x, d.position.y, dx, dy, step);
            d.position.x = x;
            d.position.y = y;
        }
        self.core.recompute_dirty();
    }

    fn nudge(&mut self, dx: i32, dy: i32, modifiers: KeyModifiers) {
        match self.focus {
            Focus::Outputs => {
                if dy < 0 {
                    let idx = self.selected_idx().saturating_sub(1);
                    self.select_output(idx);
                } else if dy > 0 {
                    let max = self.core.outputs().len().saturating_sub(1);
                    let idx = self.selected_idx().saturating_add(1).min(max);
                    self.select_output(idx);
                }
            }
            Focus::Layout | Focus::Position => {
                if !self.interaction.is_moving() {
                    self.begin_move(None);
                }
                self.nudge_while_moving(dx, dy, modifiers);
            }
            Focus::Resolution if dy != 0 => self.cycle_resolution(dy),
            Focus::Refresh if dy != 0 => self.cycle_refresh(dy),
            Focus::Transform if dy != 0 => self.cycle_transform(dy),
            Focus::Scale if dy != 0 => self.nudge_scale(if dy < 0 { 0.05 } else { -0.05 }),
            Focus::Enable if dy != 0 || dx != 0 => self.toggle_enable(),
            _ => {}
        }
    }

    fn adjust(&mut self, dir: i32, modifiers: KeyModifiers) {
        match self.focus {
            Focus::Layout | Focus::Position => {
                self.nudge(dir, 0, modifiers);
            }
            Focus::Resolution => self.cycle_resolution(dir),
            Focus::Refresh => self.cycle_refresh(dir),
            Focus::Transform => self.cycle_transform(dir),
            Focus::Scale => {
                let delta = if modifiers.contains(KeyModifiers::SHIFT) {
                    0.25
                } else {
                    0.05
                };
                self.nudge_scale(delta * f64::from(dir));
            }
            Focus::Enable => self.toggle_enable(),
            _ if self.focus.is_apply() => {
                self.focus = if dir > 0 {
                    self.focus.next()
                } else {
                    self.focus.prev()
                };
            }
            _ => {}
        }
    }

    fn nudge_scale(&mut self, delta: f64) {
        let Some(cur) = self.core.draft().map(|d| d.scale.0) else {
            return;
        };
        if let Ok(s) = validate_scale(cur + delta) {
            if let Some(d) = self.core.draft_mut() {
                d.scale = s;
                self.core.mark_dirty();
            }
        }
    }

    fn cycle_resolution(&mut self, dir: i32) {
        let Some(output) = self.core.selected().cloned() else {
            return;
        };
        let res = unique_resolutions(&output.modes);
        if res.is_empty() {
            return;
        }
        let cur = self.core.draft().and_then(|d| d.mode).or(output.current);
        let idx = cur
            .and_then(|m| res.iter().position(|p| *p == (m.width, m.height)))
            .unwrap_or(0);
        let len = res.len() as i32;
        let next = (idx as i32 + dir).rem_euclid(len) as usize;
        let (w, h) = res[next];
        let prefer = cur.map(|m| m.refresh);
        if let Some(mode) = select_mode(&output.modes, w, h, prefer) {
            if let Some(d) = self.core.draft_mut() {
                d.mode = Some(mode);
                self.core.mark_dirty();
            }
        }
    }

    fn cycle_refresh(&mut self, dir: i32) {
        let Some(output) = self.core.selected().cloned() else {
            return;
        };
        let cur = self.core.draft().and_then(|d| d.mode).or(output.current);
        let Some(cur) = cur else {
            return;
        };
        let rates = modes_for_resolution(&output.modes, cur.width, cur.height);
        if rates.is_empty() {
            return;
        }
        let idx = rates
            .iter()
            .position(|m| m.refresh == cur.refresh)
            .unwrap_or(0);
        let len = rates.len() as i32;
        let next = (idx as i32 + dir).rem_euclid(len) as usize;
        if let Some(d) = self.core.draft_mut() {
            d.mode = Some(rates[next]);
            self.core.mark_dirty();
        }
    }

    fn cycle_transform(&mut self, dir: i32) {
        let cur = self.core.draft().map(|d| d.transform);
        let Some(t) = cur else {
            return;
        };
        let idx = crate::domain::Transform::ALL
            .iter()
            .position(|x| *x == t)
            .unwrap_or(0);
        let len = crate::domain::Transform::ALL.len() as i32;
        let next = (idx as i32 + dir).rem_euclid(len) as usize;
        if let Some(d) = self.core.draft_mut() {
            d.transform = crate::domain::Transform::ALL[next];
            self.core.mark_dirty();
        }
    }

    fn toggle_enable(&mut self) {
        if let Some(d) = self.core.draft_mut() {
            d.enabled = !d.enabled;
            self.core.mark_dirty();
        }
    }

    fn activate(&mut self) -> Result<()> {
        match self.focus {
            Focus::Layout => self.begin_move(None),
            Focus::Enable => self.toggle_enable(),
            Focus::Scale => {
                if let Some(s) = self.core.draft() {
                    self.edit_buffer = format!("{:.2}", s.scale.0);
                    self.input_mode = InputMode::EditingScale;
                }
            }
            Focus::Position => {
                if let Some(s) = self.core.draft() {
                    self.edit_buffer = s.position.x.to_string();
                    self.input_mode = InputMode::EditingX;
                }
            }
            Focus::ApplyLive => self.apply(ApplyMode::Live),
            Focus::ApplySave => self.apply(ApplyMode::Persistent),
            Focus::ApplyBoth => self.apply(ApplyMode::LiveAndPersistent),
            Focus::Resolution => self.cycle_resolution(1),
            Focus::Refresh => self.cycle_refresh(1),
            Focus::Transform => self.cycle_transform(1),
            _ => {}
        }
        Ok(())
    }

    fn handle_editing_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Enter => {
                let val: String = self.edit_buffer.drain(..).collect();
                match self.input_mode {
                    InputMode::EditingScale => {
                        if let Ok(v) = val.parse::<f64>() {
                            if let Ok(s) = validate_scale(v) {
                                if let Some(d) = self.core.draft_mut() {
                                    d.scale = s;
                                    self.core.mark_dirty();
                                }
                            }
                        }
                        self.input_mode = InputMode::None;
                    }
                    InputMode::EditingX => {
                        if let Ok(v) = val.parse::<i32>() {
                            if let Some(d) = self.core.draft_mut() {
                                d.position.x = v;
                                self.core.mark_dirty();
                            }
                        }
                        if let Some(s) = self.core.draft() {
                            self.edit_buffer = s.position.y.to_string();
                        }
                        self.input_mode = InputMode::EditingY;
                    }
                    InputMode::EditingY => {
                        if let Ok(v) = val.parse::<i32>() {
                            if let Some(d) = self.core.draft_mut() {
                                d.position.y = v;
                                self.core.mark_dirty();
                            }
                        }
                        self.input_mode = InputMode::None;
                    }
                    InputMode::None => {}
                }
            }
            KeyCode::Esc => {
                self.edit_buffer.clear();
                self.input_mode = InputMode::None;
            }
            KeyCode::Backspace => {
                self.edit_buffer.pop();
            }
            KeyCode::Char(c) if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' => {
                self.edit_buffer.push(c);
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn handle_mouse(&mut self, event: MouseEvent) -> Result<()> {
        if self.overlay != Overlay::None {
            if matches!(event.kind, MouseEventKind::Down(MouseButton::Left)) {
                self.overlay = Overlay::None;
            }
            return Ok(());
        }
        let col = event.column;
        let row = event.row;

        if matches!(event.kind, MouseEventKind::Moved) {
            if !self.interaction.is_moving() {
                self.update_hover(col, row);
            }
            return Ok(());
        }

        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if self.interaction.is_moving() {
                    return Ok(());
                }
                if let Some(mode) = self.hit_apply(col, row) {
                    self.apply(mode);
                    return Ok(());
                }
                if let Some(f) = self.hit_settings_field(col, row) {
                    self.focus = f;
                    return Ok(());
                }
                if let Some(idx) = self.hit_output_list(col, row) {
                    self.select_output(idx);
                    self.focus = Focus::Outputs;
                    return Ok(());
                }
                let inner = self.hits.layout_inner;
                if inner.width < 4 || !contains(self.hits.layout, col, row) {
                    return Ok(());
                }
                let items = self.canvas_items();
                if items.is_empty() {
                    return Ok(());
                }
                let named: Vec<(&str, _)> =
                    items.iter().map(|i| (i.name.as_str(), i.world)).collect();
                let fit = self.canvas_fit();
                if let Some(name) = hit_test(&named, col, row, fit, inner) {
                    if let Some(pi) = self
                        .core
                        .outputs()
                        .iter()
                        .position(|o| o.name.as_str() == name)
                    {
                        self.select_output(pi);
                        self.focus = Focus::Layout;
                    }
                    self.begin_move(Some((col, row)));
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if self
                    .interaction
                    .moving()
                    .is_some_and(|s| s.output_name != self.current_output_name())
                {
                    self.complete_move();
                    return Ok(());
                }
                let (x, y) = {
                    let Some(session) = self.interaction.moving() else {
                        return Ok(());
                    };
                    if session.mouse.is_none() {
                        return Ok(());
                    }
                    session.position_for_mouse(event.column, event.row)
                };
                if let Some(d) = self.core.draft_mut() {
                    d.position.x = x;
                    d.position.y = y;
                }
                self.core.recompute_dirty();
            }
            MouseEventKind::Up(MouseButton::Left)
                if self.interaction.moving().is_some_and(|m| m.mouse.is_some()) =>
            {
                self.complete_move();
            }
            MouseEventKind::ScrollUp
                if contains(self.hits.outputs, col, row) && !self.interaction.is_moving() =>
            {
                let idx = self.selected_idx().saturating_sub(1);
                self.select_output(idx);
            }
            MouseEventKind::ScrollDown
                if contains(self.hits.outputs, col, row) && !self.interaction.is_moving() =>
            {
                let max = self.core.outputs().len().saturating_sub(1);
                let idx = self.selected_idx().saturating_add(1).min(max);
                self.select_output(idx);
            }
            _ => {}
        }
        Ok(())
    }

    fn update_hover(&mut self, col: u16, row: u16) {
        let inner = self.hits.layout_inner;
        if inner.width < 4 || !contains(self.hits.layout, col, row) {
            self.hovered = None;
            return;
        }
        let items = self.canvas_items();
        let named: Vec<(&str, _)> = items.iter().map(|i| (i.name.as_str(), i.world)).collect();
        self.hovered = hit_test(&named, col, row, self.canvas_fit(), inner);
    }
}

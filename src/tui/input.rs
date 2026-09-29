use anyhow::Result;
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use super::focus::Focus;
use super::layout::{contains, fit_world, world_to_term};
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

    fn step_pos(modifiers: KeyModifiers) -> i32 {
        if modifiers.contains(KeyModifiers::SHIFT) {
            10
        } else {
            1
        }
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
                let step = Self::step_pos(modifiers);
                if let Some(d) = self.core.draft_mut() {
                    d.position.x += dx * step;
                    d.position.y += dy * step;
                    self.core.mark_dirty();
                }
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
        match event.kind {
            MouseEventKind::Down(MouseButton::Left) => {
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
                let worlds: Vec<_> = items.iter().map(|i| i.world).collect();
                let fit = fit_world(&worlds, inner.width, inner.height);
                let mut clicked = None;
                for item in &items {
                    let r = world_to_term(item.world, fit, inner);
                    if contains(r, col, row) {
                        clicked = Some(item.name.clone());
                        break;
                    }
                }
                if let Some(name) = clicked {
                    if let Some(pi) = self
                        .core
                        .outputs()
                        .iter()
                        .position(|o| o.name.as_str() == name)
                    {
                        self.select_output(pi);
                        self.focus = Focus::Layout;
                    }
                    let pos = self
                        .core
                        .draft()
                        .map(|s| (s.position.x, s.position.y))
                        .unwrap_or((0, 0));
                    self.drag_state = Some(super::DragState {
                        output_name: name,
                        orig_x: pos.0,
                        orig_y: pos.1,
                        mouse_col: col,
                        mouse_row: row,
                        origin_x: fit.origin_x,
                        origin_y: fit.origin_y,
                        scale: fit.scale,
                    });
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                let drag = match self.drag_state.take() {
                    Some(d) => d,
                    None => return Ok(()),
                };
                if drag.output_name != self.current_output_name() {
                    self.drag_state = None;
                    return Ok(());
                }
                let scale = drag.scale.max(1e-6);
                let dc = (f64::from(event.column) - f64::from(drag.mouse_col)) / scale;
                let dr = (f64::from(event.row) - f64::from(drag.mouse_row)) / scale;
                if let Some(d) = self.core.draft_mut() {
                    d.position.x = drag.orig_x + dc.round() as i32;
                    d.position.y = drag.orig_y + dr.round() as i32;
                    self.core.mark_dirty();
                }
                self.drag_state = Some(drag);
            }
            MouseEventKind::Up(MouseButton::Left) => {
                self.drag_state = None;
            }
            MouseEventKind::ScrollUp if contains(self.hits.outputs, col, row) => {
                let idx = self.selected_idx().saturating_sub(1);
                self.select_output(idx);
            }
            MouseEventKind::ScrollDown if contains(self.hits.outputs, col, row) => {
                let max = self.core.outputs().len().saturating_sub(1);
                let idx = self.selected_idx().saturating_add(1).min(max);
                self.select_output(idx);
            }
            _ => {}
        }
        Ok(())
    }
}

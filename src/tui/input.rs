use anyhow::Result;
use crossterm::event::{
    KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use super::focus::Focus;
use super::interact::{move_step, nudge_position, Interaction, MoveSession};
use super::layout::contains;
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

        if self.interaction.is_mirroring() {
            return self.handle_mirror_key(key);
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
                // On a settings field, Esc reverts that field first; with
                // nothing to revert it keeps its quit meaning.
                if self.revert_focused_field() {
                    return Ok(());
                }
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
            KeyCode::Char('m') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.begin_move(None);
            }
            KeyCode::Char('c') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.begin_mirror();
            }
            KeyCode::Char('u') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.revert_selected_output();
            }
            KeyCode::Char('U') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.revert_all_outputs();
            }
            KeyCode::Char('e') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                if self.focus == Focus::Outputs {
                    self.toggle_enable();
                }
            }
            KeyCode::Char(' ') => self.handle_space()?,
            KeyCode::Char('L') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.apply(ApplyMode::Live);
            }
            KeyCode::Char('B') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.apply(ApplyMode::LiveAndPersistent);
            }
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
            KeyCode::Char('S') => self.apply(ApplyMode::Persistent),
            KeyCode::Up => self.nudge(0, -1, key.modifiers),
            KeyCode::Char('k') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.nudge(0, -1, key.modifiers);
            }
            KeyCode::Down => self.nudge(0, 1, key.modifiers),
            KeyCode::Char('j') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.nudge(0, 1, key.modifiers);
            }
            KeyCode::Left => self.adjust(-1, key.modifiers),
            KeyCode::Char('h') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.adjust(-1, key.modifiers);
            }
            KeyCode::Right => self.adjust(1, key.modifiers),
            KeyCode::Char('l') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                self.adjust(1, key.modifiers);
            }
            KeyCode::Enter => self.activate()?,
            _ => {}
        }
        Ok(())
    }

    /// Esc on a settings field reverts just that field to the observed
    /// value. Returns false when the focused field is not dirty (or focus
    /// is not on a field), so Esc falls through to its quit meaning.
    fn revert_focused_field(&mut self) -> bool {
        use crate::domain::OutputSettings;
        let field = match self.focus {
            Focus::Resolution | Focus::Refresh => "Resolution",
            Focus::Scale => "Scale",
            Focus::Position => "Position",
            Focus::Transform => "Transform",
            Focus::Enable => "Enabled",
            _ => return false,
        };
        let Some(output) = self.core.selected().cloned() else {
            return false;
        };
        let observed = OutputSettings::from_observed(&output);
        let Some(draft) = self.core.draft() else {
            return false;
        };
        let dirty = crate::domain::pending_changes(&output, draft)
            .iter()
            .any(|c| c.field == field || (field == "Resolution" && c.field == "Refresh"));
        if !dirty {
            return false;
        }
        if let Some(d) = self.core.draft_mut() {
            match self.focus {
                Focus::Resolution | Focus::Refresh => d.mode = observed.mode,
                Focus::Scale => d.scale = observed.scale,
                Focus::Position => d.position = observed.position,
                Focus::Transform => d.transform = observed.transform,
                Focus::Enable => d.enabled = observed.enabled,
                _ => return false,
            }
        }
        self.core.recompute_dirty();
        true
    }

    /// Enter mirror mode: the selected output becomes the source. Needs
    /// the Outputs pane focused and at least two enabled outputs.
    /// Creates no draft and no pending changes.
    fn begin_mirror(&mut self) {
        if self.focus != Focus::Outputs || self.interaction.is_moving() {
            return;
        }
        let Some(source_idx) = self.core.selected_index() else {
            return;
        };
        let Some(source) = self.core.outputs().get(source_idx) else {
            return;
        };
        if !source.enabled {
            return;
        }
        let enabled: Vec<usize> = self
            .core
            .outputs()
            .iter()
            .enumerate()
            .filter(|(_, o)| o.enabled)
            .map(|(i, _)| i)
            .collect();
        if enabled.len() < 2 {
            return;
        }
        let target_idx = enabled
            .iter()
            .copied()
            .find(|&i| i > source_idx && i != source_idx)
            .or_else(|| enabled.iter().copied().find(|&i| i != source_idx))
            .unwrap_or(source_idx);
        let source_name = source.name.as_str().to_string();
        self.interaction = Interaction::Mirror(super::interact::MirrorSession {
            source: source_name,
            target_idx,
        });
        if self.core.is_dirty() {
            self.core.set_status_kind(
                "Mirror applies only the mirror; pending drafts are kept untouched",
                StatusKind::Info,
            );
        }
    }

    fn handle_mirror_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => {
                // Cancelling mirror never triggers the dirty-quit prompt:
                // mirror mode created no drafts.
                self.interaction = Interaction::Idle;
            }
            KeyCode::Up | KeyCode::Char('k') => self.mirror_cycle(-1),
            KeyCode::Down | KeyCode::Char('j') => self.mirror_cycle(1),
            KeyCode::Char('?') => self.overlay = Overlay::Help,
            KeyCode::Char('l') | KeyCode::Char('L') => self.apply_mirror_mode(ApplyMode::Live),
            KeyCode::Char('s') | KeyCode::Char('S') => {
                self.apply_mirror_mode(ApplyMode::Persistent)
            }
            KeyCode::Char('b') | KeyCode::Char('B') => {
                self.apply_mirror_mode(ApplyMode::LiveAndPersistent)
            }
            _ => {}
        }
        Ok(())
    }

    fn mirror_cycle(&mut self, dir: i32) {
        let Some(session) = self.interaction.mirror() else {
            return;
        };
        let source_name = session.source.clone();
        let current = session.target_idx;
        let candidates: Vec<usize> = self
            .core
            .outputs()
            .iter()
            .enumerate()
            .filter(|(_, o)| o.enabled && o.name.as_str() != source_name)
            .map(|(i, _)| i)
            .collect();
        if candidates.is_empty() {
            return;
        }
        let pos = candidates.iter().position(|&i| i == current).unwrap_or(0);
        let len = candidates.len() as i32;
        let next = candidates[(pos as i32 + dir).rem_euclid(len) as usize];
        if let Some(s) = self.interaction.mirror_mut() {
            s.target_idx = next;
        }
    }

    fn apply_mirror_mode(&mut self, mode: ApplyMode) {
        let Some(session) = self.interaction.mirror().cloned() else {
            return;
        };
        let Some(target) = self
            .core
            .outputs()
            .get(session.target_idx)
            .map(|o| o.name.as_str().to_string())
        else {
            return;
        };
        match self.core.plan_mirror(&session.source, &target) {
            Ok(_) => {}
            Err(e) => {
                self.core
                    .set_status_kind(format!("Mirror failed: {e}"), StatusKind::Error);
                return;
            }
        }
        match self.core.apply_mirror(&session.source, &target, mode) {
            Ok(()) => {
                self.interaction = Interaction::Idle;
                let msg = match mode {
                    ApplyMode::Live => {
                        format!(
                            "{target} mirrors {} live (not written to config)",
                            session.source
                        )
                    }
                    ApplyMode::Persistent => {
                        format!(
                            "{target} mirrors {} in configuration and reloaded",
                            session.source
                        )
                    }
                    ApplyMode::LiveAndPersistent => {
                        format!(
                            "{target} mirrors {} live and in configuration",
                            session.source
                        )
                    }
                };
                self.core.set_status_kind(msg, StatusKind::Success);
            }
            Err(e) => {
                let msg = format!("{e:#}");
                let kind = if msg.contains("configuration was not saved") {
                    StatusKind::Warning
                } else {
                    StatusKind::Error
                };
                self.core
                    .set_status_kind(format!("Mirror failed: {msg}"), kind);
            }
        }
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

    fn revert_selected_output(&mut self) {
        let name = self.current_output_name().to_string();
        if self.core.revert_selected_draft() {
            self.core
                .set_status_kind(format!("Reverted {name}"), StatusKind::Info);
        } else {
            self.core
                .set_status_kind("No changes to revert", StatusKind::Info);
        }
    }

    fn revert_all_outputs(&mut self) {
        if self.core.revert_all_drafts() {
            self.core
                .set_status_kind("Reverted all pending changes", StatusKind::Info);
        } else {
            self.core
                .set_status_kind("No changes to revert", StatusKind::Info);
        }
    }

    fn handle_space(&mut self) -> Result<()> {
        match self.focus {
            Focus::Outputs | Focus::Enable => self.toggle_enable(),
            f if f.is_apply() => self.activate()?,
            _ => {}
        }
        Ok(())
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
            Focus::Layout => {
                if !self.interaction.is_moving() {
                    self.begin_move(None);
                }
                self.nudge_while_moving(dx, dy, modifiers);
            }
            f if matches!(f.pane(), super::focus::Pane::Settings) => {
                if dy < 0 {
                    self.focus = self.focus.settings_up();
                } else if dy > 0 {
                    self.focus = self.focus.settings_down();
                }
            }
            _ => {}
        }
    }

    fn adjust(&mut self, dir: i32, modifiers: KeyModifiers) {
        match self.focus {
            Focus::Layout => {
                self.nudge(dir, 0, modifiers);
            }
            Focus::Position => {
                let step = move_step(
                    modifiers.contains(KeyModifiers::SHIFT),
                    modifiers.contains(KeyModifiers::CONTROL),
                );
                if let Some(d) = self.core.draft_mut() {
                    let (x, y) = nudge_position(d.position.x, d.position.y, dir, 0, step);
                    d.position.x = x;
                    d.position.y = y;
                }
                self.core.recompute_dirty();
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
                self.focus = self.focus.apply_step(dir);
            }
            _ => {}
        }
    }

    fn nudge_scale(&mut self, delta: f64) {
        let Some(cur) = self.core.draft().map(|d| d.scale.0) else {
            return;
        };
        // Round to 4 decimals so repeated +/- 0.05 steps return cleanly to
        // exact observed values instead of drifting by IEEE-754 ULP noise.
        let next = ((cur + delta) * 10_000.0).round() / 10_000.0;
        if let Ok(s) = validate_scale(next) {
            if let Some(d) = self.core.draft_mut() {
                d.scale = s;
            }
            self.core.recompute_dirty();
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
        let prefer = output
            .current
            .filter(|m| (m.width, m.height) == (w, h))
            .or(cur)
            .map(|m| m.refresh);
        if let Some(mode) = select_mode(&output.modes, w, h, prefer) {
            if let Some(d) = self.core.draft_mut() {
                d.mode = Some(mode);
            }
            self.core.recompute_dirty();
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
        }
        self.core.recompute_dirty();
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
        }
        self.core.recompute_dirty();
    }

    fn toggle_enable(&mut self) {
        let Some(name) = self.core.selected_name().map(str::to_string) else {
            return;
        };
        let Some(cur_enabled) = self.core.draft().map(|d| d.enabled) else {
            return;
        };
        let new_enabled = !cur_enabled;
        if !new_enabled {
            let effective: Vec<crate::domain::Output> = self
                .core
                .outputs()
                .iter()
                .map(|o| {
                    let mut copy = o.clone();
                    if let Some(draft) = self.core.draft_for(o.name.as_str()) {
                        copy.enabled = draft.enabled;
                    }
                    copy
                })
                .collect();
            if let Err(err) =
                crate::domain::ensure_not_disabling_last_output(&effective, &name, false)
            {
                self.core
                    .set_status_kind(err.to_string(), StatusKind::Error);
                return;
            }
        }
        if let Some(d) = self.core.draft_mut() {
            d.enabled = new_enabled;
        }
        self.core.recompute_dirty();
    }

    fn activate(&mut self) -> Result<()> {
        match self.focus {
            Focus::Outputs => self.focus = Focus::Resolution,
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
        }
        Ok(())
    }

    fn handle_editing_key(&mut self, key: KeyEvent) -> Result<()> {
        match key.code {
            KeyCode::Enter => {
                let val: String = std::mem::take(&mut self.edit_buffer);
                match self.input_mode {
                    InputMode::EditingScale => {
                        if let Ok(v) = val.parse::<f64>() {
                            if let Ok(s) = validate_scale(v) {
                                if let Some(d) = self.core.draft_mut() {
                                    d.scale = s;
                                }
                                self.core.recompute_dirty();
                            }
                        }
                        self.input_mode = InputMode::None;
                    }
                    InputMode::EditingX => {
                        if let Ok(v) = val.parse::<i32>() {
                            if let Some(d) = self.core.draft_mut() {
                                d.position.x = v;
                            }
                            self.core.recompute_dirty();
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
                            }
                            self.core.recompute_dirty();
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
                if self.interaction.is_mirroring() {
                    self.handle_mirror_mouse_down(col, row);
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
                let projection = self.projection(inner);
                if let Some(name) = projection.hit_test(&named, col, row) {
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
            MouseEventKind::ScrollUp if !self.interaction.is_moving() => {
                if contains(self.hits.outputs, col, row) {
                    if self.interaction.is_mirroring() {
                        self.mirror_cycle(-1);
                    } else {
                        let idx = self.selected_idx().saturating_sub(1);
                        self.select_output(idx);
                    }
                } else if !self.interaction.is_mirroring() && self.input_mode == InputMode::None {
                    self.scroll_settings_field(col, row, 1);
                }
            }
            MouseEventKind::ScrollDown if !self.interaction.is_moving() => {
                if contains(self.hits.outputs, col, row) {
                    if self.interaction.is_mirroring() {
                        self.mirror_cycle(1);
                    } else {
                        let max = self.core.outputs().len().saturating_sub(1);
                        let idx = self.selected_idx().saturating_add(1).min(max);
                        self.select_output(idx);
                    }
                } else if !self.interaction.is_mirroring() && self.input_mode == InputMode::None {
                    self.scroll_settings_field(col, row, -1);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn scroll_settings_field(&mut self, col: u16, row: u16, dir: i32) {
        let Some(field) = self.hit_settings_field(col, row) else {
            return;
        };
        match field {
            Focus::Resolution => {
                self.focus = field;
                self.cycle_resolution(dir);
            }
            Focus::Refresh => {
                self.focus = field;
                self.cycle_refresh(dir);
            }
            Focus::Scale => {
                self.focus = field;
                self.nudge_scale(0.05 * f64::from(dir));
            }
            Focus::Transform => {
                self.focus = field;
                self.cycle_transform(dir);
            }
            _ => {}
        }
    }

    /// Mouse in mirror mode: Apply buttons apply; clicking an output row
    /// or canvas rect picks that target. Dragging is ignored (no move
    /// session ever starts here).
    fn handle_mirror_mouse_down(&mut self, col: u16, row: u16) {
        if let Some(mode) = self.hit_apply(col, row) {
            self.apply_mirror_mode(mode);
            return;
        }
        let set_target = |app: &mut App, idx: usize| {
            let Some(session) = app.interaction.mirror() else {
                return;
            };
            let source_name = session.source.clone();
            let Some(out) = app.core.outputs().get(idx) else {
                return;
            };
            if out.enabled && out.name.as_str() != source_name {
                if let Some(s) = app.interaction.mirror_mut() {
                    s.target_idx = idx;
                }
            }
        };
        if let Some(idx) = self.hit_output_list(col, row) {
            set_target(self, idx);
            return;
        }
        let inner = self.hits.layout_inner;
        if inner.width < 4 || !contains(self.hits.layout, col, row) {
            return;
        }
        let items = self.canvas_items();
        let named: Vec<(&str, _)> = items.iter().map(|i| (i.name.as_str(), i.world)).collect();
        if let Some(name) = self.projection(inner).hit_test(&named, col, row) {
            if let Some(pi) = self
                .core
                .outputs()
                .iter()
                .position(|o| o.name.as_str() == name)
            {
                set_target(self, pi);
            }
        }
    }

    fn update_hover(&mut self, col: u16, row: u16) {
        let inner = self.hits.layout_inner;
        if inner.width < 4 || !contains(self.hits.layout, col, row) {
            self.hovered = None;
            return;
        }
        let items = self.canvas_items();
        let named: Vec<(&str, _)> = items.iter().map(|i| (i.name.as_str(), i.world)).collect();
        self.hovered = self.projection(inner).hit_test(&named, col, row);
    }
}

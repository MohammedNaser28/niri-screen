//! Application core: backend orchestration over domain state.
//!
//! [`Core`] owns the [`NiriBackend`] (runtime), the [`ConfigStore`]
//! (persistence), and the observed [`AppState`]. Frontends (TUI and CLI)
//! drive it; they never touch commands or files directly.
//!
//! [`ApplyMode`] selects Live (`niri msg output`), Persistent (ConfigStore +
//! reload), or LiveAndPersistent (live first, then persist + reload).

use anyhow::{Context, Result};
use std::collections::HashMap;

use crate::config::{ConfigBackend, ConfigChange, ConfigStore, ConfigUpdate};
use crate::domain::Position;
use crate::domain::{
    find_layout_overlaps, format_layout_overlaps, pending_changes, validate_update, LayoutOverlap,
    Output, OutputSettings, OutputUpdate, PendingChange, ValidationError,
};
use crate::niri::{apply_output_update, NiriBackend, RealNiriBackend};

/// How an [`OutputUpdate`] should be applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyMode {
    /// Runtime only: `niri msg output ...`. Does not modify config files.
    Live,
    /// Write config.kdl then `load-config-file`. No live `output` commands.
    Persistent,
    /// Live mutations first, then persist + reload.
    ///
    /// If persist fails after live succeeded, runtime is changed and config
    /// is not; that is reported explicitly. Reload after a successful write
    /// forgets temporary live overrides in favor of the file (Niri behavior).
    LiveAndPersistent,
}

/// Status line severity. TUI maps these to color; text remains the source of
/// meaning when color is unavailable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusKind {
    #[default]
    Info,
    Success,
    Warning,
    Error,
}

/// Application state shared by frontends. Widget types (`Frame`, `Rect`,
/// `ListState`, key/mouse events) stay in the TUI.
#[derive(Debug, Default)]
pub struct AppState {
    pub outputs: Vec<Output>,
    pub focused: Option<String>,
    pub selected: Option<String>,
    pub draft: Option<OutputSettings>,
    /// Unselected outputs with edits that have not been applied.
    /// The selected output's editor state lives in [`Self::draft`].
    pub pending: HashMap<String, OutputSettings>,
    pub dirty: bool,
    pub status: Option<String>,
    pub status_kind: StatusKind,
}

/// One output with unapplied edits, in output order.
#[derive(Debug, Clone)]
pub struct PendingTarget {
    pub name: String,
    pub draft: OutputSettings,
    pub changes: Vec<PendingChange>,
}

/// One successfully applied output.
#[derive(Debug, Clone)]
pub struct AppliedEntry {
    pub name: String,
    pub changes: Vec<PendingChange>,
}

/// One output that failed to apply. The draft is retained in Core state
/// (selected draft or parked pending) so the change remains pending when it
/// still differs from observed state.
#[derive(Debug, Clone)]
pub struct FailedEntry {
    pub name: String,
    pub changes: Vec<PendingChange>,
    pub error: String,
}

/// Result of [`Core::apply_pending`]: per-output successes and failures.
///
/// `Ok(report)` is returned even when some outputs fail; callers inspect
/// `failed.is_empty()`. An `Err` is returned when the operation cannot run
/// at all — currently an overlapping draft layout, which Niri would
/// silently reposition instead of honoring.
#[derive(Debug, Clone, Default)]
pub struct ApplyPendingReport {
    pub mode: Option<ApplyMode>,
    pub applied: Vec<AppliedEntry>,
    pub failed: Vec<FailedEntry>,
    /// Runtime divergences noticed after applying: fields where the
    /// refreshed Niri state differs from what was requested, meaning Niri
    /// adjusted the layout despite valid input.
    pub notes: Vec<String>,
}

impl ApplyPendingReport {
    pub fn is_empty(&self) -> bool {
        self.applied.is_empty() && self.failed.is_empty()
    }

    pub fn applied_change_count(&self) -> usize {
        self.applied.iter().map(|a| a.changes.len()).sum()
    }

    pub fn failed_change_count(&self) -> usize {
        self.failed.iter().map(|f| f.changes.len()).sum()
    }

    pub fn total_change_count(&self) -> usize {
        self.applied_change_count() + self.failed_change_count()
    }
}

/// A validated mirror stacking: `target` moves from `target_from` to
/// `target_to` (the source's position). Pure plan, no side effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MirrorPlan {
    pub source: String,
    pub target: String,
    pub target_from: Position,
    pub target_to: Position,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MirrorError {
    #[error("cannot mirror '{0}' onto itself")]
    SameOutput(String),
    #[error("output '{0}' was not found")]
    UnknownOutput(String),
}

#[derive(Debug)]
pub struct Core {
    backend: Box<dyn NiriBackend>,
    store: ConfigStore,
    state: AppState,
}

impl Core {
    pub fn new(backend: Box<dyn NiriBackend>, store: ConfigStore) -> Self {
        Self {
            backend,
            store,
            state: AppState::default(),
        }
    }

    /// Build and immediately refresh from the backend.
    pub fn load(backend: Box<dyn NiriBackend>, store: ConfigStore) -> Result<Self> {
        let mut core = Self::new(backend, store);
        core.refresh()?;
        Ok(core)
    }

    /// Production wiring: real Niri backend plus the discovered config root.
    pub fn load_default() -> Result<Self> {
        Self::load(
            Box::new(RealNiriBackend::new()),
            ConfigStore::new(crate::config::discover_root()),
        )
    }

    /// Re-fetch outputs and focus. Draft is reset from observed state.
    pub fn refresh(&mut self) -> Result<()> {
        self.refresh_inner(false)
    }

    /// Re-fetch outputs and focus, keeping the current draft so dirty can be
    /// recomputed against actual Niri state.
    pub fn reload_observed(&mut self) -> Result<()> {
        self.refresh_inner(true)
    }

    fn refresh_keep_draft(&mut self) -> Result<()> {
        self.refresh_inner(true)
    }

    fn refresh_inner(&mut self, keep_draft: bool) -> Result<()> {
        let keep = self.state.selected.clone();
        let keep_draft_val = keep_draft.then(|| self.state.draft.clone()).flatten();
        let mut pending = if keep_draft {
            self.state.pending.clone()
        } else {
            HashMap::new()
        };
        let status = self.state.status.clone();
        let status_kind = self.state.status_kind;
        let outputs = self
            .backend
            .outputs()
            .context("failed to fetch Niri outputs")?;
        let focused = self
            .backend
            .focused_output()
            .context("failed to fetch focused output")?;
        pending.retain(|n, _| outputs.iter().any(|o| o.name.as_str() == n));
        let selected = keep
            .clone()
            .filter(|n| outputs.iter().any(|o| o.name.as_str() == n))
            .or_else(|| outputs.first().map(|o| o.name.as_str().to_string()));
        let draft = match (&selected, keep_draft_val) {
            (Some(name), Some(draft)) if keep.as_deref() == Some(name.as_str()) => {
                pending.remove(name);
                Some(draft)
            }
            (Some(name), _) => pending.remove(name).or_else(|| {
                outputs
                    .iter()
                    .find(|o| o.name.as_str() == name)
                    .map(OutputSettings::from_observed)
            }),
            _ => None,
        };
        self.state = AppState {
            outputs,
            focused,
            selected,
            draft,
            pending,
            dirty: false,
            status,
            status_kind,
        };
        self.recompute_dirty();
        Ok(())
    }

    pub fn outputs(&self) -> &[Output] {
        &self.state.outputs
    }

    pub fn focused(&self) -> Option<&str> {
        self.state.focused.as_deref()
    }

    pub fn selected_name(&self) -> Option<&str> {
        self.state.selected.as_deref()
    }

    pub fn selected_index(&self) -> Option<usize> {
        let name = self.state.selected.as_deref()?;
        self.state
            .outputs
            .iter()
            .position(|o| o.name.as_str() == name)
    }

    pub fn selected(&self) -> Option<&Output> {
        self.selected_name().and_then(|n| self.get(n))
    }

    pub fn draft(&self) -> Option<&OutputSettings> {
        self.state.draft.as_ref()
    }

    /// Editor settings for `name`: the live draft if selected, otherwise a
    /// parked pending edit.
    pub fn draft_for(&self, name: &str) -> Option<&OutputSettings> {
        if self.state.selected.as_deref() == Some(name) {
            self.state.draft.as_ref()
        } else {
            self.state.pending.get(name)
        }
    }

    /// All outputs with unapplied edits, in deterministic output order.
    ///
    /// The source of truth is `observed -> draft -> pending_changes()`:
    /// the selected draft plus every parked pending edit that still differs
    /// from observed state. Selection is irrelevant here.
    pub fn pending_targets(&self) -> Vec<PendingTarget> {
        let mut out = Vec::new();
        for output in &self.state.outputs {
            let name = output.name.as_str();
            let draft = self.draft_for(name);
            let Some(draft) = draft else { continue };
            let changes = pending_changes(output, draft);
            if changes.is_empty() {
                continue;
            }
            out.push(PendingTarget {
                name: name.to_string(),
                draft: draft.clone(),
                changes,
            });
        }
        out
    }

    /// Per-output pending changes, in output order. Empty when clean.
    pub fn pending_per_output(&self) -> Vec<(String, Vec<PendingChange>)> {
        self.pending_targets()
            .into_iter()
            .map(|t| (t.name, t.changes))
            .collect()
    }

    /// Total number of pending field changes across all outputs.
    pub fn pending_change_count(&self) -> usize {
        self.pending_targets().iter().map(|t| t.changes.len()).sum()
    }

    /// Complete draft world: every observed output paired with its desired
    /// settings (the selected draft, a parked pending edit, or observed
    /// state when untouched), in output order.
    fn draft_layout_entries(&self) -> Vec<(Output, OutputSettings)> {
        self.state
            .outputs
            .iter()
            .map(|o| {
                let draft = self
                    .draft_for(o.name.as_str())
                    .cloned()
                    .unwrap_or_else(|| OutputSettings::from_observed(o));
                (o.clone(), draft)
            })
            .collect()
    }

    /// Overlapping pairs in the complete draft world (see
    /// [`find_layout_overlaps`]). Used for pre-apply validation and for
    /// the TUI overlap warning while editing.
    pub fn layout_overlaps(&self) -> Vec<LayoutOverlap> {
        find_layout_overlaps(&self.draft_layout_entries())
    }

    /// Refuse draft layouts Niri would silently reposition: any
    /// positive-area intersection in the complete draft world. Operates on
    /// drafts (not just observed state) and validates all outputs together.
    pub fn validate_draft_layout(&self) -> Result<(), ValidationError> {
        let overlaps = self.layout_overlaps();
        if overlaps.is_empty() {
            Ok(())
        } else {
            Err(ValidationError::OverlappingLayout(format_layout_overlaps(
                &overlaps,
            )))
        }
    }

    /// Validate the hypothetical layout that would result from applying a
    /// single `update` to `name` on top of observed state. Only pairs
    /// involving `name` can newly overlap, so unrelated pre-existing
    /// overlaps never block an innocent single-output change. Unapplied
    /// drafts are ignored: a single apply sends only this update, so only
    /// the observed world plus the update determines the runtime result.
    fn validate_single_layout(
        &self,
        name: &str,
        update: &OutputUpdate,
    ) -> Result<(), ValidationError> {
        let mut entries: Vec<(Output, OutputSettings)> = self
            .state
            .outputs
            .iter()
            .map(|o| (o.clone(), OutputSettings::from_observed(o)))
            .collect();
        let Some(entry) = entries.iter_mut().find(|(o, _)| o.name.as_str() == name) else {
            return Ok(());
        };
        update.apply_to_observed(&mut entry.0);
        // Rectangles are built from settings, so re-derive the desired
        // settings from the hypothetical output.
        entry.1 = OutputSettings::from_observed(&entry.0);
        let overlaps = find_layout_overlaps(&entries)
            .into_iter()
            .filter(|o| o.first == name || o.second == name)
            .collect::<Vec<_>>();
        if overlaps.is_empty() {
            Ok(())
        } else {
            Err(ValidationError::OverlappingLayout(format_layout_overlaps(
                &overlaps,
            )))
        }
    }

    pub fn draft_mut(&mut self) -> Option<&mut OutputSettings> {
        self.state.draft.as_mut()
    }

    pub fn is_dirty(&self) -> bool {
        self.state.dirty
    }

    pub fn has_pending_changes(&self) -> bool {
        self.is_dirty()
    }

    pub fn mark_dirty(&mut self) {
        self.state.dirty = true;
    }

    /// Discard pending draft edits for the currently selected output only,
    /// leaving any parked edits on other outputs intact. Returns true when
    /// the selected output had changes that were reverted.
    pub fn revert_selected_draft(&mut self) -> bool {
        let Some(output) = self.selected().cloned() else {
            return false;
        };
        let observed = OutputSettings::from_observed(&output);
        let changed = self.state.draft.as_ref().is_some_and(|d| d != &observed);
        if !changed {
            return false;
        }
        self.state.draft = Some(observed);
        self.recompute_dirty();
        true
    }

    /// Discard all pending draft edits across every output. Returns true when
    /// at least one output had pending changes that were reverted.
    pub fn revert_all_drafts(&mut self) -> bool {
        let had_changes = self.is_dirty() || self.pending_change_count() > 0;
        self.state.pending.clear();
        if let Some(output) = self.selected().cloned() {
            self.state.draft = Some(OutputSettings::from_observed(&output));
        }
        self.recompute_dirty();
        had_changes
    }

    /// Recompute dirty from the selected draft, parked pending edits, and
    /// observed state.
    pub fn recompute_dirty(&mut self) {
        let selected_dirty = match (&self.state.selected, &self.state.draft) {
            (Some(name), Some(draft)) => self
                .state
                .outputs
                .iter()
                .find(|o| o.name.as_str() == name)
                .is_some_and(|o| draft != &OutputSettings::from_observed(o)),
            _ => false,
        };
        let pending_dirty = self.state.pending.iter().any(|(name, draft)| {
            self.state
                .outputs
                .iter()
                .find(|o| o.name.as_str() == name)
                .is_some_and(|o| draft != &OutputSettings::from_observed(o))
        });
        self.state.dirty = selected_dirty || pending_dirty;
    }

    fn park_current_draft(&mut self) {
        let Some(name) = self.state.selected.clone() else {
            return;
        };
        let Some(draft) = self.state.draft.clone() else {
            return;
        };
        let differs = self
            .get(&name)
            .is_some_and(|o| draft != OutputSettings::from_observed(o));
        if differs {
            self.state.pending.insert(name, draft);
        } else {
            self.state.pending.remove(&name);
        }
    }

    /// After a successful apply, make observed (and the matching draft)
    /// match the applied patch without another Niri round-trip.
    fn sync_after_apply(&mut self, name: &str, update: &OutputUpdate) {
        if let Some(output) = self
            .state
            .outputs
            .iter_mut()
            .find(|o| o.name.as_str() == name)
        {
            update.apply_to_observed(output);
        }
        self.state.pending.remove(name);
        if self.state.selected.as_deref() == Some(name) {
            if let Some(output) = self.get(name).cloned() {
                self.state.draft = Some(OutputSettings::from_observed(&output));
            }
        }
        self.recompute_dirty();
    }

    pub fn status(&self) -> Option<(&str, StatusKind)> {
        self.state
            .status
            .as_deref()
            .map(|s| (s, self.state.status_kind))
    }

    pub fn set_status(&mut self, message: impl Into<String>, is_error: bool) {
        self.set_status_kind(
            message,
            if is_error {
                StatusKind::Error
            } else {
                StatusKind::Success
            },
        );
    }

    pub fn set_status_kind(&mut self, message: impl Into<String>, kind: StatusKind) {
        self.state.status = Some(message.into());
        self.state.status_kind = kind;
    }

    pub fn select_index(&mut self, idx: usize) {
        let Some(output) = self.state.outputs.get(idx) else {
            return;
        };
        let new_name = output.name.as_str().to_string();
        if self.state.selected.as_deref() == Some(new_name.as_str()) {
            return;
        }
        let fallback = OutputSettings::from_observed(output);
        self.park_current_draft();
        let draft = self.state.pending.remove(&new_name).unwrap_or(fallback);
        self.state.selected = Some(new_name);
        self.state.draft = Some(draft);
        self.recompute_dirty();
    }

    pub fn select_name(&mut self, name: &str) -> bool {
        if let Some(idx) = self
            .state
            .outputs
            .iter()
            .position(|o| o.name.as_str() == name)
        {
            self.select_index(idx);
            true
        } else {
            false
        }
    }

    pub fn get(&self, name: &str) -> Option<&Output> {
        self.output(name)
    }

    /// Observed output by connector name, if connected.
    pub fn output(&self, name: &str) -> Option<&Output> {
        self.state.outputs.iter().find(|o| o.name.as_str() == name)
    }

    pub fn store(&self) -> &ConfigStore {
        &self.store
    }

    /// Apply the selected draft using `mode`. Live uses a sparse diff;
    /// persistent writes the full editor state.
    pub fn apply_selected(&mut self, mode: ApplyMode) -> Result<()> {
        let name = self.state.selected.clone().context("no output selected")?;
        let current = self
            .get(&name)
            .cloned()
            .with_context(|| format!("unknown output \"{name}\""))?;
        let draft = self
            .state
            .draft
            .clone()
            .context("no pending output settings")?;
        match mode {
            ApplyMode::Live => {
                let patch = draft.diff_from_observed(&current);
                self.apply(&name, &patch, ApplyMode::Live)
            }
            ApplyMode::Persistent => self.apply(&name, &draft.to_update(), ApplyMode::Persistent),
            ApplyMode::LiveAndPersistent => {
                let live = draft.diff_from_observed(&current);
                let persist = draft.to_update();
                self.apply_live_and_persistent(&name, &live, &persist)?;
                Ok(())
            }
        }
    }

    /// Persist the current draft (config + reload). Kept for callers that
    /// want the Phase-3 path; the TUI uses [`Self::apply_pending`].
    pub fn persist_selected(&mut self) -> Result<ConfigChange> {
        let name = self.state.selected.clone().context("no output selected")?;
        let patch = self
            .state
            .draft
            .as_ref()
            .context("no pending output settings")?
            .to_update();
        let change = self.persist(&name, &patch)?;
        let _ = self.refresh_keep_draft();
        self.sync_after_apply(&name, &patch);
        Ok(change)
    }

    /// Apply `update` to `name` as live, persistent, or both.
    ///
    /// Intended as the Phase-6 CLI entry point (`set ...`) as well as the TUI.
    pub fn apply(&mut self, name: &str, update: &OutputUpdate, mode: ApplyMode) -> Result<()> {
        self.validate_single_layout(name, update)?;
        self.apply_unchecked(name, update, mode)
    }

    /// Validate and describe stacking `target` onto `source`, without
    /// touching any backend. This is the pure planning step shared by
    /// [`Self::apply_mirror`] and the `nscr mirror` CLI path: existing
    /// outputs, source != target, and nothing else (no enabled check —
    /// disabled outputs plan the same way they always have).
    ///
    /// Semantics (unchanged): the target takes the source's position
    /// (stacking) and keeps its own mode and scale; overlap validation is
    /// skipped. Niri may still reposition at runtime.
    pub fn plan_mirror(&self, source: &str, target: &str) -> Result<MirrorPlan, MirrorError> {
        if source == target {
            return Err(MirrorError::SameOutput(source.to_string()));
        }
        let source_output = self
            .get(source)
            .ok_or_else(|| MirrorError::UnknownOutput(source.to_string()))?;
        let target_output = self
            .get(target)
            .ok_or_else(|| MirrorError::UnknownOutput(target.to_string()))?;
        Ok(MirrorPlan {
            source: source.to_string(),
            target: target.to_string(),
            target_from: target_output.position,
            target_to: source_output.position,
        })
    }

    /// Stack `target` onto `source`'s position so both show the same region.
    ///
    /// Same mode paths as [`Self::apply`], but overlap validation is
    /// skipped: stacking is the point. Note Niri may still reposition
    /// overlapping outputs at runtime.
    pub fn apply_mirror(&mut self, source: &str, target: &str, mode: ApplyMode) -> Result<()> {
        let plan = self
            .plan_mirror(source, target)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        let update = OutputUpdate {
            position: Some(plan.target_to),
            ..Default::default()
        };
        self.apply_unchecked(target, &update, mode)
    }

    fn apply_unchecked(
        &mut self,
        name: &str,
        update: &OutputUpdate,
        mode: ApplyMode,
    ) -> Result<()> {
        match mode {
            ApplyMode::Live => {
                self.apply_live(name, update)?;
                Ok(())
            }
            ApplyMode::Persistent => {
                self.apply_persistent(name, update)?;
                Ok(())
            }
            ApplyMode::LiveAndPersistent => {
                self.apply_live_and_persistent(name, update, update)?;
                Ok(())
            }
        }
    }

    /// Apply **all** pending changes, independent of the selected output.
    ///
    /// This is the frontend-agnostic Apply entry point. The TUI (and any
    /// future frontend) must call this instead of iterating over outputs
    /// itself. Selection only controls editing/inspection; the pending set
    /// (`observed -> draft -> pending_changes()`) is the source of truth.
    ///
    /// Semantics per mode mirror the single-output paths:
    /// * Live: sparse diffs to the Niri runtime, then refresh observed.
    /// * Persistent: full editor states to the [`ConfigStore`], then reload.
    /// * Both: live first, then persist + reload, per output.
    ///
    /// Every pending output is attempted even when an earlier one fails.
    /// Successful outputs are synced (observed updated, pending cleared);
    /// failed outputs retain their edits. With zero pending changes no
    /// backend mutation, config write, or reload is performed.
    ///
    /// The complete draft layout is validated first: an overlapping layout
    /// is refused as a whole (no backend is touched) because Niri would
    /// silently reposition outputs instead of honoring it.
    pub fn apply_pending(&mut self, mode: ApplyMode) -> Result<ApplyPendingReport> {
        let targets = self.pending_targets();
        let mut report = ApplyPendingReport {
            mode: Some(mode),
            applied: Vec::new(),
            failed: Vec::new(),
            notes: Vec::new(),
        };
        if targets.is_empty() {
            return Ok(report);
        }
        self.validate_draft_layout()?;
        for target in targets {
            // Re-resolve against current observed state: earlier iterations
            // refresh observed from the backend, but the desired draft is
            // absolute so recomputing the sparse live diff stays correct.
            let Some(current) = self.get(&target.name).cloned() else {
                report.failed.push(FailedEntry {
                    name: target.name.clone(),
                    changes: target.changes.clone(),
                    error: format!("unknown output \"{}\"", target.name),
                });
                continue;
            };
            let live_patch = target.draft.diff_from_observed(&current);
            let persist_patch = target.draft.to_update();
            let outcome: Result<Vec<String>> = match mode {
                ApplyMode::Live => {
                    if live_patch.is_empty() {
                        Ok(Vec::new())
                    } else {
                        self.apply_live(&target.name, &live_patch)
                    }
                }
                ApplyMode::Persistent => self.apply_persistent(&target.name, &persist_patch),
                ApplyMode::LiveAndPersistent => {
                    self.apply_live_and_persistent(&target.name, &live_patch, &persist_patch)
                }
            };
            match outcome {
                Ok(notes) => {
                    report.notes.extend(notes);
                    report.applied.push(AppliedEntry {
                        name: target.name,
                        changes: target.changes,
                    });
                }
                Err(e) => report.failed.push(FailedEntry {
                    name: target.name,
                    changes: target.changes,
                    error: format!("{e:#}"),
                }),
            }
        }
        Ok(report)
    }

    /// Fields where the refreshed runtime state differs from what was just
    /// requested: Niri adjusted the value instead of honoring it. Reported
    /// as notes rather than silently accepted.
    fn divergence_notes(name: &str, refreshed: &Output, requested: &OutputUpdate) -> Vec<String> {
        let mut notes = Vec::new();
        if let Some(mode) = requested.mode {
            if refreshed.current != Some(mode) {
                let got = refreshed
                    .current
                    .map(|m| m.display_label())
                    .unwrap_or_else(|| "-".to_string());
                notes.push(format!(
                    "{name} mode is {got} but {} was requested (Niri adjusted the runtime state)",
                    mode.display_label(),
                ));
            }
        }
        if let Some(scale) = requested.scale {
            if refreshed.scale != scale {
                notes.push(format!(
                    "{name} scale is {:.2} but {:.2} was requested (Niri adjusted the runtime state)",
                    refreshed.scale.0, scale.0,
                ));
            }
        }
        if let Some(pos) = requested.position {
            if refreshed.position != pos {
                notes.push(format!(
                    "{name} position is {},{} but {},{} was requested (Niri adjusted the runtime state)",
                    refreshed.position.x, refreshed.position.y, pos.x, pos.y,
                ));
            }
        }
        if let Some(transform) = requested.transform {
            if refreshed.transform != transform {
                notes.push(format!(
                    "{name} transform is {} but {} was requested (Niri adjusted the runtime state)",
                    refreshed.transform.display(),
                    transform.display(),
                ));
            }
        }
        if let Some(enabled) = requested.enabled {
            if refreshed.enabled != enabled {
                notes.push(format!(
                    "{name} is {} but {} was requested (Niri adjusted the runtime state)",
                    if refreshed.enabled {
                        "enabled"
                    } else {
                        "disabled"
                    },
                    if enabled { "enabled" } else { "disabled" },
                ));
            }
        }
        notes
    }

    fn apply_persistent(&mut self, name: &str, update: &OutputUpdate) -> Result<Vec<String>> {
        self.persist(name, update)?;
        self.refresh_keep_draft()?;
        let notes = self
            .get(name)
            .cloned()
            .map(|r| Self::divergence_notes(name, &r, update))
            .unwrap_or_default();
        self.sync_after_apply(name, update);
        Ok(notes)
    }

    fn apply_live(&mut self, name: &str, update: &OutputUpdate) -> Result<Vec<String>> {
        validate_update(&self.state.outputs, name, update)?;
        match apply_output_update(&*self.backend, name, update) {
            Ok(_) => {
                self.refresh_keep_draft()
                    .context("live update applied; failed to refresh runtime state")?;
                let notes = self
                    .get(name)
                    .cloned()
                    .map(|r| Self::divergence_notes(name, &r, update))
                    .unwrap_or_default();
                self.sync_after_apply(name, update);
                Ok(notes)
            }
            Err(e) => {
                let _ = self.refresh_keep_draft();
                Err(e.into())
            }
        }
    }

    fn apply_live_and_persistent(
        &mut self,
        name: &str,
        live: &OutputUpdate,
        persist: &OutputUpdate,
    ) -> Result<Vec<String>> {
        validate_update(&self.state.outputs, name, persist)?;
        if let Err(e) = apply_output_update(&*self.backend, name, live) {
            let _ = self.refresh_keep_draft();
            return Err(e.into());
        }
        match self.persist(name, persist) {
            Ok(_) => {
                if let Err(e) = self.refresh_keep_draft() {
                    self.sync_after_apply(name, persist);
                    return Err(e).context(
                        "live and persistent updates applied; failed to refresh runtime state",
                    );
                }
                let notes = self
                    .get(name)
                    .cloned()
                    .map(|r| Self::divergence_notes(name, &r, persist))
                    .unwrap_or_default();
                self.sync_after_apply(name, persist);
                Ok(notes)
            }
            Err(e) => {
                let _ = self.refresh_keep_draft();
                Err(e).context("runtime was updated; configuration was not saved")
            }
        }
    }

    /// Persist a patch for `name`: validate, resolve against observed state,
    /// write the config, and reload Niri.
    pub fn persist(&self, name: &str, patch: &OutputUpdate) -> Result<ConfigChange> {
        let current = self
            .get(name)
            .with_context(|| format!("unknown output \"{name}\""))?;

        validate_update(&self.state.outputs, name, patch)?;

        let enabled = patch.enabled.unwrap_or(current.enabled);
        let update = if enabled {
            ConfigUpdate {
                mode: patch.mode.map(|m| m.config_string()),
                scale: patch.scale.map(|s| s.0).unwrap_or(current.scale.0),
                x: patch.position.map(|p| p.x).unwrap_or(current.position.x),
                y: patch.position.map(|p| p.y).unwrap_or(current.position.y),
                transform: patch.transform.unwrap_or(current.transform),
                enabled: true,
            }
        } else {
            ConfigUpdate {
                mode: None,
                scale: current.scale.0,
                x: current.position.x,
                y: current.position.y,
                transform: current.transform,
                enabled: false,
            }
        };
        let change = ConfigBackend::update_output(&self.store, name, &update)?;
        self.backend.reload_config().with_context(|| {
            format!(
                "configuration written to {}:{}, reload failed",
                change.file.display(),
                change.line
            )
        })?;
        Ok(change)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{MilliHz, Mode, OutputName, Position, Scale, Transform};
    use crate::niri::MockNiriBackend;

    fn test_output(name: &str, enabled: bool, x: i32) -> Output {
        let mode = Mode {
            width: 1920,
            height: 1080,
            refresh: MilliHz(144000),
            preferred: true,
        };
        Output {
            name: OutputName::from(name),
            enabled,
            modes: vec![mode],
            current: enabled.then_some(mode),
            position: Position { x, y: 0 },
            scale: Scale(1.0),
            transform: Transform::Normal,
            make: None,
            model: None,
        }
    }

    /// Copy a fixture tree to a temp dir and open a store on the copy.
    fn fixture_store(name: &str, fixture_dir: &str) -> (std::path::PathBuf, ConfigStore) {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dest = std::env::temp_dir().join(format!(
            "nscr-core-test-{}-{}-{name}",
            std::process::id(),
            n
        ));
        copy_dir(
            &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join(fixture_dir),
            &dest,
        );
        let root = dest.join("config.kdl");
        (dest, ConfigStore::new(root))
    }

    fn copy_dir(src: &std::path::Path, dest: &std::path::Path) {
        std::fs::create_dir_all(dest).unwrap();
        for entry in std::fs::read_dir(src).unwrap() {
            let entry = entry.unwrap();
            let target = dest.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_dir(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }

    fn seeded_core(name: &str) -> (std::path::PathBuf, Core) {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let (dir, store) = fixture_store(name, "simple");
        let core = Core::load(Box::new(backend), store).unwrap();
        (dir, core)
    }

    #[test]
    fn plan_mirror_happy_path_stacks_target_on_source_position() {
        let (_dir, core) = seeded_core("plan-mirror");
        // seeded_core has a single output; add a second via a fresh core.
        drop(core);
        let backend = MockNiriBackend::new(vec![
            test_output("eDP-1", true, 100),
            test_output("HDMI-A-1", true, 2020),
        ]);
        let (_dir, store) = fixture_store("plan-mirror-2", "simple");
        let core = Core::load(Box::new(backend), store).unwrap();
        let plan = core.plan_mirror("eDP-1", "HDMI-A-1").unwrap();
        assert_eq!(plan.source, "eDP-1");
        assert_eq!(plan.target, "HDMI-A-1");
        assert_eq!(plan.target_from, Position { x: 2020, y: 0 });
        assert_eq!(plan.target_to, Position { x: 100, y: 0 });
    }

    #[test]
    fn plan_mirror_rejects_same_output() {
        let (_dir, core) = seeded_core("plan-mirror-same");
        let err = core.plan_mirror("eDP-1", "eDP-1").unwrap_err();
        assert_eq!(err, MirrorError::SameOutput("eDP-1".into()));
        assert!(err.to_string().contains("onto itself"), "{err}");
    }

    #[test]
    fn plan_mirror_rejects_unknown_source_or_target() {
        let (_dir, core) = seeded_core("plan-mirror-unknown");
        let err = core.plan_mirror("DP-9", "eDP-1").unwrap_err();
        assert_eq!(err, MirrorError::UnknownOutput("DP-9".into()));
        let err = core.plan_mirror("eDP-1", "DP-9").unwrap_err();
        assert_eq!(err, MirrorError::UnknownOutput("DP-9".into()));
    }

    #[test]
    fn plan_mirror_allows_disabled_outputs_as_today() {
        // Current apply_mirror has no enabled check; planning keeps that.
        let backend = MockNiriBackend::new(vec![
            test_output("eDP-1", false, 0),
            test_output("HDMI-A-1", false, 1920),
        ]);
        let (_dir, store) = fixture_store("plan-mirror-disabled", "simple");
        let core = Core::load(Box::new(backend), store).unwrap();
        let plan = core.plan_mirror("eDP-1", "HDMI-A-1").unwrap();
        assert_eq!(plan.target_to, Position { x: 0, y: 0 });
    }

    #[test]
    fn refresh_populates_ordered_outputs_and_focus() {
        let backend = MockNiriBackend::new(vec![
            test_output("DP-2", true, 1920),
            test_output("eDP-1", true, 0),
        ])
        .with_focused("eDP-1");
        let (_dir, store) = fixture_store("refresh", "simple");
        let mut core = Core::new(Box::new(backend), store);
        core.refresh().unwrap();
        let names: Vec<&str> = core.outputs().iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, vec!["eDP-1", "DP-2"]);
        assert_eq!(core.focused(), Some("eDP-1"));
        assert!(core.get("DP-2").is_some());
        assert!(core.get("nope").is_none());
        assert_eq!(core.selected_name(), Some("eDP-1"));
        assert_eq!(core.selected_index(), Some(0));
        assert!(core.draft().is_some());
    }

    #[test]
    fn select_parks_pending_edits_instead_of_discarding() {
        let backend = MockNiriBackend::new(vec![
            test_output("eDP-1", true, 0),
            test_output("DP-2", true, 1920),
        ]);
        let (_dir, store) = fixture_store("select", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        core.draft_mut().unwrap().scale = Scale(2.0);
        core.mark_dirty();
        assert!(core.is_dirty());
        assert!(core.select_name("DP-2"));
        assert_eq!(core.selected_name(), Some("DP-2"));
        assert_eq!(core.draft().unwrap().scale, Scale(1.0));
        assert!(
            core.is_dirty(),
            "eDP-1 pending scale must survive selecting DP-2"
        );
        assert_eq!(core.draft_for("eDP-1").map(|d| d.scale), Some(Scale(2.0)));
        assert!(core.select_name("eDP-1"));
        assert_eq!(core.draft().unwrap().scale, Scale(2.0));
        assert!(!core.select_name("nope"));
    }

    #[test]
    fn persist_selected_uses_draft() {
        let (dir, mut core) = seeded_core("persist-draft");
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.mark_dirty();
        core.persist_selected().unwrap();
        assert!(!core.is_dirty());
        let text = std::fs::read_to_string(dir.join("config.kdl")).unwrap();
        assert!(text.contains("scale 1.25"), "not applied:\n{text}");
    }

    #[test]
    fn persist_full_patch_writes_config_and_reloads() {
        let (dir, core) = seeded_core("persist");

        let patch = OutputUpdate {
            scale: Some(Scale(1.25)),
            ..Default::default()
        };
        let change = core.persist("eDP-1", &patch).unwrap();
        assert!(change.file.ends_with("config.kdl"));
        let text = std::fs::read_to_string(dir.join("config.kdl")).unwrap();
        assert!(text.contains("scale 1.25"), "not applied:\n{text}");
        // Partial patch preserves the existing mode line.
        assert!(
            text.contains("mode \"1920x1080@144.000\""),
            "mode lost:\n{text}"
        );
    }

    #[test]
    fn persist_rejects_disabling_last_output() {
        let (_dir, core) = seeded_core("guard");
        let patch = OutputUpdate {
            enabled: Some(false),
            ..Default::default()
        };
        let err = core.persist("eDP-1", &patch).unwrap_err();
        assert!(
            format!("{err:#}").contains("last enabled output"),
            "got: {err:#}"
        );
    }

    #[test]
    fn persist_rejects_bad_scale_and_unknown_mode() {
        let (_dir, core) = seeded_core("validation");
        let bad_scale = OutputUpdate {
            scale: Some(Scale(99.0)),
            ..Default::default()
        };
        assert!(core.persist("eDP-1", &bad_scale).is_err());

        let bad_mode = OutputUpdate {
            mode: Some(Mode {
                width: 800,
                height: 600,
                refresh: MilliHz(60000),
                preferred: false,
            }),
            ..Default::default()
        };
        let err = core.persist("eDP-1", &bad_mode).unwrap_err();
        assert!(
            format!("{err:#}").contains("not reported by Niri"),
            "got: {err:#}"
        );
    }

    #[test]
    fn persist_unknown_output_is_useful_error() {
        let (_dir, core) = seeded_core("unknown");
        let err = core.persist("DP-99", &OutputUpdate::default()).unwrap_err();
        assert!(format!("{err:#}").contains("DP-99"), "got: {err:#}");
    }

    #[test]
    fn refresh_accepts_no_focused_output() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let (_dir, store) = fixture_store("nofocus", "simple");
        let mut core = Core::new(Box::new(backend), store);
        core.refresh().unwrap();
        assert_eq!(core.focused(), None);
        assert_eq!(core.selected_name(), Some("eDP-1"));
    }

    fn live_patch() -> OutputUpdate {
        OutputUpdate {
            scale: Some(Scale(1.25)),
            ..Default::default()
        }
    }

    #[test]
    fn live_apply_records_ops_refreshes_and_clears_dirty() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let probe = backend.clone();
        let (_dir, store) = fixture_store("live-ok", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.mark_dirty();
        core.apply_selected(ApplyMode::Live).unwrap();
        assert!(!core.is_dirty());
        assert_eq!(core.get("eDP-1").unwrap().scale, Scale(1.25));
        assert_eq!(
            probe.calls(),
            vec![crate::niri::RuntimeCall::SetScale {
                output: "eDP-1".into(),
                scale: Scale(1.25)
            }]
        );
        assert_eq!(probe.reload_count(), 0);
    }

    #[test]
    fn live_validation_failure_does_not_call_backend() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let probe = backend.clone();
        let (_dir, store) = fixture_store("live-val", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        let err = core
            .apply(
                "eDP-1",
                &OutputUpdate {
                    scale: Some(Scale(99.0)),
                    ..Default::default()
                },
                ApplyMode::Live,
            )
            .unwrap_err();
        assert!(format!("{err:#}").contains("invalid scale"));
        assert!(probe.calls().is_empty());
    }

    #[test]
    fn live_backend_failure_refreshes_and_reports_partial() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)])
            .fail_on(crate::niri::RuntimeOp::Scale);
        let (_dir, store) = fixture_store("live-fail", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        let err = core
            .apply("eDP-1", &live_patch(), ApplyMode::Live)
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("Failed to apply"), "got: {msg}");
        assert!(
            msg.contains("The runtime state was refreshed"),
            "got: {msg}"
        );
        assert_eq!(core.get("eDP-1").unwrap().scale, Scale(1.0));
    }

    #[test]
    fn persistent_apply_writes_config_reloads_and_clears_dirty() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let probe = backend.clone();
        let (dir, store) = fixture_store("persist-mode", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.mark_dirty();
        core.apply_selected(ApplyMode::Persistent).unwrap();
        assert!(!core.is_dirty());
        let text = std::fs::read_to_string(dir.join("config.kdl")).unwrap();
        assert!(text.contains("scale 1.25"), "{text}");
        assert_eq!(probe.reload_count(), 1);
        assert!(!probe
            .calls()
            .iter()
            .any(|c| matches!(c, crate::niri::RuntimeCall::SetScale { .. })));
    }

    #[test]
    fn persistent_reload_failure_reports_config_written() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]).fail_reload();
        let (dir, store) = fixture_store("reload-fail", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        let err = core
            .apply("eDP-1", &live_patch(), ApplyMode::Persistent)
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("configuration written"), "got: {msg}");
        assert!(msg.contains("reload failed"), "got: {msg}");
        let text = std::fs::read_to_string(dir.join("config.kdl")).unwrap();
        assert!(text.contains("scale 1.25"), "{text}");
    }

    #[test]
    fn both_live_then_persist_records_and_saves() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let probe = backend.clone();
        let (dir, store) = fixture_store("both-ok", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.mark_dirty();
        core.apply_selected(ApplyMode::LiveAndPersistent).unwrap();
        assert!(!core.is_dirty());
        assert_eq!(core.get("eDP-1").unwrap().scale, Scale(1.25));
        assert!(std::fs::read_to_string(dir.join("config.kdl"))
            .unwrap()
            .contains("scale 1.25"));
        assert!(probe
            .calls()
            .iter()
            .any(|c| matches!(c, crate::niri::RuntimeCall::SetScale { .. })));
        assert_eq!(probe.reload_count(), 1);
    }

    #[test]
    fn both_persist_failure_after_live_is_explicit() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let probe = backend.clone();
        let dest = std::env::temp_dir().join(format!(
            "nscr-core-noconfig-{}-{}",
            std::process::id(),
            "both-cfg"
        ));
        std::fs::create_dir_all(&dest).unwrap();
        let path = dest.join("config.kdl");
        std::fs::write(&path, "input {}\n").unwrap();
        let mut core = Core::load(Box::new(backend), ConfigStore::new(path)).unwrap();
        core.draft_mut().unwrap().scale = Scale(1.25);
        let err = core
            .apply_selected(ApplyMode::LiveAndPersistent)
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("runtime was updated"), "got: {msg}");
        assert!(msg.contains("configuration was not saved"), "got: {msg}");
        assert_eq!(probe.reload_count(), 0);
        assert_eq!(core.get("eDP-1").unwrap().scale, Scale(1.25));
    }

    #[test]
    fn live_refresh_failure_after_success_is_reported() {
        let backend =
            MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]).fail_outputs_on_call(2);
        let (_dir, store) = fixture_store("live-refresh", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        let err = core
            .apply("eDP-1", &live_patch(), ApplyMode::Live)
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("live update applied") || msg.contains("failed to refresh"),
            "got: {msg}"
        );
    }

    #[test]
    fn recompute_dirty_tracks_draft_vs_observed() {
        let (_dir, mut core) = seeded_core("recompute-dirty");
        assert!(!core.is_dirty());
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.recompute_dirty();
        assert!(core.is_dirty());
        let start = core.draft().unwrap().position;
        core.draft_mut().unwrap().position.x = 50;
        core.recompute_dirty();
        assert!(core.is_dirty());
        core.draft_mut().unwrap().position = start;
        core.recompute_dirty();
        assert!(
            core.is_dirty(),
            "scale change should survive position restore"
        );
        core.draft_mut().unwrap().scale = Scale(1.0);
        core.recompute_dirty();
        assert!(!core.is_dirty());
    }

    fn two_outputs() -> Vec<Output> {
        vec![
            test_output("eDP-1", true, 0),
            test_output("HDMI-A-1", true, 1920),
        ]
    }

    fn apply_then_select_preserves(mode: ApplyMode, name: &str) {
        let backend = MockNiriBackend::new(two_outputs());
        let (_dir, store) = fixture_store(name, "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        // Negative-x placement: adjacent to HDMI-A-1 without overlapping it
        // (overlapping drafts are now refused before Apply).
        core.draft_mut().unwrap().position = Position { x: -320, y: 200 };
        core.mark_dirty();
        core.apply_selected(mode).unwrap();
        assert_eq!(
            core.get("eDP-1").unwrap().position,
            Position { x: -320, y: 200 },
            "{mode:?} observed after apply"
        );
        assert_eq!(
            core.draft().unwrap().position,
            Position { x: -320, y: 200 },
            "{mode:?} draft after apply"
        );
        assert!(core.select_name("HDMI-A-1"));
        assert_eq!(
            core.get("eDP-1").unwrap().position,
            Position { x: -320, y: 200 },
            "{mode:?} eDP-1 observed after selecting HDMI-A-1"
        );
        assert_eq!(
            core.get("HDMI-A-1").unwrap().position,
            Position { x: 1920, y: 0 }
        );
        assert!(core.select_name("eDP-1"));
        assert_eq!(
            core.draft().unwrap().position,
            Position { x: -320, y: 200 },
            "{mode:?} draft after returning to eDP-1"
        );
        assert!(!core.is_dirty(), "{mode:?} should be clean after apply");
    }

    #[test]
    fn live_apply_survives_selecting_another_output() {
        apply_then_select_preserves(ApplyMode::Live, "sel-live");
    }

    #[test]
    fn save_apply_survives_selecting_another_output() {
        apply_then_select_preserves(ApplyMode::Persistent, "sel-save");
    }

    #[test]
    fn both_apply_survives_selecting_another_output() {
        apply_then_select_preserves(ApplyMode::LiveAndPersistent, "sel-both");
    }

    #[test]
    fn apply_one_output_does_not_discard_other_pending() {
        let backend = MockNiriBackend::new(two_outputs());
        let (_dir, store) = fixture_store("pending-other", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.mark_dirty();
        assert!(core.select_name("HDMI-A-1"));
        core.draft_mut().unwrap().position = Position { x: 10, y: 20 };
        core.recompute_dirty();
        assert!(core.select_name("eDP-1"));
        core.apply_selected(ApplyMode::Live).unwrap();
        assert_eq!(core.get("eDP-1").unwrap().scale, Scale(1.25));
        assert_eq!(
            core.draft_for("HDMI-A-1").map(|d| d.position),
            Some(Position { x: 10, y: 20 }),
            "HDMI pending position must survive applying eDP-1"
        );
        assert!(core.is_dirty());
        assert!(core.select_name("HDMI-A-1"));
        assert_eq!(core.draft().unwrap().position, Position { x: 10, y: 20 });
    }

    #[test]
    fn select_same_output_does_not_rebuild_draft() {
        let (_dir, mut core) = seeded_core("select-same");
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.mark_dirty();
        assert!(core.select_name("eDP-1"));
        assert_eq!(core.draft().unwrap().scale, Scale(1.25));
    }

    fn two_output_core(name: &str) -> (std::path::PathBuf, Core, MockNiriBackend) {
        let backend = MockNiriBackend::new(two_outputs());
        let probe = backend.clone();
        let (_dir, store) = fixture_store(name, "simple");
        let dir = _dir.clone();
        let core = Core::load(Box::new(backend), store).unwrap();
        (dir, core, probe)
    }

    /// Exact regression from the report: edit eDP-1, select HDMI-A-1, Save
    /// must still apply eDP-1.
    #[test]
    fn apply_pending_ignores_selection_single_pending_save() {
        let (_dir, mut core, probe) = two_output_core("pend-save-sel");
        assert_eq!(core.selected_name(), Some("eDP-1"));
        core.draft_mut().unwrap().position = Position { x: 4104, y: 1511 };
        core.recompute_dirty();
        assert!(core.select_name("HDMI-A-1"));
        assert_eq!(core.selected_name(), Some("HDMI-A-1"));
        assert_eq!(core.pending_change_count(), 1);
        let report = core.apply_pending(ApplyMode::Persistent).unwrap();
        assert_eq!(report.failed.len(), 0);
        assert_eq!(report.applied.len(), 1);
        assert_eq!(report.applied[0].name, "eDP-1");
        assert_eq!(
            core.get("eDP-1").unwrap().position,
            Position { x: 4104, y: 1511 }
        );
        assert_eq!(core.pending_change_count(), 0);
        assert!(!core.is_dirty());
        assert_eq!(probe.reload_count(), 1);
        let text = std::fs::read_to_string(_dir.join("config.kdl")).unwrap();
        assert!(text.contains("position x=4104 y=1511"), "{text}");
    }

    #[test]
    fn apply_pending_live_applies_all_regardless_of_selection() {
        let (_dir, mut core, probe) = two_output_core("pend-live-all");
        core.draft_mut().unwrap().position = Position { x: -320, y: 200 };
        core.recompute_dirty();
        assert!(core.select_name("HDMI-A-1"));
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.recompute_dirty();
        assert_eq!(core.selected_name(), Some("HDMI-A-1"));
        assert_eq!(core.pending_change_count(), 2);
        let report = core.apply_pending(ApplyMode::Live).unwrap();
        assert!(report.failed.is_empty());
        assert_eq!(report.applied.len(), 2);
        assert_eq!(
            core.get("eDP-1").unwrap().position,
            Position { x: -320, y: 200 }
        );
        assert_eq!(core.get("HDMI-A-1").unwrap().scale, Scale(1.25));
        assert_eq!(core.pending_change_count(), 0);
        assert!(!core.is_dirty());
        assert_eq!(probe.reload_count(), 0);
        let calls = probe.calls();
        assert!(
            calls.iter().any(|c| matches!(
                c,
                crate::niri::RuntimeCall::SetPosition { output, .. } if output == "eDP-1"
            )),
            "{calls:?}"
        );
        assert!(
            calls.iter().any(|c| matches!(
                c,
                crate::niri::RuntimeCall::SetScale { output, .. } if output == "HDMI-A-1"
            )),
            "{calls:?}"
        );
    }

    #[test]
    fn apply_pending_save_persists_all_and_reloads() {
        let (_dir, mut core, probe) = two_output_core("pend-save-all");
        core.draft_mut().unwrap().position = Position { x: -320, y: 200 };
        core.recompute_dirty();
        assert!(core.select_name("HDMI-A-1"));
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.recompute_dirty();
        let report = core.apply_pending(ApplyMode::Persistent).unwrap();
        assert!(report.failed.is_empty());
        assert_eq!(report.applied.len(), 2);
        assert_eq!(core.pending_change_count(), 0);
        // One reload per persisted output (existing per-output persist semantics).
        assert_eq!(probe.reload_count(), 2);
        assert!(
            !probe.calls().iter().any(|c| matches!(
                c,
                crate::niri::RuntimeCall::SetPosition { .. }
                    | crate::niri::RuntimeCall::SetScale { .. }
            )),
            "save must not send live commands: {:?}",
            probe.calls()
        );
        let text = std::fs::read_to_string(_dir.join("config.kdl")).unwrap();
        assert!(text.contains("position x=-320 y=200"), "{text}");
        assert!(text.contains("scale 1.25"), "{text}");
    }

    #[test]
    fn apply_pending_both_runs_live_then_persist_for_all() {
        let (_dir, mut core, probe) = two_output_core("pend-both-all");
        core.draft_mut().unwrap().position = Position { x: -320, y: 200 };
        core.recompute_dirty();
        assert!(core.select_name("HDMI-A-1"));
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.recompute_dirty();
        let report = core.apply_pending(ApplyMode::LiveAndPersistent).unwrap();
        assert!(report.failed.is_empty());
        assert_eq!(report.applied.len(), 2);
        assert_eq!(core.pending_change_count(), 0);
        assert_eq!(
            core.get("eDP-1").unwrap().position,
            Position { x: -320, y: 200 }
        );
        assert_eq!(probe.reload_count(), 2);
        let text = std::fs::read_to_string(_dir.join("config.kdl")).unwrap();
        assert!(text.contains("position x=-320 y=200"), "{text}");
        assert!(text.contains("scale 1.25"), "{text}");
    }

    #[test]
    fn apply_pending_noop_touches_nothing() {
        let (dir, mut core, probe) = two_output_core("pend-noop");
        assert_eq!(core.pending_change_count(), 0);
        let before = std::fs::read_to_string(dir.join("config.kdl")).unwrap();
        let report = core.apply_pending(ApplyMode::Persistent).unwrap();
        assert!(report.is_empty());
        assert!(probe.calls().is_empty());
        assert_eq!(probe.reload_count(), 0);
        let after = std::fs::read_to_string(dir.join("config.kdl")).unwrap();
        assert_eq!(before, after);
        let live = core.apply_pending(ApplyMode::Live).unwrap();
        assert!(live.is_empty());
        assert!(probe.calls().is_empty());
    }

    #[test]
    fn apply_pending_live_partial_failure_keeps_failed_pending() {
        let backend = MockNiriBackend::new(two_outputs()).fail_on(crate::niri::RuntimeOp::Scale);
        let probe = backend.clone();
        let (_dir, store) = fixture_store("pend-partial-live", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        // eDP-1 position (succeeds) + HDMI-A-1 scale (fails on Scale op).
        core.draft_mut().unwrap().position = Position { x: -320, y: 200 };
        core.recompute_dirty();
        assert!(core.select_name("HDMI-A-1"));
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.recompute_dirty();
        let report = core.apply_pending(ApplyMode::Live).unwrap();
        assert_eq!(report.applied.len(), 1);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.applied[0].name, "eDP-1");
        assert_eq!(report.failed[0].name, "HDMI-A-1");
        assert!(!report.failed[0].error.is_empty());
        // Success stays applied; failure stays pending.
        assert_eq!(
            core.get("eDP-1").unwrap().position,
            Position { x: -320, y: 200 }
        );
        assert_eq!(core.get("HDMI-A-1").unwrap().scale, Scale(1.0));
        assert_eq!(core.pending_change_count(), 1);
        assert!(core.is_dirty());
        assert_eq!(
            core.draft_for("HDMI-A-1").map(|d| d.scale),
            Some(Scale(1.25))
        );
        let _ = probe;
    }

    #[test]
    fn apply_pending_save_partial_failure_on_validation() {
        let (_dir, mut core, _probe) = two_output_core("pend-partial-save");
        core.draft_mut().unwrap().position = Position { x: -320, y: 200 };
        core.recompute_dirty();
        assert!(core.select_name("HDMI-A-1"));
        // Invalid scale fails validation; eDP-1 position is valid.
        core.draft_mut().unwrap().scale = Scale(99.0);
        core.recompute_dirty();
        let report = core.apply_pending(ApplyMode::Persistent).unwrap();
        assert_eq!(report.applied.len(), 1);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.applied[0].name, "eDP-1");
        assert_eq!(report.failed[0].name, "HDMI-A-1");
        assert!(report.failed[0].error.contains("invalid scale"));
        assert_eq!(
            core.get("eDP-1").unwrap().position,
            Position { x: -320, y: 200 }
        );
        // Failed output remains pending with accurate count.
        assert_eq!(core.pending_change_count(), 1);
        assert!(core.is_dirty());
        let text = std::fs::read_to_string(_dir.join("config.kdl")).unwrap();
        assert!(text.contains("position x=-320 y=200"), "{text}");
    }

    #[test]
    fn pending_count_covers_all_outputs_not_just_selected() {
        let (_dir, mut core, _probe) = two_output_core("pend-count");
        assert_eq!(core.pending_change_count(), 0);
        core.draft_mut().unwrap().scale = Scale(1.25);
        core.recompute_dirty();
        assert_eq!(core.pending_change_count(), 1);
        assert!(core.select_name("HDMI-A-1"));
        // eDP-1 edit parked; HDMI clean so total still 1.
        assert_eq!(core.pending_change_count(), 1);
        core.draft_mut().unwrap().scale = Scale(1.5);
        core.recompute_dirty();
        assert_eq!(core.pending_change_count(), 2);
    }

    /// Reported session: eDP-1 (631,456 1920x1080) vs HDMI-A-1 (2446,475
    /// 2560x1440) overlap by 105 logical px horizontally.
    #[test]
    fn reported_overlap_is_detected_in_draft_world() {
        let backend = MockNiriBackend::new(vec![
            test_output("eDP-1", true, 0),
            test_output("HDMI-A-1", true, 1920),
        ]);
        // Widen HDMI to the reported 2560x1440 mode for exactness.
        let (_dir, store) = fixture_store("overlap-reported", "simple");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        core.draft_mut().unwrap().position = Position { x: 631, y: 456 };
        core.recompute_dirty();
        assert!(core.select_name("HDMI-A-1"));
        // HDMI draft keeps x=1920; eDP spans 631..2551, HDMI 1920..3840
        // (test mode is 1920 wide) -> 2551-1920 = 631px overlap here.
        let overlaps = core.layout_overlaps();
        assert_eq!(overlaps.len(), 1);
        assert_eq!(overlaps[0].first, "eDP-1");
        assert_eq!(overlaps[0].second, "HDMI-A-1");
        let err = core.validate_draft_layout().unwrap_err();
        let msg = format!("{err}");
        assert!(msg.contains("Cannot apply layout"), "{msg}");
        assert!(msg.contains("eDP-1"), "{msg}");
        assert!(msg.contains("HDMI-A-1"), "{msg}");
    }

    #[test]
    fn apply_pending_refuses_overlapping_layout_without_touching_backends() {
        let backend = MockNiriBackend::new(two_outputs());
        let probe = backend.clone();
        let (dir, store) = fixture_store("overlap-refuse", "simple");
        let before = std::fs::read_to_string(dir.join("config.kdl")).unwrap();
        let mut core = Core::load(Box::new(backend), store).unwrap();
        // eDP-1 0..1920 moved to 1820..3740: 100px into HDMI-A-1 at 1920.
        core.draft_mut().unwrap().position = Position { x: 1820, y: 0 };
        core.recompute_dirty();
        for mode in [
            ApplyMode::Live,
            ApplyMode::Persistent,
            ApplyMode::LiveAndPersistent,
        ] {
            let err = core.apply_pending(mode).unwrap_err();
            let msg = format!("{err:#}");
            assert!(msg.contains("Cannot apply layout"), "{mode:?}: {msg}");
            assert!(msg.contains("eDP-1"), "{mode:?}: {msg}");
            assert!(msg.contains("HDMI-A-1"), "{mode:?}: {msg}");
        }
        assert!(probe.calls().is_empty());
        assert_eq!(probe.reload_count(), 0);
        assert_eq!(
            std::fs::read_to_string(dir.join("config.kdl")).unwrap(),
            before
        );
        // Drafts are untouched: the user fixes the position, nothing moved.
        assert_eq!(core.pending_change_count(), 1);
        assert!(core.is_dirty());
        assert_eq!(core.get("eDP-1").unwrap().position, Position { x: 0, y: 0 });
    }

    #[test]
    fn single_apply_refuses_overlapping_position_but_allows_touching() {
        let (_dir, mut core, probe) = two_output_core("overlap-single");
        // eDP-1 0..1920 shifted to 100..2020 overlaps HDMI-A-1 at 1920.
        let err = core
            .apply(
                "eDP-1",
                &OutputUpdate {
                    position: Some(Position { x: 100, y: 0 }),
                    ..Default::default()
                },
                ApplyMode::Live,
            )
            .unwrap_err();
        assert!(format!("{err:#}").contains("Cannot apply layout"));
        assert!(probe.calls().is_empty());
        // Exact edge touch (eDP-1 right == HDMI-A-1 left) stays valid.
        core.apply(
            "HDMI-A-1",
            &OutputUpdate {
                position: Some(Position { x: 1920, y: 0 }),
                ..Default::default()
            },
            ApplyMode::Live,
        )
        .unwrap();
    }

    #[test]
    fn touching_edge_draft_applies_cleanly() {
        let (_dir, mut core, probe) = two_output_core("overlap-touch");
        // eDP-1 (-1920,0) touches HDMI-A-1 (1920..) with a gap: valid.
        // Then HDMI-A-1 to x=0? No: keep it simple, stack vertically adjacent.
        core.draft_mut().unwrap().position = Position { x: 0, y: -1080 };
        core.recompute_dirty();
        assert!(core.layout_overlaps().is_empty());
        let report = core.apply_pending(ApplyMode::Live).unwrap();
        assert!(report.failed.is_empty());
        assert_eq!(report.applied.len(), 1);
        assert_eq!(
            core.get("eDP-1").unwrap().position,
            Position { x: 0, y: -1080 }
        );
        assert!(!probe.calls().is_empty());
    }

    #[test]
    fn disabled_output_is_excluded_from_overlap_validation() {
        let (_dir, mut core, _probe) = two_output_core("overlap-disabled");
        // Park eDP-1 exactly on top of HDMI-A-1, then disable it: no rect,
        // no overlap, and disabling is allowed (HDMI-A-1 stays enabled).
        core.draft_mut().unwrap().position = Position { x: 1920, y: 0 };
        core.draft_mut().unwrap().enabled = false;
        core.recompute_dirty();
        assert!(core.layout_overlaps().is_empty());
        let report = core.apply_pending(ApplyMode::Live).unwrap();
        assert!(report.failed.is_empty());
    }

    #[test]
    fn multi_output_pending_positions_validated_together() {
        let (_dir, mut core, _probe) = two_output_core("overlap-multi");
        // Each move is harmless alone, overlapping together: eDP-1 to
        // 1000..2920 and HDMI-A-1 to 2000..3920 -> 920px intersection.
        core.draft_mut().unwrap().position = Position { x: 1000, y: 0 };
        core.recompute_dirty();
        assert!(core.select_name("HDMI-A-1"));
        core.draft_mut().unwrap().position = Position { x: 2000, y: 0 };
        core.recompute_dirty();
        let overlaps = core.layout_overlaps();
        assert_eq!(overlaps.len(), 1);
        assert_eq!(overlaps[0].overlap.x_overlap, 920);
        assert!(core.apply_pending(ApplyMode::Live).is_err());
    }
}

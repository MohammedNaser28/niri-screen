//! Application core: backend orchestration over domain state.
//!
//! [`Core`] owns the [`NiriBackend`] (runtime), the [`ConfigStore`]
//! (persistence), and the observed [`AppState`]. Frontends (TUI now, CLI
//! later) drive it; they never touch commands or files directly.
//!
//! [`ApplyMode`] selects Live (`niri msg output`), Persistent (ConfigStore +
//! reload), or LiveAndPersistent (live first, then persist + reload).

use anyhow::{Context, Result};

use crate::config::{ConfigBackend, ConfigChange, ConfigStore, ConfigUpdate};
use crate::domain::{validate_update, Output, OutputSettings, OutputUpdate};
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
    pub dirty: bool,
    pub status: Option<String>,
    pub status_kind: StatusKind,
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
        let selected = keep
            .clone()
            .filter(|n| outputs.iter().any(|o| o.name.as_str() == n))
            .or_else(|| outputs.first().map(|o| o.name.as_str().to_string()));
        let draft = match (&selected, keep_draft_val) {
            (Some(name), Some(draft)) if keep.as_deref() == Some(name.as_str()) => Some(draft),
            (Some(name), _) => outputs
                .iter()
                .find(|o| o.name.as_str() == name)
                .map(OutputSettings::from_observed),
            _ => None,
        };
        let dirty = match (&selected, &draft) {
            (Some(name), Some(draft)) => outputs
                .iter()
                .find(|o| o.name.as_str() == name)
                .map(|o| draft != &OutputSettings::from_observed(o))
                .unwrap_or(false),
            _ => false,
        };
        self.state = AppState {
            outputs,
            focused,
            selected,
            draft,
            dirty,
            status,
            status_kind,
        };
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

    pub fn draft_mut(&mut self) -> Option<&mut OutputSettings> {
        self.state.draft.as_mut()
    }

    pub fn is_dirty(&self) -> bool {
        self.state.dirty
    }

    pub fn mark_dirty(&mut self) {
        self.state.dirty = true;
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
        if let Some(output) = self.state.outputs.get(idx) {
            self.state.selected = Some(output.name.as_str().to_string());
            self.state.draft = Some(OutputSettings::from_observed(output));
            self.state.dirty = false;
        }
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
                self.apply_live_and_persistent(&name, &live, &persist)
            }
        }
    }

    /// Persist the current draft (config + reload). Kept for callers that
    /// want the Phase-3 path; the TUI uses [`Self::apply_selected`].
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
        self.state.dirty = false;
        Ok(change)
    }

    /// Apply `update` to `name` as live, persistent, or both.
    ///
    /// Intended as the Phase-6 CLI entry point (`set ...`) as well as the TUI.
    pub fn apply(&mut self, name: &str, update: &OutputUpdate, mode: ApplyMode) -> Result<()> {
        match mode {
            ApplyMode::Live => self.apply_live(name, update),
            ApplyMode::Persistent => {
                self.persist(name, update)?;
                self.refresh_keep_draft()?;
                self.state.dirty = false;
                Ok(())
            }
            ApplyMode::LiveAndPersistent => self.apply_live_and_persistent(name, update, update),
        }
    }

    fn apply_live(&mut self, name: &str, update: &OutputUpdate) -> Result<()> {
        validate_update(&self.state.outputs, name, update)?;
        match apply_output_update(&*self.backend, name, update) {
            Ok(_) => {
                self.refresh_keep_draft()
                    .context("live update applied; failed to refresh runtime state")?;
                Ok(())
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
    ) -> Result<()> {
        validate_update(&self.state.outputs, name, persist)?;
        if let Err(e) = apply_output_update(&*self.backend, name, live) {
            let _ = self.refresh_keep_draft();
            return Err(e.into());
        }
        match self.persist(name, persist) {
            Ok(_) => {
                if let Err(e) = self.refresh_keep_draft() {
                    return Err(e).context(
                        "live and persistent updates applied; failed to refresh runtime state",
                    );
                }
                self.state.dirty = false;
                Ok(())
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
        let dest =
            std::env::temp_dir().join(format!("ndm-core-test-{}-{}-{name}", std::process::id(), n));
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
    fn select_switches_draft_and_clears_dirty() {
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
        assert!(!core.is_dirty());
        assert_eq!(core.draft().unwrap().scale, Scale(1.0));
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
            "ndm-core-noconfig-{}-{}",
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
}

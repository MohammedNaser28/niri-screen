//! Application core: backend orchestration over domain state.
//!
//! [`Core`] owns the [`NiriBackend`] (runtime), the [`ConfigStore`]
//! (persistence), and the observed [`AppState`]. Frontends (TUI now, CLI
//! later) drive it; they never touch commands or files directly.
//!
//! The persist path resolves a [`OutputUpdate`] patch against observed state,
//! runs reusable domain validation, writes through the config backend, and
//! asks Niri to reload. It performs no runtime/live changes (a later phase).

use anyhow::{Context, Result};

use crate::config::{ConfigBackend, ConfigChange, ConfigStore, ConfigUpdate};
use crate::domain::{validate_update, Output, OutputSettings, OutputUpdate};
use crate::niri::{NiriBackend, RealNiriBackend};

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
    pub status_is_error: bool,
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

    /// Re-fetch outputs and focus from the backend.
    ///
    /// Selection is preserved when the previously selected output is still
    /// present; otherwise the first output is selected. Draft state is reset
    /// from observed values.
    pub fn refresh(&mut self) -> Result<()> {
        let keep = self.state.selected.clone();
        let outputs = self
            .backend
            .outputs()
            .context("failed to fetch Niri outputs")?;
        let focused = self
            .backend
            .focused_output()
            .context("failed to fetch focused output")?;
        let selected = keep
            .filter(|n| outputs.iter().any(|o| o.name.as_str() == n))
            .or_else(|| outputs.first().map(|o| o.name.as_str().to_string()));
        let draft = selected.as_ref().and_then(|n| {
            outputs
                .iter()
                .find(|o| o.name.as_str() == n)
                .map(OutputSettings::from_observed)
        });
        self.state = AppState {
            outputs,
            focused,
            selected,
            draft,
            dirty: false,
            status: None,
            status_is_error: false,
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

    pub fn status(&self) -> Option<(&str, bool)> {
        self.state
            .status
            .as_deref()
            .map(|s| (s, self.state.status_is_error))
    }

    pub fn set_status(&mut self, message: impl Into<String>, is_error: bool) {
        self.state.status = Some(message.into());
        self.state.status_is_error = is_error;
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

    /// Persist the current draft for the selected output.
    pub fn persist_selected(&mut self) -> Result<ConfigChange> {
        let name = self.state.selected.clone().context("no output selected")?;
        let patch = self
            .state
            .draft
            .as_ref()
            .context("no pending output settings")?
            .to_update();
        let change = self.persist(&name, &patch)?;
        self.state.dirty = false;
        Ok(change)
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
        self.backend.reload_config()?;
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
}

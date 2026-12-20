//! CLI frontend over [`crate::core::Core`].
//!
//! Parsing and presentation live here. Validation, apply, and persistence
//! stay in Domain/Core.

use std::io::Write;

use anyhow::{bail, Context, Result};
use clap::{Args, Parser, Subcommand, ValueEnum};
use serde::Serialize;

use crate::core::{ApplyMode, Core};
use crate::domain::{
    parse_mode_spec, resolve_mode, validate_scale, Output, OutputUpdate, Position, Transform,
    ValidationError,
};

const AFTER_HELP: &str = "\
Apply modes:
  live   Change the running Niri session only. Does not write config files.
  save   Write the Niri config and reload it. Does not send live output commands.
  both   Apply live first, then write the config and reload.

If no subcommand is given, the TUI opens.

Examples:
  ndm list
  ndm get eDP-1
  ndm set eDP-1 --scale 1.25 --apply live
  ndm set eDP-1 --position 0 0 --apply save
  ndm set eDP-1 --mode 2560x1440@143.981 --scale 1.25 --apply both
  ndm mirror eDP-1 HDMI-A-1 --apply live
  ndm disable HDMI-A-1 --apply live
";

#[derive(Debug, Parser)]
#[command(
    name = "ndm",
    version,
    about = "Standalone terminal-first Niri display manager",
    after_help = AFTER_HELP,
    propagate_version = true
)]
pub struct Cli {
    /// When to use ANSI color in the TUI: always, auto, or never.
    /// Overrides $NDM_COLOR; `auto` (the default) honors $NO_COLOR,
    /// TERM=dumb, and TTY detection.
    #[arg(long, value_enum, global = true, value_name = "WHEN")]
    pub color: Option<crate::tui::ColorChoice>,
    /// Color palette for the TUI: rgb (fixed truecolor, the default)
    /// or ansi (ANSI-16, theme-dependent). rgb falls back to ansi when
    /// COLORTERM is not truecolor/24bit. Overrides $NDM_PALETTE.
    #[arg(long, value_enum, global = true, value_name = "PALETTE")]
    pub palette: Option<crate::tui::PaletteKind>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Debug, Subcommand)]
pub enum Command {
    /// List connected outputs
    List {
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },
    /// Show one output
    Get {
        output: String,
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },
    /// Change output settings (requires --apply)
    Set {
        output: String,
        #[command(flatten)]
        fields: SetFields,
        #[command(flatten)]
        apply: ApplyArgs,
    },
    /// Enable an output (requires --apply)
    Enable {
        output: String,
        #[command(flatten)]
        apply: ApplyArgs,
    },
    /// Disable an output (requires --apply)
    Disable {
        output: String,
        #[command(flatten)]
        apply: ApplyArgs,
    },
    /// Stack an output onto another's position (requires --apply)
    Mirror {
        source: String,
        target: String,
        #[command(flatten)]
        apply: ApplyArgs,
    },
    /// Re-fetch observed Niri state
    Refresh,
    /// Open the interactive display manager
    Tui,
}

#[derive(Debug, Args)]
pub struct ApplyArgs {
    /// How to apply: live (runtime only), save (config + reload), both
    #[arg(long, value_enum, required = true)]
    pub apply: ApplyArg,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ApplyArg {
    /// Runtime only (`niri msg output`). Does not modify config files.
    Live,
    /// Write config then reload Niri. No live output commands.
    Save,
    /// Live mutations first, then persist + reload.
    Both,
}

impl ApplyArg {
    pub fn to_mode(self) -> ApplyMode {
        match self {
            ApplyArg::Live => ApplyMode::Live,
            ApplyArg::Save => ApplyMode::Persistent,
            ApplyArg::Both => ApplyMode::LiveAndPersistent,
        }
    }
}

#[derive(Debug, Args)]
pub struct SetFields {
    /// Mode, e.g. 2560x1440 or 2560x1440@143.981
    #[arg(long)]
    pub mode: Option<String>,
    /// Scale factor (0 < scale <= 10)
    #[arg(long)]
    pub scale: Option<f64>,
    /// Global position as two integers: X Y
    #[arg(long, num_args = 2, value_names = ["X", "Y"])]
    pub position: Option<Vec<i32>>,
    /// Transform: normal, 90, 180, 270, flipped, flipped-90, ...
    #[arg(long)]
    pub transform: Option<String>,
    /// Enable this output
    #[arg(long, conflicts_with = "disable")]
    pub enable: bool,
    /// Disable this output
    #[arg(long, conflicts_with = "enable")]
    pub disable: bool,
}

impl SetFields {
    fn is_empty(&self) -> bool {
        self.mode.is_none()
            && self.scale.is_none()
            && self.position.is_none()
            && self.transform.is_none()
            && !self.enable
            && !self.disable
    }
}

#[derive(Debug, Serialize)]
struct OutputJson {
    name: String,
    enabled: bool,
    focused: bool,
    mode: Option<ModeJson>,
    scale: f64,
    position: PosJson,
    transform: String,
    make: Option<String>,
    model: Option<String>,
}

#[derive(Debug, Serialize)]
struct ModeJson {
    width: u32,
    height: u32,
    refresh_mhz: u32,
    label: String,
}

#[derive(Debug, Serialize)]
struct PosJson {
    x: i32,
    y: i32,
}

fn output_json(output: &Output, focused: Option<&str>) -> OutputJson {
    OutputJson {
        name: output.name.to_string(),
        enabled: output.enabled,
        focused: focused == Some(output.name.as_str()),
        mode: output.current.map(|m| ModeJson {
            width: m.width,
            height: m.height,
            refresh_mhz: m.refresh.0,
            label: m.config_string(),
        }),
        scale: output.scale.0,
        position: PosJson {
            x: output.position.x,
            y: output.position.y,
        },
        transform: output.transform.as_config_str().to_string(),
        make: output.make.clone(),
        model: output.model.clone(),
    }
}

fn mode_cell(output: &Output) -> String {
    match output.current {
        Some(m) => format!(
            "{}x{} @ {}",
            m.width,
            m.height,
            m.refresh.format_hz_compact()
        ),
        None => "-".into(),
    }
}

fn format_list(core: &Core) -> String {
    let rows: Vec<[String; 6]> = core
        .outputs()
        .iter()
        .map(|o| {
            [
                o.name.to_string(),
                if o.enabled {
                    "enabled".into()
                } else {
                    "disabled".into()
                },
                mode_cell(o),
                format!("{:.2}", o.scale.0),
                format!("{},{}", o.position.x, o.position.y),
                o.transform.as_config_str().to_string(),
            ]
        })
        .collect();
    let headers = ["OUTPUT", "STATE", "MODE", "SCALE", "POSITION", "TRANSFORM"];
    let mut widths = headers.map(|h| h.len());
    for row in &rows {
        for (i, cell) in row.iter().enumerate() {
            widths[i] = widths[i].max(cell.len());
        }
    }
    let mut out = String::new();
    for (i, h) in headers.iter().enumerate() {
        if i > 0 {
            out.push_str("  ");
        }
        out.push_str(&format!("{h:<width$}", width = widths[i]));
    }
    out.push('\n');
    for row in rows {
        for (i, cell) in row.iter().enumerate() {
            if i > 0 {
                out.push_str("  ");
            }
            out.push_str(&format!("{cell:<width$}", width = widths[i]));
        }
        out.push('\n');
    }
    if core.outputs().is_empty() {
        out.push_str("(no outputs)\n");
    }
    out
}

fn format_get(core: &Core, output: &Output) -> String {
    let focused = if core.focused() == Some(output.name.as_str()) {
        "yes"
    } else {
        "no"
    };
    let state = if output.enabled {
        "enabled"
    } else {
        "disabled"
    };
    format!(
        "{name}\n  state:     {state}\n  focused:   {focused}\n  mode:      {mode}\n  scale:     {scale:.2}\n  position:  {x}, {y}\n  transform: {transform}\n",
        name = output.name,
        mode = mode_cell(output),
        scale = output.scale.0,
        x = output.position.x,
        y = output.position.y,
        transform = output.transform.as_config_str(),
    )
}

fn require_output<'a>(core: &'a Core, name: &str) -> Result<&'a Output> {
    core.output(name)
        .ok_or_else(|| anyhow::anyhow!("output '{name}' was not found"))
}

fn build_set_update(core: &Core, name: &str, fields: &SetFields) -> Result<OutputUpdate> {
    if fields.is_empty() {
        bail!(
            "nothing to change; pass --mode, --scale, --position, --transform, --enable, or --disable"
        );
    }
    let current = require_output(core, name)?;
    let mut update = OutputUpdate::default();
    if let Some(mode) = &fields.mode {
        let spec = parse_mode_spec(mode)?;
        update.mode = Some(resolve_mode(current, spec)?);
    }
    if let Some(scale) = fields.scale {
        update.scale = Some(validate_scale(scale).map_err(|e| match e {
            ValidationError::ScaleOutOfRange(_) => anyhow::anyhow!(
                "invalid scale '{scale}'\n\nscale must be greater than 0 and no greater than 10"
            ),
            other => other.into(),
        })?);
    }
    if let Some(pos) = &fields.position {
        let x = *pos.first().context("missing position X")?;
        let y = *pos.get(1).context("missing position Y")?;
        update.position = Some(Position { x, y });
    }
    if let Some(t) = &fields.transform {
        update.transform = Some(Transform::from_user(t)?);
    }
    if fields.enable {
        update.enabled = Some(true);
    }
    if fields.disable {
        update.enabled = Some(false);
    }
    Ok(update)
}

fn apply_success(name: &str, mode: ApplyMode) -> String {
    match mode {
        ApplyMode::Live => format!("{name} updated live (not written to config)"),
        ApplyMode::Persistent => format!("{name} saved to configuration and reloaded"),
        ApplyMode::LiveAndPersistent => {
            format!("{name} applied live and saved to configuration")
        }
    }
}

fn mirror_success(source: &str, target: &str, mode: ApplyMode) -> String {
    match mode {
        ApplyMode::Live => format!("{target} mirrors {source} live (not written to config)"),
        ApplyMode::Persistent => {
            format!("{target} mirrors {source} in configuration and reloaded")
        }
        ApplyMode::LiveAndPersistent => {
            format!("{target} mirrors {source} live and in configuration")
        }
    }
}

/// Dispatch a parsed command against an existing [`Core`].
pub fn run_command(command: Command, core: &mut Core, out: &mut dyn Write) -> Result<()> {
    match command {
        Command::Tui => bail!("tui must be launched from main"),
        Command::List { json } => {
            if json {
                let focused = core.focused();
                let views: Vec<OutputJson> = core
                    .outputs()
                    .iter()
                    .map(|o| output_json(o, focused))
                    .collect();
                writeln!(out, "{}", serde_json::to_string_pretty(&views)?)?;
            } else {
                write!(out, "{}", format_list(core))?;
            }
        }
        Command::Get { output, json } => {
            let found = require_output(core, &output)?;
            if json {
                writeln!(
                    out,
                    "{}",
                    serde_json::to_string_pretty(&output_json(found, core.focused()))?
                )?;
            } else {
                write!(out, "{}", format_get(core, found))?;
            }
        }
        Command::Set {
            output,
            fields,
            apply,
        } => {
            let update = build_set_update(core, &output, &fields)?;
            let mode = apply.apply.to_mode();
            core.apply(&output, &update, mode)
                .with_context(|| format!("failed to update '{output}'"))?;
            writeln!(out, "{}", apply_success(&output, mode))?;
        }
        Command::Enable { output, apply } => {
            require_output(core, &output)?;
            let mode = apply.apply.to_mode();
            let update = OutputUpdate {
                enabled: Some(true),
                ..Default::default()
            };
            core.apply(&output, &update, mode)
                .with_context(|| format!("failed to enable '{output}'"))?;
            writeln!(out, "{}", apply_success(&output, mode))?;
        }
        Command::Disable { output, apply } => {
            require_output(core, &output)?;
            let mode = apply.apply.to_mode();
            let update = OutputUpdate {
                enabled: Some(false),
                ..Default::default()
            };
            core.apply(&output, &update, mode)
                .with_context(|| format!("failed to disable '{output}'"))?;
            writeln!(out, "{}", apply_success(&output, mode))?;
        }
        Command::Mirror {
            source,
            target,
            apply,
        } => {
            let mode = apply.apply.to_mode();
            core.plan_mirror(&source, &target)
                .map_err(|e| anyhow::anyhow!("{e}"))
                .with_context(|| format!("failed to mirror '{target}' onto '{source}'"))?;
            core.apply_mirror(&source, &target, mode)
                .with_context(|| format!("failed to mirror '{target}' onto '{source}'"))?;
            writeln!(out, "{}", mirror_success(&source, &target, mode))?;
        }
        Command::Refresh => {
            core.refresh().context("failed to refresh Niri state")?;
            writeln!(
                out,
                "Niri state refreshed ({} output{})",
                core.outputs().len(),
                if core.outputs().len() == 1 { "" } else { "s" }
            )?;
        }
    }
    Ok(())
}

/// Parse argv including the binary name.
pub fn parse_from<I, T>(iter: I) -> Result<Cli, clap::Error>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    Cli::try_parse_from(iter)
}

pub fn print_error(err: &anyhow::Error) {
    let text = format!("{err:#}");
    let mut lines = text.lines();
    if let Some(first) = lines.next() {
        eprintln!("error: {first}");
    } else {
        eprintln!("error: {err}");
    }
    for line in lines {
        eprintln!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ConfigStore;
    use crate::domain::{MilliHz, Mode, OutputName, Scale};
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

    fn fixture_store(name: &str) -> (std::path::PathBuf, ConfigStore) {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dest =
            std::env::temp_dir().join(format!("ndm-cli-test-{}-{}-{name}", std::process::id(), n));
        copy_dir(
            &std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("tests")
                .join("fixtures")
                .join("simple"),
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

    fn seeded(name: &str, outputs: Vec<Output>) -> (std::path::PathBuf, Core) {
        let backend = MockNiriBackend::new(outputs);
        let (dir, store) = fixture_store(name);
        let core = Core::load(Box::new(backend), store).unwrap();
        (dir, core)
    }

    fn parse_ok(args: &[&str]) -> Cli {
        let mut full = vec!["ndm"];
        full.extend_from_slice(args);
        parse_from(&full).expect("parse")
    }

    fn parse_err(args: &[&str]) -> clap::Error {
        let mut full = vec!["ndm"];
        full.extend_from_slice(args);
        parse_from(&full).expect_err("expected clap error")
    }

    fn run(args: &[&str], core: &mut Core) -> Result<String> {
        let cli = parse_ok(args);
        let cmd = cli.command.expect("subcommand");
        let mut buf = Vec::new();
        run_command(cmd, core, &mut buf)?;
        Ok(String::from_utf8(buf).unwrap())
    }

    #[test]
    fn parse_list_get_refresh() {
        assert!(matches!(
            parse_ok(&["list"]).command,
            Some(Command::List { json: false })
        ));
        assert!(matches!(
            parse_ok(&["list", "--json"]).command,
            Some(Command::List { json: true })
        ));
        match parse_ok(&["get", "eDP-1"]).command {
            Some(Command::Get { output, json }) => {
                assert_eq!(output, "eDP-1");
                assert!(!json);
            }
            _ => panic!("get"),
        }
        assert!(matches!(
            parse_ok(&["refresh"]).command,
            Some(Command::Refresh)
        ));
        assert!(parse_ok(&[]).command.is_none());
    }

    #[test]
    fn parse_set_valid_fields() {
        let cli = parse_ok(&[
            "set",
            "eDP-1",
            "--mode",
            "2560x1440@143.981",
            "--scale",
            "1.25",
            "--position",
            "0",
            "0",
            "--transform",
            "normal",
            "--apply",
            "live",
        ]);
        match cli.command {
            Some(Command::Set {
                output,
                fields,
                apply,
            }) => {
                assert_eq!(output, "eDP-1");
                assert_eq!(fields.mode.as_deref(), Some("2560x1440@143.981"));
                assert_eq!(fields.scale, Some(1.25));
                assert_eq!(fields.position.as_deref(), Some(&[0, 0][..]));
                assert_eq!(fields.transform.as_deref(), Some("normal"));
                assert!(matches!(apply.apply, ApplyArg::Live));
            }
            _ => panic!("set"),
        }
    }

    #[test]
    fn parse_mirror() {
        match parse_ok(&["mirror", "eDP-1", "HDMI-A-1", "--apply", "live"]).command {
            Some(Command::Mirror {
                source,
                target,
                apply,
            }) => {
                assert_eq!(source, "eDP-1");
                assert_eq!(target, "HDMI-A-1");
                assert!(matches!(apply.apply, ApplyArg::Live));
            }
            _ => panic!("mirror"),
        }
        assert!(
            parse_err(&["mirror", "eDP-1"]).kind()
                == clap::error::ErrorKind::MissingRequiredArgument
        );
        assert!(
            parse_err(&["mirror", "eDP-1", "HDMI-A-1"]).kind()
                == clap::error::ErrorKind::MissingRequiredArgument
        );
    }

    #[test]
    fn parse_missing_apply_and_conflicts() {
        assert!(
            parse_err(&["set", "eDP-1", "--scale", "1.25"]).kind()
                == clap::error::ErrorKind::MissingRequiredArgument
        );
        assert!(parse_err(&["get"]).kind() == clap::error::ErrorKind::MissingRequiredArgument);
        assert!(
            parse_err(&["set", "eDP-1", "--enable", "--disable", "--apply", "live"]).kind()
                == clap::error::ErrorKind::ArgumentConflict
        );
    }

    #[test]
    fn list_and_get_human_and_json() {
        let (_dir, mut core) = seeded(
            "list",
            vec![
                test_output("eDP-1", true, 0),
                test_output("HDMI-A-1", true, 1920),
            ],
        );
        let list = run(&["list"], &mut core).unwrap();
        assert!(list.contains("eDP-1"));
        assert!(list.contains("HDMI-A-1"));
        assert!(list.contains("OUTPUT"));
        let get = run(&["get", "eDP-1"], &mut core).unwrap();
        assert!(get.contains("state:     enabled"));
        assert!(get.contains("scale:     1.00"));
        let json = run(&["get", "eDP-1", "--json"], &mut core).unwrap();
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["name"], "eDP-1");
        assert_eq!(v["transform"], "normal");
    }

    #[test]
    fn get_missing_output() {
        let (_dir, mut core) = seeded("missing", vec![test_output("eDP-1", true, 0)]);
        let err = run(&["get", "DP-9"], &mut core).unwrap_err();
        assert!(format!("{err:#}").contains("was not found"));
    }

    #[test]
    fn live_apply_scale() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let probe = backend.clone();
        let (_dir, store) = fixture_store("live");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        let out = run(
            &["set", "eDP-1", "--scale", "1.25", "--apply", "live"],
            &mut core,
        )
        .unwrap();
        assert!(out.contains("updated live"));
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
    fn persistent_apply_writes() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let probe = backend.clone();
        let (dir, store) = fixture_store("save");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        let out = run(
            &["set", "eDP-1", "--scale", "1.25", "--apply", "save"],
            &mut core,
        )
        .unwrap();
        assert!(out.contains("saved to configuration"));
        let text = std::fs::read_to_string(dir.join("config.kdl")).unwrap();
        assert!(text.contains("scale 1.25"), "{text}");
        assert_eq!(probe.reload_count(), 1);
    }

    #[test]
    fn both_apply() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let probe = backend.clone();
        let (dir, store) = fixture_store("both");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        run(
            &["set", "eDP-1", "--scale", "1.25", "--apply", "both"],
            &mut core,
        )
        .unwrap();
        assert!(probe
            .calls()
            .iter()
            .any(|c| matches!(c, crate::niri::RuntimeCall::SetScale { .. })));
        assert_eq!(probe.reload_count(), 1);
        assert!(std::fs::read_to_string(dir.join("config.kdl"))
            .unwrap()
            .contains("scale 1.25"));
    }

    #[test]
    fn enable_disable_and_last_output() {
        let (_dir, mut core) = seeded(
            "en",
            vec![
                test_output("eDP-1", true, 0),
                test_output("HDMI-A-1", true, 1920),
            ],
        );
        run(&["disable", "HDMI-A-1", "--apply", "live"], &mut core).unwrap();
        let err = run(&["disable", "eDP-1", "--apply", "live"], &mut core).unwrap_err();
        assert!(
            format!("{err:#}").contains("last enabled output"),
            "{err:#}"
        );
        run(&["enable", "HDMI-A-1", "--apply", "live"], &mut core).unwrap();
    }

    #[test]
    fn mirror_stacks_target_onto_source_live() {
        let backend = MockNiriBackend::new(vec![
            test_output("eDP-1", true, 0),
            test_output("HDMI-A-1", true, 1920),
        ]);
        let probe = backend.clone();
        let (_dir, store) = fixture_store("mirror");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        // Same move via `set` would be refused as an overlap.
        let err = run(
            &["set", "HDMI-A-1", "--position", "0", "0", "--apply", "live"],
            &mut core,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("Cannot apply layout"));
        let out = run(
            &["mirror", "eDP-1", "HDMI-A-1", "--apply", "live"],
            &mut core,
        )
        .unwrap();
        assert!(out.contains("HDMI-A-1 mirrors eDP-1 live"));
        assert_eq!(
            probe.calls(),
            vec![crate::niri::RuntimeCall::SetPosition {
                output: "HDMI-A-1".into(),
                position: Position { x: 0, y: 0 },
            }]
        );
    }

    #[test]
    fn mirror_rejects_self_and_unknown_outputs() {
        let (_dir, mut core) = seeded("mirror-err", vec![test_output("eDP-1", true, 0)]);
        let err = run(
            &["mirror", "eDP-1", "eDP-1", "--apply", "live"],
            &mut core,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("onto itself"));
        let err = run(&["mirror", "DP-9", "eDP-1", "--apply", "live"], &mut core).unwrap_err();
        assert!(format!("{err:#}").contains("was not found"));
        let err = run(&["mirror", "eDP-1", "DP-9", "--apply", "live"], &mut core).unwrap_err();
        assert!(format!("{err:#}").contains("was not found"));
    }

    #[test]
    fn overlapping_position_is_refused_before_apply() {
        let (_dir, mut core) = seeded(
            "overlap",
            vec![
                test_output("eDP-1", true, 0),
                test_output("HDMI-A-1", true, 1920),
            ],
        );
        // eDP-1 0..1920 moved to 1820..3740: 100px into HDMI-A-1.
        let err = run(
            &["set", "eDP-1", "--position", "1820", "0", "--apply", "live"],
            &mut core,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("Cannot apply layout"));
        // Adjacent (touching) placement is accepted.
        run(
            &["set", "eDP-1", "--position", "0", "0", "--apply", "live"],
            &mut core,
        )
        .unwrap();
    }

    #[test]
    fn invalid_scale_and_mode_and_transform() {
        let (_dir, mut core) = seeded("bad", vec![test_output("eDP-1", true, 0)]);
        let err = run(
            &["set", "eDP-1", "--scale", "0", "--apply", "live"],
            &mut core,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("invalid scale '0'"));
        let err = run(
            &["set", "eDP-1", "--mode", "800x600", "--apply", "live"],
            &mut core,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("unknown mode"));
        let err = run(
            &["set", "eDP-1", "--transform", "sideways", "--apply", "live"],
            &mut core,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("invalid transform"));
        let err = run(&["set", "eDP-1", "--apply", "live"], &mut core).unwrap_err();
        assert!(format!("{err:#}").contains("nothing to change"));
    }

    #[test]
    fn runtime_and_persist_failures() {
        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)])
            .fail_on(crate::niri::RuntimeOp::Scale);
        let (_dir, store) = fixture_store("rtfail");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        let err = run(
            &["set", "eDP-1", "--scale", "1.25", "--apply", "live"],
            &mut core,
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("Failed") || msg.contains("failed"), "{msg}");
        assert!(msg.contains("Applied") || msg.contains("runtime"), "{msg}");

        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]).fail_reload();
        let (dir, store) = fixture_store("reloadfail");
        let mut core = Core::load(Box::new(backend), store).unwrap();
        let err = run(
            &["set", "eDP-1", "--scale", "1.25", "--apply", "save"],
            &mut core,
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("configuration written"), "{msg}");
        assert!(std::fs::read_to_string(dir.join("config.kdl"))
            .unwrap()
            .contains("scale 1.25"));

        let backend = MockNiriBackend::new(vec![test_output("eDP-1", true, 0)]);
        let dest =
            std::env::temp_dir().join(format!("ndm-cli-noconfig-{}-both", std::process::id()));
        std::fs::create_dir_all(&dest).unwrap();
        let path = dest.join("config.kdl");
        std::fs::write(&path, "input {}\n").unwrap();
        let mut core = Core::load(Box::new(backend), ConfigStore::new(path)).unwrap();
        let err = run(
            &["set", "eDP-1", "--scale", "1.25", "--apply", "both"],
            &mut core,
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("runtime was updated"), "{msg}");
        assert!(msg.contains("configuration was not saved"), "{msg}");
    }

    #[test]
    fn refresh_command() {
        let (_dir, mut core) = seeded("ref", vec![test_output("eDP-1", true, 0)]);
        let out = run(&["refresh"], &mut core).unwrap();
        assert!(out.contains("Niri state refreshed"));
    }
}

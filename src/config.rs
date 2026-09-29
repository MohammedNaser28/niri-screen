use std::path::Path;

use anyhow::{Context, Result};

use crate::types::Transform;

/// Reads, surgically modifies output blocks, and writes niri's KDL config.
pub struct NiriConfig {
    path: std::path::PathBuf,
}

impl NiriConfig {
    pub fn new() -> Self {
        let path = std::env::var("NIRI_CONFIG")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
                std::path::PathBuf::from(home).join(".config/niri/config.kdl")
            });
        Self { path }
    }

    #[cfg(test)]
    pub fn with_path(path: std::path::PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Apply settings for a single output. Only the targeted output block is
    /// touched; all other blocks, binds, comments, and formatting survive
    /// unchanged.
    ///
    /// NOTE: 7-arg shape is pre-existing; Phase 3 will collapse these into a
    /// params struct when the domain model is refactored.
    #[allow(clippy::too_many_arguments)]
    pub fn apply_output(
        &self,
        output_name: &str,
        mode_string: Option<&str>,
        scale: f64,
        x: i32,
        y: i32,
        transform: Transform,
        enabled: bool,
    ) -> Result<()> {
        let text = std::fs::read_to_string(&self.path)
            .with_context(|| format!("Failed to read config: {}", self.path.display()))?;

        let needle = format!("output \"{output_name}\"");

        let new_block = if enabled {
            let mut b = format!("output \"{output_name}\" {{\n");
            if let Some(mode) = mode_string {
                b.push_str(&format!("    mode \"{mode}\"\n"));
            }
            b.push_str(&format!("    scale {scale}\n"));
            b.push_str(&format!("    position x={x} y={y}\n"));
            if transform != Transform::Normal {
                b.push_str(&format!(
                    "    transform \"{}\"\n",
                    transform.as_config_str()
                ));
            }
            b.push('}');
            b
        } else {
            format!("output \"{output_name}\" {{\n    off\n}}")
        };

        let modified = rewrite_output_block(&text, &needle, &new_block)?;

        atomic_write(&self.path, modified.as_bytes())
            .with_context(|| format!("Failed to write config: {}", self.path.display()))?;

        Ok(())
    }
}

/// Write `contents` to `path` atomically.
///
/// Creates a temporary file in the same directory (same filesystem, so
/// `rename` is atomic), writes + syncs it, preserves the existing file's
/// permissions where practical, then renames over the target.
///
/// No `.bak` chain is created in this phase: a single crash-safe write is
/// the goal, not versioned backups.
fn atomic_write(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    let file_name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "config.kdl".to_string());

    // Resolve the directory: explicit parent, else current dir.
    let dir = match parent {
        Some(p) => p.to_path_buf(),
        None => std::path::PathBuf::from("."),
    };

    let existing_permissions = std::fs::metadata(path).map(|m| m.permissions()).ok();

    let pid = std::process::id();
    let mut tmp_path = std::path::PathBuf::new();
    let mut tmp_file = None;
    for attempt in 0..100 {
        tmp_path = dir.join(format!(".{file_name}.tmp.{pid}-{attempt}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp_path)
        {
            Ok(f) => {
                tmp_file = Some(f);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(e).with_context(|| {
                    format!("Failed to create temp file: {}", tmp_path.display())
                });
            }
        }
    }
    let mut tmp_file = tmp_file
        .with_context(|| format!("Failed to create temp file in directory: {}", dir.display()))?;

    let write_result: Result<()> = (|| {
        if let Some(perms) = existing_permissions {
            // Best-effort: a restrictive original umask/mode should survive.
            let _ = tmp_file.set_permissions(perms);
        }
        use std::io::Write;
        tmp_file.write_all(contents)?;
        tmp_file.sync_all()?;
        Ok(())
    })();

    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }
    drop(tmp_file);

    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e).with_context(|| {
            format!(
                "Failed to rename temp file {} to {}",
                tmp_path.display(),
                path.display()
            )
        });
    }
    Ok(())
}

/// Walk through `text` line-by-line. When a line starting with `needle` is
/// found, replace the entire output block (balanced-braces) with
/// `new_block`. Everything else is kept verbatim.
///
/// Errors when the block is missing or appears more than once: silently
/// writing an unchanged file back (and reporting success) is worse than
/// failing loudly. Split-file (`include`) resolution is out of scope for
/// this phase; the root file is searched and a missing block is an error.
fn rewrite_output_block(text: &str, needle: &str, new_block: &str) -> Result<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut matches = 0usize;
    let mut i = 0;

    while i < lines.len() {
        let trimmed = lines[i].trim();

        if trimmed.starts_with(needle) {
            matches += 1;
            if matches > 1 {
                anyhow::bail!(
                    "multiple output blocks matching {needle:?} found; refusing to guess which one to update"
                );
            }
            let mut depth: i32 = trimmed.chars().filter(|c| *c == '{').count() as i32;
            depth -= trimmed.chars().filter(|c| *c == '}').count() as i32;

            if depth == 0 && trimmed.ends_with('}') {
                // self-contained single-line, just replace
                out.push(new_block.to_string());
                i += 1;
                continue;
            }

            // slurp the rest of the block
            while depth > 0 && i + 1 < lines.len() {
                i += 1;
                depth += lines[i].matches('{').count() as i32;
                depth -= lines[i].matches('}').count() as i32;
            }

            let indent = leading_whitespace(lines[i]);
            let indented = if indent.is_empty() {
                new_block.to_string()
            } else {
                new_block
                    .lines()
                    .enumerate()
                    .map(|(idx, line)| {
                        if idx == 0 {
                            line.to_string()
                        } else if line.trim().is_empty() {
                            String::new()
                        } else {
                            format!("{indent}{line}")
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            out.push(indented);
            i += 1;
            continue;
        }

        out.push(lines[i].to_string());
        i += 1;
    }

    if matches == 0 {
        anyhow::bail!(
            "output block {needle:?} not found in this config file; \
             if your outputs live in an `include`d file, move the block here or wait for split-config support"
        );
    }

    // Preserve the file's trailing-newline behavior instead of normalizing it.
    let mut joined = out.join("\n");
    if text.ends_with('\n') {
        joined.push('\n');
    }

    Ok(joined)
}

fn leading_whitespace(line: &str) -> String {
    line.chars().take_while(|c| c.is_whitespace()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_dir(name: &str) -> std::path::PathBuf {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "niri-display-manager-test-{}-{}-{name}",
            std::process::id(),
            n
        ));
        std::fs::create_dir_all(&dir).expect("create test dir");
        dir
    }

    #[test]
    fn missing_block_is_error_not_silent_noop() {
        let text = "output \"eDP-1\" {\n    scale 1\n}\n";
        let err =
            rewrite_output_block(text, "output \"DP-1\"", "output \"DP-1\" {\n}").unwrap_err();
        assert!(
            err.to_string().contains("not found"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn duplicate_blocks_are_error() {
        let text = "output \"eDP-1\" {\n    scale 1\n}\noutput \"eDP-1\" {\n    scale 2\n}\n";
        let err =
            rewrite_output_block(text, "output \"eDP-1\"", "output \"eDP-1\" {\n}").unwrap_err();
        assert!(
            err.to_string().contains("multiple"),
            "unexpected error: {err:#}"
        );
    }

    #[test]
    fn existing_block_is_replaced_and_rest_preserved() {
        let text = "// header\noutput \"eDP-1\" {\n    scale 1\n}\noutput \"HDMI-A-1\" {\n    scale 1\n}\n";
        let out = rewrite_output_block(text, "output \"eDP-1\"", "output \"eDP-1\" {\n    off\n}")
            .unwrap();
        assert!(out.contains("output \"eDP-1\" {\n    off\n}"));
        assert!(out.contains("// header"));
        assert!(out.contains("output \"HDMI-A-1\""));
    }

    #[test]
    fn trailing_newline_behavior_preserved() {
        let new = "output \"eDP-1\" {\n    off\n}";
        let with_nl = "output \"eDP-1\" {\n    scale 1\n}\n";
        let without_nl = "output \"eDP-1\" {\n    scale 1\n}";
        assert!(rewrite_output_block(with_nl, "output \"eDP-1\"", new)
            .unwrap()
            .ends_with('\n'));
        assert!(!rewrite_output_block(without_nl, "output \"eDP-1\"", new)
            .unwrap()
            .ends_with('\n'));
    }

    #[test]
    fn atomic_write_roundtrips_and_leaves_no_temp_files() {
        let dir = test_dir("atomic");
        let path = dir.join("config.kdl");
        std::fs::write(&path, b"original\n").unwrap();

        atomic_write(&path, b"updated\n").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"updated\n");

        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().into_string().unwrap()))
            .filter(|n| n.contains(".tmp."))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn atomic_write_preserves_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = test_dir("perms");
        let path = dir.join("config.kdl");
        std::fs::write(&path, b"original\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        atomic_write(&path, b"updated\n").unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_output_writes_config_transform_spelling() {
        let dir = test_dir("transform");
        let path = dir.join("config.kdl");
        std::fs::write(&path, "output \"eDP-1\" {\n    scale 1\n}\n").unwrap();
        let cfg = NiriConfig::with_path(path.clone());
        cfg.apply_output(
            "eDP-1",
            Some("1920x1080@144.000"),
            1.0,
            0,
            0,
            Transform::Flipped90,
            true,
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(
            text.contains("transform \"flipped-90\""),
            "unexpected content:\n{text}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_output_omits_transform_when_normal() {
        let dir = test_dir("normal");
        let path = dir.join("config.kdl");
        std::fs::write(&path, "output \"eDP-1\" {\n    scale 2\n}\n").unwrap();
        let cfg = NiriConfig::with_path(path.clone());
        cfg.apply_output("eDP-1", None, 1.0, 0, 0, Transform::Normal, true)
            .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("transform"), "unexpected content:\n{text}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn apply_output_missing_block_errors() {
        let dir = test_dir("missing");
        let path = dir.join("config.kdl");
        std::fs::write(&path, "output \"eDP-1\" {\n    scale 1\n}\n").unwrap();
        let cfg = NiriConfig::with_path(path);
        let err = cfg
            .apply_output("DP-1", None, 1.0, 0, 0, Transform::Normal, true)
            .unwrap_err();
        assert!(err.to_string().contains("not found"), "unexpected: {err:#}");
        std::fs::remove_dir_all(&dir).ok();
    }
}

//! Niri configuration backend: include-aware discovery and surgical output edits.
//!
//! # Root discovery
//!
//! The root file is `$NIRI_CONFIG`, falling back to
//! `~/.config/niri/config.kdl`.
//!
//! # Include resolution
//!
//! Starting from the root, top-level `include "path"` nodes are resolved
//! recursively, depth-first, in source order. Paths resolve relative to the
//! file containing the `include` (not the root); absolute paths and `~/`
//! (since Niri 26.04) are honored. `include optional=true "..."` tolerates a
//! missing file; a missing required file is [`ConfigError::IncludeNotFound`].
//! Cycles are detected on canonical paths and reported as
//! [`ConfigError::IncludeCycle`]; files included more than once are parsed a
//! single time.
//!
//! # Output discovery
//!
//! Top-level `output "<name>"` nodes are collected across the resolved graph
//! in deterministic order (root first, then includes depth-first). Zero
//! matches yield [`ConfigError::OutputNotFound`]; more than one yields
//! [`ConfigError::AmbiguousOutput`] — the backend never guesses.
//!
//! # Editing and preservation
//!
//! The `kdl` crate is used for *discovery only*: parsing locates nodes and
//! yields byte spans. Edits are spliced into the original source text, so
//! everything outside the touched spans (comments, blank lines, ordering,
//! unrelated blocks, trailing newlines, line endings) survives byte-identical
//! by construction. Enabling an output upserts only the managed children
//! (`mode`, `scale`, `position`, `transform`) and removes `off`, leaving all
//! other children (e.g. `variable-refresh-rate`, `focus-at-startup`, nested
//! `layout`) untouched. Disabling replaces the block with the canonical
//! lone-`off` form from Niri's documentation.
//!
//! Every edit is validated by re-parsing the result before the Phase-1 atomic
//! write runs.
//!
//! # Limitations (documented, not silent)
//!
//! * Output names match exactly (Niri itself matches case-insensitively since
//!   0.1.6; a differently-cased block reports `OutputNotFound`).
//! * Names containing `"` or newlines are rejected rather than escaped.
//! * Disabling an output discards that block's interior (including comments
//!   inside it); the rest of the file is untouched.
//! * Newly inserted child lines use `\n` and spaces; exotic original
//!   indentation of *neighboring* lines is never altered.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result};
use kdl::{KdlDocument, KdlValue};
use thiserror::Error;

use crate::domain::Transform;

/// Structured configuration errors. Every variant carries the paths (and line
/// numbers where known) a user needs to fix the problem.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("output block \"{name}\" not found (searched {n} file(s): {list})", n = .files.len(), list = .files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join(", "))]
    OutputNotFound { name: String, files: Vec<PathBuf> },
    #[error("output \"{name}\" is defined in multiple places, refusing to guess:\n{}", locations.iter().map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n"))]
    AmbiguousOutput {
        name: String,
        locations: Vec<OutputLocation>,
    },
    #[error("included file not found: {path} (included from {from}:{line})", path = .path.display(), from = .from.display())]
    IncludeNotFound {
        path: PathBuf,
        from: PathBuf,
        line: usize,
    },
    #[error("include cycle detected: {}", .chain.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(" -> "))]
    IncludeCycle { chain: Vec<PathBuf> },
    #[error("invalid KDL in {path}: {reason}", path = .path.display())]
    InvalidConfig { path: PathBuf, reason: String },
    #[error("filesystem error for {path}: {reason}", path = .path.display())]
    Io { path: PathBuf, reason: String },
}

/// Where an `output` block lives. Displayed as `path:line`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutputLocation {
    pub file: PathBuf,
    pub line: usize,
}

impl std::fmt::Display for OutputLocation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.file.display(), self.line)
    }
}

/// Result of a successful persistent update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigChange {
    pub file: PathBuf,
    pub line: usize,
}

/// Settings for one persistent output update.
///
/// `mode` is `Some` to upsert the mode line, `None` to leave any existing
/// mode line untouched. `transform == Transform::Normal` removes an existing
/// transform line (Niri's default); any other value upserts it.
#[derive(Debug, Clone)]
pub struct ConfigUpdate {
    pub mode: Option<String>,
    pub scale: f64,
    pub x: i32,
    pub y: i32,
    pub transform: Transform,
    pub enabled: bool,
}

/// One file participating in the configuration.
#[derive(Debug, Clone)]
pub struct ResolvedFile {
    /// Human-facing path (absolute, lexically normalized, symlinks intact).
    pub path: PathBuf,
    /// Canonical path, used only for cycle/dedupe identity.
    pub canonical: PathBuf,
    pub source: String,
    pub includes: Vec<ResolvedInclude>,
    /// `optional=true` includes that were missing and skipped.
    pub skipped_optional: Vec<PathBuf>,
}

/// One resolved `include` edge.
#[derive(Debug, Clone)]
pub struct ResolvedInclude {
    pub raw: String,
    pub path: PathBuf,
    pub line: usize,
    pub optional: bool,
}

/// The configuration reachable from a root file, in deterministic
/// depth-first order (root first).
#[derive(Debug, Clone)]
pub struct ConfigGraph {
    pub root: PathBuf,
    pub files: Vec<ResolvedFile>,
}

/// Persistence seam consumed by the application core.
///
/// [`ConfigStore`] already exposes this API; the trait exists so Core
/// depends on a backend, not on filesystem details.
pub trait ConfigBackend {
    fn find_output(&self, name: &str) -> Result<OutputLocation, ConfigError>;
    fn update_output(&self, name: &str, update: &ConfigUpdate)
        -> Result<ConfigChange, ConfigError>;
}

/// Include-aware configuration backend. Knows nothing about any UI.
#[derive(Debug, Clone)]
pub struct ConfigStore {
    root: PathBuf,
}

impl ConfigBackend for ConfigStore {
    fn find_output(&self, name: &str) -> Result<OutputLocation, ConfigError> {
        ConfigStore::find_output(self, name)
    }

    fn update_output(
        &self,
        name: &str,
        update: &ConfigUpdate,
    ) -> Result<ConfigChange, ConfigError> {
        ConfigStore::update_output(self, name, update)
    }
}

impl ConfigStore {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Read and recursively resolve the configuration graph.
    pub fn resolve(&self) -> Result<ConfigGraph, ConfigError> {
        let mut graph = ConfigGraph {
            root: self.root.clone(),
            files: Vec::new(),
        };
        let mut index: HashMap<PathBuf, usize> = HashMap::new();
        let mut stack: Vec<PathBuf> = Vec::new();
        self.load_file(&self.root, &mut graph, &mut index, &mut stack)?;
        Ok(graph)
    }

    /// Locate the single definition of `name` across the graph.
    pub fn find_output(&self, name: &str) -> Result<OutputLocation, ConfigError> {
        let graph = self.resolve()?;
        find_in_graph(&graph, name)
    }

    /// Persist `update` for output `name`: resolve, locate, splice, validate,
    /// atomically write. Exactly one source file is modified.
    pub fn update_output(
        &self,
        name: &str,
        update: &ConfigUpdate,
    ) -> Result<ConfigChange, ConfigError> {
        reject_unsafe_name(name)?;
        let graph = self.resolve()?;
        let loc = find_in_graph(&graph, name)?;
        let file = graph
            .files
            .iter()
            .find(|f| f.path == loc.file)
            .expect("find_in_graph only returns graph files");
        let new_source = apply_update_to_source(&file.source, name, update, &file.path)?;
        // Defensive validation: the splice must yield parseable KDL that still
        // defines this output exactly once.
        let check: KdlDocument =
            new_source
                .parse()
                .map_err(|e: kdl::KdlError| ConfigError::InvalidConfig {
                    path: file.path.clone(),
                    reason: format!("generated invalid KDL (this is a bug): {e}"),
                })?;
        if output_nodes(&check, name).len() != 1 {
            return Err(ConfigError::InvalidConfig {
                path: file.path.clone(),
                reason: "edit did not preserve a single output definition (this is a bug)"
                    .to_string(),
            });
        }
        atomic_write(&file.path, new_source.as_bytes())?;
        Ok(ConfigChange {
            file: file.path.clone(),
            line: loc.line,
        })
    }

    fn load_file(
        &self,
        display: &Path,
        graph: &mut ConfigGraph,
        index: &mut HashMap<PathBuf, usize>,
        stack: &mut Vec<PathBuf>,
    ) -> Result<usize, ConfigError> {
        let source = std::fs::read_to_string(display).map_err(|e| ConfigError::Io {
            path: display.to_path_buf(),
            reason: e.to_string(),
        })?;
        // Identity only; the display path keeps symlinks for readable errors.
        let canonical = std::fs::canonicalize(display).unwrap_or_else(|_| display.to_path_buf());
        if stack.contains(&canonical) {
            let pos = stack.iter().position(|p| p == &canonical).unwrap_or(0);
            let mut chain: Vec<PathBuf> = stack[pos..].to_vec();
            chain.push(display.to_path_buf());
            return Err(ConfigError::IncludeCycle { chain });
        }
        if let Some(&idx) = index.get(&canonical) {
            return Ok(idx);
        }
        let doc: KdlDocument =
            source
                .parse()
                .map_err(|e: kdl::KdlError| ConfigError::InvalidConfig {
                    path: display.to_path_buf(),
                    reason: e.to_string(),
                })?;
        let from_dir = display.parent().unwrap_or(Path::new("."));
        let mut includes = Vec::new();
        let mut skipped_optional = Vec::new();
        for node in doc.nodes() {
            if node.name().value() != "include" {
                continue;
            }
            let line = line_of(&source, node.span().offset());
            let raw = match node.get(0) {
                Some(KdlValue::String(s)) => s.clone(),
                _ => {
                    return Err(ConfigError::InvalidConfig {
                        path: display.to_path_buf(),
                        reason: format!("include at line {line} has no string path"),
                    });
                }
            };
            let optional = matches!(node.get("optional"), Some(KdlValue::Bool(true)));
            let resolved = resolve_include_path(from_dir, &raw).map_err(|reason| {
                ConfigError::InvalidConfig {
                    path: display.to_path_buf(),
                    reason: format!("include at line {line}: {reason}"),
                }
            })?;
            if !resolved.exists() {
                if optional {
                    skipped_optional.push(resolved);
                    continue;
                }
                return Err(ConfigError::IncludeNotFound {
                    path: resolved,
                    from: display.to_path_buf(),
                    line,
                });
            }
            includes.push(ResolvedInclude {
                raw,
                path: resolved,
                line,
                optional,
            });
        }
        stack.push(canonical.clone());
        let idx = graph.files.len();
        graph.files.push(ResolvedFile {
            path: display.to_path_buf(),
            canonical: canonical.clone(),
            source,
            includes,
            skipped_optional,
        });
        index.insert(canonical, idx);
        // Clone edge targets first: recursion mutably borrows the graph.
        let targets: Vec<PathBuf> = graph.files[idx]
            .includes
            .iter()
            .map(|e| e.path.clone())
            .collect();
        for target in &targets {
            self.load_file(target, graph, index, stack)?;
        }
        stack.pop();
        Ok(idx)
    }
}

fn find_in_graph(graph: &ConfigGraph, name: &str) -> Result<OutputLocation, ConfigError> {
    let mut matches = Vec::new();
    for file in &graph.files {
        let doc: KdlDocument =
            file.source
                .parse()
                .map_err(|e: kdl::KdlError| ConfigError::InvalidConfig {
                    path: file.path.clone(),
                    reason: e.to_string(),
                })?;
        for node in output_nodes(&doc, name) {
            matches.push(OutputLocation {
                file: file.path.clone(),
                line: line_of(&file.source, node.span().offset()),
            });
        }
    }
    match matches.len() {
        0 => Err(ConfigError::OutputNotFound {
            name: name.to_string(),
            files: graph.files.iter().map(|f| f.path.clone()).collect(),
        }),
        1 => Ok(matches.into_iter().next().expect("len == 1")),
        _ => Err(ConfigError::AmbiguousOutput {
            name: name.to_string(),
            locations: matches,
        }),
    }
}

/// Top-level `output "<name>"` nodes, in source order.
fn output_nodes<'a>(doc: &'a KdlDocument, name: &str) -> Vec<&'a kdl::KdlNode> {
    doc.nodes()
        .iter()
        .filter(|n| {
            n.name().value() == "output" && n.get(0).and_then(|v| v.as_string()) == Some(name)
        })
        .collect()
}

fn reject_unsafe_name(name: &str) -> Result<(), ConfigError> {
    if name.is_empty() || name.contains('"') || name.contains('\n') || name.contains('\r') {
        return Err(ConfigError::InvalidConfig {
            path: PathBuf::new(),
            reason: format!("refusing to render unsafe output name {name:?}"),
        });
    }
    Ok(())
}

/// Resolve one `include` target against the including file's directory.
fn resolve_include_path(from_dir: &Path, raw: &str) -> Result<PathBuf, String> {
    let joined = if raw == "~" || raw.starts_with("~/") {
        let home =
            std::env::var("HOME").map_err(|_| "cannot expand ~: $HOME is not set".to_string())?;
        PathBuf::from(home).join(raw.trim_start_matches('~').trim_start_matches('/'))
    } else {
        let p = PathBuf::from(raw);
        if p.is_absolute() {
            p
        } else {
            from_dir.join(p)
        }
    };
    Ok(normalize_lexically(&joined))
}

/// Collapse `.` and `..` lexically (no filesystem access, so missing files
/// and symlinks are left alone).
fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// 1-based line number of a byte offset.
fn line_of(source: &str, offset: usize) -> usize {
    source[..offset.min(source.len())].matches('\n').count() + 1
}

/// Byte offset of the start of the line containing `offset`.
fn line_start(source: &str, offset: usize) -> usize {
    source[..offset.min(source.len())]
        .rfind('\n')
        .map_or(0, |i| i + 1)
}

/// Byte offset just past the line containing `offset` (including `\n`).
fn line_end_incl(source: &str, offset: usize) -> usize {
    let rest = &source[offset.min(source.len())..];
    match rest.find('\n') {
        Some(i) => offset.min(source.len()) + i + 1,
        None => source.len(),
    }
}

/// Leading whitespace of the line containing `offset`.
fn line_indent(source: &str, offset: usize) -> &str {
    let start = line_start(source, offset);
    let line = &source[start..offset.min(source.len())];
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    &source[start..start + indent_len]
}

/// True when the only non-whitespace on the line is `source[start..end]`.
fn is_only_on_line(source: &str, start: usize, end: usize) -> bool {
    let ls = line_start(source, start);
    let le = line_end_incl(source, end);
    source[ls..start].trim().is_empty() && source[end..le].trim().is_empty()
}

/// Offset of the `{` opening a node whose span starts at `span_start`.
/// Skips whitespace, comments, and the quoted name argument (which may itself
/// contain braces). Bounded, parser-anchored scanning: both endpoints come
/// from the parsed node span.
fn open_brace_offset(source: &str, span_start: usize, span_end: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut i = span_start.min(source.len());
    let end = span_end.min(source.len());
    while i < end {
        match bytes[i] {
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            b'{' => return Some(i),
            b'}' => return None,
            b'"' => {
                // Skip the quoted name argument, honoring `\"` escapes.
                i += 1;
                while i < end {
                    match bytes[i] {
                        b'\\' => i += 2,
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
            }
            b'/' if source[i..].starts_with("//") => {
                i = line_end_incl(source, i);
            }
            b'/' if source[i..].starts_with("/*") => {
                let rest = &source[i..end];
                match rest.find("*/") {
                    Some(j) => i += j + 2,
                    None => return None,
                }
            }
            _ => i += 1,
        }
    }
    None
}

#[derive(Debug)]
enum Splice {
    /// Replace `source[start..end]` with `text`.
    Replace {
        start: usize,
        end: usize,
        text: String,
    },
    /// Insert `text` at `pos` (after any replacement ending there).
    Insert { pos: usize, text: String },
}

/// Compute the new source for one output update. Pure function of the file
/// text: no I/O, fully unit-testable.
fn apply_update_to_source(
    source: &str,
    name: &str,
    update: &ConfigUpdate,
    path: &Path,
) -> Result<String, ConfigError> {
    let invalid = |reason: String| ConfigError::InvalidConfig {
        path: path.to_path_buf(),
        reason,
    };
    let doc: KdlDocument = source
        .parse()
        .map_err(|e: kdl::KdlError| invalid(e.to_string()))?;
    let found = output_nodes(&doc, name);
    if found.len() != 1 {
        return Err(invalid(format!(
            "expected exactly one output block for {name:?} during edit"
        )));
    }
    let node = found[0];
    let span = node.span();
    let (node_start, node_end) = (span.offset(), span.offset() + span.len());

    if !update.enabled {
        let base = line_indent(source, node_start).to_string();
        let child_indent = format!("{base}    ");
        let block = format!("output \"{name}\" {{\n{child_indent}off\n{base}}}");
        let mut out = source.to_string();
        out.replace_range(node_start..node_end, &block);
        return Ok(out);
    }

    // Enabled path: per-child upserts, everything else untouched.
    struct Child {
        key: String,
        start: usize,
        end: usize,
    }
    let children: Vec<Child> = node
        .children()
        .map(|docs| {
            docs.nodes()
                .iter()
                .map(|c| {
                    let cs = c.span();
                    Child {
                        key: c.name().value().to_string(),
                        start: cs.offset(),
                        end: cs.offset() + cs.len(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    // Desired managed children in canonical order.
    let mut wanted: Vec<(String, Option<String>)> = Vec::new();
    if let Some(mode) = &update.mode {
        wanted.push(("mode".to_string(), Some(format!("mode \"{mode}\""))));
    }
    wanted.push(("scale".to_string(), Some(format!("scale {}", update.scale))));
    wanted.push((
        "position".to_string(),
        Some(format!("position x={} y={}", update.x, update.y)),
    ));
    if update.transform != Transform::Normal {
        wanted.push((
            "transform".to_string(),
            Some(format!(
                "transform \"{}\"",
                update.transform.as_config_str()
            )),
        ));
    }
    // Managed children that must be absent.
    let mut drop_keys = vec!["off".to_string()];
    if update.transform == Transform::Normal {
        drop_keys.push("transform".to_string());
    }

    let mut splices: Vec<Splice> = Vec::new();
    let mut removed: Vec<usize> = Vec::new(); // indices into `children`
    for (i, child) in children.iter().enumerate() {
        if drop_keys.iter().any(|k| k == &child.key) {
            removed.push(i);
            if is_only_on_line(source, child.start, child.end) {
                splices.push(Splice::Replace {
                    start: line_start(source, child.start),
                    end: line_end_incl(source, child.end),
                    text: String::new(),
                });
            } else {
                splices.push(Splice::Replace {
                    start: child.start,
                    end: child.end,
                    text: String::new(),
                });
            }
        } else if let Some((_, text)) = wanted.iter().find(|(k, _)| k == &child.key) {
            splices.push(Splice::Replace {
                start: child.start,
                end: child.end,
                text: text.clone().expect("wanted entries are Some here"),
            });
        }
    }
    let remaining: Vec<&Child> = children
        .iter()
        .enumerate()
        .filter(|(i, _)| !removed.contains(i))
        .map(|(_, c)| c)
        .collect();

    let missing: Vec<String> = wanted
        .iter()
        .filter(|(k, _)| !children.iter().any(|c| &c.key == k))
        .map(|(_, t)| t.clone().expect("wanted entries are Some here"))
        .collect();
    if !missing.is_empty() {
        if let Some(last) = remaining.last() {
            let indent = line_indent(source, last.start).to_string();
            let mut text = String::new();
            for m in &missing {
                text.push('\n');
                text.push_str(&indent);
                text.push_str(m);
            }
            // If `}` shares the last child's line, push it onto its own line.
            let line_end = line_end_incl(source, last.end);
            let trailing = &source[last.end..line_end];
            if trailing.contains('}') {
                let base = line_indent(source, node_start).to_string();
                splices.push(Splice::Insert {
                    pos: node_end - 1,
                    text: format!("\n{base}"),
                });
            }
            splices.push(Splice::Insert {
                pos: last.end,
                text,
            });
        } else {
            // No children left: anchor on the braces.
            let brace = open_brace_offset(source, node_start, node_end).ok_or_else(|| {
                invalid("could not locate output block braces (this is a bug)".to_string())
            })?;
            let close = node_end - 1;
            if source.as_bytes().get(close) != Some(&b'}') {
                return Err(invalid(
                    "output block does not end with `}` (this is a bug)".to_string(),
                ));
            }
            let base = line_indent(source, node_start).to_string();
            let indent = format!("{base}    ");
            let interior = &source[brace + 1..close];
            if interior.trim().is_empty() {
                let mut text = String::new();
                for m in &missing {
                    text.push('\n');
                    text.push_str(&indent);
                    text.push_str(m);
                }
                text.push('\n');
                text.push_str(&base);
                splices.push(Splice::Replace {
                    start: brace + 1,
                    end: close,
                    text,
                });
            } else {
                // Interior holds comments: append after them, before `}`.
                let mut text = String::new();
                if !interior.ends_with('\n') {
                    text.push('\n');
                }
                for m in &missing {
                    text.push_str(&indent);
                    text.push_str(m);
                    text.push('\n');
                }
                text.push_str(&base);
                splices.push(Splice::Insert { pos: close, text });
            }
        }
    }

    // Single ascending pass over original coordinates.
    splices.sort_by_key(|s| match s {
        Splice::Replace { start, .. } => *start,
        Splice::Insert { pos, .. } => *pos,
    });
    let mut out = String::with_capacity(source.len() + 128);
    let mut cursor = 0usize;
    for splice in &splices {
        let (start, end, text) = match splice {
            Splice::Replace { start, end, text } => (*start, *end, text),
            Splice::Insert { pos, text } => (*pos, *pos, text),
        };
        if start < cursor {
            return Err(invalid(
                "overlapping edits computed (this is a bug)".to_string(),
            ));
        }
        out.push_str(&source[cursor..start]);
        out.push_str(text);
        cursor = end;
    }
    out.push_str(&source[cursor..]);
    Ok(out)
}

/// Root config location: `$NIRI_CONFIG`, else `~/.config/niri/config.kdl`.
pub fn discover_root() -> PathBuf {
    std::env::var("NIRI_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".to_string());
            PathBuf::from(home).join(".config/niri/config.kdl")
        })
}

/// Reads, surgically modifies output blocks, and writes niri's KDL config.
///
/// Thin facade over [`ConfigStore`]: resolves includes, locates the output
/// wherever it is defined, and persists the change. The caller never learns
/// which file held the block.
pub struct NiriConfig {
    path: std::path::PathBuf,
}

impl Default for NiriConfig {
    fn default() -> Self {
        Self::new()
    }
}

impl NiriConfig {
    pub fn new() -> Self {
        Self {
            path: discover_root(),
        }
    }

    #[cfg(test)]
    pub fn with_path(path: std::path::PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn store(&self) -> ConfigStore {
        ConfigStore::new(self.path.clone())
    }

    /// Apply settings for a single output.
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
        let update = ConfigUpdate {
            mode: mode_string.map(str::to_string),
            scale,
            x,
            y,
            transform,
            enabled,
        };
        self.store()
            .update_output(output_name, &update)
            .with_context(|| format!("Failed to update output \"{output_name}\""))?;
        Ok(())
    }
}

/// Write `contents` to `path` atomically.
///
/// Creates a temporary file in the same directory (same filesystem, so
/// `rename` is atomic), writes + syncs it, preserves the existing file's
/// permissions where practical, then renames over the target.
///
/// No `.bak` chain is created: a single crash-safe write is the goal, not
/// versioned backups.
fn atomic_write(path: &Path, contents: &[u8]) -> Result<(), ConfigError> {
    let io_err = |reason: String| ConfigError::Io {
        path: path.to_path_buf(),
        reason,
    };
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
                return Err(io_err(format!(
                    "failed to create temp file {}: {e}",
                    tmp_path.display()
                )));
            }
        }
    }
    let mut tmp_file = tmp_file.ok_or_else(|| {
        io_err(format!(
            "failed to create temp file in directory {}",
            dir.display()
        ))
    })?;

    let write_result: Result<(), String> = (|| {
        if let Some(perms) = existing_permissions {
            // Best-effort: a restrictive original umask/mode should survive.
            let _ = tmp_file.set_permissions(perms);
        }
        use std::io::Write;
        tmp_file.write_all(contents).map_err(|e| e.to_string())?;
        tmp_file.sync_all().map_err(|e| e.to_string())?;
        Ok(())
    })();

    if let Err(reason) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(io_err(reason));
    }
    drop(tmp_file);

    if let Err(e) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(io_err(format!(
            "failed to rename temp file {}: {e}",
            tmp_path.display()
        )));
    }
    Ok(())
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

    fn update_enabled() -> ConfigUpdate {
        ConfigUpdate {
            mode: Some("1920x1080@144.000".to_string()),
            scale: 1.0,
            x: 0,
            y: 0,
            transform: Transform::Normal,
            enabled: true,
        }
    }

    #[test]
    fn include_path_relative_to_including_file() {
        let got =
            resolve_include_path(Path::new("/home/u/.config/niri/cfg"), "monitors.kdl").unwrap();
        assert_eq!(got, PathBuf::from("/home/u/.config/niri/cfg/monitors.kdl"));
    }

    #[test]
    fn include_path_dot_segments_normalize_lexically() {
        let got = resolve_include_path(Path::new("/home/u/.config/niri"), "cfg/../cfg/display.kdl")
            .unwrap();
        assert_eq!(got, PathBuf::from("/home/u/.config/niri/cfg/display.kdl"));
    }

    #[test]
    fn include_path_absolute_passthrough() {
        let got = resolve_include_path(Path::new("/anywhere"), "/etc/niri/extra.kdl").unwrap();
        assert_eq!(got, PathBuf::from("/etc/niri/extra.kdl"));
    }

    #[test]
    fn brace_scan_skips_braces_inside_quoted_name() {
        let src = "output \"weird{name\" {\n    scale 1\n}\n";
        assert_eq!(open_brace_offset(src, 0, src.len()), Some(20));
    }

    #[test]
    fn update_replaces_only_managed_children() {
        let src = "// header\noutput \"eDP-1\" {\n    mode \"1920x1080@60.000\"\n    scale 2\n    variable-refresh-rate\n    // keep me\n}\noutput \"HDMI-A-1\" {\n    scale 1\n}\n";
        let mut update = update_enabled();
        update.scale = 1.25;
        let out = apply_update_to_source(src, "eDP-1", &update, Path::new("config.kdl")).unwrap();
        assert!(out.contains("scale 1.25"), "scale not updated:\n{out}");
        assert!(
            out.contains("mode \"1920x1080@144.000\""),
            "mode not updated:\n{out}"
        );
        assert!(
            out.contains("variable-refresh-rate"),
            "unmanaged child lost:\n{out}"
        );
        assert!(out.contains("// keep me"), "comment lost:\n{out}");
        assert!(out.contains("// header"), "header lost:\n{out}");
        assert!(out.contains("output \"HDMI-A-1\""), "sibling lost:\n{out}");
    }

    #[test]
    fn update_removes_transform_when_normal() {
        let src = "output \"eDP-1\" {\n    scale 1\n    transform \"90\"\n}\n";
        let out = apply_update_to_source(src, "eDP-1", &update_enabled(), Path::new("c")).unwrap();
        assert!(
            !out.contains("transform"),
            "transform line survived:\n{out}"
        );
        assert!(out.contains("scale 1"), "scale lost:\n{out}");
    }

    #[test]
    fn update_removes_off_when_enabling() {
        let src = "output \"eDP-1\" {\n    off\n}\n";
        let out = apply_update_to_source(src, "eDP-1", &update_enabled(), Path::new("c")).unwrap();
        assert!(!out.contains("off"), "off survived:\n{out}");
        assert!(out.contains("scale 1"), "scale missing:\n{out}");
    }

    #[test]
    fn update_preserves_mode_when_none() {
        let src = "output \"eDP-1\" {\n    mode \"1280x720@60.000\"\n    scale 1\n}\n";
        let mut update = update_enabled();
        update.mode = None;
        let out = apply_update_to_source(src, "eDP-1", &update, Path::new("c")).unwrap();
        assert!(
            out.contains("mode \"1280x720@60.000\""),
            "mode lost:\n{out}"
        );
    }

    #[test]
    fn disable_renders_lone_off_block() {
        let src = "output \"eDP-1\" {\n    mode \"1920x1080@60.000\"\n    scale 1\n}\n";
        let update = ConfigUpdate {
            enabled: false,
            ..update_enabled()
        };
        let out = apply_update_to_source(src, "eDP-1", &update, Path::new("c")).unwrap();
        assert_eq!(out, "output \"eDP-1\" {\n    off\n}\n");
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
    fn apply_output_missing_block_errors() {
        let dir = test_dir("missing");
        let path = dir.join("config.kdl");
        std::fs::write(&path, "output \"eDP-1\" {\n    scale 1\n}\n").unwrap();
        let cfg = NiriConfig::with_path(path);
        let err = cfg
            .apply_output("DP-1", None, 1.0, 0, 0, Transform::Normal, true)
            .unwrap_err();
        assert!(
            format!("{err:#}").contains("not found"),
            "unexpected: {err:#}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }
}

use std::path::Path;

use anyhow::{Context, Result};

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

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Apply settings for a single output. Only the targeted output block is
    /// touched; all other blocks, binds, comments, and formatting survive
    /// unchanged.
    pub fn apply_output(
        &self,
        output_name: &str,
        mode_string: Option<&str>,
        scale: f64,
        x: i32,
        y: i32,
        transform: &str,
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
            if transform != "Normal" {
                b.push_str(&format!("    transform \"{transform}\"\n"));
            }
            b.push_str("}");
            b
        } else {
            format!("output \"{output_name}\" {{\n    off\n}}")
        };

        let modified = rewrite_output_block(&text, &needle, &new_block)?;

        std::fs::write(&self.path, modified.as_bytes())
            .with_context(|| format!("Failed to write config: {}", self.path.display()))?;

        Ok(())
    }
}

/// Walk through `text` line-by-line. When a line starting with `needle` is
/// found, replace the entire output block (balanced-braces) with
/// `new_block`. Everything else is kept verbatim.
fn rewrite_output_block(text: &str, needle: &str, new_block: &str) -> Result<String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    let mut i = 0;

    while i < lines.len() {
        let trimmed = lines[i].trim();

        if trimmed.starts_with(needle) {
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

    Ok(out.join("\n"))
}

fn leading_whitespace(line: &str) -> String {
    line.chars().take_while(|c| c.is_whitespace()).collect()
}

//! Builtin filesystem tools.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{anyhow, bail, Context, Result};
use async_trait::async_trait;
use globset::{Glob, GlobSet, GlobSetBuilder};
use regex::Regex;
use serde_json::{json, Value};
use walkdir::WalkDir;

use crate::tools::scope::Scope;
use crate::tools::{truncate_result, Tool, ToolContext};

const MAX_READ_BYTES: usize = 8_000;
const MAX_HITS: usize = 100;
const MAX_LINE_CHARS: usize = 200;
const MAX_LS_ENTRIES: usize = 200;

pub fn all_tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ReadTool),
        Arc::new(WriteTool),
        Arc::new(EditTool),
        Arc::new(GrepTool),
        Arc::new(GlobTool),
        Arc::new(LsTool),
    ]
}

fn str_arg<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("missing required string parameter `{key}`"))
}

fn opt_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn usize_arg(args: &Value, key: &str) -> Option<usize> {
    args.get(key)
        .and_then(Value::as_u64)
        .map(|value| value as usize)
}

fn resolve_path(ctx: &ToolContext, input: &str) -> Result<PathBuf> {
    match &ctx.scope {
        Some(scope) => scope.resolve(input),
        None => Scope::new(ctx.root.clone()).resolve(input),
    }
}

fn check_write(ctx: &ToolContext, path: &Path) -> Result<()> {
    match &ctx.scope {
        Some(scope) => scope.check_write(path),
        None => Scope::new(ctx.root.clone()).check_write(path),
    }
}

fn read_text(path: &Path) -> Result<String> {
    let bytes =
        std::fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        text.chars().take(max).collect()
    }
}

fn is_heavy_dir(name: &std::ffi::OsStr) -> bool {
    matches!(
        name.to_str(),
        Some(".git") | Some(".ren") | Some("target") | Some("node_modules")
    )
}

fn walk(base: &Path) -> impl Iterator<Item = walkdir::DirEntry> {
    WalkDir::new(base)
        .into_iter()
        .filter_entry(|entry| entry.depth() == 0 || !is_heavy_dir(entry.file_name()))
        .filter_map(|entry| entry.ok())
}

fn relative_to(base: &Path, base_is_file: bool, path: &Path) -> Option<PathBuf> {
    if base_is_file {
        path.file_name().map(PathBuf::from)
    } else {
        path.strip_prefix(base).ok().map(Path::to_path_buf)
    }
}

fn build_glob(pattern: &str) -> Result<GlobSet> {
    let glob = Glob::new(pattern).with_context(|| format!("invalid glob pattern: {pattern}"))?;
    let mut builder = GlobSetBuilder::new();
    builder.add(glob);
    builder
        .build()
        .with_context(|| format!("failed to build glob set for {pattern}"))
}

struct ReadTool;

#[async_trait]
impl Tool for ReadTool {
    fn name(&self) -> &str {
        "read"
    }

    fn description(&self) -> &str {
        "Read a text file from the workspace with numbered lines."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "File path relative to the workspace root." },
                "offset": { "type": "integer", "description": "1-based line number to start reading at." },
                "limit": { "type": "integer", "description": "Maximum number of lines to read (default 400)." }
            },
            "required": ["path"]
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> Result<String> {
        let path = resolve_path(ctx, str_arg(&args, "path")?)?;
        let text = read_text(&path)?;
        let offset = usize_arg(&args, "offset").unwrap_or(1).max(1);
        let limit = usize_arg(&args, "limit").unwrap_or(400);

        let mut out = String::new();
        for (index, line) in text.lines().enumerate() {
            let line_no = index + 1;
            if line_no < offset {
                continue;
            }
            if line_no >= offset.saturating_add(limit) {
                break;
            }
            let entry = format!("{line_no}\t{line}\n");
            if !out.is_empty() && out.len() + entry.len() > MAX_READ_BYTES {
                break;
            }
            out.push_str(&entry);
        }

        Ok(truncate_result(out, ctx.max_result_chars))
    }
}

struct WriteTool;

#[async_trait]
impl Tool for WriteTool {
    fn name(&self) -> &str {
        "write"
    }

    fn description(&self) -> &str {
        "Write content to a file, creating parent directories as needed."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "File path relative to the workspace root." },
                "content": { "type": "string", "description": "Full file content to write." }
            },
            "required": ["path", "content"]
        })
    }

    fn resource(&self, args: &Value) -> Option<String> {
        args.get("path")
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> Result<String> {
        let input = str_arg(&args, "path")?;
        let content = str_arg(&args, "content")?;
        let path = resolve_path(ctx, input)?;
        check_write(ctx, &path)?;

        let before = if path.exists() {
            read_text(&path).unwrap_or_default()
        } else {
            String::new()
        };
        if let Some(budget) = &ctx.budget {
            budget.check(&path, &before, content)?;
        }

        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        std::fs::write(&path, content)
            .with_context(|| format!("failed to write {}", path.display()))?;

        Ok(format!(
            "wrote {} bytes to {}",
            content.len(),
            path.display()
        ))
    }
}

struct EditTool;

#[async_trait]
impl Tool for EditTool {
    fn name(&self) -> &str {
        "edit"
    }

    fn description(&self) -> &str {
        "Replace an exact string in a file. Requires a unique match unless replace_all is set."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "File path relative to the workspace root." },
                "old_string": { "type": "string", "description": "Exact text to replace." },
                "new_string": { "type": "string", "description": "Replacement text." },
                "replace_all": { "type": "boolean", "description": "Replace every occurrence (default false)." }
            },
            "required": ["path", "old_string", "new_string"]
        })
    }

    fn resource(&self, args: &Value) -> Option<String> {
        args.get("path")
            .and_then(Value::as_str)
            .map(ToString::to_string)
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> Result<String> {
        let input = str_arg(&args, "path")?;
        let old_string = str_arg(&args, "old_string")?;
        let new_string = str_arg(&args, "new_string")?;
        let replace_all = args
            .get("replace_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);

        if old_string.is_empty() {
            bail!("old_string must not be empty");
        }

        let path = resolve_path(ctx, input)?;
        check_write(ctx, &path)?;
        let before = read_text(&path)?;

        let matches = before.matches(old_string).count();
        if matches == 0 {
            bail!("old_string was not found in {}", path.display());
        }
        if !replace_all && matches != 1 {
            bail!(
                "old_string matched {matches} times in {}; add more context or set replace_all",
                path.display()
            );
        }

        let after = if replace_all {
            before.replace(old_string, new_string)
        } else {
            before.replacen(old_string, new_string, 1)
        };

        if let Some(budget) = &ctx.budget {
            budget.check(&path, &before, &after)?;
        }
        std::fs::write(&path, &after)
            .with_context(|| format!("failed to write {}", path.display()))?;

        let replaced = if replace_all { matches } else { 1 };
        Ok(format!(
            "replaced {replaced} occurrence(s) in {}",
            path.display()
        ))
    }
}

struct GrepTool;

#[async_trait]
impl Tool for GrepTool {
    fn name(&self) -> &str {
        "grep"
    }

    fn description(&self) -> &str {
        "Search file contents with a regular expression."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Rust regular expression to search for." },
                "path": { "type": "string", "description": "File or directory to search (default \".\")." },
                "glob": { "type": "string", "description": "Optional glob filter applied to relative paths." }
            },
            "required": ["pattern"]
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> Result<String> {
        let pattern = str_arg(&args, "pattern")?;
        let regex =
            Regex::new(pattern).with_context(|| format!("invalid regex pattern: {pattern}"))?;
        let matcher = match opt_str(&args, "glob") {
            Some(glob) => Some(build_glob(glob)?),
            None => None,
        };
        let base = resolve_path(ctx, opt_str(&args, "path").unwrap_or("."))?;
        let base_is_file = base.is_file();

        let mut hits = Vec::new();
        'outer: for entry in walk(&base) {
            if !entry.file_type().is_file() {
                continue;
            }
            let Some(rel) = relative_to(&base, base_is_file, entry.path()) else {
                continue;
            };
            if let Some(matcher) = &matcher {
                if !matcher.is_match(&rel) {
                    continue;
                }
            }
            let bytes = match std::fs::read(entry.path()) {
                Ok(bytes) => bytes,
                Err(_) => continue,
            };
            if bytes.contains(&0) {
                continue;
            }
            let text = String::from_utf8_lossy(&bytes);
            for (index, line) in text.lines().enumerate() {
                if regex.is_match(line) {
                    hits.push(format!(
                        "{}:{}: {}",
                        rel.display(),
                        index + 1,
                        truncate_chars(line, MAX_LINE_CHARS)
                    ));
                    if hits.len() >= MAX_HITS {
                        break 'outer;
                    }
                }
            }
        }

        Ok(truncate_result(hits.join("\n"), ctx.max_result_chars))
    }
}

struct GlobTool;

#[async_trait]
impl Tool for GlobTool {
    fn name(&self) -> &str {
        "glob"
    }

    fn description(&self) -> &str {
        "Find files and directories by glob pattern."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "pattern": { "type": "string", "description": "Glob pattern, e.g. \"**/*.rs\"." },
                "path": { "type": "string", "description": "Directory to search (default \".\")." }
            },
            "required": ["pattern"]
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> Result<String> {
        let pattern = str_arg(&args, "pattern")?;
        let matcher = build_glob(pattern)?;
        let base = resolve_path(ctx, opt_str(&args, "path").unwrap_or("."))?;
        let base_is_file = base.is_file();

        let mut matches = Vec::new();
        for entry in walk(&base) {
            if entry.depth() == 0 && !base_is_file {
                continue;
            }
            let Some(rel) = relative_to(&base, base_is_file, entry.path()) else {
                continue;
            };
            if matcher.is_match(&rel) {
                matches.push(rel.to_string_lossy().into_owned());
            }
        }
        matches.sort();
        matches.truncate(MAX_HITS);

        Ok(truncate_result(matches.join("\n"), ctx.max_result_chars))
    }
}

struct LsTool;

#[async_trait]
impl Tool for LsTool {
    fn name(&self) -> &str {
        "ls"
    }

    fn description(&self) -> &str {
        "List entries in a directory (directories end with a slash)."
    }

    fn parameters(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "path": { "type": "string", "description": "Directory to list (default \".\")." }
            }
        })
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> Result<String> {
        let path = resolve_path(ctx, opt_str(&args, "path").unwrap_or("."))?;
        if !path.is_dir() {
            bail!("not a directory: {}", path.display());
        }

        let mut names = Vec::new();
        for entry in std::fs::read_dir(&path)
            .with_context(|| format!("failed to list {}", path.display()))?
        {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path().is_dir() {
                names.push(format!("{name}/"));
            } else {
                names.push(name);
            }
        }
        names.sort();
        names.truncate(MAX_LS_ENTRIES);

        Ok(truncate_result(names.join("\n"), ctx.max_result_chars))
    }
}

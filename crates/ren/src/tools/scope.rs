//! Scope enforcement and the shared changed-line budget.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;

use anyhow::{bail, Result};
use similar::{ChangeTag, TextDiff};

#[derive(Debug, Clone)]
pub struct Scope {
    pub root: PathBuf,
    pub allowed: Vec<PathBuf>,
    pub read_only: bool,
}

impl Scope {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            allowed: Vec::new(),
            read_only: false,
        }
    }

    pub fn read_only(root: PathBuf) -> Self {
        Self {
            root,
            allowed: Vec::new(),
            read_only: true,
        }
    }

    pub fn allow(&mut self, path: PathBuf) {
        self.allowed.push(path);
    }

    pub fn resolve(&self, input: &str) -> Result<PathBuf> {
        let raw = Path::new(input);
        let joined = if raw.is_absolute() {
            raw.to_path_buf()
        } else {
            self.root.join(raw)
        };
        let resolved = canonicalize_best(&joined);
        let root = canonicalize_best(&self.root);
        self.ensure_contained(&resolved, &root)?;
        Ok(resolved)
    }

    pub fn check_write(&self, path: &Path) -> Result<()> {
        if self.read_only {
            bail!("scope is read-only: refusing to write {}", path.display());
        }
        let resolved = canonicalize_best(path);
        let root = canonicalize_best(&self.root);
        self.ensure_contained(&resolved, &root)
    }

    fn ensure_contained(&self, resolved: &Path, root: &Path) -> Result<()> {
        if is_git_path(resolved) {
            bail!(
                "path is under .git and is not accessible: {}",
                resolved.display()
            );
        }
        if !resolved.starts_with(root) {
            bail!(
                "path escapes scope root: {} is outside {}",
                resolved.display(),
                root.display()
            );
        }
        if !self.allowed.is_empty() {
            let allowed = self.allowed.iter().any(|allowed| {
                let allowed = if allowed.is_absolute() {
                    allowed.clone()
                } else {
                    self.root.join(allowed)
                };
                resolved.starts_with(canonicalize_best(&allowed))
            });
            if !allowed {
                bail!("path is outside the allowed paths: {}", resolved.display());
            }
        }
        Ok(())
    }
}

fn is_git_path(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == OsStr::new(".git"))
}

/// Lexically normalize `.` and `..` without touching the filesystem.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => out.push(prefix.as_os_str()),
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::Normal(part) => out.push(part),
        }
    }
    out
}

/// Canonicalize a path, falling back to the closest existing ancestor and
/// re-joining the non-existent tail. The result is always lexically normalized.
fn canonicalize_best(path: &Path) -> PathBuf {
    let normalized = normalize(path);
    let mut current = normalized.clone();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    loop {
        match std::fs::canonicalize(&current) {
            Ok(mut base) => {
                for part in tail.iter().rev() {
                    base.push(part);
                }
                return normalize(&base);
            }
            Err(_) => match current.file_name() {
                Some(name) => {
                    tail.push(name.to_os_string());
                    if !current.pop() {
                        return normalized;
                    }
                }
                None => return normalized,
            },
        }
    }
}

#[derive(Debug, Default)]
pub struct ChangeBudget {
    pub limit: usize,
    entries: Mutex<HashMap<PathBuf, (String, usize)>>,
}

impl ChangeBudget {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            entries: Mutex::new(HashMap::new()),
        }
    }

    pub fn check(&self, path: &Path, before: &str, after: &str) -> Result<()> {
        if is_log(path) {
            return Ok(());
        }

        let key = normalize(path);
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let baseline = entries
            .get(&key)
            .map(|(version, _)| version.clone())
            .unwrap_or_else(|| before.to_string());

        let diff = TextDiff::from_lines(baseline.as_str(), after);
        let changed = diff
            .iter_all_changes()
            .filter(|change| change.tag() != ChangeTag::Equal)
            .count();

        let prior = entries.get(&key).map(|(_, total)| *total).unwrap_or(0);
        entries.insert(key, (after.to_string(), prior + changed));

        let total: usize = entries.values().map(|(_, total)| *total).sum();
        if total > self.limit {
            bail!(
                "change budget exceeded: {total} changed lines (limit {})",
                self.limit
            );
        }
        Ok(())
    }

    /// Total number of changed lines recorded across all paths.
    pub fn total(&self) -> usize {
        let entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        entries.values().map(|(_, total)| *total).sum()
    }

    pub fn changed(&self) -> usize {
        self.total()
    }

    pub fn total_changed(&self) -> usize {
        self.total()
    }
}

/// Whether a path should be exempt from the changed-line budget.
pub fn is_log(path: &Path) -> bool {
    path.components().any(|component| {
        let Component::Normal(name) = component else {
            return false;
        };
        let name = name.to_string_lossy();
        name == ".ren"
            || name == "target"
            || name.ends_with(".log")
            || name.ends_with(".jsonl")
            || name.ends_with(".lock")
    })
}

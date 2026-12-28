//! Decides which files of a folder belong to the project.

use crate::error::Context;
use crate::fsx::{self, Parent, Root};
use crate::path::{is_git_name, within, STAGE_DIR};
use crate::{Error, Result};
use cap_fs_ext::DirExt;
use cap_std::fs::Dir;
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::Match;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::Read;

/// Left out of snapshots unless git tracks them or a `.gitignore` re-includes
/// them (`!.env`). Folders with a `CACHEDIR.TAG` are left out too.
const DEFAULT_EXCLUDES: &[&str] = &[
    "node_modules/", ".venv/", "__pycache__/", ".pytest_cache/", ".mypy_cache/", ".ruff_cache/",
    ".gradle/", ".DS_Store", "Thumbs.db", "desktop.ini", ".env", ".env.*", "!.env.example",
    "!.env.sample", "!.env.template",
];

/// Folders are matched below this made-up root, so rules never see real paths.
const RULE_ROOT: &str = "/project";
const MAX_IGNORE_FILE: u64 = 1 << 20;

/// Sizes above which a project is refused rather than copied.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields, default)]
pub struct Limits {
    pub max_files: usize,
    pub max_file_bytes: u64,
    pub max_total_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_files: 200_000, max_file_bytes: 1 << 30, max_total_bytes: 8 << 30 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SkipReason {
    /// Matches a built-in rule for secrets, caches or system files.
    DefaultExclude,
    /// Matches an `exclude` rule of the application.
    Excluded,
    /// An ignored file that was copied in for the task's use only.
    Included,
    /// A folder the task shares with the project, or what replaced it.
    Linked,
    /// The folder is marked as a cache (`CACHEDIR.TAG`).
    Cache,
    /// The name or link target is not UTF-8.
    NotUtf8,
    /// A socket, device or pipe.
    Special,
}

/// A path that is not part of the snapshot although no `.gitignore` says so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub path: String,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub path: String,
    pub link: bool,
}

#[derive(Default)]
pub(crate) struct Scan {
    pub files: Vec<Entry>,
    pub skipped: Vec<Skipped>,
}

pub(crate) struct Rules {
    exclude: Gitignore,
    outside: Gitignore,
    default: Gitignore,
    limits: Limits,
}

fn compile<S: AsRef<str>>(root: &str, lines: &[S], what: &str) -> Result<Gitignore> {
    let mut builder = GitignoreBuilder::new(root);
    for line in lines {
        builder
            .add_line(None, line.as_ref())
            .map_err(|e| Error::Unsupported(format!("{what} rule {:?}: {e}", line.as_ref())))?;
    }
    builder.build().map_err(|e| Error::Unsupported(format!("{what} rules: {e}")))
}

pub(crate) fn compile_include(lines: &[String]) -> Result<Gitignore> {
    compile(RULE_ROOT, lines, "include")
}

impl Rules {
    pub fn new(exclude: &[String], outside: &[String], defaults: bool, limits: Limits) -> Result<Rules> {
        // git skips rules it cannot read in these files, and so do we.
        let mut builder = GitignoreBuilder::new(RULE_ROOT);
        for line in outside {
            let _ = builder.add_line(None, line);
        }
        Ok(Rules {
            exclude: compile(RULE_ROOT, exclude, "exclude")?,
            outside: builder.build().unwrap_or_else(|_| Gitignore::empty()),
            default: compile(RULE_ROOT, if defaults { DEFAULT_EXCLUDES } else { &[] }, "built-in")?,
            limits,
        })
    }
}

struct Walk<'a> {
    rules: &'a Rules,
    include: &'a Gitignore,
    known: &'a BTreeMap<String, bool>,
    linked: &'a [String],
    scan: Scan,
    bytes: u64,
}

/// Lists the project files in `root`: everything not ignored, and every path in
/// `known` (tracked by git, or part of the snapshot this one follows) that is
/// still there. New files that match `include` are task-only copies. Nothing at
/// or in a path of `linked` counts, whatever the rules say.
pub(crate) fn scan(
    root: &Root,
    rules: &Rules,
    include: &Gitignore,
    known: &BTreeMap<String, bool>,
    linked: &[String],
) -> Result<Scan> {
    let mut walk = Walk { rules, include, known, linked, scan: Scan::default(), bytes: 0 };
    walk.folder(root.dir(), "", &mut Vec::new())?;
    walk.known(root)?;
    walk.scan.files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(walk.scan)
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() { name.to_string() } else { format!("{folder}/{name}") }
}

fn rule_path(path: &str) -> String {
    if path.is_empty() { RULE_ROOT.to_string() } else { format!("{RULE_ROOT}/{path}") }
}

impl Walk<'_> {
    fn skip(&mut self, path: String, reason: SkipReason) {
        self.scan.skipped.push(Skipped { path, reason });
    }

    fn folder(&mut self, dir: &Dir, folder: &str, ignores: &mut Vec<Gitignore>) -> Result<()> {
        let reading = || format!("list {}", if folder.is_empty() { "the folder" } else { folder });
        let own = read_ignore(dir, folder);
        let pushed = own.is_some();
        ignores.extend(own);
        for entry in dir.entries().context(reading)? {
            let entry = entry.context(reading)?;
            let kind = entry.file_type().context(reading)?;
            let Ok(name) = entry.file_name().into_string() else {
                self.skip(join(folder, &entry.file_name().to_string_lossy()), SkipReason::NotUtf8);
                continue;
            };
            let path = join(folder, &name);
            if folder.is_empty() && (name == ".git" || name.eq_ignore_ascii_case(STAGE_DIR)) {
                continue;
            }
            if self.linked.iter().any(|folder| within(folder, &path)) {
                self.skip(path, SkipReason::Linked);
                continue;
            }
            if self.ignored(&path, kind.is_dir(), ignores) {
                continue;
            }
            if is_git_name(&name) {
                return Err(Error::Unsupported(format!(
                    "{} holds another git repository",
                    if folder.is_empty() { &path } else { folder }
                )));
            }
            if kind.is_dir() {
                let Ok(child) = dir.open_dir_nofollow(&name) else {
                    // Replaced since it was listed, or not readable.
                    if fsx::stat(dir, &name).context(reading)?.is_some_and(|meta| meta.is_dir()) {
                        dir.open_dir_nofollow(&name).context(|| format!("open {path}"))?;
                    }
                    continue;
                };
                if self.rules.default.num_ignores() > 0 && is_cache(&child) {
                    self.skip(path, SkipReason::Cache);
                    continue;
                }
                self.folder(&child, &path, ignores)?;
            } else {
                self.file(dir, path, &name)?;
            }
        }
        if pushed {
            ignores.pop();
        }
        Ok(())
    }

    /// Deepest rules win, as in git; built-in rules only fill gaps.
    fn ignored(&mut self, path: &str, is_dir: bool, ignores: &[Gitignore]) -> bool {
        let known = !is_dir && self.known.contains_key(path);
        let full = rule_path(path);
        if !known && self.rules.exclude.matched(&full, is_dir).is_ignore() {
            self.skip(path.to_string(), SkipReason::Excluded);
            return true;
        }
        // Before the project's own rules: a task that edits .gitignore must not
        // turn the secrets it was lent into project files.
        if !known && !is_dir && self.include.matched_path_or_any_parents(&full, false).is_ignore() {
            self.skip(path.to_string(), SkipReason::Included);
            return true;
        }
        for rules in ignores.iter().rev().chain([&self.rules.outside]) {
            match rules.matched(&full, is_dir) {
                Match::None => {}
                // Known files that are ignored come back in `known`.
                Match::Ignore(_) => return true,
                Match::Whitelist(_) => return false,
            }
        }
        if known {
            return false;
        }
        if self.rules.default.matched(&full, is_dir).is_ignore() {
            self.skip(path.to_string(), SkipReason::DefaultExclude);
            return true;
        }
        false
    }

    fn file(&mut self, dir: &Dir, path: String, name: &str) -> Result<()> {
        let Some(meta) = fsx::stat(dir, name).context(|| format!("read {path}"))? else { return Ok(()) };
        let link = meta.is_symlink();
        if link && fsx::read_link(dir, name).is_err() {
            self.skip(path, SkipReason::NotUtf8);
            return Ok(());
        }
        if !link && !meta.is_file() {
            self.skip(path, SkipReason::Special);
            return Ok(());
        }
        crate::path::check(&path)?;
        let limits = self.rules.limits;
        self.bytes = self.bytes.saturating_add(meta.len());
        if meta.len() > limits.max_file_bytes {
            return Err(Error::LimitExceeded(format!("{path} has {} bytes", meta.len())));
        }
        if self.bytes > limits.max_total_bytes {
            return Err(Error::LimitExceeded(format!("its files have over {} bytes", limits.max_total_bytes)));
        }
        self.scan.files.push(Entry { path, link });
        if self.scan.files.len() > limits.max_files {
            return Err(Error::LimitExceeded(format!("it has over {} files", limits.max_files)));
        }
        Ok(())
    }

    fn known(&mut self, root: &Root) -> Result<()> {
        let found: BTreeSet<String> = self.scan.files.iter().map(|entry| entry.path.clone()).collect();
        let missing: Vec<&String> = self
            .known
            .keys()
            .filter(|path| !found.contains(*path) && !self.linked.iter().any(|folder| within(folder, path)))
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        let mut listings = BTreeMap::new();
        for path in missing {
            let Parent::Found(dir, name) = root.parent(path).context(|| format!("read {path}"))? else {
                continue;
            };
            let Some(meta) = fsx::stat(&dir, name).context(|| format!("read {path}"))? else { continue };
            if meta.is_dir() {
                continue;
            }
            // Some systems find a file by other spellings of its name too: in
            // other letter case, or with accents composed differently. Only the
            // spelling in the listing counts, or one file would become two.
            if !listed(root, path, &mut listings) {
                continue;
            }
            self.file(&dir, path.clone(), name)?;
        }
        Ok(())
    }
}

/// Whether every part of `path` is spelled as its folder lists it.
pub(crate) fn listed(root: &Root, path: &str, listings: &mut BTreeMap<String, BTreeSet<OsString>>) -> bool {
    let ends = path.match_indices('/').map(|(at, _)| at).chain([path.len()]);
    let mut start = 0;
    for end in ends {
        let folder = &path[..start.max(1) - 1];
        let names = listings.entry(folder.to_string()).or_insert_with(|| {
            let dir = match folder {
                "" => root.dir().try_clone().ok(),
                _ => match root.parent(folder) {
                    Ok(Parent::Found(dir, name)) => dir.open_dir_nofollow(name).ok(),
                    _ => None,
                },
            };
            let entries = dir.and_then(|dir| dir.entries().ok());
            entries.map_or_else(BTreeSet::new, |entries| entries.flatten().map(|entry| entry.file_name()).collect())
        });
        if !names.contains(OsStr::new(&path[start..end])) {
            return false;
        }
        start = end + 1;
    }
    true
}

/// Whether snapshots leave `path` out.
pub(crate) fn left_out(
    root: &Root,
    rules: &Rules,
    include: &Gitignore,
    known: &BTreeMap<String, bool>,
    path: &str,
    is_dir: bool,
) -> bool {
    let mut walk = Walk { rules, include, known, linked: &[], scan: Scan::default(), bytes: 0 };
    if known.contains_key(path) {
        return false;
    }
    let mut ignores: Vec<Gitignore> = read_ignore(root.dir(), "").into_iter().collect();
    for (at, _) in path.match_indices('/') {
        let folder = &path[..at];
        if walk.ignored(folder, true, &ignores) {
            return true;
        }
        if let Ok(Parent::Found(dir, name)) = root.parent(folder) {
            if let Ok(dir) = dir.open_dir_nofollow(name) {
                ignores.extend(read_ignore(&dir, folder));
            }
        }
    }
    walk.ignored(path, is_dir, &ignores)
}

fn read_ignore(dir: &Dir, folder: &str) -> Option<Gitignore> {
    let file = fsx::open_regular(dir, ".gitignore").ok()?;
    let mut bytes = Vec::new();
    file.take(MAX_IGNORE_FILE).read_to_end(&mut bytes).ok()?;
    let mut builder = GitignoreBuilder::new(rule_path(folder));
    for line in String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').lines() {
        let _ = builder.add_line(None, line);
    }
    builder.build().ok()
}

fn is_cache(dir: &Dir) -> bool {
    let mut start = [0; 43];
    fsx::open_regular(dir, "CACHEDIR.TAG").is_ok_and(|mut file| file.read_exact(&mut start).is_ok())
        && &start == b"Signature: 8a477f597d28d172789f06886806bc55"
}

/// Ignored files that match `include`, for copying into a task folder.
pub(crate) fn included(root: &Root, include: &Gitignore, files: &[Entry], linked: &[String]) -> Result<Vec<String>> {
    if include.num_ignores() == 0 {
        return Ok(Vec::new());
    }
    let project: BTreeSet<&str> = files.iter().map(|entry| entry.path.as_str()).collect();
    let mut found = Vec::new();
    let mut folders = vec![(root.dir().try_clone().context(|| "open the project".into())?, String::new())];
    while let Some((dir, folder)) = folders.pop() {
        for entry in dir.entries().context(|| format!("list {folder}"))?.flatten() {
            let (Ok(kind), Ok(name)) = (entry.file_type(), entry.file_name().into_string()) else { continue };
            if is_git_name(&name) || (folder.is_empty() && name.eq_ignore_ascii_case(STAGE_DIR)) {
                continue;
            }
            let path = join(&folder, &name);
            if linked.iter().any(|folder| within(folder, &path)) {
                continue;
            }
            if kind.is_dir() {
                if let Ok(child) = dir.open_dir_nofollow(&name) {
                    folders.push((child, path));
                }
            } else if (kind.is_file() || kind.is_symlink())
                && !project.contains(path.as_str())
                && include.matched_path_or_any_parents(rule_path(&path), false).is_ignore()
            {
                found.push(path);
            }
        }
    }
    Ok(found)
}

#[cfg(test)]
mod limits_tests {
    use super::Limits;

    #[test]
    fn a_misspelled_limit_is_refused() {
        assert_eq!(serde_json::from_str::<Limits>(r#"{"maxFiles":1}"#).unwrap().max_files, 1);
        assert!(serde_json::from_str::<Limits>(r#"{"maxFile":1}"#).is_err());
    }
}

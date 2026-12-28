//! What the store remembers about a changeset, as one JSON file each.

use crate::error::Context;
use crate::history::Actor;
use crate::{fsx, Error, Result};
use serde::{Deserialize, Serialize};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub(crate) const STATE_VERSION: u32 = 1;
/// For changesets with linked folders. Versions of this library that do not know
/// about them would take the links for changes, so they must refuse the state.
pub(crate) const LINKED_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Status {
    /// `begin` has not finished. Removed when the store is next opened.
    Creating,
    /// No changes captured yet.
    Open,
    /// The task's changes are saved.
    Captured,
    /// The task folder holds a merge with conflicts to resolve.
    Conflicted,
    /// The task folder holds a clean merge, ready to land.
    Merged,
    /// The changes are in the project.
    Landed,
    /// `discard` has not finished. Completed when the store is next opened.
    Removing,
}

/// A file both sides changed in ways that cannot be combined.
///
/// `base`, `project` and `task` name copies of the three versions, relative to
/// the task folder; `None` means the file did not exist in that version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub path: String,
    /// What git calls the conflict, such as `contents`, `binary` or
    /// `modify/delete`.
    pub kinds: Vec<String>,
    /// Whether the file in the task folder has conflict markers. If not, it is
    /// one side's version and the other side's change is not in it.
    pub markers: bool,
    pub base: Option<String>,
    pub project: Option<String>,
    pub task: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LandedAt {
    pub before: String,
    pub after: String,
}

/// Commits are in the private repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ChangesetState {
    pub version: u32,
    pub id: String,
    pub status: Status,
    pub created_ms: u64,
    /// Whom the history names for this changeset.
    pub actor: Option<Actor>,
    pub root: PathBuf,
    /// Whether the task folder is a worktree of the project's repository.
    pub worktree: bool,
    /// Rules for ignored files that were copied in.
    pub include: Vec<String>,
    /// Folders the task shares with the project, and ones that were to be shared
    /// but did not exist.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub linked: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    /// The project version the task's changes are relative to.
    pub base: String,
    /// The task folder as last captured or written.
    pub task: String,
    /// A clean merge, whose parent is `base`.
    pub merged: Option<String>,
    pub landed: Option<LandedAt>,
    pub conflicts: Vec<Conflict>,
}

impl ChangesetState {
    pub fn commits(&self) -> Vec<&str> {
        let mut commits = vec![self.base.as_str(), self.task.as_str()];
        commits.extend(self.merged.as_deref());
        if let Some(landed) = &self.landed {
            commits.extend([landed.before.as_str(), landed.after.as_str()]);
        }
        commits
    }
}

pub(crate) fn path(folder: &Path, id: &str) -> PathBuf {
    folder.join(id).join("state.json")
}

pub(crate) fn save(folder: &Path, state: &ChangesetState) -> Result<()> {
    crate::failpoint::hit()?;
    let bytes = serde_json::to_vec_pretty(state).expect("the state is plain data");
    fsx::write_durable(&path(folder, &state.id), &bytes).context(|| format!("save changeset {}", state.id))?;
    crate::failpoint::hit()
}

pub(crate) fn load(folder: &Path, id: &str) -> Result<ChangesetState> {
    let path = path(folder, id);
    let bytes = match std::fs::read(&path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Err(Error::NotFound(id.to_string())),
        other => other.context(|| format!("read {}", path.display()))?,
    };
    let bad = |reason| Error::Store { path: path.clone(), reason };
    let state: ChangesetState = serde_json::from_slice(&bytes).map_err(|e| bad(e.to_string()))?;
    if !matches!(state.version, STATE_VERSION | LINKED_VERSION) {
        return Err(bad(format!("version {} is not known", state.version)));
    }
    if state.id != id {
        // The same id in other letter case, on a file system that ignores it.
        return Err(Error::NotFound(id.to_string()));
    }
    Ok(state)
}

/// Ids become folder and git ref names.
pub(crate) fn check_id(id: &str) -> Result<()> {
    let fine = (1..=64).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && !id.contains("..")
        && !id.ends_with('.')
        && !id.to_ascii_lowercase().ends_with(".lock")
        && !is_device_name(id);
    if fine { Ok(()) } else { Err(Error::InvalidId(id.to_string())) }
}

/// Names Windows gives to devices, with any extension.
fn is_device_name(id: &str) -> bool {
    let stem = id.split('.').next().unwrap_or_default().to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.as_bytes()[3].is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::check_id;

    #[test]
    fn ids_are_safe_names_everywhere() {
        for id in ["a", "task-42", "A_b.c", "0f8fad5b-d9cb-469f-a165-70867728950e"] {
            assert!(check_id(id).is_ok(), "{id}");
        }
        for id in ["", ".a", "-a", "a/b", "a..b", "a.", "x.lock", "x.LOCK", "nul", "COM1.x", "é", "a b", &"a".repeat(65)] {
            assert!(check_id(id).is_err(), "{id}");
        }
    }
}

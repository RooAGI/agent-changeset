//! Results as plain data, the same for every language binding.

use crate::{Landing, Merge, Merged, Undo, Usage};
use serde::Serialize;
use serde_json::{json, Value};

pub fn value(value: impl Serialize) -> Value {
    serde_json::to_value(value).expect("results are plain data")
}

/// Adds the name of the outcome to its fields.
fn outcome(name: &str, fields: impl Serialize) -> Value {
    let mut fields = value(fields);
    fields["outcome"] = name.into();
    fields
}

pub fn merged(merged: &Merged) -> Value {
    json!({ "outcome": "clean", "token": merged.token(), "changes": merged.changes })
}

pub fn merge(merge: &Merge) -> Value {
    match merge {
        Merge::Clean(result) => merged(result),
        Merge::Conflicts(conflicts) => json!({ "outcome": "conflicts", "conflicts": conflicts }),
    }
}

pub fn landing(landing: &Landing) -> Value {
    match landing {
        Landing::Landed(landed) => outcome("landed", landed),
        Landing::ProjectChanged(changed) => outcome("project_changed", changed),
        Landing::NeedsApproval(changes) => json!({ "outcome": "needs_approval", "changes": changes }),
    }
}

pub fn undo(undo: &Undo) -> Value {
    match undo {
        Undo::Undone(landed) => outcome("undone", landed),
        Undo::ProjectChanged(changed) => outcome("project_changed", changed),
    }
}

/// Paths or ids an error is about, for programs to use.
pub fn error_paths(error: &crate::Error) -> Option<&[String]> {
    match error {
        crate::Error::Unresolved(names)
        | crate::Error::TaskFolderChanged(names)
        | crate::Error::UnlandedWork(names) => Some(names),
        crate::Error::CannotLink { path, .. } => Some(std::slice::from_ref(path)),
        _ => None,
    }
}

pub fn usage(usage: &Usage) -> Value {
    json!({ "store_bytes": usage.store_bytes, "workspace_bytes": usage.workspace_bytes })
}

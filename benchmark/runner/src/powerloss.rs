//! The program that loses power, and the check of what is left.
//!
//! The project goes through numbered versions. Each step marks the disk's log
//! once the library has said it is done; from then on it must survive.

use crate::files::{self, File, Tree};
use agent_changeset::{
    Action, Actor, Content, Edit, Expected, HistoryQuery, LandOptions, Landing, Merge, Store, StoreOptions, Undo,
};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Command;

/// Version 0 is the start; 1 is landed, 2 is undone, 3 lands again, 4 is edited.
fn version(number: usize) -> Tree {
    let big = |name: &str, seed: usize| {
        let line = move |n: usize| format!("{name} {seed} {}\n", n * 7919 + seed);
        File::Bytes((0..4000).map(line).collect::<String>().into_bytes())
    };
    let small = |text: &str| File::Bytes(text.into());
    let mut tree = Tree::new();
    tree.insert("same.txt".into(), small("same\n"));
    if matches!(number, 0 | 2) {
        tree.insert("a.txt".into(), small("old\n"));
        tree.insert("big".into(), big("big", 0));
        tree.insert("gone/deep/file".into(), small("gone\n"));
        tree.insert("swap".into(), small("a file\n"));
    } else {
        tree.insert("a.txt".into(), small("new\n"));
        tree.insert("big".into(), big("big", 1));
        tree.insert("new/deep/file".into(), big("new", 2));
        tree.insert("swap/inside".into(), small("a folder\n"));
    }
    if number == 4 {
        tree.insert("a.txt".into(), small("edited\n"));
        tree.insert("edited".into(), small("added\n"));
    }
    tree
}

const STEPS: [&str; 5] = ["begun", "landed", "undone", "relanded", "edited"];

fn open(folder: &Path) -> agent_changeset::Result<Store> {
    Store::open(StoreOptions::new(folder.join("project"), folder.join("data")))
}

pub fn work(folder: &Path, device: &str) {
    let mark = |step: &str| {
        let done = Command::new("dmsetup").args(["message", device, "0", "mark", step]).status().unwrap();
        assert!(done.success());
    };
    let project = folder.join("project");
    files::write(&project, &version(0));
    assert!(Command::new("sync").status().unwrap().success());
    let store = open(folder).unwrap();
    let task = store.begin_as("t", Actor::new("worker")).unwrap();
    mark(STEPS[0]);
    files::write(task.root(), &version(1));
    let land = || {
        let Merge::Clean(merged) = task.merge().unwrap() else { panic!("a conflict") };
        assert!(matches!(task.land(&merged, LandOptions::default()).unwrap(), Landing::Landed(_)));
    };
    land();
    mark(STEPS[1]);
    assert!(matches!(task.undo().unwrap(), Undo::Undone(_)));
    mark(STEPS[2]);
    land();
    mark(STEPS[3]);
    let sha256 = Sha256::digest("new\n").iter().map(|byte| format!("{byte:02x}")).collect();
    let write = |path: &str, expected, text: &str| Edit {
        path: path.into(),
        expected,
        content: Content::Write { bytes: text.into(), executable: None },
    };
    let edits = [write("a.txt", Expected::Sha256(sha256), "edited\n"), write("edited", Expected::Absent, "added\n")];
    assert!(matches!(store.apply(&edits).unwrap(), Landing::Landed(_)));
    mark(STEPS[4]);
    for number in 0..STEPS.len() {
        assert!(files::read(&project) == version(number) || number != 4);
    }
}

/// `reached` is the last step marked before the power went.
pub fn check(folder: &Path, reached: &str) {
    let reached = STEPS.iter().position(|step| *step == reached).expect("a known step");
    let store = open(folder).unwrap_or_else(|e| panic!("the store does not open: {e}"));
    let now = files::read(&folder.join("project"));
    let last = (reached + 1).min(STEPS.len() - 1);
    // Whole, not older than promised, and at most one step ahead. Versions 0
    // and 2 are the same files, as are 1 and 3; the history tells them apart.
    let records = store.history(&HistoryQuery::default()).unwrap();
    let done = records.iter().filter(|record| !matches!(record.action, Action::TakenBack | Action::Outside)).count();
    assert!((reached..=last).contains(&done), "{reached} steps were done, the history has {done}: {records:#?}");
    assert!(now == version(done), "the project is not version {done}: {:?}", now.keys());
    assert!(!records.iter().any(|record| record.action == Action::Outside), "unexplained changes: {records:#?}");
    assert!(!folder.join("project/.agent-changeset").exists(), "staging files are left");
    for record in &records {
        for change in &record.changes {
            store.history_diff(&record.id, &change.path).unwrap_or_else(|e| panic!("no diff of {}: {e}", change.path));
        }
    }
    // The task still works.
    let task = store.get("t").unwrap();
    task.capture().unwrap_or_else(|e| panic!("the task cannot be captured: {e}"));
    let next = store.begin("next").unwrap();
    assert!(files::read(next.root()) == now);
}

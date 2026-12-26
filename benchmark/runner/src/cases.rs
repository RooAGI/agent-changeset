//! Merges cases of the form `<case>/{base,project,task}/` and, if someone
//! resolved them, `<case>/resolved/`. Prints one line of JSON for each.
//!
//! For every case:
//! - the merge must equal plain git's, file for file and conflict for conflict;
//! - the copies of conflicting versions must be the ones that went in;
//! - no line that one side added may be missing from the result;
//! - the resolution must land exactly, and undo must restore the project.

use crate::files::{self, File, Tree};
use agent_changeset::{Change, LandOptions, Landing, Merge, Merged, Store, StoreOptions, Undo};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

pub fn run(folder: &Path, jobs: usize) {
    let mut names: Vec<PathBuf> = std::fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("project").is_dir() || path.join("task").is_dir())
        .collect();
    names.sort();
    let next = AtomicUsize::new(0);
    std::panic::set_hook(Box::new(|_| {}));
    std::thread::scope(|scope| {
        for _ in 0..jobs.max(1) {
            scope.spawn(|| {
                while let Some(case) = names.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let name = case.file_name().unwrap().to_string_lossy();
                    let mut result = catch_unwind(AssertUnwindSafe(|| check(case))).unwrap_or_else(|panic| {
                        let text = panic.downcast_ref::<String>().cloned();
                        let text = text.or_else(|| panic.downcast_ref::<&str>().map(|text| text.to_string()));
                        json!({ "failed": text.unwrap_or_else(|| "a panic".into()) })
                    });
                    result["case"] = json!(name);
                    println!("{result}");
                }
            });
        }
    });
}

fn git(repo: &Path, work: &Path, args: &[&str]) -> (i32, String) {
    let output = Command::new("git")
        .arg("--git-dir")
        .arg(repo)
        .arg("--work-tree")
        .arg(work)
        .args(["-c", "core.autocrlf=false", "-c", "core.excludesFile=", "-c", "core.attributesFile="])
        .args(["-c", "core.fsync=none", "-c", "core.precomposeUnicode=false", "-c", "gc.auto=0"])
        .args(["-c", "user.name=b", "-c", "user.email=b@localhost", "-c", "commit.gpgSign=false"])
        .args(["-c", "merge.conflictStyle=merge", "-c", "merge.directoryRenames=conflict", "-c", "merge.renames=true"])
        .args(args)
        .output()
        .unwrap();
    let code = output.status.code().unwrap();
    assert!(code < 2, "git {args:?}: {}", String::from_utf8_lossy(&output.stderr));
    (code, String::from_utf8(output.stdout).unwrap())
}

fn tree_id(repo: &Path, work: &Path) -> String {
    git(repo, work, &["read-tree", "--empty"]);
    // The staging area must hold what is there, whatever ignore files say.
    git(repo, work, &["add", "-A", "-f", "--", ".", ":(exclude).agent-changeset"]);
    git(repo, work, &["write-tree"]).1.trim().to_string()
}

/// What plain git makes of the merge: its tree, and the conflicting paths.
fn plain_git(repo: &Path, case: &Path, empty: &Path) -> (String, BTreeSet<String>) {
    git(repo, empty, &["init", "-q", "--template="]);
    std::fs::create_dir_all(repo.join("info")).unwrap();
    std::fs::write(repo.join("info/attributes"), "* !merge -text -filter -ident\n").unwrap();
    let commit = |side: &str, parent: Option<&str>| {
        let folder = case.join(side);
        let tree = tree_id(repo, if folder.is_dir() { &folder } else { empty });
        let mut args = vec!["commit-tree", &tree, "-m", side];
        args.extend(parent.iter().flat_map(|parent| ["-p", parent]));
        git(repo, empty, &args).1.trim().to_string()
    };
    let base = commit("base", None);
    for side in ["project", "task"] {
        let id = commit(side, Some(&base));
        // The names appear in conflict markers.
        git(repo, empty, &["update-ref", &format!("refs/cs/case/{side}"), &id]);
    }
    let merge = |renames: &str| {
        let sides = ["cs/case/project", "cs/case/task"];
        git(repo, empty, &[&["-c", renames, "merge-tree", "--write-tree", "-z", "--messages"][..], &sides].concat()).1
    };
    let mut out = merge("merge.directoryRenames=conflict");
    // git's own bug: it lost a file. The library then merges like this too.
    if out.split('\0').any(|field| field.starts_with("000000 ")) {
        out = merge("merge.directoryRenames=false");
    }
    let mut fields = out.split('\0');
    let tree = fields.next().unwrap().trim().to_string();
    let mut paths = BTreeSet::new();
    for field in fields.by_ref().take_while(|field| !field.is_empty()) {
        paths.insert(field.split_once('\t').unwrap().1.to_string());
    }
    while let Some(count) = fields.next().and_then(|count| count.trim().parse().ok()) {
        let named: Vec<&str> = fields.by_ref().take(count).collect();
        if fields.next().unwrap().starts_with("CONFLICT") {
            paths.extend(named.into_iter().map(String::from));
        }
        fields.next();
    }
    (tree, paths)
}

fn bytes(file: Option<&File>) -> Option<&[u8]> {
    match file {
        Some(File::Bytes(bytes) | File::Executable(bytes)) => Some(bytes),
        _ => None,
    }
}

fn lines(bytes: &[u8]) -> BTreeSet<&[u8]> {
    // Line endings aside: a last line may gain one.
    bytes.split(|byte| *byte == b'\n').map(|line| line.strip_suffix(b"\r").unwrap_or(line)).collect()
}

/// Lines one side added that are nowhere in the result.
fn lost(base: &Tree, side: &Tree, result: &Tree, copies: &[Vec<u8>]) -> Vec<String> {
    let mut everywhere: BTreeSet<&[u8]> = BTreeSet::new();
    everywhere.extend(result.values().filter_map(|file| bytes(Some(file))).flat_map(lines));
    everywhere.extend(copies.iter().flat_map(|copy| lines(copy)));
    let old: BTreeSet<&[u8]> = base.values().filter_map(|file| bytes(Some(file))).flat_map(lines).collect();
    side.iter()
        .filter(|(path, file)| base.get(*path) != Some(file))
        .filter(|(_, file)| {
            bytes(Some(file)).is_some_and(|bytes| {
                lines(bytes).iter().any(|line| !old.contains(line) && !everywhere.contains(line))
            })
        })
        .map(|(path, _)| path.clone())
        .collect()
}

fn without_markers(text: &[u8]) -> Vec<u8> {
    text.split_inclusive(|byte| *byte == b'\n')
        .filter(|line| {
            let line = line.strip_suffix(b"\n").unwrap_or(line);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            !(line.starts_with(b"<<<<<<< cs/") || line.starts_with(b">>>>>>> cs/") || line == b"=======")
        })
        .collect::<Vec<_>>()
        .concat()
}

fn approve(changes: &[Change]) -> LandOptions {
    LandOptions { approved: changes.iter().map(|change| change.path.clone()).collect(), ..Default::default() }
}

fn clean(merge: Merge) -> Merged {
    match merge {
        Merge::Clean(merged) => merged,
        Merge::Conflicts(conflicts) => panic!("conflicts after resolving: {conflicts:?}"),
    }
}

fn check(case: &Path) -> Value {
    let temp = tempfile::tempdir().unwrap();
    let (project, empty) = (temp.path().join("project"), temp.path().join("empty"));
    std::fs::create_dir_all(&empty).unwrap();
    let [base, ours, theirs] = ["base", "project", "task"].map(|side| files::read(&case.join(side)));
    let resolved = case.join("resolved").is_dir().then(|| files::read(&case.join("resolved")));
    files::write(&project, &base);

    let mut options = StoreOptions::new(&project, temp.path().join("data"));
    options.default_excludes = false;
    let store = Store::open(options).unwrap();
    let task = store.begin("case").unwrap();
    assert!(files::read(task.root()) == base, "the copy differs from the project");
    files::write(task.root(), &theirs);
    files::write(&project, &ours);
    let merge = task.merge().unwrap();
    assert!(files::read(&project) == ours, "the merge changed the project");

    let repo = temp.path().join("plain.git");
    let (tree, paths) = plain_git(&repo, case, &empty);
    let result = files::read(task.root());
    assert!(tree_id(&repo, task.root()) == tree, "the merge differs from plain git's");

    let conflicts = match &merge {
        Merge::Clean(_) => Vec::new(),
        Merge::Conflicts(conflicts) => conflicts.clone(),
    };
    let found: BTreeSet<String> = conflicts.iter().map(|conflict| conflict.path.clone()).collect();
    assert!(found == paths, "conflicts {found:?} differ from plain git's {paths:?}");
    let mut kinds: HashMap<String, usize> = HashMap::new();
    let mut copies = Vec::new();
    let known: BTreeSet<&[u8]> = [&base, &ours, &theirs]
        .into_iter()
        .flat_map(|side| side.values())
        .filter_map(|file| bytes(Some(file)))
        .flat_map(lines)
        .collect();
    for conflict in &conflicts {
        for kind in &conflict.kinds {
            *kinds.entry(kind.clone()).or_default() += 1;
        }
        for (copy, side) in [(&conflict.base, &base), (&conflict.project, &ours), (&conflict.task, &theirs)] {
            let Some(copy) = copy else { continue };
            let copy = std::fs::read(task.root().join(copy)).unwrap();
            let same = |file: &File| match file {
                File::Bytes(bytes) | File::Executable(bytes) => *bytes == copy,
                File::Link(target) => target.as_bytes() == copy,
            };
            // Where a file was renamed, git's version of one side can already
            // hold the other side's changes. Every line must still be someone's.
            // Markers inside such a version are longer than usual.
            let marker = |line: &[u8]| [b"<<<<<<<", b"=======", b">>>>>>>"].iter().any(|mark| line.starts_with(*mark));
            let fine = side.values().any(same) || lines(&copy).iter().all(|line| marker(line) || known.contains(line));
            assert!(fine, "a copy of {} is wrong", conflict.path);
            copies.push(copy);
        }
    }
    for (name, side) in [("project", &ours), ("task", &theirs)] {
        let lost = lost(&base, side, &result, &copies);
        assert!(lost.is_empty(), "lines added by the {name} are lost: {lost:?}");
    }

    // Files git merged without asking, but not the way the developers did.
    let mut different = 0;
    let mut same = 0;
    if let Some(resolved) = &resolved {
        for (path, file) in resolved.iter().filter(|(path, _)| !found.contains(*path)) {
            if result.get(path) == Some(file) { same += 1 } else { different += 1 }
        }
    }
    let mut wanted = resolved.unwrap_or_else(|| result.clone());
    for conflict in conflicts.iter().filter(|conflict| conflict.markers) {
        if let Some(File::Bytes(text) | File::Executable(text)) = wanted.get_mut(&conflict.path) {
            *text = without_markers(text);
        }
    }
    if !conflicts.is_empty() {
        assert!(task.merge().is_err(), "merging went on with open conflicts");
        files::write(task.root(), &wanted);
        let left = task.resolve(&found.iter().cloned().collect::<Vec<_>>()).unwrap();
        assert!(left.is_empty());
    } else {
        files::write(task.root(), &wanted);
    }
    let merged = clean(task.merge().unwrap());
    let landing = task.land(&merged, approve(&merged.changes)).unwrap();
    assert!(matches!(landing, Landing::Landed(_)), "it did not land: {landing:?}");
    assert!(files::read(&project) == wanted, "what landed differs from the resolution");
    assert!(matches!(task.undo().unwrap(), Undo::Undone(_)), "it could not be undone");
    assert!(files::read(&project) == ours, "undo did not restore the project");
    json!({
        "files": theirs.len().max(ours.len()),
        "conflicts": found.len(),
        "kinds": kinds,
        "merged_like_developers": same,
        "merged_unlike_developers": different,
    })
}

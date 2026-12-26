//! Checks that every platform gives the same answer.
//!
//! Each case and each random run is reduced to a few lines of text, which must
//! equal `tests/conformance.txt` on every system, for projects with and without
//! git. After a deliberate change of behavior, rewrite the file and review the
//! difference:
//!
//! ```text
//! cargo test --test conformance rewrite -- --ignored
//! ```
mod common;

use agent_changeset::*;
use common::*;
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

type Files = BTreeMap<String, Vec<u8>>;

struct Case {
    name: &'static str,
    base: Vec<(&'static str, Vec<u8>)>,
    task: fn(&Path),
    project: fn(&Path),
}

fn put(root: &Path, path: &str, bytes: impl AsRef<[u8]>) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn del(root: &Path, path: &str) {
    fs::remove_file(root.join(path)).unwrap();
    // git does not record empty folders, so a task cannot rely on them.
    let mut folder = Path::new(path).parent();
    while let Some(path) = folder.filter(|path| !path.as_os_str().is_empty()) {
        if fs::remove_dir(root.join(path)).is_err() {
            break;
        }
        folder = path.parent();
    }
}

fn mv(root: &Path, from: &str, to: &str) {
    fs::create_dir_all(root.join(to).parent().unwrap()).unwrap();
    fs::rename(root.join(from), root.join(to)).unwrap();
}

fn edit(root: &Path, path: &str, from: &str, to: &str) {
    let text = read(root, path);
    assert!(text.contains(from), "{path} has no {from:?}");
    fs::write(root.join(path), text.replace(from, to)).unwrap();
}

fn lines(name: &str) -> Vec<u8> {
    (1..=20).map(|n| format!("{name} line {n:02}\n")).collect::<String>().into()
}

fn cases() -> Vec<Case> {
    let nothing: fn(&Path) = |_| {};
    let text = |name| vec![(name, lines(name))];
    let case = |name, base, task, project| Case { name, base, task, project };
    vec![
        case("no changes", text("a"), nothing, nothing),
        case("empty project", vec![], |r| put(r, "a", "x"), nothing),
        case("all files deleted", text("d/a"), |r| del(r, "d/a"), nothing),
        case("only the project changed", text("a"), nothing, |r| put(r, "b", "x")),
        case("different files", text("a"), |r| put(r, "t", "t"), |r| put(r, "p", "p")),
        case("distant lines of one file", text("a"), |r| edit(r, "a", "line 01", "T"), |r| edit(r, "a", "line 20", "P")),
        case("adjacent lines", text("a"), |r| edit(r, "a", "line 10", "T"), |r| edit(r, "a", "line 11", "P")),
        case("same line", text("a"), |r| edit(r, "a", "line 10", "T"), |r| edit(r, "a", "line 10", "P")),
        case("same change on both sides", text("a"), |r| edit(r, "a", "line 10", "S"), |r| edit(r, "a", "line 10", "S")),
        case("both add the same file", vec![], |r| put(r, "n", "same"), |r| put(r, "n", "same")),
        case("both add different files", vec![], |r| put(r, "n", "t\n"), |r| put(r, "n", "p\n")),
        case("both delete", text("a"), |r| del(r, "a"), |r| del(r, "a")),
        case("task deletes, project edits", text("a"), |r| del(r, "a"), |r| edit(r, "a", "line 10", "P")),
        case("task edits, project deletes", text("a"), |r| edit(r, "a", "line 10", "T"), |r| del(r, "a")),
        case("task renames, project edits", text("a"), |r| mv(r, "a", "b"), |r| edit(r, "a", "line 10", "P")),
        case("task edits, project renames", text("a"), |r| edit(r, "a", "line 10", "T"), |r| mv(r, "a", "b")),
        case("both rename the same way", text("a"), |r| mv(r, "a", "b"), |r| mv(r, "a", "b")),
        case("both rename differently", text("a"), |r| mv(r, "a", "t"), |r| mv(r, "a", "p")),
        case("two files renamed to one name", vec![("a", lines("a")), ("b", lines("b"))], |r| mv(r, "a", "c"), |r| mv(r, "b", "c")),
        case("folder renamed, file added to it", vec![("d/a", lines("a")), ("d/b", lines("b"))],
            |r| { mv(r, "d/a", "e/a"); mv(r, "d/b", "e/b"); }, |r| put(r, "d/new", "n")),
        case("names swapped", vec![("a", lines("a")), ("b", lines("b"))],
            |r| { mv(r, "a", "x"); mv(r, "b", "a"); mv(r, "x", "b"); }, nothing),
        case("file becomes folder", text("a"), |r| { del(r, "a"); put(r, "a/in", "x"); }, nothing),
        case("folder becomes file", vec![("d/a", lines("a")), ("d/e/b", lines("b"))],
            |r| { del(r, "d/a"); del(r, "d/e/b"); put(r, "d", "x"); }, nothing),
        case("file against folder", vec![], |r| put(r, "n", "file"), |r| put(r, "n/in", "folder")),
        case("empty file filled and emptied", vec![("e", vec![]), ("f", b"x".to_vec())], |r| { put(r, "e", "x"); put(r, "f", ""); }, nothing),
        case("no newline at the end", vec![("a", b"one\ntwo".to_vec())], |r| put(r, "a", "one\ntwo\n"), |r| put(r, "a", "ONE\ntwo")),
        case("CRLF lines", vec![("a", b"1\r\n2\r\n3\r\n4\r\n5\r\n".to_vec())], |r| put(r, "a", "T\r\n2\r\n3\r\n4\r\n5\r\n"), |r| put(r, "a", "1\r\n2\r\n3\r\n4\r\nP\r\n")),
        case("line endings changed by one side", vec![("a", b"1\n2\n3\n".to_vec())], |r| put(r, "a", "1\r\n2\r\n3\r\n"), |r| put(r, "a", "1\nP\n3\n")),
        case("binary changed by one side", vec![("b", b"\0\xff\x01".to_vec())], |r| put(r, "b", b"\0\xfe\r\n\x02"), nothing),
        case("binary changed by both", vec![("b", b"\0base".to_vec())], |r| put(r, "b", b"\0task"), |r| put(r, "b", b"\0project")),
        case("text that is not UTF-8", vec![("l", b"caf\xe9\n2\n3\n4\n5\n".to_vec())], |r| put(r, "l", b"CAF\xc9\n2\n3\n4\n5\n"), |r| put(r, "l", b"caf\xe9\n2\n3\n4\nF\xdcNF\n")),
        case("byte order mark", vec![("a", b"\xef\xbb\xbfone\n2\n3\n4\n".to_vec())], |r| edit(r, "a", "4", "T"), nothing),
        case("text that looks like markers", vec![("m", b"<<<<<<< x\n=======\n>>>>>>> y\n".to_vec())], |r| put(r, "m", "<<<<<<< x\n=======\nmore\n>>>>>>> y\n"), nothing),
        case("one very long line", vec![("a", vec![b'x'; 300_000])], |r| put(r, "a", vec![b'y'; 300_001]), nothing),
        case("a large file", vec![("big", (0..3_000_000u32).map(|n| (n % 251) as u8).collect())], |r| put(r, "big2", vec![7; 2_000_000]), |r| put(r, "p", "p")),
        case("unusual names", vec![(" lead", lines("s")), ("-dash", lines("d")), ("#hash", lines("h")), ("!bang", lines("b")),
                ("[a-z]", lines("r")), ("%41", lines("p")), ("it's $HOME `x`", lines("q")), ("é/ü/日本語.txt", lines("u")), ("👩‍👩‍👧.txt", lines("e"))],
            |r| for name in [" lead", "-dash", "#hash", "!bang", "[a-z]", "%41", "it's $HOME `x`", "é/ü/日本語.txt", "👩‍👩‍👧.txt"] { edit(r, name, "line 01", "T") },
            |r| for name in [" lead", "-dash", "#hash", "!bang", "[a-z]", "%41", "it's $HOME `x`", "é/ü/日本語.txt", "👩‍👩‍👧.txt"] { edit(r, name, "line 20", "P") }),
        case("a decomposed accent", vec![("cafe\u{301}.txt", lines("c"))], |r| edit(r, "cafe\u{301}.txt", "line 01", "T"), nothing),
        case("deep folders and a long name", vec![], |r| { put(r, "a/b/c/d/e/f/g/h/i/j/k/l/m/n/o/p", "x"); put(r, &"n".repeat(150), "y"); }, nothing),
        case("many files in one folder", vec![], |r| for n in 0..300 { put(r, &format!("m/{n}"), format!("{n}")) }, nothing),
        case("ignore rules change", vec![(".gitignore", b"*.tmp\n".to_vec()), ("a", lines("a"))],
            |r| { put(r, ".gitignore", "*.out\n"); put(r, "x.tmp", "t"); put(r, "x.out", "o"); }, |r| put(r, "p.tmp", "p")),
        case("nested and negated ignore rules", vec![(".gitignore", b"*.log\n/top\nd/*\n!d/keep\n".to_vec()), ("s/.gitignore", b"!see.log\n".to_vec())],
            |r| for path in ["a.log", "s/a.log", "s/see.log", "top", "s/top", "d/drop", "d/keep"] { put(r, path, path) }, nothing),
        case("ignored folder next to files", vec![(".gitignore", b"out/\n".to_vec())], |r| { put(r, "out/x", "x"); put(r, "s/out/y", "y"); put(r, "s/outer", "z"); }, nothing),
        case("a dot file and a trailing dot folder", vec![], |r| { put(r, ".hidden", "h"); put(r, ".d/x", "x"); }, nothing),
    ]
}

fn files(root: &Path) -> Files {
    fn walk(root: &Path, folder: &Path, found: &mut Files) {
        for entry in fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_str().unwrap().replace('\\', "/");
            if name == ".git" || name == ".agent-changeset" {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, found);
            } else {
                found.insert(name, fs::read(&path).unwrap());
            }
        }
    }
    let mut found = Files::new();
    walk(root, root, &mut found);
    found
}

fn digest(files: &Files) -> String {
    use sha2::Digest;
    let mut hasher = sha2::Sha256::new();
    for (path, bytes) in files {
        hasher.update(format!("{}\0{path}\0{}\0", path.len(), bytes.len()));
        hasher.update(bytes);
    }
    format!("{} files {}", files.len(), hasher.finalize().iter().take(8).map(|b| format!("{b:02x}")).collect::<String>())
}

/// Merges and lands, resolving conflicts by a fixed rule. Checks on the way
/// that nothing is lost, and describes what happened.
fn run(store: &Store, id: &str, project: &Path, task_edit: impl Fn(&Path), project_edit: impl Fn(&Path)) -> String {
    let approve = |merged: &Merged| LandOptions {
        approved: merged.changes.iter().map(|change| change.path.clone()).collect(),
        ..Default::default()
    };
    let task = store.begin(id).unwrap();
    let base = files(project);
    assert_eq!(files(task.root()), base, "{id}: the copy is exact");
    task_edit(task.root());
    project_edit(project);
    let ours = files(project);
    let theirs = files(task.root());
    let mut report = String::new();
    let merged = match task.merge().unwrap() {
        Merge::Clean(merged) => merged,
        Merge::Conflicts(conflicts) => {
            assert_eq!(files(project), ours, "{id}: merging leaves the project alone");
            for conflict in &conflicts {
                let mark = if conflict.markers { " with markers" } else { "" };
                // Labels contain the changeset id; git may add them to names.
                let path = conflict.path.replace(&format!("cs_{id}_"), "cs_ID_");
                writeln!(report, "  conflict \"{path}\": {}{mark}", conflict.kinds.join(", ")).unwrap();
                for (copy, side) in [(&conflict.project, &ours), (&conflict.task, &theirs), (&conflict.base, &base)] {
                    if let Some(copy) = copy {
                        let bytes = fs::read(task.root().join(copy)).unwrap();
                        assert!(side.values().any(|v| *v == bytes) || conflict.markers || !bytes.is_empty(), "{id}: {path}");
                    }
                }
            }
            for conflict in &conflicts {
                if conflict.markers {
                    let text = fs::read(task.root().join(&conflict.path)).unwrap();
                    let kept: Vec<&[u8]> = text
                        .split_inclusive(|byte| *byte == b'\n')
                        .filter(|line| ![&b"<<<<<<< cs/"[..], b">>>>>>> cs/", b"=======\n", b"=======\r\n"].iter().any(|m| line.starts_with(m)))
                        .collect();
                    fs::write(task.root().join(&conflict.path), kept.concat()).unwrap();
                }
            }
            let paths: Vec<String> = conflicts.into_iter().map(|conflict| conflict.path).collect();
            assert!(task.resolve(&paths).unwrap().is_empty());
            clean(task.merge().unwrap())
        }
    };
    let result = files(task.root());
    landed(task.land(&merged, approve(&merged)).unwrap());
    let after = files(project);
    for (path, bytes) in &result {
        if after.contains_key(path) {
            assert_eq!(after.get(path), Some(bytes), "{id}: {path} landed as merged");
        }
    }
    writeln!(report, "  {}", digest(&after)).unwrap();
    for change in &merged.changes {
        if merged.changes.len() <= 12 {
            let path = change.path.replace(&format!("cs_{id}_"), "cs_ID_");
            writeln!(report, "  {:?} \"{path}\"", change.kind).unwrap();
        }
    }
    assert!(matches!(task.undo().unwrap(), Undo::Undone(_)));
    assert_eq!(files(project), ours, "{id}: undo is exact");
    let again = clean(task.merge().unwrap());
    landed(task.land(&again, approve(&again)).unwrap());
    assert_eq!(files(project), after, "{id}: landing again gives the same");
    task.discard().unwrap();
    report
}

fn run_cases(with_git: bool) -> String {
    let mut report = String::new();
    for (index, case) in cases().into_iter().enumerate() {
        let fixture = if with_git { Fixture::git(&[]) } else { Fixture::new(&[]) };
        for (path, bytes) in &case.base {
            put(&fixture.project, path, bytes);
        }
        if with_git {
            git(&fixture.project, &["add", "-A"]);
            git(&fixture.project, &["commit", "-q", "--allow-empty", "-m", "base"]);
        }
        writeln!(report, "{}", case.name).unwrap();
        report += &run(&fixture.store(), &format!("c{index}"), &fixture.project, case.task, case.project);
    }
    report
}

/// A small generator with the same results everywhere.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % limit as u64) as usize
    }
}

/// Changes a few files; `side` makes its lines unlike the other side's.
fn scramble(root: &Path, random: &mut Random, side: &str) {
    const NAMES: [&str; 10] = ["a", "b", "c d", "é", "x/1", "x/2", "x/y/3", "z/1", "z/2", "w"];
    for _ in 0..1 + random.below(5) {
        let name = NAMES[random.below(NAMES.len())];
        let path = root.join(name);
        match random.below(6) {
            0 if path.is_file() => del(root, name),
            _ if path.is_file() => {
                let text = read(root, name);
                let mut lines: Vec<&str> = text.split_inclusive('\n').collect();
                let new = format!("{side} {}\n", random.below(1_000_000));
                let at = random.below(lines.len() + 1);
                match random.below(3) {
                    0 if at < lines.len() => lines[at] = &new,
                    1 if at < lines.len() => drop(lines.remove(at)),
                    _ => lines.insert(at, &new),
                }
                fs::write(path, lines.concat()).unwrap();
            }
            _ => {
                let text: String = (0..12).map(|n| format!("{side} {n} {}\n", random.below(1_000_000))).collect();
                put(root, name, text);
            }
        }
    }
}

fn run_random(with_git: bool) -> String {
    const ROUNDS: u64 = 40;
    let mut report = String::new();
    let fixture = if with_git { Fixture::git(&[]) } else { Fixture::new(&[]) };
    let store = fixture.store();
    for seed in 0..ROUNDS {
        // Each round starts from the project the last one left.
        writeln!(report, "random {seed}").unwrap();
        report += &run(
            &store,
            &format!("r{seed}"),
            &fixture.project,
            |root| scramble(root, &mut Random(seed * 2), "task"),
            |root| scramble(root, &mut Random(seed * 2 + 1), "project"),
        );
    }
    report
}

fn expected() -> String {
    include_str!("conformance.txt").replace("\r\n", "\n")
}

#[track_caller]
fn compare(found: &str, title: &str) {
    let all = expected();
    let wanted = all.split("== ").find_map(|part| part.strip_prefix(title)).expect("a section").trim();
    for (number, (found, wanted)) in found.trim().lines().zip(wanted.lines()).enumerate() {
        assert_eq!(found, wanted, "line {number} of {title}");
    }
    assert_eq!(found.trim().lines().count(), wanted.lines().count());
}

#[test]
fn cases_without_git() {
    compare(&run_cases(false), "cases");
}

#[test]
fn cases_with_git() {
    compare(&run_cases(true), "cases");
}

#[test]
fn random_without_git() {
    compare(&run_random(false), "random");
}

#[test]
fn random_with_git() {
    compare(&run_random(true), "random");
}

#[test]
#[ignore = "rewrites conformance.txt"]
fn rewrite() {
    let text = format!("== cases\n{}\n== random\n{}", run_cases(false), run_random(false));
    fs::write(Path::new(file!()).with_extension("txt"), text).unwrap();
}

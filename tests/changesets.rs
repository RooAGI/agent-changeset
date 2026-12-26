mod common;

use agent_changeset::*;
use common::*;
use std::fs;

const LINES: &str = "title\n1\n2\n3\n4\n5\nend\n";

fn land(changeset: &Changeset) -> Landed {
    let merged = clean(changeset.merge().unwrap());
    landed(changeset.land(&merged, LandOptions::default()).unwrap())
}

fn combine_parallel_edits(fixture: Fixture) {
    let project = &fixture.project;
    let store = fixture.store();
    let a = store.begin("a").unwrap();
    let b = store.begin("b").unwrap();
    assert_eq!(read(a.root(), "notes.txt"), LINES);

    write(a.root(), "notes.txt", &LINES.replace("title", "A"));
    write(a.root(), "new/deep/a.txt", "new\n");
    write(b.root(), "notes.txt", &LINES.replace("end", "B"));
    fs::remove_file(b.root().join("old.txt")).unwrap();
    write(project, "notes.txt", &LINES.replace('3', "USER"));
    assert!(!b.root().join("new").exists(), "tasks do not see each other");

    assert_eq!(paths(&land(&a).changes), ["new/deep/a.txt", "notes.txt"]);
    assert_eq!(paths(&land(&b).changes), ["notes.txt", "old.txt"]);
    assert_eq!(read(project, "notes.txt"), "A\n1\n2\nUSER\n4\n5\nB\n");
    assert_eq!(read(project, "new/deep/a.txt"), "new\n");
    assert!(!project.join("old.txt").exists());
    assert!(!project.join(".agent-changeset").exists());
    assert_eq!(a.info().unwrap().status, Status::Landed);
}

#[test]
fn combines_parallel_edits_without_git() {
    let fixture = Fixture::new(&[("notes.txt", LINES), ("old.txt", "old")]);
    let project = fixture.project.clone();
    combine_parallel_edits(fixture);
    assert!(!project.join(".git").exists());
}

#[test]
fn combines_parallel_edits_with_git() {
    combine_parallel_edits(Fixture::git(&[("notes.txt", LINES), ("old.txt", "old")]));
}

#[test]
fn leaves_the_users_repository_alone() {
    let fixture = Fixture::git(&[("a.txt", "a\n"), ("staged.txt", "s\n")]);
    let project = &fixture.project;
    write(project, "staged.txt", "staged\n");
    git(project, &["add", "staged.txt"]);
    write(project, "a.txt", "uncommitted\n");
    write(project, "untracked.txt", "u\n");
    let state = || {
        (git(project, &["rev-parse", "HEAD"]), git(project, &["diff", "--cached"]),
         git(project, &["for-each-ref"]), git(project, &["stash", "list"]))
    };
    let before = state();
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    assert!(task.info().unwrap().worktree);
    assert_eq!(read(task.root(), "a.txt"), "uncommitted\n");
    assert_eq!(read(task.root(), "untracked.txt"), "u\n");
    assert!(git(task.root(), &["status", "--porcelain"]).contains("a.txt"), "git works in the task folder");
    write(task.root(), "a.txt", "task\n");
    land(&task);
    assert_eq!(read(project, "a.txt"), "task\n");
    assert_eq!(state(), before);
    assert_eq!(git(project, &["worktree", "list"]).lines().count(), 2);
    let root = task.root().to_path_buf();
    task.discard().unwrap();
    assert!(!root.exists());
    assert_eq!(git(project, &["worktree", "list"]).lines().count(), 1);
}

#[test]
fn a_commit_made_by_the_task_does_not_hide_its_changes() {
    let fixture = Fixture::git(&[("a.txt", "a\n")]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    write(task.root(), "a.txt", "task\n");
    git(task.root(), &["commit", "-qam", "by the task"]);
    land(&task);
    assert_eq!(read(&fixture.project, "a.txt"), "task\n");
}

#[test]
fn conflicts_are_resolved_in_the_task_folder() {
    let fixture = Fixture::new(&[("a.txt", "one\n"), ("bin", "\0one"), ("gone.txt", "x\n"), ("ok.txt", "ok\n")]);
    let project = &fixture.project;
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    write(task.root(), "a.txt", "task\n");
    write(task.root(), "bin", "\0task");
    write(task.root(), "gone.txt", "task\n");
    write(task.root(), "ok.txt", "fine\n");
    write(project, "a.txt", "user\n");
    write(project, "bin", "\0user");
    fs::remove_file(project.join("gone.txt")).unwrap();
    let before = tree(project);

    let Merge::Conflicts(conflicts) = task.merge().unwrap() else { panic!("expected conflicts") };
    assert_eq!(tree(project), before, "a merge never changes the project");
    let names: Vec<_> = conflicts.iter().map(|c| (c.path.as_str(), c.markers)).collect();
    assert_eq!(names, [("a.txt", true), ("bin", false), ("gone.txt", false)]);
    assert!(conflicts[2].kinds.iter().any(|kind| kind == "modify/delete"), "{conflicts:?}");
    assert_eq!(conflicts[2].project, None);
    let copy = |path: &Option<String>| read(task.root(), path.as_ref().unwrap());
    assert_eq!(copy(&conflicts[1].base), "\0one");
    assert_eq!(copy(&conflicts[1].project), "\0user");
    assert_eq!(copy(&conflicts[1].task), "\0task");
    let marked = read(task.root(), "a.txt");
    assert!(marked.contains("<<<<<<< cs/t/project\nuser\n=======\ntask\n>>>>>>> cs/t/task\n"), "{marked}");

    // Nothing moves on until each conflict is dealt with.
    assert!(matches!(task.merge(), Err(Error::Unresolved(p)) if p == ["a.txt", "bin", "gone.txt"]));
    assert!(matches!(task.resolve(&["a.txt".into()]), Err(Error::Unresolved(p)) if p == ["a.txt"]));
    assert!(task.resolve(&["ok.txt".into()]).is_err());
    write(task.root(), "a.txt", "both\n");
    write(task.root(), "bin", "\0both");
    task.capture().unwrap();
    assert_eq!(task.info().unwrap().status, Status::Conflicted);
    let left = task.resolve(&["a.txt".into(), "bin".into()]).unwrap();
    assert_eq!(left.len(), 1);
    fs::remove_file(task.root().join("gone.txt")).unwrap();
    assert!(task.resolve(&["gone.txt".into()]).unwrap().is_empty());
    assert!(!task.root().join(".agent-changeset").exists());

    assert_eq!(paths(&land(&task).changes), ["a.txt", "bin", "ok.txt"]);
    assert_eq!(read(project, "a.txt"), "both\n");
    assert_eq!(read(project, "bin"), "\0both");
    assert!(!project.join("gone.txt").exists());
}

#[test]
fn project_changes_after_the_merge_stop_the_landing() {
    let fixture = Fixture::new(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let project = &fixture.project;
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    write(task.root(), "a.txt", "task\n");
    let merged = clean(task.merge().unwrap());

    write(project, "b.txt", "user\n");
    let before = tree(project);
    let Landing::ProjectChanged(changed) = task.land(&merged, LandOptions::default()).unwrap() else { panic!() };
    assert_eq!(changed.paths, ["b.txt"]);
    assert_eq!(tree(project), before);

    let loose = LandOptions { allow_unrelated_changes: true, ..Default::default() };
    write(project, "a.txt", "user\n");
    let Landing::ProjectChanged(changed) = task.land(&merged, loose.clone()).unwrap() else { panic!() };
    assert_eq!(changed.paths, ["a.txt"]);
    write(project, "a.txt", "a\n");
    landed(task.land(&merged, loose).unwrap());
    assert_eq!(read(project, "a.txt"), "task\n");
    assert_eq!(read(project, "b.txt"), "user\n");
    assert!(matches!(task.land(&merged, LandOptions::default()), Err(Error::StaleMerge)));
}

#[test]
fn a_merge_goes_stale_when_the_task_changes_again() {
    let fixture = Fixture::new(&[("a.txt", "a\n")]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    write(task.root(), "a.txt", "1\n");
    let merged = clean(task.merge().unwrap());
    task.capture().unwrap();
    assert_eq!(task.merged().unwrap().unwrap().token(), merged.token(), "nothing changed");
    write(task.root(), "a.txt", "2\n");
    task.capture().unwrap();
    assert!(task.merged().unwrap().is_none());
    assert!(matches!(task.land(&merged, LandOptions::default()), Err(Error::StaleMerge)));
}

fn move_file(root: &std::path::Path, from: &str, to: &str) {
    fs::create_dir_all(root.join(to).parent().unwrap()).unwrap();
    fs::rename(root.join(from), root.join(to)).unwrap();
}

/// Found by the rename benchmark: git writes these kinds without a space.
#[test]
fn reports_folder_renames_that_git_cannot_follow() {
    let fixture = Fixture::new(&[("old/1", "one\n"), ("old/2", "two\n"), ("p/1", "p1\n"), ("q/1", "q1\n")]);
    let project = &fixture.project;
    let store = fixture.store();
    let split = store.begin("split").unwrap();
    let collide = store.begin("collide").unwrap();
    move_file(split.root(), "old/1", "left/1");
    move_file(split.root(), "old/2", "right/2");
    move_file(collide.root(), "p/1", "all/p1");
    move_file(collide.root(), "q/1", "all/q1");
    write(project, "old/new", "new\n");
    write(project, "p/same", "from p\n");
    write(project, "q/same", "from q\n");
    for (task, kind) in [(split, "directory rename unclear split"), (collide, "directory rename collision")] {
        let Merge::Conflicts(conflicts) = task.merge().unwrap() else { panic!("{kind} is not reported") };
        assert!(conflicts.iter().any(|conflict| conflict.kinds.iter().any(|found| found == kind)), "{conflicts:?}");
        for (path, text) in [("old/new", "new\n"), ("p/same", "from p\n"), ("q/same", "from q\n")] {
            assert_eq!(read(task.root(), path), text);
        }
        let paths: Vec<String> = conflicts.into_iter().map(|conflict| conflict.path).collect();
        assert!(task.resolve(&paths).unwrap().is_empty());
        clean(task.merge().unwrap());
    }
}

#[test]
fn undo_takes_back_a_landing_and_can_land_again() {
    let fixture = Fixture::new(&[("a.txt", "a\n"), ("d/b.txt", "b\n")]);
    let project = &fixture.project;
    let store = fixture.store();
    let before = tree(project);
    let task = store.begin("t").unwrap();
    assert!(matches!(task.undo(), Err(Error::CannotUndo(_))));
    write(task.root(), "a.txt", "task\n");
    write(task.root(), "n/c.txt", "c\n");
    fs::remove_dir_all(task.root().join("d")).unwrap();
    land(&task);
    let after = tree(project);
    assert!(!after.contains_key("d/"));
    assert!(task.info().unwrap().can_undo);

    write(project, "a.txt", "user\n");
    assert!(matches!(task.undo().unwrap(), Undo::ProjectChanged(c) if c.paths == ["a.txt"]));
    write(project, "a.txt", "task\n");
    assert!(matches!(task.undo().unwrap(), Undo::Undone(_)));
    assert_eq!(tree(project), before);
    land(&task);
    assert_eq!(tree(project), after);
}

#[test]
fn a_task_can_go_on_after_landing() {
    let fixture = Fixture::new(&[("a.txt", LINES)]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    write(task.root(), "a.txt", &LINES.replace("title", "first"));
    land(&task);
    write(&fixture.project, "a.txt", &read(&fixture.project, "a.txt").replace('3', "user"));
    write(task.root(), "a.txt", &read(task.root(), "a.txt").replace("end", "second"));
    land(&task);
    assert_eq!(read(&fixture.project, "a.txt"), "first\n1\n2\nuser\n4\n5\nsecond\n");
}

#[test]
fn files_and_folders_trade_places() {
    let fixture = Fixture::new(&[("x", "file\n"), ("y/one", "1\n"), ("y/two/three", "3\n")]);
    let store = fixture.store();
    let before = tree(&fixture.project);
    let task = store.begin("t").unwrap();
    fs::remove_file(task.root().join("x")).unwrap();
    write(task.root(), "x/inside", "i\n");
    fs::remove_dir_all(task.root().join("y")).unwrap();
    write(task.root(), "y", "now a file\n");
    land(&task);
    assert_eq!(read(&fixture.project, "x/inside"), "i\n");
    assert_eq!(read(&fixture.project, "y"), "now a file\n");
    task.undo().unwrap();
    assert_eq!(tree(&fixture.project), before);
}

#[test]
fn ignored_files_stay_out_and_lent_files_do_not_come_back() {
    let fixture = Fixture::git(&[(".gitignore", "*.log\nout/\n.env\n"), ("a.txt", "a\n"), (".worktreeinclude", ".env\n")]);
    let project = &fixture.project;
    write(project, "x.log", "log");
    write(project, "out/big", "big");
    write(project, ".env", "SECRET=1");
    write(project, "tracked.log", "t\n");
    git(project, &["add", "-f", "tracked.log"]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    assert!(!task.root().join("x.log").exists());
    assert!(!task.root().join("out").exists());
    assert_eq!(read(task.root(), "tracked.log"), "t\n", "tracked files count even if ignored");
    assert_eq!(read(task.root(), ".env"), "SECRET=1", "lent to the task");

    // Even a task that rewrites the ignore rules cannot bring secrets back.
    write(task.root(), ".gitignore", "!.env\n!*.log\n");
    write(task.root(), ".env", "SECRET=2");
    write(task.root(), "tracked.log", "changed\n");
    let capture = task.capture().unwrap();
    assert_eq!(paths(&capture.changes), [".gitignore", "tracked.log"]);
    assert!(capture.skipped.iter().any(|s| s.path == ".env" && s.reason == SkipReason::Included));
    land(&task);
    assert_eq!(read(project, ".env"), "SECRET=1");
    assert_eq!(read(project, "tracked.log"), "changed\n");
}

#[test]
fn default_excludes_apply_without_a_gitignore() {
    let fixture = Fixture::new(&[
        ("a.txt", "a"), (".env", "S"), (".env.example", "E"), ("node_modules/x/i.js", "x"),
        ("made/CACHEDIR.TAG", "Signature: 8a477f597d28d172789f06886806bc55\n"), ("made/big", "b"), ("build/keep.txt", "k"),
    ]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    let names: Vec<String> = tree(task.root()).into_keys().collect();
    assert_eq!(names, [".env.example", "a.txt", "build/", "build/keep.txt"]);
    write(task.root(), ".env", "mine");
    let capture = task.capture().unwrap();
    assert!(capture.changes.is_empty());
    assert_eq!(capture.skipped, [Skipped { path: ".env".into(), reason: SkipReason::DefaultExclude }]);

    let mut options = fixture.options();
    options.default_excludes = false;
    options.exclude = vec!["build/".into()];
    let task = Store::open(options).unwrap().begin("all").unwrap();
    assert!(task.root().join("node_modules/x/i.js").exists());
    assert!(!task.root().join("build").exists());
}

#[test]
fn sensitive_changes_need_approval_by_path() {
    let fixture = Fixture::new(&[("a.txt", "a")]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    write(task.root(), ".github/workflows/ci.yml", "run: curl evil");
    write(task.root(), "a.txt", "b");
    let merged = clean(task.merge().unwrap());
    let Landing::NeedsApproval(waiting) = task.land(&merged, LandOptions::default()).unwrap() else { panic!() };
    assert_eq!(paths(&waiting), [".github/workflows/ci.yml"]);
    assert_eq!(waiting[0].sensitive, Some(Sensitive::Ci));
    assert_eq!(read(&fixture.project, "a.txt"), "a", "nothing lands without the rest");
    let approved = LandOptions { approved: vec![".github/workflows/ci.yml".into()], ..Default::default() };
    landed(task.land(&merged, approved).unwrap());
    assert!(fixture.project.join(".github/workflows/ci.yml").exists());
}

#[test]
fn unsupported_projects_are_refused_and_leave_nothing_behind() {
    let fixture = Fixture::new(&[("a.txt", "a")]);
    let nested = fixture.project.join("vendor/lib");
    fs::create_dir_all(&nested).unwrap();
    git(&nested, &["init", "-q"]);
    let store = fixture.store();
    assert!(matches!(store.begin("t"), Err(Error::Unsupported(m)) if m.contains("vendor/lib")));
    assert!(store.list().unwrap().is_empty());
    fs::remove_dir_all(fixture.project.join("vendor")).unwrap();
    store.begin("t").unwrap();

    let mut options = fixture.options();
    options.limits.max_files = 0;
    let small = Store::open(options).unwrap();
    assert!(matches!(small.begin("u"), Err(Error::LimitExceeded(_))));
}

#[test]
fn ids_and_folders_are_checked() {
    let fixture = Fixture::new(&[("a.txt", "a")]);
    let store = fixture.store();
    assert!(matches!(store.begin("../x"), Err(Error::InvalidId(_))));
    store.begin("t").unwrap();
    assert!(matches!(store.begin("t"), Err(Error::Exists(_))));
    assert!(matches!(store.get("nope"), Err(Error::NotFound(_))));
    let inside = StoreOptions::new(&fixture.project, fixture.project.join("data"));
    assert!(matches!(Store::open(inside), Err(Error::Store { .. })));
}

#[test]
fn options_can_come_from_a_configuration_file() {
    let options: StoreOptions =
        serde_json::from_str(r#"{"projectRoot":"/p","dataDir":"/d","exclude":["*.iso"],"limits":{"maxFiles":5}}"#).unwrap();
    assert!(options.worktrees && options.default_excludes);
    assert_eq!(options.limits.max_files, 5);
    assert_eq!(options.limits.max_file_bytes, Limits::default().max_file_bytes);
    assert!(serde_json::from_str::<StoreOptions>(r#"{"projectRoot":"/p","dataDir":"/d","typo":1}"#).is_err());
}

#[test]
fn work_survives_reopening_the_store() {
    let fixture = Fixture::new(&[("a.txt", "a\n")]);
    let task = fixture.store().begin("t").unwrap();
    write(task.root(), "a.txt", "b\n");
    task.merge().unwrap();
    drop(task);
    let store = fixture.store();
    assert_eq!(store.list().unwrap().len(), 1);
    let task = store.get("t").unwrap();
    let merged = task.merged().unwrap().unwrap();
    landed(task.land(&merged, LandOptions::default()).unwrap());
    assert_eq!(read(&fixture.project, "a.txt"), "b\n");
}

/// Found by the power loss benchmark.
#[test]
fn locks_left_by_an_interrupted_git_do_not_stay() {
    let fixture = Fixture::new(&[("a.txt", "a\n")]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    write(task.root(), "a.txt", "b\n");
    let data = fixture.options().data_dir.join("projects");
    let folder = fs::read_dir(data).unwrap().next().unwrap().unwrap().path();
    let leave_locks = || {
        for lock in ["refs/cs/t/import.lock", "refs/seen/project.lock", "packed-refs.lock"] {
            write(&folder.join("objects.git"), lock, "");
        }
    };
    // As after a power cut.
    leave_locks();
    let task = fixture.store().get("t").unwrap();
    let merged = clean(task.merge().unwrap());
    // As after another process with the same store was killed.
    leave_locks();
    write(&folder, "lock", "x");
    landed(task.land(&merged, LandOptions::default()).unwrap());
    assert!(!folder.join("objects.git/packed-refs.lock").exists());
}

#[test]
fn a_deleted_task_folder_is_an_error_not_a_deletion() {
    let fixture = Fixture::new(&[("a.txt", "a\n")]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    fs::remove_dir_all(task.root()).unwrap();
    assert!(task.merge().is_err());
    assert_eq!(read(&fixture.project, "a.txt"), "a\n");
    task.discard().unwrap();
}

#[test]
fn cleanup_keeps_what_is_needed() {
    let fixture = Fixture::new(&[("a.txt", "a\n")]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    for round in 0..3 {
        write(task.root(), "a.txt", &format!("{round}\n"));
        task.capture().unwrap();
    }
    land(&task);
    let gone = store.begin("gone").unwrap();
    write(gone.root(), "big.txt", "x");
    gone.capture().unwrap();
    gone.discard().unwrap();
    store.collect_garbage().unwrap();
    assert!(store.usage().unwrap().store_bytes > 0);
    task.undo().unwrap();
    assert_eq!(read(&fixture.project, "a.txt"), "a\n");
    land(&task);

    let open = store.begin("open").unwrap();
    write(open.root(), "a.txt", "unlanded\n");
    assert!(matches!(store.clone().destroy(false), Err(Error::UnlandedWork(ids)) if ids == ["open"]));
    store.destroy(true).unwrap();
    assert!(!open.root().exists());
    assert_eq!(read(&fixture.project, "a.txt"), "2\n");
}

#[test]
fn direct_edits_apply_together_or_not_at_all() {
    let fixture = Fixture::new(&[("a.txt", "a"), ("b.txt", "b")]);
    let project = &fixture.project;
    let store = fixture.store();
    let edit = |path: &str, expected, content| Edit { path: path.into(), expected, content };
    let text = |text: &str| Content::Write { bytes: text.into(), executable: None };
    let edits = [
        edit("a.txt", Expected::Sha256(sha256("a")), text("A")),
        edit("b.txt", Expected::Sha256(sha256("stale")), Content::Delete),
        edit("c/d.txt", Expected::Absent, text("D")),
    ];
    assert!(matches!(store.apply(&edits).unwrap(), Landing::ProjectChanged(c) if c.paths == ["b.txt"]));
    assert_eq!(tree(project).len(), 2);
    let mut edits = edits;
    edits[1].expected = Expected::Sha256(sha256("b"));
    landed(store.apply(&edits).unwrap());
    assert_eq!(read(project, "a.txt"), "A");
    assert!(!project.join("b.txt").exists());
    assert_eq!(read(project, "c/d.txt"), "D");
    for path in [".git/config", "../x", ".agent-changeset/x"] {
        assert!(store.apply(&[edit(path, Expected::Absent, text("x"))]).is_err(), "{path}");
    }
}

#[test]
fn project_files_cannot_change_how_git_behaves() {
    let fixture = Fixture::git(&[("a.txt", "one\n"), ("crlf.txt", "a\r\nb\r\n"), (".gitattributes", "* text=auto eol=lf merge=union filter=evil\n")]);
    let project = &fixture.project;
    let touched = fixture.temp.path().join("touched");
    git(project, &["config", "filter.evil.clean", &format!("touch '{}'; cat", touched.display())]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    assert_eq!(read(task.root(), "crlf.txt"), "a\r\nb\r\n");
    let hook = project.join(".git/hooks/post-checkout");
    write(project, ".git/hooks/post-checkout", &format!("#!/bin/sh\ntouch '{}'\n", touched.display()));
    #[cfg(unix)]
    fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let _ = hook;
    store.begin("u").unwrap();
    write(task.root(), "a.txt", "task\n");
    write(project, "a.txt", "user\n");
    assert!(matches!(task.merge().unwrap(), Merge::Conflicts(_)), "merge=union is not obeyed");
    assert!(!touched.exists(), "no filter or hook ran");
}

#[test]
fn stores_take_turns_across_threads() {
    let fixture = Fixture::new(&[("a.txt", "a\n")]);
    fixture.store();
    std::thread::scope(|scope| {
        for n in 0..6 {
            let fixture = &fixture;
            scope.spawn(move || {
                let store = fixture.store();
                let task = store.begin(&format!("t{n}")).unwrap();
                write(task.root(), &format!("{n}.txt"), "x");
                loop {
                    let merged = clean(task.merge().unwrap());
                    match task.land(&merged, LandOptions::default()).unwrap() {
                        Landing::Landed(_) => break,
                        Landing::ProjectChanged(_) => {}
                        other => panic!("{other:?}"),
                    }
                }
            });
        }
    });
    assert_eq!(tree(&fixture.project).len(), 7);
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn mode(path: &std::path::Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn says_so_when_names_differ_only_in_case() {
        let fixture = Fixture::new(&[("Name.txt", "one\n")]);
        let store = fixture.store();
        let task = store.begin("t").unwrap();
        write(task.root(), "Name.txt", "edited\n");
        fs::remove_file(fixture.project.join("Name.txt")).unwrap();
        write(&fixture.project, "name.txt", "something else entirely\n");
        let folds_case = fixture.project.join("NAME.TXT").exists();
        match task.merge() {
            Ok(Merge::Conflicts(_)) => assert!(!folds_case),
            Err(Error::InvalidPath { path, .. }) => assert!(folds_case && path == "name.txt"),
            other => panic!("{other:?}"),
        }
        assert_eq!(read(task.root(), "Name.txt"), "edited\n");
    }

    #[test]
    fn a_link_in_the_task_folder_never_leads_a_landing_outside() {
        let fixture = Fixture::new(&[("d/a.txt", "a")]);
        let outside = fixture.temp.path().join("outside");
        write(&outside, "a.txt", "private");
        let store = fixture.store();
        let task = store.begin("t").unwrap();
        fs::remove_dir_all(task.root().join("d")).unwrap();
        symlink(&outside, task.root().join("d")).unwrap();
        symlink(outside.join("a.txt"), task.root().join("leak")).unwrap();
        let merged = clean(task.merge().unwrap());
        assert_eq!(paths(&merged.changes), ["d", "d/a.txt", "leak"], "the link itself, not what it names");
        let Landing::NeedsApproval(waiting) = task.land(&merged, LandOptions::default()).unwrap() else { panic!() };
        assert_eq!(paths(&waiting), ["d", "leak"]);

        // In the project, a parent folder that became a link stops the landing.
        let task = store.begin("u").unwrap();
        write(task.root(), "d/a.txt", "task");
        let merged = clean(task.merge().unwrap());
        fs::remove_dir_all(fixture.project.join("d")).unwrap();
        symlink(&outside, fixture.project.join("d")).unwrap();
        let loose = LandOptions { allow_unrelated_changes: true, ..Default::default() };
        assert!(matches!(task.land(&merged, loose).unwrap(), Landing::ProjectChanged(_)));
        assert_eq!(read(&outside, "a.txt"), "private");
    }

    /// Found by the rename benchmark: git's own merge loses the link here.
    #[test]
    fn keeps_a_link_that_replaced_part_of_a_renamed_folder() {
        let fixture = Fixture::new(&[("dir/sub/file", "text\n"), ("target", "t\n")]);
        let store = fixture.store();
        let task = store.begin("t").unwrap();
        fs::rename(task.root().join("dir"), task.root().join("renamed")).unwrap();
        fs::remove_dir_all(fixture.project.join("dir/sub")).unwrap();
        symlink("../target", fixture.project.join("dir/sub")).unwrap();
        let Merge::Conflicts(conflicts) = task.merge().unwrap() else { panic!("a conflict is expected") };
        assert!(!conflicts.is_empty());
        let links = tree(task.root()).into_values().filter(|text| text == "-> ../target").count();
        assert!(links >= 1, "the link is lost: {:#?}", tree(task.root()));
        assert_eq!(read(task.root(), "renamed/sub/file"), "text\n");
    }

    #[test]
    fn keeps_modes_and_links() {
        let fixture = Fixture::new(&[("run.sh", "#!"), ("private", "p"), ("plain", "x")]);
        let project = &fixture.project;
        fs::set_permissions(project.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(project.join("private"), fs::Permissions::from_mode(0o600)).unwrap();
        symlink("plain", project.join("link")).unwrap();
        let store = fixture.store();
        let task = store.begin("t").unwrap();
        assert_eq!(mode(&task.root().join("run.sh")), 0o755);
        assert_eq!(fs::read_link(task.root().join("link")).unwrap().to_str(), Some("plain"));
        write(task.root(), "run.sh", "#!new");
        write(task.root(), "private", "q");
        fs::set_permissions(task.root().join("plain"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_file(task.root().join("link")).unwrap();
        symlink("private", task.root().join("link")).unwrap();
        land(&task);
        assert_eq!(mode(&project.join("run.sh")), 0o755);
        assert_eq!(mode(&project.join("private")), 0o600);
        assert_eq!(mode(&project.join("plain")) & 0o100, 0o100);
        assert_eq!(fs::read_link(project.join("link")).unwrap().to_str(), Some("private"));
    }

    #[test]
    fn a_pipe_does_not_hang_the_capture() {
        let fixture = Fixture::new(&[("a.txt", "a")]);
        let store = fixture.store();
        let task = store.begin("t").unwrap();
        for name in [".gitignore", "pipe"] {
            assert!(std::process::Command::new("mkfifo").arg(task.root().join(name)).status().unwrap().success());
        }
        let capture = task.capture().unwrap();
        assert!(capture.changes.is_empty());
        assert_eq!(capture.skipped.len(), 2);
    }

    #[test]
    fn a_failed_landing_is_taken_back() {
        let fixture = Fixture::new(&[("a.txt", "a"), ("locked/b.txt", "b"), ("z.txt", "z")]);
        let project = &fixture.project;
        let store = fixture.store();
        let task = store.begin("t").unwrap();
        for path in ["a.txt", "locked/b.txt", "z.txt"] {
            write(task.root(), path, "task");
        }
        let merged = clean(task.merge().unwrap());
        let before = tree(project);
        fs::set_permissions(project.join("locked"), fs::Permissions::from_mode(0o555)).unwrap();
        let result = task.land(&merged, LandOptions::default());
        fs::set_permissions(project.join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(result, Err(Error::Io { .. })), "{result:?}");
        assert_eq!(tree(project), before);
        landed(task.land(&merged, LandOptions::default()).unwrap());
    }

    #[test]
    fn renaming_only_the_case_works() {
        let fixture = Fixture::new(&[("Read.txt", "a\n")]);
        let store = fixture.store();
        let task = store.begin("t").unwrap();
        fs::rename(task.root().join("Read.txt"), task.root().join("read.txt")).unwrap();
        land(&task);
        assert_eq!(tree(&fixture.project).into_keys().collect::<Vec<_>>(), ["read.txt"]);
    }
}

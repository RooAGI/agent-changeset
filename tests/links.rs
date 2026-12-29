//! Folders a task shares with the project. Whatever happens in or to a task,
//! the project's folder must stay as it was.
mod common;

use agent_changeset::*;
use common::*;
use std::fs;
use std::path::Path;

const IGNORE: &str = "node_modules/\n";
const FILES: &[(&str, &str)] = &[
    (".gitignore", IGNORE),
    ("a.txt", "a\n"),
    ("web/b.txt", "b\n"),
    ("node_modules/pkg/index.js", "pkg\n"),
    ("web/node_modules/dep/index.js", "dep\n"),
];
const LINKS: &[&str; 2] = &["node_modules", "web/node_modules"];

fn store(fixture: &Fixture, link: &[&str]) -> Store {
    let mut options = fixture.options();
    options.link = link.iter().map(|path| path.to_string()).collect();
    Store::open(options).unwrap()
}

fn refused(fixture: &Fixture, link: &str) -> String {
    let store = store(fixture, &[link]);
    let error = store.begin("t").err().unwrap_or_else(|| panic!("{link} was linked"));
    assert_eq!(error.code(), "cannot_link", "{error}");
    assert_eq!(json::error_paths(&error), Some(&[link.to_string()][..]));
    assert!(store.list().unwrap().is_empty());
    let left = |folder: &str| tree(&fixture.temp.path().join("data").join(folder)).into_keys().filter(|p| p.contains("/t")).count();
    assert_eq!(left("workspaces"), 0, "nothing is left behind");
    error.to_string()
}

/// Removes a link, not what it leads to.
fn unlink(link: &Path) {
    if cfg!(windows) { fs::remove_dir(link) } else { fs::remove_file(link) }.unwrap();
}

fn is_link(root: &Path, path: &str) -> bool {
    fs::symlink_metadata(root.join(path)).is_ok_and(|meta| meta.is_symlink())
}

fn land(task: &Changeset) -> Vec<String> {
    let merged = clean(task.merge().unwrap());
    paths(&landed(task.land(&merged, LandOptions::default()).unwrap()).changes).iter().map(|p| p.to_string()).collect()
}

#[test]
fn a_task_uses_the_projects_folders_and_lands_only_its_work() {
    for fixture in [Fixture::new(FILES), Fixture::git(FILES)] {
        let before = tree(&fixture.project.join("node_modules"));
        let store = store(&fixture, &["node_modules", "web/node_modules", "api/node_modules"]);
        let task = store.begin("t").unwrap();
        for path in LINKS {
            assert!(is_link(task.root(), path));
            let real = |root: &Path| root.join(path).canonicalize().unwrap();
            assert_eq!(real(task.root()), real(&fixture.project));
        }
        assert_eq!(read(task.root(), "node_modules/pkg/index.js"), "pkg\n");
        let info = task.info().unwrap();
        assert_eq!(info.linked, LINKS);
        assert_eq!(info.missing, ["api/node_modules"]);

        let capture = task.capture().unwrap();
        assert!(capture.changes.is_empty(), "{:?}", capture.changes);
        let mut skipped: Vec<_> = capture.skipped.iter().map(|s| (s.path.as_str(), s.reason)).collect();
        skipped.sort_by_key(|(path, _)| *path);
        assert_eq!(skipped, LINKS.iter().map(|path| (*path, SkipReason::Linked)).collect::<Vec<_>>());

        write(task.root(), "a.txt", "task\n");
        assert_eq!(land(&task), ["a.txt"]);
        assert!(task.undo().is_ok());
        task.discard().unwrap();
        assert_eq!(tree(&fixture.project.join("node_modules")), before);
        assert!(!is_link(&fixture.project, "node_modules"));
    }
}

#[test]
fn whatever_a_task_puts_at_a_linked_path_stays_there() {
    type Act = fn(&Path);
    let replace: Act = |root| {
        unlink(&root.join("node_modules"));
        write(root, "node_modules/own.js", "own\n");
    };
    let delete: Act = |root| unlink(&root.join("node_modules"));
    let file: Act = |root| {
        unlink(&root.join("node_modules"));
        write(root, "node_modules", "a file\n");
    };
    let elsewhere: Act = |root| {
        unlink(&root.join("node_modules"));
        link_folder(&std::env::temp_dir(), &root.join("node_modules"));
    };
    for act in [replace, delete, file, elsewhere] {
        let fixture = Fixture::git(FILES);
        let before = tree(&fixture.project.join("node_modules"));
        let store = store(&fixture, LINKS);
        let task = store.begin("t").unwrap();
        act(task.root());
        write(task.root(), ".gitignore", "!node_modules\n!node_modules/**\n");
        write(task.root(), "a.txt", "task\n");
        assert_eq!(paths(&task.capture().unwrap().changes), [".gitignore", "a.txt"]);
        assert_eq!(land(&task), [".gitignore", "a.txt"]);
        assert_eq!(tree(&fixture.project.join("node_modules")), before);
        task.discard().unwrap();
        assert_eq!(tree(&fixture.project.join("node_modules")), before);
    }
}

#[test]
fn the_project_may_start_to_track_a_linked_folder() {
    let fixture = Fixture::git(FILES);
    let store = store(&fixture, LINKS);
    let task = store.begin("t").unwrap();
    git(&fixture.project, &["add", "-f", "node_modules"]);
    write(task.root(), "a.txt", "task\n");
    assert_eq!(land(&task), ["a.txt"]);
    assert_eq!(read(&fixture.project, "node_modules/pkg/index.js"), "pkg\n");
    let outside = store.history(&HistoryQuery { action: Some(Action::Outside), ..Default::default() }).unwrap();
    assert!(outside.is_empty(), "{outside:?}");
    task.discard().unwrap();
    assert!(refused(&fixture, "node_modules").contains("git tracks"));
}

#[test]
fn refuses_what_would_hide_a_tasks_work() {
    let fixture = Fixture::git(FILES);
    write(&fixture.project, "src/new.rs", "n\n");
    assert!(refused(&fixture, "src").contains("not ignored"));
    assert!(refused(&fixture, "a.txt").contains("not a folder"));
    let project = &fixture.project;
    fs::write(project.join(".git/info/exclude"), "shared\n").unwrap();
    link_folder(&project.join("node_modules"), &project.join("shared"));
    assert!(refused(&fixture, "shared").contains("not a folder"));
}

#[test]
fn refuses_paths_that_make_no_sense() {
    let fixture = Fixture::git(FILES);
    for (link, code) in [
        (&["../x"][..], "invalid_path"),
        (&["/etc"], "invalid_path"),
        (&["node_modules/"], "invalid_path"),
        (&[".git"], "invalid_path"),
        (&["node_modules", "node_modules"], "invalid_options"),
        (&["node_modules/pkg", "node_modules"], "invalid_options"),
    ] {
        let mut options = fixture.options();
        options.link = link.iter().map(|path| path.to_string()).collect();
        let error = Store::open(options).err().unwrap_or_else(|| panic!("{link:?} was taken"));
        assert_eq!(error.code(), code, "{link:?}: {error}");
    }
}

#[test]
fn a_missing_folder_is_left_to_the_task() {
    let fixture = Fixture::git(&FILES[..3]);
    let store = store(&fixture, &["node_modules"]);
    let task = store.begin("t").unwrap();
    let info = task.info().unwrap();
    assert!(info.linked.is_empty());
    assert_eq!(info.missing, ["node_modules"]);
    write(task.root(), "node_modules/own.js", "own\n");
    write(task.root(), "a.txt", "task\n");
    assert_eq!(land(&task), ["a.txt"]);
    assert!(!fixture.project.join("node_modules").exists());
}

#[test]
fn included_files_in_a_linked_folder_are_not_copied() {
    let mut files = FILES.to_vec();
    files.extend([(".env", "KEY\n"), ("node_modules/pkg/.env", "PKG\n")]);
    let fixture = Fixture::new(&files);
    let mut options = fixture.options();
    options.link = vec!["node_modules".into()];
    options.include = vec![".env".into()];
    let task = Store::open(options).unwrap().begin("t").unwrap();
    assert!(is_link(task.root(), "node_modules"));
    assert_eq!(read(task.root(), ".env"), "KEY\n");
}

#[test]
fn linked_folders_do_not_count_toward_limits() {
    let fixture = Fixture::new(FILES);
    let mut options = fixture.options();
    options.link = LINKS.iter().map(|path| path.to_string()).collect();
    options.default_excludes = false;
    options.limits.max_files = 3;
    Store::open(options).unwrap().begin("t").unwrap();
}

#[test]
fn a_task_keeps_the_links_it_began_with() {
    let fixture = Fixture::git(FILES);
    let task = store(&fixture, LINKS).begin("t").unwrap();
    let root = task.root().to_path_buf();
    drop(task);
    let later = store(&fixture, &[]);
    let task = later.get("t").unwrap();
    write(&root, ".gitignore", "");
    assert_eq!(paths(&task.capture().unwrap().changes), [".gitignore"]);
    assert!(later.begin("u").unwrap().info().unwrap().linked.is_empty());
}

#[test]
fn destroy_leaves_the_projects_folder() {
    let fixture = Fixture::git(FILES);
    let before = tree(&fixture.project);
    let store = store(&fixture, LINKS);
    let task = store.begin("t").unwrap();
    // Deleting something read-only takes another way, which must not follow links.
    let locked = task.root().join("locked");
    fs::create_dir(&locked).unwrap();
    link_folder(&fixture.project.join("node_modules"), &locked.join("again"));
    write(&locked, "file", "");
    for path in [locked.join("file"), locked] {
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
    }
    let mode = || fs::metadata(fixture.project.join("node_modules")).unwrap().permissions();
    let mode_before = mode();
    store.destroy(true).unwrap();
    assert_eq!(tree(&fixture.project), before);
    assert_eq!(mode(), mode_before);
}

#[test]
fn older_versions_refuse_a_store_with_links_only() {
    let fixture = Fixture::git(FILES);
    let version = |id: &str| {
        let projects = fixture.temp.path().join("data/projects");
        let folder = fs::read_dir(projects).unwrap().next().unwrap().unwrap().path();
        let state = fs::read_to_string(folder.join("changesets").join(id).join("state.json")).unwrap();
        let state: serde_json::Value = serde_json::from_str(&state).unwrap();
        (state["version"].as_u64().unwrap(), state.get("linked").is_some())
    };
    store(&fixture, &[]).begin("plain").unwrap();
    store(&fixture, &["api/node_modules"]).begin("missing").unwrap();
    store(&fixture, LINKS).begin("linked").unwrap();
    assert_eq!(version("plain"), (1, false));
    assert_eq!(version("missing").0, 1);
    assert_eq!(version("linked"), (2, true));
}

/// These systems find the project's folder under either spelling.
#[cfg(any(windows, target_os = "macos"))]
#[test]
fn another_spelling_of_a_linked_path_is_the_same_path() {
    let fixture = Fixture::git(FILES);
    let before = tree(&fixture.project.join("node_modules"));
    let task = store(&fixture, LINKS).begin("t").unwrap();
    let root = task.root();
    unlink(&root.join("node_modules"));
    write(root, "Node_Modules/pkg/index.js", "changed\n");
    write(root, "Node_Modules/own.js", "own\n");
    write(root, ".gitignore", "!*\n");
    assert_eq!(paths(&task.capture().unwrap().changes), [".gitignore"]);
    assert_eq!(land(&task), [".gitignore"]);
    assert_eq!(tree(&fixture.project.join("node_modules")), before);
}

/// Tasks with other links see other parts of the project. That is not an edit.
#[test]
fn tasks_with_different_links_do_not_invent_history() {
    let fixture = Fixture::git(FILES);
    let linked = store(&fixture, LINKS).begin("linked").unwrap();
    let plain = store(&fixture, &[]);
    git(&fixture.project, &["add", "-f", "node_modules"]);
    let other = plain.begin("other").unwrap();
    for round in 0..2 {
        write(linked.root(), "a.txt", &format!("linked {round}\n"));
        land(&linked);
        clean(other.merge().unwrap());
    }
    let outside = plain.history(&HistoryQuery { action: Some(Action::Outside), ..Default::default() }).unwrap();
    let deleted: Vec<_> = outside.iter().flat_map(|r| &r.changes).filter(|c| c.kind == ChangeKind::Deleted).collect();
    assert!(deleted.is_empty(), "{deleted:?}");
    assert!(outside.len() <= 1, "{outside:#?}");
}

/// A project of packages that use each other, as npm, pnpm and Yarn set it up.
fn workspace() -> Fixture {
    let fixture = Fixture::git(&[
        (".gitignore", "node_modules/\nbuilt/\n"),
        ("packages/a/index.js", "project a\n"),
        ("packages/b/index.js", "project b\n"),
        ("built/c/index.js", "built c\n"),
        ("packages/a/node_modules/old/index.js", "old\n"),
        ("node_modules/react/index.js", "react\n"),
        ("node_modules/.package-lock.json", "{}\n"),
        ("node_modules/.bin/tool", "tool\n"),
        ("node_modules/@s/plain/index.js", "plain\n"),
        ("node_modules/.store/deep/index.js", "deep\n"),
    ]);
    let project = &fixture.project;
    for (link, target) in [
        ("node_modules/a", "packages/a"),
        ("node_modules/@s/b", "packages/b"),
        ("node_modules/c", "built/c"),
        ("node_modules/deep", "node_modules/.store/deep"),
    ] {
        link_inside(project, link, target);
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink("../a/index.js", project.join("node_modules/.bin/a")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("../packages/gone", project.join("node_modules/gone")).unwrap();
    fixture
}

#[test]
fn a_task_uses_its_own_version_of_the_projects_packages() {
    let fixture = workspace();
    let before = tree(&fixture.project);
    let store = store(&fixture, &["node_modules", "packages/a/node_modules"]);
    let task = store.begin("t").unwrap();
    let root = task.root();
    assert_eq!(task.info().unwrap().linked, ["node_modules", "packages/a/node_modules"]);
    write(root, "packages/a/index.js", "task a\n");
    write(root, "packages/b/index.js", "task b\n");
    for (path, text) in [
        ("node_modules/a/index.js", "task a\n"),
        ("node_modules/@s/b/index.js", "task b\n"),
        ("node_modules/a/node_modules/old/index.js", "old\n"),
        ("node_modules/@s/plain/index.js", "plain\n"),
        ("node_modules/react/index.js", "react\n"),
        ("node_modules/deep/index.js", "deep\n"),
        // The task has no copy of this one, because git ignores it.
        ("node_modules/c/index.js", "built c\n"),
        ("node_modules/.package-lock.json", "{}\n"),
        ("node_modules/.bin/tool", "tool\n"),
        #[cfg(unix)]
        ("node_modules/.bin/a", "task a\n"),
    ] {
        assert_eq!(read(root, path), text, "{path}");
    }
    // Dependencies are links, not copies; and a file is the task's own.
    assert!(is_link(root, "node_modules/react") && is_link(root, "node_modules/@s/plain"));
    write(root, "node_modules/.package-lock.json", "task\n");
    assert_eq!(tree(&fixture.project), before);

    write(root, "node_modules/new/index.js", "new\n");
    write(root, ".gitignore", "");
    assert_eq!(land(&task), [".gitignore", "packages/a/index.js", "packages/b/index.js"]);
    assert!(!fixture.project.join("node_modules/new").exists());
    task.discard().unwrap();
    assert_eq!(read(&fixture.project, "node_modules/react/index.js"), "react\n");
    assert_eq!(read(&fixture.project, "packages/a/index.js"), "task a\n");
}

#[test]
fn a_private_copy_is_the_tasks_own() {
    for fixture in [workspace(), Fixture::git(FILES)] {
        let project = &fixture.project;
        let packages = project.join("packages").exists();
        write(project, "node_modules/pkg/empty/x", "");
        fs::remove_file(project.join("node_modules/pkg/empty/x")).unwrap();
        write(project, "node_modules/pkg/run", "run\n");
        let neighbor = fixture.temp.path().join("neighbor");
        write(&neighbor, "n.js", "neighbor\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::{symlink, PermissionsExt};
            symlink("../../../neighbor", project.join("node_modules/pkg/out")).unwrap();
            symlink("nowhere", project.join("node_modules/pkg/broken")).unwrap();
            fs::set_permissions(project.join("node_modules/pkg/run"), fs::Permissions::from_mode(0o755)).unwrap();
            fs::set_permissions(project.join("node_modules/pkg/empty"), fs::Permissions::from_mode(0o555)).unwrap();
        }
        #[cfg(windows)]
        link_folder(&neighbor, &project.join("node_modules/pkg/out"));
        link_inside(project, "node_modules/pkg/source", "web");
        link_inside(project, "node_modules/pkg/beside", "node_modules/react");
        // By another name of the project's folder.
        let alias = fixture.temp.path().join("alias");
        link_folder(project, &alias);
        link_folder(&alias.join("node_modules/react"), &project.join("node_modules/pkg/alias"));
        let before = tree(project);

        let mut link = vec!["node_modules"];
        link.push(if packages { "packages/a/node_modules" } else { "web/node_modules" });
        let store = store(&fixture, &link);
        let task = store.begin("t").unwrap();
        let root = task.root();
        let folders = ["node_modules".to_string(), "node_modules".to_string()];
        task.make_private(&folders).unwrap();
        assert!(!is_link(root, "node_modules") && !is_link(root, "node_modules/pkg"));
        assert!(is_link(root, link[1]), "only what was asked for");
        assert!(!root.join(".agent-changeset").exists());
        assert!(root.join("node_modules/pkg/empty").is_dir());
        assert_eq!(read(root, "node_modules/pkg/run"), "run\n");
        assert_eq!(read(root, "node_modules/pkg/out/n.js"), "neighbor\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &str| fs::metadata(root.join(path)).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode("node_modules/pkg/run"), mode("node_modules/pkg/empty")), (0o755, 0o755));
            assert!(is_link(root, "node_modules/pkg/broken"));
        }
        if packages {
            write(root, "packages/a/index.js", "task a\n");
            assert_eq!(read(root, "node_modules/a/index.js"), "task a\n");
            write(root, "node_modules/react/index.js", "task react\n");
            assert_eq!(read(root, "node_modules/pkg/beside/index.js"), "task react\n");
            assert_eq!(read(root, "node_modules/pkg/alias/index.js"), "task react\n");
        } else {
            write(root, "web/b.txt", "task b\n");
            assert_eq!(read(root, "node_modules/pkg/source/b.txt"), "task b\n");
        }
        write(root, "node_modules/pkg/index.js", "installed\n");
        write(root, "node_modules/new/index.js", "new\n");
        assert_eq!(tree(project), before);

        // Again, and after the task removed something: nothing comes back.
        fs::remove_dir_all(root.join("node_modules/new")).unwrap();
        fs::remove_file(root.join("node_modules/pkg/run")).unwrap();
        let mine = tree(root);
        task.make_private(&folders[..1]).unwrap();
        assert_eq!(tree(root), mine);
        let changes = task.capture().unwrap().changes;
        assert!(changes.iter().all(|change| !change.path.contains("node_modules")), "{changes:?}");
        task.discard().unwrap();
        assert_eq!(tree(project), before);
    }
}

#[test]
fn copies_only_the_projects_folder() {
    let fixture = Fixture::git(FILES);
    let store = store(&fixture, LINKS);
    let task = store.begin("t").unwrap();
    let root = task.root();
    let secret = fixture.temp.path().join("secret");
    write(&secret, "key", "secret\n");
    unlink(&root.join("node_modules"));
    link_folder(&secret, &root.join("node_modules"));
    task.make_private(&["node_modules".into()]).unwrap();
    assert!(is_link(root, "node_modules"), "the task's own link is left alone");
    // Nothing there: the task gets a copy.
    unlink(&root.join("node_modules"));
    // The task cannot send the copy, or its removal, somewhere else.
    fs::create_dir_all(root.join(".agent-changeset")).unwrap();
    link_folder(&secret, &root.join(".agent-changeset/linked folders"));
    task.make_private(&["node_modules".into()]).unwrap();
    assert_eq!(read(root, "node_modules/pkg/index.js"), "pkg\n");
    assert_eq!(tree(&secret), [("key".to_string(), "secret\n".to_string())].into());

    for path in ["api/node_modules", "web", "../x", ""] {
        assert_eq!(task.make_private(&[path.into()]).unwrap_err().code(), "invalid_path", "{path:?}");
    }
}

#[test]
fn links_folders_that_appear_after_the_task_began() {
    let fixture = Fixture::git(&FILES[..3]);
    let project = &fixture.project;
    let folders = LINKS.map(String::from);
    let store = store(&fixture, &[]);
    let task = store.begin("t").unwrap();
    let root = task.root();
    task.link(&folders).unwrap();
    assert_eq!(task.info().unwrap().missing, folders);
    write(root, "a.txt", "task\n");
    write(root, "web/node_modules/own.js", "own\n");

    write(project, "node_modules/pkg/index.js", "pkg\n");
    write(project, "web/node_modules/dep/index.js", "dep\n");
    let before = tree(project);
    for _ in 0..2 {
        task.link(&folders).unwrap();
        let info = task.info().unwrap();
        assert_eq!((info.linked, info.missing), (vec![folders[0].clone()], vec![folders[1].clone()]));
        assert_eq!(read(root, "node_modules/pkg/index.js"), "pkg\n");
        assert_eq!(read(root, "web/node_modules/own.js"), "own\n", "what the task made stays");
    }
    assert!(is_link(root, "node_modules") && !root.join(".agent-changeset").exists());
    // A link the task deleted comes back.
    unlink(&root.join("node_modules"));
    task.link(&folders).unwrap();
    assert!(is_link(root, "node_modules"));

    write(root, "src/new.rs", "new\n");
    task.capture().unwrap();
    write(project, "src/mine.rs", "mine\n");
    for path in ["src", "a.txt"] {
        assert_eq!(task.link(&[path.into()]).unwrap_err().code(), "cannot_link", "{path}");
    }
    assert_eq!(task.link(&["node_modules/pkg".into()]).unwrap_err().code(), "invalid_options");
    fs::remove_dir_all(project.join("src")).unwrap();
    write(root, ".gitignore", "");
    fs::remove_file(root.join("web/node_modules/own.js")).unwrap();
    assert_eq!(tree(project), before);
    assert_eq!(land(&task), [".gitignore", "a.txt", "src/new.rs"]);
}

#[test]
fn build_output_gets_no_links() {
    let mut files = FILES.to_vec();
    files.push(("dist/app/node_modules/dep/index.js", "built\n"));
    files[0] = (".gitignore", "node_modules/\ndist/\n");
    let fixture = Fixture::git(&files);
    let store = store(&fixture, &["node_modules", "dist/app/node_modules"]);
    let task = store.begin("t").unwrap();
    let info = task.info().unwrap();
    assert_eq!((info.linked, info.missing), (vec!["node_modules".to_string()], vec!["dist/app/node_modules".to_string()]));
    assert!(!task.root().join("dist").exists());
}

/// Threads work on the same store, each through a store of its own, as processes would.
#[test]
fn work_on_the_same_task_waits_for_a_copy() {
    let fixture = Fixture::git(FILES);
    for n in 0..1_000 {
        write(&fixture.project, &format!("node_modules/p{}/{n}.js", n / 40), "x\n");
    }
    let task = store(&fixture, LINKS).begin("t").unwrap();
    let root = task.root().to_path_buf();
    std::thread::scope(|scope| {
        let copy = scope.spawn(|| task.make_private(&["node_modules".into()]).unwrap());
        while !root.join(".agent-changeset").exists() && !copy.is_finished() {
            std::thread::yield_now();
        }
        // Otherwise it would clear the unfinished copy away.
        let same = store(&fixture, LINKS).get("t").unwrap();
        assert!(same.capture().unwrap().changes.is_empty());
        assert!(!is_link(&root, "node_modules"));
        assert_eq!(read(&root, "node_modules/p24/999.js"), "x\n");
    });
    assert!(!root.join(".agent-changeset").exists());
}

#[test]
fn a_task_or_store_is_not_deleted_under_a_copy() {
    for whole_store in [false, true] {
        let fixture = Fixture::git(FILES);
        for n in 0..1_000 {
            write(&fixture.project, &format!("node_modules/p{}/{n}.js", n / 40), "x\n");
        }
        let before = tree(&fixture.project);
        let task = store(&fixture, LINKS).begin("t").unwrap();
        let root = task.root().to_path_buf();
        std::thread::scope(|scope| {
            let copy = scope.spawn(|| task.make_private(&["node_modules".into()]));
            while !root.join(".agent-changeset").exists() && !copy.is_finished() {
                std::thread::yield_now();
            }
            let store = store(&fixture, LINKS);
            if whole_store {
                store.destroy(true).unwrap();
            } else {
                store.get("t").unwrap().discard().unwrap();
            }
            copy.join().unwrap().unwrap();
        });
        assert!(!root.exists());
        assert_eq!(tree(&fixture.project), before);
    }
}

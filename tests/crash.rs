//! Stops each operation at every one of its steps, reopens the store, and
//! checks that nothing is half done and the work can be finished.
mod common;

use agent_changeset::failpoint::{arm, disarm, Action as Fail};
use agent_changeset::*;
use common::*;
use std::collections::BTreeMap;
use std::fs;

const FILES: &[(&str, &str)] =
    &[("a.txt", "a\n"), ("d/gone.txt", "g\n"), ("swap", "file\n"), ("z.txt", "z\n")];

fn fixture() -> Fixture {
    Fixture::new(FILES)
}

/// A replacement, a deletion, new files, and a file that becomes a folder.
fn work(task: &Changeset) {
    let root = task.root();
    write(root, "a.txt", "A\n");
    write(root, "n/e/w.txt", "w\n");
    let _ = fs::remove_dir_all(root.join("d"));
    if root.join("swap").is_file() {
        fs::remove_file(root.join("swap")).unwrap();
    }
    write(root, "swap/in.txt", "i\n");
    write(root, "z.txt", "Z\n");
}

fn result() -> BTreeMap<String, String> {
    [("a.txt", "A\n"), ("n/", ""), ("n/e/", ""), ("n/e/w.txt", "w\n"), ("swap/", ""), ("swap/in.txt", "i\n"), ("z.txt", "Z\n")]
        .map(|(path, text)| (path.to_string(), text.to_string()))
        .into()
}

fn land_all(task: &Changeset) {
    let merged = match task.merged().unwrap() {
        Some(merged) => merged,
        None => clean(task.merge().unwrap()),
    };
    landed(task.land(&merged, LandOptions::default()).unwrap());
}

/// Runs `act` stopped at step 0, 1, 2, ... until it completes, on a fresh
/// fixture each time, with `check` after each stop.
fn at_every_step<T>(
    prepare: impl Fn(&Fixture) -> T,
    act: impl Fn(&Fixture, T) -> Result<()>,
    check: impl Fn(&Fixture, usize),
) {
    for step in 0.. {
        assert!(step < 2_000, "the operation never completes");
        let fixture = fixture();
        let prepared = prepare(&fixture);
        arm(step, Fail::Stop);
        let outcome = act(&fixture, prepared);
        disarm();
        match outcome {
            Ok(()) => {
                assert!(step > 3, "only {step} steps: are failpoints missing?");
                return;
            }
            Err(Error::Stopped) => check(&fixture, step),
            Err(e) => panic!("step {step}: {e}"),
        }
    }
}

fn ready_to_land(fixture: &Fixture) -> (Changeset, Merged) {
    let task = fixture.store().begin("t").unwrap();
    work(&task);
    let merged = clean(task.merge().unwrap());
    (task, merged)
}

#[test]
fn begin() {
    at_every_step(
        |_| (),
        |fixture, ()| fixture.store_result()?.begin("t").map(drop),
        |fixture, step| {
            let store = fixture.store();
            let task = match store.get("t") {
                Ok(task) => task,
                Err(Error::NotFound(_)) => store.begin("t").unwrap_or_else(|e| panic!("step {step}: {e}")),
                Err(e) => panic!("step {step}: {e}"),
            };
            work(&task);
            land_all(&task);
            assert_eq!(tree(&fixture.project), result());
        },
    );
}

#[test]
fn merge() {
    at_every_step(
        |fixture| {
            let task = fixture.store().begin("t").unwrap();
            work(&task);
            write(&fixture.project, "user/u.txt", "u\n");
            write(&fixture.project, "more.txt", "m\n");
            task
        },
        |_, task| task.merge().map(drop),
        |fixture, step| {
            let store = fixture.store();
            let task = store.get("t").unwrap();
            land_all(&task);
            let mut wanted = result();
            wanted.extend([("user/", ""), ("user/u.txt", "u\n"), ("more.txt", "m\n")].map(|(p, t)| (p.into(), t.into())));
            assert_eq!(tree(&fixture.project), wanted, "step {step}");
            assert_eq!(tree(task.root()), wanted, "step {step}");
        },
    );
}

#[test]
fn merge_with_conflicts() {
    at_every_step(
        |fixture| {
            let task = fixture.store().begin("t").unwrap();
            work(&task);
            write(&fixture.project, "a.txt", "user\n");
            task
        },
        |_, task| task.merge().map(drop),
        |fixture, step| {
            let task = fixture.store().get("t").unwrap();
            if task.info().unwrap().status != Status::Conflicted {
                assert!(matches!(task.merge().unwrap(), Merge::Conflicts(_)), "step {step}");
            }
            let conflicts = task.info().unwrap().conflicts;
            assert_eq!(read(task.root(), conflicts[0].task.as_ref().unwrap()), "A\n", "step {step}");
            assert!(read(task.root(), "a.txt").contains("<<<<<<<"), "step {step}");
            write(task.root(), "a.txt", "A\n");
            task.resolve(&["a.txt".into()]).unwrap();
            land_all(&task);
            assert_eq!(tree(&fixture.project), result(), "step {step}");
        },
    );
}

#[test]
fn land() {
    at_every_step(
        ready_to_land,
        |_, (task, merged)| task.land(&merged, LandOptions::default()).map(|landing| drop(landed(landing))),
        |fixture, step| {
            let store = fixture.store();
            let task = store.get("t").unwrap();
            let now = tree(&fixture.project);
            // One record per landing, whichever way it went.
            let records = store.history(&HistoryQuery::default()).unwrap();
            let landings = records.iter().filter(|record| record.action == Action::Landed).count();
            assert_eq!(landings, usize::from(now == result()), "step {step}: {records:#?}");
            assert!(records.iter().all(|record| record.action != Action::Outside), "step {step}: {records:#?}");
            // Whole, and the store agrees with the folder.
            if task.info().unwrap().status == Status::Landed {
                assert_eq!(now, result(), "step {step}");
                assert!(matches!(task.undo().unwrap(), Undo::Undone(_)));
            }
            assert_eq!(tree(&fixture.project), tree(&self::fixture().project), "step {step}");
            land_all(&task);
            assert_eq!(tree(&fixture.project), result(), "step {step}");
        },
    );
}

#[test]
fn undo() {
    at_every_step(
        |fixture| {
            let (task, merged) = ready_to_land(fixture);
            landed(task.land(&merged, LandOptions::default()).unwrap());
            task
        },
        |_, task| task.undo().map(drop),
        |fixture, step| {
            let task = fixture.store().get("t").unwrap();
            if task.info().unwrap().can_undo {
                assert_eq!(tree(&fixture.project), result(), "step {step}");
                task.undo().unwrap();
            }
            assert_eq!(tree(&fixture.project), tree(&self::fixture().project), "step {step}");
        },
    );
}

#[test]
fn discard() {
    at_every_step(
        |fixture| {
            let task = fixture.store().begin("t").unwrap();
            work(&task);
            task
        },
        |_, task| task.discard(),
        |fixture, _| {
            let store = fixture.store();
            if let Ok(task) = store.get("t") {
                assert_eq!(tree(task.root()), result(), "a discard that did not start");
                task.discard().unwrap();
            }
            assert!(store.list().unwrap().is_empty());
            store.begin("t").unwrap();
        },
    );
}

/// Whatever is interrupted, the project's side of a link is not touched, and a
/// task has either all of its links or does not exist.
mod links {
    use super::*;

    fn store(fixture: &Fixture) -> Result<Store> {
        let mut options = fixture.options();
        options.link = vec!["node_modules".into(), "web/node_modules".into()];
        Store::open(options)
    }

    fn dependencies(fixture: &Fixture) {
        for path in [".gitignore", "node_modules/p/i.js", "web/node_modules/q/i.js"] {
            write(&fixture.project, path, "node_modules/\n");
        }
        // A package of the project, so the folder is linked entry by entry.
        write(&fixture.project, "packages/a/i.js", "a\n");
        write(&fixture.project, "web/w.txt", "w\n");
        link_inside(&fixture.project, "node_modules/a", "packages/a");
    }

    fn intact(fixture: &Fixture, step: usize) {
        let wanted = self::fixture();
        dependencies(&wanted);
        let files = |fixture: &Fixture| {
            let mut files = tree(&fixture.project);
            // Absolute on Windows, so not the same in both.
            files.retain(|_, text| !text.starts_with("-> "));
            files
        };
        assert_eq!(files(fixture), files(&wanted), "step {step}");
        assert_eq!(read(&fixture.project, "node_modules/a/i.js"), "a\n", "step {step}");
    }

    fn linked(task: &Changeset, step: usize) {
        for path in ["node_modules/a", "node_modules/p", "web/node_modules"] {
            assert!(task.root().join(path).is_symlink(), "step {step}: {path}");
        }
        assert!(task.capture().unwrap().changes.is_empty(), "step {step}");
        write(task.root(), "packages/a/i.js", "task\n");
        assert_eq!(read(task.root(), "node_modules/a/i.js"), "task\n", "step {step}");
    }

    #[test]
    fn begin_with_links() {
        at_every_step(
            dependencies,
            |fixture, ()| store(fixture)?.begin("t").map(drop),
            |fixture, step| {
                let store = store(fixture).unwrap();
                intact(fixture, step);
                let task = store.get("t").or_else(|_| store.begin("t")).unwrap_or_else(|e| panic!("step {step}: {e}"));
                linked(&task, step);
                task.discard().unwrap();
                intact(fixture, step);
            },
        );
    }

    #[test]
    fn make_private() {
        let folders = ["node_modules".to_string(), "web/node_modules".to_string()];
        at_every_step(
            |fixture| {
                dependencies(fixture);
                store(fixture).unwrap().begin("t").unwrap()
            },
            |_, task| task.make_private(&folders),
            |fixture, step| {
                let store = store(fixture).unwrap();
                intact(fixture, step);
                let task = store.get("t").unwrap();
                let whole = |step: usize| {
                    for path in ["node_modules/p/i.js", "web/node_modules/q/i.js"] {
                        assert_eq!(read(task.root(), path), "node_modules/\n", "step {step}: {path}");
                    }
                };
                // Any operation repairs it, whether or not the copy is wanted still.
                if step % 2 == 0 {
                    assert!(task.capture().unwrap().changes.is_empty(), "step {step}");
                    whole(step);
                    assert!(!task.root().join(".agent-changeset").exists(), "step {step}");
                }
                task.make_private(&folders).unwrap();
                whole(step);
                for path in ["node_modules/p/i.js", "web/node_modules/q/i.js"] {
                    write(task.root(), path, "task\n");
                }
                assert!(!task.root().join(".agent-changeset").exists(), "step {step}");
                intact(fixture, step);
                task.discard().unwrap();
                intact(fixture, step);
            },
        );
    }

    /// At every step of a copy, another task begins and lands.
    #[test]
    fn others_go_on_while_a_copy_is_made() {
        use std::sync::{mpsc, Mutex};
        static OTHER: Mutex<Option<StoreOptions>> = Mutex::new(None);
        fn other() {
            let options = OTHER.lock().unwrap().clone().unwrap();
            let (done, finished) = mpsc::channel();
            std::thread::spawn(move || {
                let project = options.project_root.clone();
                let task = Store::open(options).unwrap().begin("other").unwrap();
                write(task.root(), "z.txt", "other\n");
                land_all(&task);
                task.discard().unwrap();
                done.send(read(&project, "z.txt")).unwrap();
            });
            let landed = finished.recv_timeout(std::time::Duration::from_secs(30));
            assert_eq!(landed.expect("the other task has to wait for the copy"), "other\n");
            *OTHER.lock().unwrap() = None;
        }
        let folders = ["node_modules".to_string(), "web/node_modules".to_string()];
        for step in 0.. {
            assert!(step < 200);
            let fixture = fixture();
            dependencies(&fixture);
            let task = store(&fixture).unwrap().begin("t").unwrap();
            *OTHER.lock().unwrap() = Some(fixture.options());
            arm(step, Fail::Call(other));
            task.make_private(&folders).unwrap();
            disarm();
            for path in ["node_modules/p/i.js", "web/node_modules/q/i.js"] {
                write(task.root(), path, "task\n");
                assert_eq!(read(&fixture.project, path), "node_modules/\n", "step {step}");
            }
            assert!(task.capture().unwrap().changes.is_empty(), "step {step}");
            if OTHER.lock().unwrap().is_some() {
                assert!(step > 3, "only {step} steps: are failpoints missing?");
                return;
            }
        }
    }

    #[test]
    fn link_later() {
        let folders = ["node_modules".to_string(), "web/node_modules".to_string()];
        at_every_step(
            |fixture| {
                write(&fixture.project, "web/w.txt", "w\n");
                let task = fixture.store().begin("t").unwrap();
                dependencies(fixture);
                task
            },
            |_, task| task.link(&folders),
            |fixture, step| {
                let task = fixture.store().get("t").unwrap();
                intact(fixture, step);
                assert!(task.capture().unwrap().changes.is_empty(), "step {step}");
                assert!(!task.root().join(".agent-changeset").exists(), "step {step}");
                task.link(&folders).unwrap();
                assert_eq!(task.info().unwrap().linked, folders, "step {step}");
                for path in ["node_modules/p/i.js", "web/node_modules/q/i.js"] {
                    assert_eq!(read(task.root(), path), "node_modules/\n", "step {step}: {path}");
                }
                task.discard().unwrap();
                intact(fixture, step);
            },
        );
    }

    #[test]
    fn discard_with_links() {
        at_every_step(
            |fixture| {
                dependencies(fixture);
                store(fixture).unwrap().begin("t").unwrap()
            },
            |_, task| task.discard(),
            |fixture, step| {
                let store = store(fixture).unwrap();
                intact(fixture, step);
                if let Ok(task) = store.get("t") {
                    linked(&task, step);
                    task.discard().unwrap();
                }
                assert!(store.list().unwrap().is_empty());
                intact(fixture, step);
            },
        );
    }
}

/// The person edits a file between the crash and the restart. That edit must
/// survive whatever recovery decides.
#[test]
fn edits_made_after_a_crash_survive_recovery() {
    let edits: &[(&str, Option<&str>)] = &[
        ("a.txt", Some("USER\n")), ("a.txt", None), ("d/gone.txt", Some("USER\n")),
        ("n/e/w.txt", Some("USER\n")), ("swap", Some("USER\n")), ("z.txt", Some("USER\n")),
    ];
    for &(path, text) in edits {
        at_every_step(
            ready_to_land,
            |_, (task, merged)| task.land(&merged, LandOptions::default()).map(drop),
            |fixture, step| {
                let project = &fixture.project;
                let blocked = match text {
                    None => fs::remove_file(project.join(path)).is_err(),
                    // Something else may be in the way, as for a real editor.
                    Some(text) => {
                        let _ = fs::create_dir_all(project.join(path).parent().unwrap());
                        fs::write(project.join(path), text).is_err()
                    }
                };
                let store = fixture.store();
                let now = tree(project);
                let context = format!("{path} {text:?} step {step}: {:?}\n{now:#?}", store.recovered());
                if !blocked {
                    assert_eq!(now.get(path).map(String::as_str), text, "{context}");
                }
                // Every other file is from one side: all old, or all new.
                let (old, new) = (tree(&self::fixture().project), result());
                let from = |side: &BTreeMap<String, String>| {
                    old.keys().chain(new.keys()).filter(|p| !p.ends_with('/') && *p != path).all(|p| {
                        // The edit may hold a place the other side needs.
                        (path == "swap" && p.starts_with("swap/")) || now.get(p) == side.get(p)
                    })
                };
                assert!(from(&old) || from(&new), "{context}");
                assert!(!project.join(".agent-changeset").exists(), "{context}");
                store.get("t").unwrap();
            },
        );
    }
}

/// Stops the recovery itself, again and again.
#[test]
fn recovery_can_be_interrupted_too() {
    for step in (0..200).step_by(3) {
        let fixture = fixture();
        let (task, merged) = ready_to_land(&fixture);
        arm(step, Fail::Stop);
        let outcome = task.land(&merged, LandOptions::default());
        disarm();
        if outcome.is_ok() {
            return;
        }
        for again in 0.. {
            arm(again, Fail::Stop);
            let opened = fixture.store_result();
            disarm();
            match opened {
                Ok(_) => break,
                Err(Error::Stopped) => {}
                Err(e) => panic!("step {step}, recovery step {again}: {e}"),
            }
        }
        let now = tree(&fixture.project);
        assert!(now == result() || now == tree(&self::fixture().project), "step {step}: {now:#?}");
    }
    panic!("the landing never completed");
}

impl Fixture {
    fn store_result(&self) -> Result<Store> {
        Store::open(self.options())
    }
}

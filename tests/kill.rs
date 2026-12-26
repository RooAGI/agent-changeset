//! Ends the whole process during a landing, at every step. Run without the
//! usual test harness so the program can start itself as the victim.
mod common;

use agent_changeset::failpoint::{arm, Action as Fail};
use agent_changeset::*;
use common::*;
use std::process::Command;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|arg| arg == "victim") {
        let store = Store::open(StoreOptions::new(&args[2], &args[3])).unwrap();
        let task = store.get("t").unwrap();
        let merged = task.merged().unwrap().unwrap();
        arm(args[4].parse().unwrap(), Fail::Abort);
        landed(task.land(&merged, LandOptions::default()).unwrap());
        return;
    }
    let files = [("a.txt", "a"), ("b/c.txt", "c"), ("d.txt", "d")];
    for step in 0.. {
        assert!(step < 500);
        let fixture = Fixture::new(&files);
        let store = fixture.store();
        let task = store.begin("t").unwrap();
        write(task.root(), "a.txt", "A");
        std::fs::remove_dir_all(task.root().join("b")).unwrap();
        write(task.root(), "e/f.txt", "F");
        let wanted = tree(task.root());
        let before = tree(&fixture.project);
        clean(task.merge().unwrap());
        drop((task, store));
        let output = Command::new(std::env::current_exe().unwrap())
            .arg("victim")
            .args([&fixture.project, &fixture.options().data_dir])
            .arg(step.to_string())
            .output()
            .unwrap();
        let store = fixture.store();
        let now = tree(&fixture.project);
        let records = store.history(&HistoryQuery { action: Some(Action::Landed), ..Default::default() }).unwrap();
        assert_eq!(records.len(), usize::from(now == wanted), "step {step}");
        let landed = store.get("t").unwrap().info().unwrap().status == Status::Landed;
        assert_eq!(now, if landed { wanted } else { before }, "step {step}");
        if output.status.success() {
            assert!(landed && step > 10);
            println!("killed at {step} steps: every landing was whole after a restart");
            return;
        }
    }
}

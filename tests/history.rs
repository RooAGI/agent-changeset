mod common;

use agent_changeset::*;
use common::*;
use std::fs;
use std::process::Command;

fn all(store: &Store) -> Vec<Record> {
    store.history(&HistoryQuery::default()).unwrap()
}

fn land(task: &Changeset) {
    let merged = clean(task.merge().unwrap());
    landed(task.land(&merged, LandOptions::default()).unwrap());
}

fn summary(records: &[Record]) -> Vec<String> {
    records
        .iter()
        .map(|record| {
            let who = record.actor.as_ref().map_or("-", |actor| &actor.agent);
            let files: Vec<&str> = record.changes.iter().map(|change| change.path.as_str()).collect();
            format!("{:?} {who} {}", record.action, files.join(" "))
        })
        .collect()
}

fn write_edit(path: &str, expected: Expected, text: &str) -> Edit {
    Edit { path: path.into(), expected, content: Content::Write { bytes: text.into(), executable: None } }
}

#[test]
fn says_which_files_changed_by_whom_and_when() {
    let fixture = Fixture::git(&[("a.txt", "one\n"), ("src/b.txt", "b\n"), ("src2", "x\n")]);
    let project = &fixture.project;
    let start = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let store = fixture.store();
    let a = store.begin_as("a", Actor::new("alice").label("run", "1")).unwrap();
    let b = store.begin_as("b", Actor::new("bob").label("run", "2")).unwrap();
    write(a.root(), "a.txt", "two\n");
    write(a.root(), "src/new.txt", "n\n");
    write(b.root(), "src/b.txt", "bob\n");
    fs::remove_file(b.root().join("src2")).unwrap();
    land(&a);
    land(&b);
    write(project, "a.txt", "by hand\n");
    store.begin("c").unwrap();
    landed(store.apply_as(&[write_edit("d.txt", Expected::Absent, "d")], &Actor::new("dora")).unwrap());
    assert!(matches!(b.undo_as(&Actor::new("person")).unwrap(), Undo::Undone(_)));
    a.discard().unwrap();
    b.discard().unwrap();

    let records = all(&store);
    assert_eq!(
        summary(&records),
        [
            "Undone person src/b.txt src2", "Edited dora d.txt", "Outside - a.txt",
            "Landed bob src/b.txt src2", "Landed alice a.txt src/new.txt",
        ]
    );
    assert!(records.iter().all(|record| record.time_ms >= start && !record.recovered));
    assert!(records[2].since_ms.unwrap() <= records[2].time_ms);

    let find = |query: HistoryQuery| summary(&store.history(&query).unwrap());
    let query = HistoryQuery::default;
    assert_eq!(find(HistoryQuery { agent: Some("bob".into()), ..query() }), ["Landed bob src/b.txt src2"]);
    assert_eq!(
        find(HistoryQuery { path: Some("src/".into()), ..query() }),
        ["Undone person src/b.txt", "Landed bob src/b.txt", "Landed alice src/new.txt"]
    );
    assert_eq!(find(HistoryQuery { path: Some("a.txt".into()), limit: Some(1), ..query() }), ["Outside - a.txt"]);
    assert_eq!(find(HistoryQuery { changeset: Some("a".into()), ..query() }).len(), 1);
    assert_eq!(find(HistoryQuery { labels: [("run".into(), "1".into())].into(), ..query() }).len(), 1);
    assert_eq!(find(HistoryQuery { action: Some(Action::Undone), ..query() }).len(), 1);
    assert_eq!(find(HistoryQuery { until_ms: Some(start), ..query() }).len(), 0);
    assert_eq!(find(HistoryQuery { since_ms: Some(start), ..query() }).len(), 5);

    // The tasks are gone; what they did can still be shown.
    store.collect_garbage().unwrap();
    assert_eq!(
        store.history_diff(&records[4].id, "a.txt").unwrap(),
        "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1 +1 @@\n-one\n+two\n"
    );
    assert!(store.history_diff(&records[4].id, "src/new.txt").unwrap().contains("--- /dev/null\n+++ b/src/new.txt\n"));
    assert!(store.history_diff(&records[3].id, "src2").unwrap().contains("deleted file mode 100644\n"));
    assert!(store.history_diff(&records[2].id, "a.txt").unwrap().contains("-two\n+by hand\n"));
    assert!(store.history_diff(&records[1].id, "d.txt").unwrap().contains("+d\n"));
    assert!(matches!(store.history_diff(&records[1].id, "a.txt"), Err(Error::NotFound(_))));
}

#[test]
fn outside_changes_are_told_from_our_own() {
    let fixture = Fixture::new(&[(".gitignore", "*.log\n"), ("a.txt", "0\n"), ("b.txt", "0\n")]);
    let project = &fixture.project;
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    write(task.root(), "a.txt", "1\n");
    write(task.root(), "sub/new.txt", "n\n");
    land(&task);
    landed(store.apply(&[write_edit("b.txt", Expected::Sha256(sha256("0\n")), "1\n")]).unwrap());
    task.undo().unwrap();
    land(&task);
    store.begin("u").unwrap();
    let ours = all(&store).len();
    assert_eq!(ours, 4, "{:?}", summary(&all(&store)));

    // Back to what it was before our landing: still an outside change.
    write(project, "a.txt", "0\n");
    write(project, "x.log", "ignored\n");
    fs::remove_file(project.join("b.txt")).unwrap();
    store.begin("v").unwrap();
    store.begin("w").unwrap();
    let records = all(&store);
    assert_eq!(records.len(), ours + 1);
    assert_eq!(summary(&records)[0], "Outside - a.txt b.txt");
    assert!(store.history_diff(&records[0].id, "a.txt").unwrap().contains("-1\n+0\n"));

    // New ignore rules hide a file; nobody deleted it.
    write(project, ".gitignore", "*.log\nsub/\n");
    store.begin("x").unwrap();
    assert_eq!(summary(&all(&store))[0], "Outside - .gitignore");
    write(project, ".gitignore", "*.log\n");
    store.begin("y").unwrap();
    assert_eq!(summary(&all(&store))[0], "Outside - .gitignore");
}

#[test]
fn secrets_edited_directly_are_named_but_not_kept() {
    let fixture = Fixture::git(&[(".gitignore", "private/\n"), ("a.txt", "a")]);
    let store = fixture.store();
    let edits = [".env", "private/key", "node_modules/x.js", "a2.txt"].map(|path| write_edit(path, Expected::Absent, "TOPSECRET"));
    landed(store.apply(&edits).unwrap());
    let record = &all(&store)[0];
    let withheld: Vec<bool> = record.changes.iter().map(|change| change.withheld).collect();
    assert_eq!(summary(&all(&store)), ["Edited - .env a2.txt node_modules/x.js private/key"]);
    assert_eq!(withheld, [true, false, true, true]);
    assert!(record.changes[0].after.is_none());
    assert!(matches!(store.history_diff(&record.id, ".env"), Err(Error::ContentsNotKept(_))));
    assert!(store.history_diff(&record.id, "a2.txt").is_ok());
    store.begin("t").unwrap();
    assert_eq!(all(&store).len(), 1, "nor are they noticed as outside changes");
}

#[test]
fn contents_are_kept_only_as_long_as_configured() {
    let fixture = Fixture::new(&[("a.txt", "one\n")]);
    let mut options = fixture.options();
    let store = Store::open(options.clone()).unwrap();
    let task = store.begin("t").unwrap();
    write(task.root(), "a.txt", "two\n");
    land(&task);
    let id = all(&store)[0].id.clone();
    task.discard().unwrap();
    store.collect_garbage().unwrap();
    assert!(store.history_diff(&id, "a.txt").is_ok());
    drop(store);
    options.history.keep_contents_days = 0;
    let store = Store::open(options).unwrap();
    store.collect_garbage().unwrap();
    assert!(matches!(store.history_diff(&id, "a.txt"), Err(Error::ContentsNotKept(_))));
    assert_eq!(all(&store).len(), 1);
    landed(store.apply(&[write_edit("a.txt", Expected::Sha256(sha256("two\n")), "three\n")]).unwrap());
    store.collect_garbage().unwrap();
    assert!(store.history_diff(&all(&store)[0].id, "a.txt").is_err());
}

#[test]
fn a_refused_landing_leaves_no_record() {
    let fixture = Fixture::new(&[("a.txt", "a")]);
    let store = fixture.store();
    let task = store.begin("t").unwrap();
    write(task.root(), "a.txt", "b");
    let merged = clean(task.merge().unwrap());
    write(&fixture.project, "a.txt", "c");
    let options = LandOptions { allow_unrelated_changes: true, ..Default::default() };
    assert!(matches!(task.land(&merged, options).unwrap(), Landing::ProjectChanged(_)));
    assert!(all(&store).is_empty());
    assert!(matches!(store.begin_as("u", Actor::new("")), Err(Error::InvalidOptions(_))));
    assert!(matches!(store.begin_as("u", Actor::new("a\nb")), Err(Error::InvalidOptions(_))));
}

#[test]
fn the_command_shows_the_history() {
    let fixture = Fixture::new(&[("a.txt", "one\n")]);
    let run = |args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_agent-changeset"))
            .args(&args[..1])
            .arg("--project")
            .arg(&fixture.project)
            .arg("--data")
            .arg(fixture.options().data_dir)
            .args(&args[1..])
            .output()
            .unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (output.status.success(), text(output.stdout), text(output.stderr))
    };
    fs::create_dir(fixture.options().data_dir).unwrap();
    let (fine, _, error) = run(&["history"]);
    assert!(!fine && error.contains("does not exist"), "{error}");
    assert!(tree(&fixture.options().data_dir).is_empty(), "looking creates nothing");

    let store = fixture.store();
    let task = store.begin_as("t", Actor::new("alice").label("run", "9")).unwrap();
    write(task.root(), "a.txt", "two\n");
    land(&task);
    let id = all(&store)[0].id.clone();
    let (fine, text, _) = run(&["history", "--agent", "alice", "--since", "1h", "--path", "a.txt"]);
    assert!(fine && text.contains("alice  landed  task t  run=9") && text.contains("\n  M a.txt\n"), "{text}");
    let (_, text, _) = run(&["history", "--json"]);
    assert_eq!(serde_json::from_str::<Record>(&text).unwrap(), all(&store)[0]);
    assert_eq!(run(&["history", "--agent", "bob"]).1, "No matching changes.\n");
    assert!(run(&["diff", &id, "a.txt"]).1.ends_with("-one\n+two\n"));
    for wrong in [&["history", "--typo"][..], &["history", "--since", "soon"], &["diff", &id], &["history", "x"], &["change"]] {
        assert!(!run(wrong).0, "{wrong:?}");
    }
}

#[cfg(feature = "telemetry")]
mod telemetry {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    /// Answers requests until told to stop, and returns their heads and bodies.
    fn collect(listener: TcpListener, count: usize) -> std::thread::JoinHandle<Vec<(String, serde_json::Value)>> {
        std::thread::spawn(move || {
            let mut found = Vec::new();
            let mut spans = 0;
            while spans < count {
                let mut stream = BufReader::new(listener.accept().unwrap().0);
                loop {
                    let mut head = String::new();
                    while !head.ends_with("\r\n\r\n") {
                        if stream.read_line(&mut head).unwrap() == 0 {
                            break;
                        }
                    }
                    if head.is_empty() {
                        break;
                    }
                    let head = head.to_lowercase();
                    let length = head.split("content-length: ").nth(1).unwrap().lines().next().unwrap().parse().unwrap();
                    let mut body = vec![0; length];
                    stream.read_exact(&mut body).unwrap();
                    stream.get_mut().write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}").unwrap();
                    let body: serde_json::Value = serde_json::from_slice(&body).unwrap();
                    spans += body["resourceSpans"][0]["scopeSpans"][0]["spans"].as_array().unwrap().len();
                    found.push((head, body));
                    if spans >= count {
                        break;
                    }
                }
            }
            found
        })
    }

    #[test]
    fn reports_operations_without_paths_or_contents() {
        let fixture = Fixture::new(&[("secret-name.txt", "secret-text\n")]);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut options = fixture.options();
        let mut telemetry = TelemetryOptions::new(format!("http://{}/", listener.local_addr().unwrap()));
        telemetry.headers.insert("x-token".into(), "abc".into());
        assert!(!format!("{telemetry:?}").contains("abc"));
        options.telemetry = Some(telemetry);
        let server = collect(listener, 4);
        let store = Store::open(options).unwrap();
        let task = store.begin_as("t", Actor::new("alice").label("l", "secret-label")).unwrap();
        write(task.root(), "secret-name.txt", "secret-two\n");
        land(&task);
        assert!(store.begin("t").is_err());
        drop((task, store));
        let requests = server.join().unwrap();
        assert!(requests[0].0.starts_with("post /v1/traces http/1.1") && requests[0].0.contains("x-token: abc"));
        let spans: Vec<&serde_json::Value> = requests
            .iter()
            .flat_map(|(_, body)| body["resourceSpans"][0]["scopeSpans"][0]["spans"].as_array().unwrap())
            .collect();
        let names: Vec<&str> = spans.iter().map(|span| span["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["agent_changeset.begin", "agent_changeset.merge", "agent_changeset.land", "agent_changeset.begin"]);
        let land = spans[2].to_string();
        assert!(land.contains("alice") && land.contains("landed") && land.contains(r#""intValue":"1""#), "{land}");
        assert_eq!(spans[3]["status"]["code"], 2);
        assert_eq!(spans[3]["status"]["message"], "exists");
        assert_eq!(spans[0]["traceId"].as_str().unwrap().len(), 32);
        assert_eq!(spans[0]["spanId"].as_str().unwrap().len(), 16);
        assert_ne!(spans[0]["spanId"], spans[1]["spanId"]);
        assert!(!format!("{requests:?}").contains("secret"));
    }

    #[test]
    fn work_goes_on_without_the_collector() {
        let fixture = Fixture::new(&[("a.txt", "a")]);
        let mut options = fixture.options();
        options.telemetry = Some(TelemetryOptions::new("ftp://x"));
        assert!(matches!(Store::open(options.clone()), Err(Error::InvalidOptions(_))));
        // Accepts connections, never answers.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        options.telemetry = Some(TelemetryOptions::new(format!("http://{}", listener.local_addr().unwrap())));
        let store = Store::open(options).unwrap();
        let task = store.begin("t").unwrap();
        write(task.root(), "a.txt", "b");
        land(&task);
        let closing = std::time::Instant::now();
        drop((task, store));
        assert!(closing.elapsed().as_secs() < 5);
        assert_eq!(read(&fixture.project, "a.txt"), "b");
    }
}

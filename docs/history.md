# Who changed what

Every landing, undo and direct edit is recorded with its time, its files and the
agent your application named.

## Name the agent

Pass an actor when a task begins. Labels are anything else you want to search by,
such as a run or a model.

=== "Python"

    ```python
    task = store.begin("task-42", Actor("writer", {"run": "7"}))
    ```

=== "Rust"

    ```rust
    let task = store.begin_as("task-42", Actor::new("writer").label("run", "7"))?;
    ```

=== "Node.js"

    ```js
    const task = await store.begin('task-42', { agent: 'writer', labels: { run: '7' } })
    ```

Names are recorded as given; the library cannot check them.

## Search

=== "Python"

    ```python
    for record in store.history(path="src/", agent="writer", limit=20):
        print(record["time_ms"], record["action"], [c["path"] for c in record["changes"]])
        print(store.history_diff(record["id"], record["changes"][0]["path"]))
    ```

=== "Rust"

    ```rust
    let query = HistoryQuery { path: Some("src/".into()), limit: Some(20), ..Default::default() };
    for record in store.history(&query)? {
        println!("{} {:?}", record.time_ms, record.action);
    }
    ```

=== "Node.js"

    ```js
    for (const record of await store.history({ path: 'src/', agent: 'writer', limit: 20 })) {
      console.log(new Date(record.time_ms), record.action, record.changes)
    }
    ```

Records come newest first. Every filter that is set must match: agent, labels,
changeset, path (a file or a folder), action, time and limit.

| Action | Meaning |
| --- | --- |
| `landed` | a changeset was landed |
| `undone` | a landing was undone |
| `edited` | `apply` changed files directly |
| `outside` | files changed without the library, by a person or another program |
| `taken_back` | an interrupted operation was reversed |

`outside` changes are noticed when the project is next read, so they have a time
span and no author.

## The command

`agent-changeset` answers the same questions in a terminal. It only reads.

```sh
cargo install --git https://github.com/RooAGI/agent-changeset --tag v0.1.0 agent-changeset
```

```console
$ agent-changeset history --config changeset.json --path src/ --since 7d
2026-12-26T09:14:03Z  writer  landed  task task-42  run=7
  record 1884c0a2f1b3e700-5d1c-3
  M src/lib.rs

$ agent-changeset diff --config changeset.json 1884c0a2f1b3e700-5d1c-3 src/lib.rs
```

Instead of `--config`, you can give `--project` and `--data`. Filters are
`--agent`, `--label name=value`, `--changeset`, `--path`, `--action`, `--since`,
`--until` and `--limit`. `--json` prints one record per line. Times are UTC.

## What is kept

- Records stay until the store is deleted.
- Contents, which diffs need, are kept for 30 days unless
  [configured otherwise](configuration.md#settings).
- Files that snapshots leave out, such as `.env`, are listed without contents.

The history is a record, not proof: whoever can write to the data folder can
change it.

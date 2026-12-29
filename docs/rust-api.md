# Rust API

```sh
cargo add agent-changeset
cargo doc --package agent-changeset --open    # every type, with its documentation
```

It needs Rust 1.89 or newer. Calls block; run them on a blocking thread in async
code. `Store` and `Changeset` can be shared between threads, and operations on one
store take turns, across processes too.

## `Store`

| Method | Result |
| --- | --- |
| `Store::open(options)` | the store; also repairs what a crash interrupted |
| `project_root()` | the project's folder |
| `recovered()` | interrupted operations that were finished or taken back |
| `begin(id)`, `begin_as(id, actor)` | a new `Changeset` |
| `get(id)`, `list()` | existing changesets |
| `apply(edits)`, `apply_as(edits, actor)` | a `Landing`: edits files directly, all or none |
| `history(query)` | records, newest first |
| `history_diff(record, path)` | one file's difference, as a patch |
| `usage()` | bytes used by the store and the task folders |
| `collect_garbage()` | deletes snapshots that nothing needs |
| `destroy(force)` | deletes the store; refuses if work has not landed, unless forced |

An id has 1 to 64 letters, digits, `-`, `_` or `.`, and starts with a letter or
digit.

## `Changeset`

| Method | Result |
| --- | --- |
| `id()`, `root()` | its name, and the task's folder |
| `info()` | status, conflicts, actor and whether it can be undone |
| `capture()` | the task's changes, saved, and what was skipped |
| `merge()` | `Merge::Clean(merged)` or `Merge::Conflicts(conflicts)` |
| `merged()` | the current clean merge, after a restart for example |
| `link(folders)` | links more folders, such as dependencies installed since the task began |
| `make_private(folders)` | gives the task its own copy of [linked folders](configuration.md#dependencies) |
| `resolve(paths)` | the conflicts that are left |
| `land(&merged, options)` | `Landing::Landed`, `ProjectChanged` or `NeedsApproval` |
| `undo()`, `undo_as(actor)` | `Undo::Undone` or `ProjectChanged` |
| `discard()` | deletes the task's folder and snapshots |

## Read the history only

`History::open(&options)` reads the history of a store without opening or
repairing it, with `query` and `diff`. The command uses this.

## Features

| Feature | Default | Effect |
| --- | --- | --- |
| `telemetry` | on | reports to an OpenTelemetry collector, if configured |
| `failpoints` | off | for this library's tests only: **skips disk flushes** |

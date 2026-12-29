# Python API

```sh
pip install agent-changeset
```

It needs Python 3.9 or newer. The package has type hints.

Calls block and let other threads run in the meantime. With asyncio, use
`await asyncio.to_thread(task.merge)`.

Results are dictionaries. Those that can turn out in several ways have an
`outcome`.

## `Store`

`Store(project_root, data_dir, *, ...)` takes the
[settings](configuration.md#settings) as keyword arguments.
`Store.from_config(file)` reads them from a JSON file.

| Member | Result |
| --- | --- |
| `project_root` | the project's folder, a `Path` |
| `recovered()` | interrupted operations that were finished or taken back |
| `begin(id, actor=None)` | a new `Changeset` |
| `get(id)` | an existing `Changeset` |
| `list()` | the `info()` of each changeset, oldest first |
| `apply(edits, actor=None)` | `landed` or `project_changed` |
| `history(*, agent, labels, changeset, path, action, since_ms, until_ms, limit)` | records, newest first |
| `history_diff(record, path)` | one file's difference, as a patch |
| `usage()` | `store_bytes` and `workspace_bytes` |
| `collect_garbage()` | deletes snapshots that nothing needs |
| `destroy(*, force=False)` | deletes the store; refuses if work has not landed, unless forced |

## `Changeset`

| Member | Result |
| --- | --- |
| `id`, `root` | its name, and the task's folder as a `Path` |
| `info()` | `status`, `conflicts`, `actor`, `created_ms`, `can_undo` and more |
| `capture()` | `changes` and `skipped` |
| `merge()` | `clean` with `changes`, or `conflicts` with `conflicts` |
| `merged()` | the current clean merge, or `None` |
| `link(folders)` | links more folders, such as dependencies installed since the task began |
| `make_private(folders)` | gives the task its own copy of [linked folders](configuration.md#dependencies) |
| `resolve(paths)` | the conflicts that are left |
| `land(merged, *, approved=(), allow_unrelated_changes=False)` | `landed`, `project_changed` or `needs_approval` |
| `undo(actor=None)` | `undone` or `project_changed` |
| `discard()` | deletes the task's folder and snapshots |

## `Actor` and `Edit`

- `Actor(agent, labels={})` names who makes a change.
- `Edit(path, expected_sha256, content, executable=None)` is one file for
  `apply`. `expected_sha256=None` means the file must not exist; `content=None`
  deletes it.

## `ChangesetError`

Has a `code`, listed under [Errors](errors.md), and for some codes the `paths` it
is about.

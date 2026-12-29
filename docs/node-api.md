# Node.js API

```sh
npm install @rooagi/agent-changeset
```

`agent-changeset` is the same package under a shorter name.

It needs Node.js 20 or newer. Every operation runs on a worker thread and returns a promise. TypeScript types are
included; [`index.d.ts`](https://github.com/RooAGI/agent-changeset/blob/main/bindings/node/index.d.ts)
describes every field.

Options and arguments use `camelCase`. Fields inside results, such as `time_ms`
and `can_undo`, use `snake_case`, as in every language.

## `Store`

| Member | Result |
| --- | --- |
| `Store.open(options)` | the store; also repairs what a crash interrupted |
| `projectRoot` | the project's folder |
| `recovered()` | interrupted operations that were finished or taken back; not a promise |
| `begin(id, actor?)` | a new `Changeset` |
| `get(id)`, `list()` | existing changesets |
| `apply(edits, actor?)` | `landed` or `project_changed` |
| `history(query?)` | records, newest first |
| `historyDiff(record, path)` | one file's difference, as a patch |
| `usage()` | `storeBytes` and `workspaceBytes` |
| `collectGarbage()` | deletes snapshots that nothing needs |
| `destroy({ force }?)` | deletes the store; refuses if work has not landed, unless forced |

## `Changeset`

| Member | Result |
| --- | --- |
| `id`, `root` | its name, and the task's folder |
| `info()` | status, conflicts, actor and whether it can be undone |
| `capture()` | `changes` and `skipped` |
| `merge()` | `clean` with `changes`, or `conflicts` with `conflicts` |
| `merged()` | the current clean merge, or `null` |
| `link(folders)` | links more folders, such as dependencies installed since the task began |
| `makePrivate(folders)` | gives the task its own copy of [linked folders](configuration.md#dependencies) |
| `resolve(paths)` | the conflicts that are left |
| `land(merged, { approved, allowUnrelatedChanges }?)` | `landed`, `project_changed` or `needs_approval` |
| `undo(actor?)` | `undone` or `project_changed` |
| `discard()` | deletes the task's folder and snapshots |

Failures are a `ChangesetError` with a `code`, listed under [Errors](errors.md),
and for some codes the `paths` it is about.

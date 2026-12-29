# Design

What the library promises, how it keeps those promises, and where they end.

## Guarantees

1. **All or nothing.** A landing, undo or direct edit changes every file it
   lists, or none. If it is interrupted, the next `Store::open` or operation
   finishes it or takes it back.
2. **No silent overwrite.** A project file is replaced only if it is still the
   version that was merged. What was replaced is checked after the swap, and put
   back if it was something else.
3. **A merge never touches the project.** Only `land`, `undo` and `apply` do.
4. **What was checked is what lands.** By default, landing stops if any project
   file changed since the merge.
5. **Nothing from a task runs.** Git reads file contents only as streams from
   this library, so no hook, filter or attribute in a project or task is used.
6. **Every change is recorded.** The history entry is part of the journal, so it
   exists exactly when the change does.

Operations on one store take turns, across threads and processes, through a file
lock. Each task also has a lock, always taken first. `make_private`, which can take
long and changes only the task's folder, holds just that one while it copies, so
other tasks go on.

### Where they end

- Other programs can see a landing half done.
- An editor that holds a file open can write to the old version after it was
  replaced. That version is then copied to `rescued/` and reported.
- An edit made after a crash and before recovery is kept. Recovery takes the
  rest of the landing back around it, or finishes it if they do not collide.
- After a power loss, the promises need a disk that honors flush requests. They
  cover the project, the store and a new task folder. Files the task wrote since
  and did not flush may be missing or empty, as with any program. `capture` would
  take that for changes, so check a task's folder before going on after one.
- On Windows a replaced file is absent for a moment between two renames.

## Storage

Everything is below the `data_dir` the application chooses, readable by the
current user only.

```text
<data_dir>/
  projects/<hash of the project's path>/
    format              version of this layout
    project             the project's path
    lock
    locks/              one file for each task, or a few that share it
    objects.git/        a private bare repository with all snapshots
    changesets/<id>/state.json
    journal/<id>.json   operations in progress; normally empty
    history/log.jsonl   one record per line
    history/seen.json   the project as last read, to notice outside changes
    rescued/
  workspaces/<hash>/<id>/   task folders, unless `workspace_dir` is set
```

git flushes its files but not the folders that hold them, so the library flushes
the private repository before anything names a new snapshot. Locks that git leaves
behind when interrupted are removed once the store's own lock shows that nobody
uses them.

Refs in the private repository keep snapshots alive: `refs/cs/<id>/…` until a
changeset is discarded, `refs/history/<record>/…` until contents expire, and
`refs/seen/project`. The project's own repository is separate, so its cleanup
cannot remove a snapshot. This costs disk space.

If the project moves, its path hash changes and it gets a new, empty store.

## Snapshots

A snapshot holds everything not ignored by `.gitignore` files, git's own exclude
files, the application's `exclude` rules or the built-in ones (dependencies,
caches, `.env`), plus everything git tracks. Built-in rules only fill gaps: a
project can re-include a file with `!.env`.

Files matching `include`, or the project's `.worktreeinclude`, are lent to the
task folder and never come back, even if the task edits the ignore rules.

Folders in `link` are links to the project's own, by absolute path (on Windows,
junctions), made after the
base snapshot. The paths are kept with the changeset, and nothing at or in them is
read into a snapshot, whatever the task puts there. `link` adds paths to a
task that has begun, and saves them before it makes the links. Where disks ignore letter case,
so does this rule. A folder that holds links to the project's own packages, as in an npm
workspace, is made in the task with a link for each entry instead, so that the task
uses its own version of those packages. State with links has version 2, which 0.1.x refuses to read; it
would take the links for changes. Without links it stays version 1.

`make_private` copies such a folder of the project, never what a link in the task
leads to, into `.agent-changeset/` in the task folder. It flushes the copy, moves the
link out of the way and the copy in. What is a link and what is a copy is read from
the disk. If it is interrupted, the next `capture`, `merge` or `make_private` puts
back a link whose copy did not arrive, and removes the rest. Links in the folder that
lead out of it lead to the task's version of their target, or else to the same place.

A file that changes while it is read makes the snapshot start over, and after
four tries fail with `Busy`. Submodules, nested repositories and projects over
the limits are refused before anything is written.

## Merge

`git merge-tree` combines three snapshots: the base, the project now, and the
task. The result is written to the task folder. Conflicts are left there, with
markers in text files, and copies of the three versions in
`.agent-changeset/conflicts/`. `resolve` refuses files that still have markers.

When a folder was renamed on one side and files were added to it on the other,
git's guess about where they belong is reported as a conflict, not applied. If git
loses a file because of such a guess, which it can when a link replaced part of
the folder, the merge is done again without guesses.

## Landing

1. Check that every file is the expected version. Stop if not.
2. Write a journal, then all new versions to `.agent-changeset/<id>/` in the
   project, on the same disk. Flush them.
3. Mark the journal `swapping`. Delete, then replace, then add: each a rename or
   exchange that also moves the old version into the staging folder, where it is
   checked. A mismatch turns the landing around.
4. Mark the journal `applied`. Save the changeset's state and the history record.
5. Remove the staging folder, then the journal.

| Interrupted in phase | Recovery |
| --- | --- |
| staging | removes the staging folder |
| swapping | finishes, or takes back if a file no longer fits |
| reverting | keeps taking back |
| applied | saves the state and record, and cleans up |

What was swapped is worked out from the files present, not from the journal, so
recovery may itself be interrupted any number of times.

Undo is a landing in the other direction, with the same steps.

## History

A record has an id, time, action, changeset, actor, and the changed files with
the git object ids of both versions. The log is append-only; a line cut short by
a crash is dropped and written again from the journal.

The project is compared with its last known state whenever it is read. What the
log does not explain becomes an `outside` record, with the time span in which it
happened. Several outside edits between two reads appear as one, and an edit that
was reversed in between is not seen.

Actors are claims by the application. Whoever can write to the data folder can
change the log: it is a record, not proof against tampering.

Expired contents are removed at most once a day, when a store is opened, and by
`collect_garbage`.

## Telemetry

Off unless configured. Finished operations are sent as OTLP/HTTP JSON traces from
a separate thread with a bounded queue. If the collector is slow or away, reports
are dropped. Error codes are sent, not messages, because messages name files. No
proxy or other setting is read from the environment, and redirects are not
followed.

## Threats

A task's files are untrusted. The application, its data folder and the git
program are trusted.

| Threat | Answer |
| --- | --- |
| a symlink in a path leads outside | every folder is opened in turn without following links |
| changes to `.git`, or names that some systems treat as `.git` | refused |
| CI, git hook, agent and editor settings that run later | landing needs approval for each path |
| links that point outside the project | the same |
| `.gitattributes` chooses filters or merge drivers | overridden in the private repository |
| hooks or file monitors in the project's repository | disabled for every git command |
| inherited `GIT_*` variables redirect git | removed for git processes; none are read or set |
| pipes and devices that block a reader | never opened; reported as skipped |
| huge projects | limits on file count and sizes |
| a task replaces a linked folder to change the project's | nothing at that path is captured or landed |
| a task writes through a link into the project | not prevented: the sandbox must deny it |
| terminal codes in names | replaced by the command before printing |

A task that can write to the data folder can defeat all of this, so sandboxes
must deny it. This library is not a sandbox.

## Tests

- `tests/changesets.rs`: behavior, including hostile links and pipes.
- `tests/crash.rs`: stops every operation at each of its steps, reopens the store
  and checks that the project is entirely old or entirely new. Also stops the
  recovery, and edits files between crash and recovery.
- `tests/links.rs`: folders a task shares with the project.
- `tests/kill.rs`: the same for landings, by ending a real process.
- `tests/history.rs`: records, queries, the command and telemetry.
- `tests/conformance.rs`: corner cases and seeded random edits, whose results must
  equal `tests/conformance.txt` on every system, with and without git.

Crash tests end programs, not the machine, and skip disk flushes for speed.
[`benchmark/`](https://github.com/RooAGI/agent-changeset/tree/main/benchmark) simulates power loss on Linux file systems,
and runs merges that others collected. Power loss on macOS and Windows is not
tested.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/agent-changeset-logo-dark.svg">
    <img alt="RooAGI Agent Changeset" src="assets/agent-changeset-logo.svg" width="360">
  </picture>
</p>

# RooAGI Agent Changeset

**Let several agents change the same project at once, then merge their work and
land it safely.**

> **Status: design stage.** There is no code to install yet. This README
> describes what we are building, and details may change.

When agents share one project folder, they see each other's half-finished
edits, and their builds and tests run against a mixture of everyone's work.
Agent Changeset is the layer your application calls to give each task its own
copy of the project and bring the finished changes back. It will:

- **isolate:** each task works in its own folder, starting from the project as
  it is now, including uncommitted changes;
- **merge:** changes from different tasks, and your own edits made in the
  meantime, are combined with a three-way merge;
- **report conflicts:** overlapping changes are returned for someone to
  resolve, never silently overwritten;
- **land safely:** results are written to the project through a journal, so an
  interrupted landing can be finished after a crash;
- **undo:** a landed changeset can be reversed while its files are unchanged.

It is designed for projects **with or without git**, on macOS, Linux, and
Windows.

## How it works

```text
                 ┌─ task A's folder ─ edits ─┐
your project ────┼─ task B's folder ─ edits ─┼──── merge ──── land ──── your project
  (snapshot)     └─ task C's folder ─ edits ─┘       │
                                                     └─ conflict: resolve, merge again
```

1. **Begin.** Take a snapshot of the project and create a separate folder for
   the task.
2. **Work.** The agent reads, edits, and tests in that folder.
3. **Capture.** Save the task's changes so they survive a restart.
4. **Merge.** Combine three versions: the original snapshot, the project as it
   is now, and the task's result.
5. **Land.** Write the result to the project as ordinary, uncommitted file
   changes. If the project changed after the merge, stop and merge again.

A **changeset** is the unit that moves through these steps. The task's folder is
only where its changes are made.

## Planned API

The core will be a Rust library with a Node.js binding. This sketch shows the
intended shape; it does not run yet.

```rust
let store = Store::open(options)?;

let mut changeset = store.begin("task-42")?;
run_agent(changeset.root())?;          // your code
changeset.capture()?;

match changeset.merge()? {
    Merge::Clean(result) => {
        run_checks(result.root())?;    // your code
        changeset.land(result)?;       // landed, or the project changed
    }
    Merge::Conflicts(conflicts) => resolve(conflicts)?,
}
```

## Projects with and without git

Agent Changeset uses the git program as its snapshot and merge engine. Your
project does not have to be a git repository.

| | Git project | Any other folder |
| --- | --- | --- |
| **Snapshots are kept in** | the project's own repository, under hidden refs | a private repository outside the project |
| **Task folder** | a git worktree | a plain folder |
| **Added to the project folder** | data inside `.git` | nothing |
| **Your branch, staged changes, and history** | not changed | not applicable |

Snapshots are copies of your files, kept on your machine. Applications that use
this library should tell people that these copies exist and let them delete
them.

## Design priorities

When these conflict, the higher one wins:

1. **Reliability.** Never lose user work. When in doubt, stop and report.
2. **Security.** Treat everything a task produces as untrusted: no writing
   outside the project through symlinks, no changes to `.git`, and no running
   git hooks or filters that a task supplied.
3. **Portability.** Offer the same guarantees on macOS, Linux, and Windows.
4. **Speed.** Use copy-on-write file cloning where the system supports it, and
   ordinary copies elsewhere.

### Known limits

- No operating system can replace many files in one step, so another program
  may briefly see a partly landed changeset.
- Another program could save a file in the instant between the final check and
  the write. The previous version is kept to limit the damage, but this cannot
  be prevented completely.
- Images, Office documents, and other binary files cannot be merged. If both
  sides changed one, it is reported as a conflict.

## What it does not do

Agent Changeset does not run agents, commands, or tests. It does not ask for
approval, schedule work, commit to your branch, or push to a remote. Your
application decides when to merge and land.

It is not a sandbox either: a separate folder does not stop a process from
reading or writing elsewhere. Use
[Agent Supervisor](https://github.com/RooAGI/agent-supervisor) to run and
confine the processes that work in a task's folder.

## Roadmap

- [ ] Design document: guarantees, threat model, on-disk format, and recovery
- [ ] Landing, undo, and crash recovery
- [ ] Snapshot, capture, and merge for folders without git
- [ ] Git projects, using worktrees
- [ ] Copy-on-write task folders and selected ignored files
- [ ] Node.js binding

## License

[Apache-2.0](LICENSE)

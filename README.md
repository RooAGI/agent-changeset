<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/agent-changeset-logo-dark.svg">
    <img alt="RooAGI Agent Changeset" src="assets/agent-changeset-logo.svg" width="360">
  </picture>
</p>

# RooAGI Agent Changeset

**Let several agents change the same project at once, then merge their work and
land it safely.**

<p align="center">
  <img alt="Twelve agents, each with its own color, change 90 files of one project at the same time. One conflict turns red and is resolved. It ends with 96 changes landed and 0 lost." src="assets/twelve-agents.gif" width="820">
</p>

Each tile is a file, and each color is an agent. This is a sped-up replay of a
[real run](bindings/python/examples/twelve_agents.py) with the library, in which
scripts stood in for the agents: 96 changes, 1 conflict, 0 lost.

> **Status: early.** Its API may still change.

When agents share one project folder, they see each other's half-finished
edits, and their builds and tests run against a mixture of everyone's work.
Agent Changeset is the layer your application calls to give each task its own
copy of the project and bring the finished changes back. It can:

- **isolate:** each task works in its own folder, starting from the project as
  it is now, including uncommitted changes;
- **share dependencies:** tasks can use the project's `node_modules` or `.venv`
  through a link, without copying it;
- **merge:** changes from different tasks, and your own edits made in the
  meantime, are combined with a three-way merge;
- **report conflicts:** overlapping changes are returned for someone to
  resolve, never silently overwritten;
- **land safely:** results are written to the project through a journal, so an
  interrupted landing can be finished after a crash;
- **undo:** a landed changeset can be reversed while its files are unchanged;
- **remember:** you can ask later which files changed, by which agent, and when.

Use it from [**Python**](#python), [**JavaScript or TypeScript**](#javascript-and-typescript),
or [**Rust**](#rust). It works for projects **with or without git**, and is built
for macOS, Linux, and Windows. It needs git 2.38 or newer on the machine.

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

## Use

Use it from **Python, JavaScript or TypeScript, and Rust**. All three run the same
Rust core, so they have the same features and give the same results.

| Language | Package | Needs | Reference |
| --- | --- | --- | --- |
| **Python** | [`bindings/python`](bindings/python), with type hints | Python 3.9 or newer | [Python API](docs/python-api.md) |
| **JavaScript, TypeScript** | [`bindings/node`](bindings/node), with TypeScript types | Node.js 20 or newer | [Node.js API](docs/node-api.md) |
| **Rust** | this crate | Rust 1.89 or newer | [Rust API](docs/rust-api.md) |

The Python and Node.js packages include builds for macOS, Linux (glibc 2.28 or
newer) and Windows (x64).

### Python

```sh
pip install agent-changeset
```

```python
from agent_changeset import Actor, Store

store = Store("/path/to/project", "/path/to/app-data")

task = store.begin("task-42", Actor("writer", {"run": "7"}))
run_agent(task.root)                # your code; the agent works in this folder

merged = task.merge()
if merged["outcome"] == "clean":
    landing = task.land(merged)     # landed, project_changed or needs_approval
else:
    ...                             # fix merged["conflicts"], call task.resolve, merge again
```

Calls block and let other threads run. With asyncio, use
`await asyncio.to_thread(task.merge)`.

### JavaScript and TypeScript

```sh
npm install @rooagi/agent-changeset
```

`agent-changeset` is the same package under a shorter name.

```js
import { Store } from '@rooagi/agent-changeset'

const store = await Store.open({ projectRoot: '/path/to/project', dataDir: '/path/to/app-data' })

const task = await store.begin('task-42', { agent: 'writer', labels: { run: '7' } })
await runAgent(task.root) // your code; the agent works in this folder

const merged = await task.merge()
if (merged.outcome === 'clean') {
  const landing = await task.land(merged) // landed, project_changed or needs_approval
} else {
  // fix merged.conflicts, call task.resolve, merge again
}
```

Every operation returns a promise and runs on a worker thread. It is for Node.js,
not browsers.

### Rust

```sh
cargo add agent-changeset
```

```rust
let store = Store::open(StoreOptions::new("/path/to/project", "/path/to/app-data"))?;

let changeset = store.begin_as("task-42", Actor::new("writer").label("run", "7"))?;
run_agent(changeset.root())?;                    // your code

match changeset.merge()? {
    Merge::Clean(merged) => {
        run_checks(changeset.root())?;           // your code; the folder holds the merged files
        match changeset.land(&merged, LandOptions::default())? {
            Landing::Landed(landed) => report(landed),
            Landing::ProjectChanged(_) => { /* merge again */ }
            Landing::NeedsApproval(changes) => { /* CI, hooks, agent settings: ask a person */ }
        }
    }
    Merge::Conflicts(conflicts) => { /* fix them in the folder, call resolve, merge again */ }
}
```

### The command

`agent-changeset` shows the [history](#who-changed-what) in a terminal:

```sh
cargo install agent-changeset
```

### Configuration

The options can be read from a JSON file. The library is configured only
through it, never through environment variables:

```json
{
  "projectRoot": "/path/to/project",
  "dataDir": "/path/to/app-data",
  "exclude": ["*.iso"],
  "include": [".env"],
  "link": ["node_modules"],
  "limits": { "maxFiles": 200000 },
  "history": { "keepContentsDays": 30 },
  "telemetry": { "endpoint": "http://localhost:4318" }
}
```

### Dependencies

A task folder leaves out ignored folders such as `node_modules`. List them in `link`,
and each task gets a link to the project's own folder, which takes no time or space.
A task that installs packages first gets its own copy with `makePrivate`
(`make_private` in Python and Rust). Neither is ever landed.

**A write through the link changes the project's real folder**, so your sandbox must
deny it. Without a sandbox, use `include`, which gives each task a copy. See
[Dependencies](docs/configuration.md#dependencies).

## Who changed what

Every landing, undo and direct edit is recorded with its time and the agent your
application named. Changes made without the library are recorded as `outside`,
without an author, when the project is next read.

```console
$ agent-changeset history --config changeset.json --path src/ --since 7d
2026-12-26T09:14:03Z  writer  landed  task task-42  run=7
  record 1884c0a2f1b3e700-5d1c-3
  M src/lib.rs

$ agent-changeset diff --config changeset.json 1884c0a2f1b3e700-5d1c-3 src/lib.rs
```

The command only reads, and `--json` prints records for other programs. The same
queries are `store.history(...)` in Rust, Node.js and Python. Names are recorded as
given; the library cannot check them.

Diffs work for 30 days unless configured otherwise; the records stay. Files that
snapshots leave out, such as `.env`, are listed but their contents are not kept.

With `telemetry` set, each operation is also reported to an OpenTelemetry
collector: its name, changeset, agent, duration, outcome, and number of files.
Paths, labels, and file contents are never sent.

## Projects with and without git

Agent Changeset uses the git program as its snapshot and merge engine. Your
project does not have to be a git repository.

| | Git project | Any other folder |
| --- | --- | --- |
| **Snapshots are kept in** | a private repository outside the project | the same |
| **Task folder** | a git worktree | a plain folder |
| **Added to the project folder** | a worktree entry in `.git` for each task | nothing |
| **Your branch, staged changes, and history** | not changed | not applicable |

While a changeset lands, a folder named `.agent-changeset` holds the new and old
versions; it is removed at the end. Projects with submodules or other
repositories inside them are not supported yet, and are refused.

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
- Windows cannot swap two files in one step, so a file being replaced is missing
  for a moment. A crash at that point is repaired when the store is next opened.
- Extended attributes and access lists of replaced files are not kept.
- Images, Office documents, and other binary files cannot be merged. If both
  sides changed one, it is reported as a conflict.

## What it does not do

Agent Changeset does not run agents, commands, or tests. It reports changes that
need approval but does not ask for it. It does not schedule work, commit to your branch, or push to a remote. Your
application decides when to merge and land.

It is not a sandbox either: a separate folder does not stop a process from
reading or writing elsewhere. Use
[Agent Supervisor](https://github.com/RooAGI/agent-supervisor) to run and
confine the processes that work in a task's folder.

## More

- [Documentation](https://rooagi.github.io/agent-changeset/): quickstart, guides and API reference
- [Design](docs/design.md): guarantees, storage, recovery, and threats
- [Benchmarks](benchmark/README.md): real conflicts, git's rename cases, power loss
- [Contributing](AGENTS.md): rules for people and agents who change this code

## License and credit

**Please credit RooAGI when you use Agent Changeset**, also in an online service or inside your
company. You can copy this line:

```md
Powered by [Agent Changeset](https://github.com/RooAGI/agent-changeset) from [RooAGI](https://www.rooagi.com)
```

Agent Changeset is open source under [Apache-2.0](LICENSE): you may use, change and sell software
that includes it. If you give others a copy, changed or not, credit is required: include
the [LICENSE](LICENSE), keep the copyright notices, and pass on the [NOTICE](NOTICE), for
example on your app's page of open-source licenses.

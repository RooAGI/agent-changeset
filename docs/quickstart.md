# Quickstart

You need git 2.38 or newer on the machine. Your project does not have to be a
git repository.

## Install

0.1.0 is not on crates.io, PyPI or npm. Install it from the repository; Python
and Node.js build it from source, which needs [Rust](https://rustup.rs) 1.89 or
newer.

=== "Python"

    ```sh
    pip install "git+https://github.com/RooAGI/agent-changeset@v0.1.0#subdirectory=bindings/python"
    ```

=== "Rust"

    ```sh
    cargo add agent-changeset --git https://github.com/RooAGI/agent-changeset --tag v0.1.0
    ```

=== "Node.js"

    ```sh
    git clone --branch v0.1.0 https://github.com/RooAGI/agent-changeset
    cd agent-changeset/bindings/node
    node build.mjs
    cd /path/to/your/app && npm install /path/to/agent-changeset/bindings/node
    ```

## Your first changeset

This gives a task its own copy of a project, changes a file there, and lands it.

=== "Python"

    ```python
    from agent_changeset import Actor, Store

    store = Store("/path/to/project", "/path/to/app-data")
    task = store.begin("task-1", Actor("writer"))

    # Your agent works here. The project does not change.
    (task.root / "hello.txt").write_text("hello\n")

    merged = task.merge()
    if merged["outcome"] == "clean":
        print(task.land(merged)["outcome"])    # landed
    else:
        print(merged["conflicts"])
    ```

=== "Rust"

    ```rust
    use agent_changeset::{Actor, LandOptions, Landing, Merge, Store, StoreOptions};

    fn main() -> Result<(), Box<dyn std::error::Error>> {
        let store = Store::open(StoreOptions::new("/path/to/project", "/path/to/app-data"))?;
        let task = store.begin_as("task-1", Actor::new("writer"))?;

        // Your agent works here. The project does not change.
        std::fs::write(task.root().join("hello.txt"), "hello\n")?;

        match task.merge()? {
            Merge::Clean(merged) => match task.land(&merged, LandOptions::default())? {
                Landing::Landed(landed) => println!("landed {} files", landed.changes.len()),
                other => println!("not landed: {other:?}"),
            },
            Merge::Conflicts(conflicts) => println!("{conflicts:?}"),
        }
        Ok(())
    }
    ```

=== "Node.js"

    ```js
    import { writeFile } from 'node:fs/promises'
    import { join } from 'node:path'
    import { Store } from '@rooagi/agent-changeset'

    const store = await Store.open({ projectRoot: '/path/to/project', dataDir: '/path/to/app-data' })
    const task = await store.begin('task-1', { agent: 'writer' })

    // Your agent works here. The project does not change.
    await writeFile(join(task.root, 'hello.txt'), 'hello\n')

    const merged = await task.merge()
    if (merged.outcome === 'clean') {
      console.log((await task.land(merged)).outcome) // landed
    } else {
      console.log(merged.conflicts)
    }
    ```

The file is now in your project as an ordinary, uncommitted change. Your branch
and staged changes are untouched.

!!! warning "Choose the data folder with care"
    The data folder holds copies of your project's files. Keep it outside the
    project, and do not let tasks read or write it. Tell the people who use your
    application that these copies exist.

## The life of a changeset

```mermaid
flowchart LR
    begin --> work["work in the task's folder"] --> merge
    merge -- clean --> land
    merge -- conflicts --> resolve --> merge
    land -- project changed --> merge
    land --> undo
    land --> discard
```

| Step | What it does |
| --- | --- |
| `begin` | copies the project, with uncommitted changes, to a new folder |
| `capture` | saves the task's changes, so they survive the loss of its folder; `merge` does this too |
| `merge` | combines them with the project as it is now, in the task's folder |
| `land` | writes a clean merge to the project |
| `undo` | takes the last landing back out |
| `discard` | deletes the task's folder and snapshots; what has landed stays |

Stop the task's processes before you merge. The folder then holds the merged
files, so this is the moment to run your checks.

Changesets survive a restart: `store.list()` shows them, and `store.get(id)`
returns one.

## Next

- [Resolve conflicts](merging.md)
- [Ask a person before sensitive files land](landing.md#approval)
- [Find out who changed a file](history.md)

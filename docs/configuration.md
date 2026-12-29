# Configuration

All settings are in the options you open a store with. Environment variables are
never read. Unknown names are refused, so a typing mistake cannot go unnoticed.

The options can come from a JSON file, which the
[`agent-changeset` command](history.md#the-command) also reads:

```json
{
  "projectRoot": "/path/to/project",
  "dataDir": "/path/to/app-data",
  "exclude": ["*.iso"],
  "include": [".env"],
  "limits": { "maxFiles": 200000 },
  "history": { "keepContentsDays": 30 },
  "telemetry": { "endpoint": "http://localhost:4318" }
}
```

=== "Python"

    ```python
    store = Store.from_config("changeset.json")
    ```

=== "Rust"

    ```rust
    let options: StoreOptions = serde_json::from_slice(&std::fs::read("changeset.json")?)?;
    let store = Store::open(options)?;
    ```

=== "Node.js"

    ```js
    const store = await Store.open(JSON.parse(await readFile('changeset.json', 'utf8')))
    ```

## Settings

JSON and Node.js use the names below. Rust and Python use the same names in
`snake_case`, such as `data_dir`.

| Name | Default | Meaning |
| --- | --- | --- |
| `projectRoot` | required | the project's folder |
| `dataDir` | required | private to your application; no task may read or write it |
| `workspaceDir` | `workspaces` in `dataDir` | where task folders go; set it if a sandbox keeps tasks out of `dataDir` |
| `git` | `git` on the PATH | the git program, 2.38 or newer |
| `exclude` | none | more files to leave out of snapshots, in `.gitignore` syntax |
| `include` | none | ignored files to lend to tasks; never landed |
| `link` | none | folders a task shares with the project, such as `node_modules`; never landed. See [below](#dependencies) |
| `defaultExcludes` | `true` | leave out common secrets, caches and system files |
| `worktrees` | `true` | for git projects, make task folders worktrees, so git works in them |
| `limits.maxFiles` | 200,000 | larger projects are refused, not copied |
| `limits.maxFileBytes` | 1 GiB | for one file |
| `limits.maxTotalBytes` | 8 GiB | for all files |
| `history.keepContentsDays` | 30 | how long diffs work; 0 keeps no contents |
| `telemetry` | off | see [Telemetry](telemetry.md) |

## Which files a task gets

A task gets everything that is not ignored by `.gitignore` files, plus everything
git tracks.

With `defaultExcludes`, these are left out as well: `node_modules/`, `.venv/`,
`__pycache__/`, `.pytest_cache/`, `.mypy_cache/`, `.ruff_cache/`, `.gradle/`,
`.DS_Store`, `Thumbs.db`, `desktop.ini`, and `.env` files other than
`.env.example`, `.env.sample` and `.env.template`. A project can take one back in
with a rule such as `!.env` in its `.gitignore`.

If tasks need an ignored file, such as `.env` for tests, list it in `include` or
in a `.worktreeinclude` file in the project. The task gets a copy, and changes to
it never come back.

### Dependencies

A task folder has no `node_modules`, so builds and tests may fail in it. List such
folders in `link`, and each task gets a link to the project's own folder, which
takes no time or space:

```json
{ "link": ["node_modules", "web/node_modules"] }
```

!!! warning

    A task that writes through the link changes the project's real folder. This
    library cannot prevent that: your sandbox must deny it. Without a sandbox, use
    `include`, which gives each task a copy.

- Entries are exact paths, not patterns.
- On Windows the link is a junction, which needs no special rights. It cannot lead
  to a network drive, so `begin` fails there.
- `begin` fails with `cannot_link`, and names the entry, if it is not a folder, holds
  files git tracks, or is not ignored, because the task's changes to it would be lost.
- An entry is passed over if the project does not have it, or if the task does not
  have the folder around it, as in build output. `info()` lists `linked` and `missing`
  folders. If dependencies are installed later, `link(folders)` adds them to a task.
- Whatever a task puts in place of the link is never captured or landed.

**Tasks that install packages** need a folder of their own. Replace the link with a
copy before the task writes to it:

```js
await task.makePrivate(['node_modules'])   // Python and Rust: make_private
```

- Stop the task's processes that use the folder, and any install in the project,
  first. Only operations on the same task wait until the copy is made.
- `info()` still lists the folder under `linked`.
- The copy never lands. After the change to `package.json` has landed, install in the
  project too.
- In a Python environment, run `python -m pip`, not `pip`: that script names the
  Python of the original folder.

**Packages that use each other.** In a workspace, npm, pnpm, Yarn and Bun make
`node_modules/a` a link to the project's own `packages/a`. The task must use its
version of `a`, not the project's. So if a listed folder holds such links, directly
or in an `@scope`, the task gets a real folder with a link for each entry, and those
to the project's packages lead to the task's.

- A real `node_modules` in a task therefore does not mean that it installed something.
- List each package's own `node_modules` too, such as `packages/a/node_modules`.
- Packages added to the project later do not appear in tasks that have begun.
- A package that git ignores, or a dependency that itself needs one of your packages,
  still uses the project's version.
- So does a Python environment with your project installed as editable (`pip install
  -e`): it names the project's folder. Give such a task its own environment.

`capture` reports files that a task made but that were left out, with the reason,
under `skipped`.

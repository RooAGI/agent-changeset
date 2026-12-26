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

`capture` reports files that a task made but that were left out, with the reason,
under `skipped`.

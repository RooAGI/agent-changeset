# Landing, approval and undo

`land` writes a clean merge to the project as ordinary, uncommitted changes. It
changes every file or none. If it is interrupted, it is finished or taken back
the next time the store is used.

## Outcomes

| Outcome | What to do |
| --- | --- |
| `landed` | done; `changes` lists the files |
| `project_changed` | the project changed after the merge: merge again |
| `needs_approval` | ask a person about the listed changes, then land with `approved` |

By default, landing stops if *any* project file changed since the merge, because
the result you tested is then not the result you would get. To check only the
files that land, set `allow_unrelated_changes` (`allowUnrelatedChanges` in
Node.js).

A file that someone edited in the meantime is never overwritten. If an editor
saves to an old version at the last moment, a copy is kept and listed under
`rescued`.

## Approval

Some files run later, outside the task, or change what agents may do. Landing
them needs approval for each path:

| `sensitive` | Examples |
| --- | --- |
| `ci` | `.github/workflows/`, `.gitlab-ci.yml`, `Jenkinsfile` |
| `hook` | `.husky/`, `.githooks/`, `.pre-commit-config.yaml` |
| `git_settings` | `.gitattributes`, `.gitmodules` |
| `agent_settings` | `AGENTS.md`, `CLAUDE.md`, `.claude/`, `.cursor/`, `.mcp.json` |
| `editor_settings` | `.vscode/`, `.idea/`, `.devcontainer/`, `.envrc` |
| `outside_link` | a symlink that leads outside the project |

=== "Python"

    ```python
    landing = task.land(merged)
    if landing["outcome"] == "needs_approval":
        paths = [change["path"] for change in landing["changes"]]
        if ask_a_person(paths):    # your code
            landing = task.land(merged, approved=paths)
    ```

=== "Rust"

    ```rust
    let mut landing = task.land(&merged, LandOptions::default())?;
    if let Landing::NeedsApproval(changes) = &landing {
        let approved: Vec<String> = changes.iter().map(|change| change.path.clone()).collect();
        if ask_a_person(&approved) { // your code
            landing = task.land(&merged, LandOptions { approved, ..Default::default() })?;
        }
    }
    ```

=== "Node.js"

    ```js
    let landing = await task.land(merged)
    if (landing.outcome === 'needs_approval') {
      const approved = landing.changes.map((change) => change.path)
      if (await askAPerson(approved)) landing = await task.land(merged, { approved }) // your code
    }
    ```

This list is not complete: a build script, for example, also runs later and does
not need approval. Review what agents change as you would any other work.

## Undo

`undo` takes the last landing of a changeset back out. If one of its files changed
since, nothing is undone and the outcome is `project_changed`. The task's folder
keeps the changes.

## Edit files directly

`apply` changes a few project files without a task folder, also all or none. Each
edit names the SHA-256 the file must have, so an edit based on an old version is
refused with `project_changed`.

=== "Python"

    ```python
    import hashlib
    from agent_changeset import Actor, Edit

    old = (store.project_root / "notes.txt").read_bytes()
    edits = [
        Edit("notes.txt", hashlib.sha256(old).hexdigest(), old + b"more\n"),
        Edit("new.txt", None, "a new file\n"),
    ]
    store.apply(edits, Actor("editor"))
    ```

=== "Node.js"

    ```js
    import { createHash } from 'node:crypto'
    import { readFile } from 'node:fs/promises'
    import { join } from 'node:path'

    const old = await readFile(join(store.projectRoot, 'notes.txt'))
    const expectedSha256 = createHash('sha256').update(old).digest('hex')
    await store.apply(
      [
        { path: 'notes.txt', expectedSha256, content: Buffer.concat([old, Buffer.from('more\n')]) },
        { path: 'new.txt', expectedSha256: null, content: 'a new file\n' },
      ],
      { agent: 'editor' },
    )
    ```

`apply` does not ask for approval of sensitive files.

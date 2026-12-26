# Merging and conflicts

`merge` combines three versions: the project when the task began, the project
now, and the task's result. It never changes the project. The task's folder then
holds the merged files.

<div class="demo">
<section class="stage" data-stage aria-label="Example: two agents edit one file">
  <p class="home-hidden">Agent A and agent B each get a copy of login.py. If they change different lines, the project ends up with both changes. If they change the same line, a conflict is reported, someone settles it, and the result is written to the project.</p>
  <div class="stage__bar">
    <div class="stage__choice" role="group" aria-label="Example">
      <button type="button" data-scene="apart" aria-pressed="true">Different lines</button>
      <button type="button" data-scene="same" aria-pressed="false">Same line</button>
    </div>
    <button type="button" class="stage__play" data-play>Play</button>
  </div>
  <div class="stage__cards" aria-hidden="true">
    <div class="file file--a" data-card="a"><div class="file__top"><b>Agent A</b><span>own copy</span></div><div class="file__code"></div></div>
    <div class="file file--project" data-card="project"><div class="file__top"><b>Your project</b><span>login.py</span></div><div class="file__code"></div></div>
    <div class="file file--b" data-card="b"><div class="file__top"><b>Agent B</b><span>own copy</span></div><div class="file__code"></div></div>
  </div>
  <div class="stage__steps" role="group" aria-label="Step">
    <button type="button" data-step="0">Begin</button><button type="button" data-step="1">Work</button><button type="button" data-step="2">Merge</button><button type="button" data-step="3">Land</button>
  </div>
  <p class="stage__caption" data-caption>Each agent gets its own copy of the project.</p>
</section>
</div>

This is an animation. Our tests run the same example with the real library and get
these results. A real conflict also has git's `<<<<<<<` markers.

## Resolve conflicts

If both sides changed the same lines, the outcome is `conflicts`. Fix the files in
the task's folder, by hand or with an agent, mark them as resolved, and merge
again:

=== "Python"

    ```python
    result = task.merge()
    while result["outcome"] == "conflicts":
        for conflict in result["conflicts"]:
            fix(task.root / conflict["path"], conflict)    # your code
        task.resolve([conflict["path"] for conflict in result["conflicts"]])
        result = task.merge()
    ```

=== "Rust"

    ```rust
    let merged = loop {
        match task.merge()? {
            Merge::Clean(merged) => break merged,
            Merge::Conflicts(conflicts) => {
                for conflict in &conflicts {
                    fix(&task.root().join(&conflict.path), conflict)?; // your code
                }
                let paths: Vec<String> = conflicts.into_iter().map(|c| c.path).collect();
                task.resolve(&paths)?;
            }
        }
    };
    ```

=== "Node.js"

    ```js
    let result = await task.merge()
    while (result.outcome === 'conflicts') {
      for (const conflict of result.conflicts) await fix(task.root, conflict) // your code
      await task.resolve(result.conflicts.map((conflict) => conflict.path))
      result = await task.merge()
    }
    ```

Deleting the file is a resolution too. `resolve` fails with `unresolved` if a file
still has conflict markers, and otherwise returns the conflicts that are left.

## What a conflict tells you

| Field | Meaning |
| --- | --- |
| `path` | the file |
| `kinds` | what git calls it, such as `contents`, `binary` or `modify/delete` |
| `markers` | whether the file has conflict markers; if not, it is one side's version |
| `base`, `project`, `task` | copies of the three versions, relative to the task's folder; empty if that side has no such file |

Images, Office documents and other binary files cannot be merged. If both sides
changed one, it is a conflict, and you choose a version.

## Renamed folders

If one side renames a folder and the other adds a file to it, git can guess where
the file belongs. The guess is reported as a conflict, for someone to confirm. It
is not applied silently.

## When a merge goes out of date

A clean merge can land until new changes are captured from the task, it is merged
again, or it lands. After that, `land` fails with `stale_merge`: merge again. After
a restart, `merged()` returns the current clean merge, if there is one.

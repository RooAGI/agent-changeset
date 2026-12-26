# Agent Changeset for Python

Give each agent task its own copy of a project, merge the results, and land them
safely. See the [main README](https://github.com/RooAGI/agent-changeset) for what
it does and its limits. Needs Python 3.9 and git 2.38, or newer.

```sh
pip install "git+https://github.com/RooAGI/agent-changeset@v0.1.0#subdirectory=bindings/python"
```

This builds the package, which needs Rust. It is not on PyPI yet.

```python
from agent_changeset import Actor, Store

store = Store("/path/to/project", "/path/to/app-data")
task = store.begin("task-42", Actor("writer", {"run": "7"}))
run_agent(task.root)                    # your code

result = task.merge()
if result["outcome"] == "clean":
    landing = task.land(result)         # landed, project_changed or needs_approval
else:
    ...                                 # fix result["conflicts"] in task.root, resolve, merge again

for record in store.history(path="src/"):
    print(record["time_ms"], record["actor"], record["action"])
```

`Store.from_config("changeset.json")` reads the settings from a file. Errors are
`ChangesetError`, with a stable `code`.

Calls block, and let other Python threads run in the meantime. With asyncio, use
`await asyncio.to_thread(task.merge)`.

"""Twelve agents change one project at the same time. No change is lost.

The agents are simple scripts. Each changes 8 of 90 files: 7 on its own, and one
that another agent changes too. One pair changes the same line of its file, which
is a conflict.

    python twelve_agents.py [recording.json]

The recording is what the home page of the documentation replays.
"""

import json
import pathlib
import random
import sys
import tempfile
import threading
import time

from agent_changeset import Actor, Store

AGENTS = 12
OWN_FILES = 7
LINES = 12


def plan(rng):
    """For each agent, the line it changes in each of its files."""
    numbers = list(range(AGENTS * OWN_FILES + AGENTS // 2))
    rng.shuffle(numbers)
    shared = [numbers.pop() for _ in range(AGENTS // 2)]
    clash = rng.randrange(len(shared))
    edits = []
    for agent in range(AGENTS):
        own = {numbers.pop(): rng.randrange(LINES) for _ in range(OWN_FILES)}
        pair, second = divmod(agent, 2)
        own[shared[pair]] = 2 if pair == clash or not second else 9
        edits.append(own)
    return edits


def settle(text):
    """Stands in for whoever resolves a conflict: keeps what both sides wrote."""
    result, sides = [], None
    for line in text.splitlines():
        if line.startswith("<<<<<<<"):
            sides = []
        elif line.startswith(">>>>>>>"):
            name = sides[0].split(" = ")[0]
            result.append(name + " = " + " + ".join(side.split(" = ")[1] for side in sides))
            sides = None
        elif not line.startswith("=======") or sides is None:
            (result if sides is None else sides).append(line)
    return "\n".join(result) + "\n"


def main(recording=None):
    rng = random.Random(7)
    edits = plan(rng)
    work_seconds = [rng.uniform(1, 9) for _ in edits]
    events, problems = [], []
    with tempfile.TemporaryDirectory() as temp:
        project = pathlib.Path(temp) / "project"
        project.mkdir()
        files = [f"part_{number:02}.txt" for number in range(AGENTS * OWN_FILES + AGENTS // 2)]
        for file in files:
            text = "".join(f"value_{line} = old\n" for line in range(LINES))
            (project / file).write_bytes(text.encode())
        store = Store(project, pathlib.Path(temp) / "data")
        start = time.monotonic()

        def note(agent, kind, paths=()):
            seconds = round(time.monotonic() - start, 3)
            events.append({"at": seconds, "agent": agent, "kind": kind, "files": sorted(map(files.index, paths))})

        def work(agent):
            task = store.begin(f"task-{agent}", Actor(f"agent-{agent}"))
            note(agent, "began")
            for number, line in edits[agent].items():
                path = task.root / files[number]
                old = f"value_{line} = old\n"
                path.write_bytes(path.read_bytes().replace(old.encode(), f"value_{line} = agent_{agent}\n".encode()))
            time.sleep(work_seconds[agent])
            while True:
                merged = task.merge()
                if merged["outcome"] == "conflicts":
                    paths = [conflict["path"] for conflict in merged["conflicts"]]
                    note(agent, "conflict", paths)
                    time.sleep(3)  # someone thinks about it
                    for path in paths:
                        text = (task.root / path).read_bytes().decode()
                        (task.root / path).write_bytes(settle(text).encode())
                    task.resolve(paths)
                    continue
                landing = task.land(merged)
                if landing["outcome"] == "landed":
                    note(agent, "landed", [change["path"] for change in landing["changes"]])
                    return

        def guarded(agent):
            try:
                work(agent)
            except Exception as error:  # reported below
                problems.append(error)

        threads = [threading.Thread(target=guarded, args=(agent,)) for agent in range(AGENTS)]
        for thread in threads:
            thread.start()
        for thread in threads:
            thread.join()
        if problems:
            raise problems[0]

        # Every change of every agent must be in the project.
        kept = 0
        for agent, own in enumerate(edits):
            for number, line in own.items():
                value = (project / files[number]).read_text().splitlines()[line].split(" = ")[1]
                kept += f"agent_{agent}" in value.split(" + ")
        changes = sum(map(len, edits))
        landed = [record["actor"]["agent"] for record in store.history(action="landed")]
        assert sorted(landed) == sorted(f"agent-{agent}" for agent in range(AGENTS))

    result = {
        "agents": AGENTS,
        "files": len(files),
        "changes": changes,
        "conflicts": sum(event["kind"] == "conflict" for event in events),
        "lost": changes - kept,
        "events": events,
    }
    print(*(f"{name}: {value}" for name, value in result.items() if name != "events"), sep=", ")
    if recording:
        rows = ",\n".join("    " + json.dumps(event) for event in result.pop("events"))
        head = json.dumps(result)[:-1]
        pathlib.Path(recording).write_text(f'{head}, "events": [\n{rows}\n]}}\n')
    return changes - kept


if __name__ == "__main__":
    sys.exit(1 if main(*sys.argv[1:]) else 0)

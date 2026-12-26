#!/usr/bin/env python3
"""Runs agent-changeset on merges that other people collected.

  run.py renames         the cases of git's own directory rename tests
  run.py conflictbench   180 real conflicts from Java projects
  run.py congra          real conflicts from C, C++, Java and Python projects
  run.py all             all three

The data is downloaded to benchmark/cache once, and checked. See README.md.
"""

import argparse
import collections
import hashlib
import json
import os
import pathlib
import random
import re
import shutil
import subprocess
import sys
import tarfile
import time
import urllib.request

HERE = pathlib.Path(__file__).resolve().parent
CACHE = HERE / "cache"
RESULTS = HERE / "results"

GIT_VERSION = "v2.51.0"
GIT_SCRIPTS = {
    "t6422-merge-rename-corner-cases.sh": "446ebc3844877ef7ba6519031cecf07d036d5f8402ab6874e02d071e2298e46f",
    "t6423-merge-rename-directories.sh": "e3e71b158fb702cce80ca6ee3bf89f5ec7daaedc63b766e1f876c6230f5afca9",
}
CONFLICTBENCH_COMMIT = "92e89168de27962cbe9bb251746919c6445d734e"
CONFLICTBENCH = f"https://codeload.github.com/UBOWENVT/ConflictBench/tar.gz/{CONFLICTBENCH_COMMIT}"
CONGRA = "https://api.figshare.com/v2/file/download/46967428"
# Published in the dataset's README.
CONGRA_MD5 = "869a312f577adcfe3a8654314a56d2a3"
CONGRA_GROUPS = 300


def download(url, name, algorithm=None, digest=None):
    path = CACHE / name
    if not path.exists():
        print(f"downloading {url}", file=sys.stderr)
        part = path.with_name(path.name + ".part")
        request = urllib.request.Request(url, headers={"User-Agent": "Mozilla/5.0 (compatible; benchmark)"})
        with urllib.request.urlopen(request, timeout=60) as source, open(part, "wb") as target:
            shutil.copyfileobj(source, target)
        part.replace(path)
    if digest:
        hasher = hashlib.new(algorithm)
        with open(path, "rb") as file:
            while part := file.read(1 << 20):
                hasher.update(part)
        found = hasher.hexdigest()
        if found != digest:
            sys.exit(f"{path} is not the expected file ({algorithm} {found}); delete it to download it again")
    return path


def make_cache():
    CACHE.mkdir(parents=True, exist_ok=True)
    # Keeps macOS from indexing hundreds of thousands of files.
    (CACHE / ".metadata_never_index").touch()


def fresh(name):
    """An empty folder for prepared cases, and a way to say it is complete."""
    folder = CACHE / "cases" / name
    shutil.rmtree(folder, ignore_errors=True)
    folder.mkdir(parents=True)
    return folder


def prepared(name, version):
    stamp = CACHE / "cases" / f"{name}.done"
    if stamp.exists() and stamp.read_text() == version:
        return CACHE / "cases" / name
    return None


def finish(name, version):
    (CACHE / "cases" / f"{name}.done").write_text(version)


def safe(path):
    # An ignore file in the data would hide other files of the same case.
    return re.sub(r"(^|/)\.gitignore$", r"\1gitignore", path)


def prepare_renames():
    version = f"{GIT_VERSION} 2"
    if folder := prepared("renames", version):
        return folder
    folder = fresh("renames")
    work = CACHE / "renames-work"
    shutil.rmtree(work, ignore_errors=True)
    for script, digest in GIT_SCRIPTS.items():
        source = download(f"https://raw.githubusercontent.com/git/git/{GIT_VERSION}/t/{script}", script, "sha256", digest)
        here = work / script[:5]
        here.mkdir(parents=True)
        text = source.read_text().replace(". ./test-lib.sh", f'. "{HERE / "git-renames.sh"}"')
        text = re.sub(r'^\. "\$TEST_DIRECTORY".*$', "", text, flags=re.M)
        (here / "script.sh").write_text(text)
        subprocess.run(["sh", "script.sh"], cwd=here, check=True, stdout=subprocess.DEVNULL)
        if (here / "failed.txt").exists():
            print(f"{script}: could not set up {(here / 'failed.txt').read_text().split()}", file=sys.stderr)
        for repo in sorted((here / "built").glob("*/*/.git")):
            def git(*args):
                return subprocess.run(["git", "-C", repo.parent, *args], capture_output=True, text=True)
            # The scripts have several ways to name the two sides.
            pairs = [("A", "B"), ("L", "R"), ("left", "right"), ("people", "rename-the-ring"), ("D", "E")]
            exists = lambda name: git("rev-parse", "--verify", "--quiet", f"refs/heads/{name}").returncode == 0
            one, two = next((pair for pair in pairs if all(map(exists, pair))), pairs[0])
            bases = git("merge-base", "--all", one, two).stdout.split()
            name = f"{script[:5]}-{repo.parent.parent.name}"
            if len(bases) != 1:
                print(f"{name}: left out, as it has {len(bases)} merge bases", file=sys.stderr)
                continue
            # Both ways round, as the project's side comes first.
            for project, task in [(one, two), (two, one)]:
                for side, commit in [("base", bases[0]), ("project", project), ("task", task)]:
                    target = folder / f"{name}.{project}-{task}" / side
                    target.mkdir(parents=True)
                    archive = subprocess.run(["git", "-C", repo.parent, "archive", commit], capture_output=True, check=True)
                    subprocess.run(["tar", "-x", "-C", target], input=archive.stdout, check=True)
    shutil.rmtree(work)
    finish("renames", version)
    return folder


def unpack(archive, folder, place):
    """Extracts files; `place` maps a name to a path in `folder`, or None."""
    with tarfile.open(archive) as tar:
        for member in tar:
            if not member.isfile() or not (path := place(member.name)):
                continue
            target = folder / safe(path)
            if not target.resolve().is_relative_to(folder.resolve()):
                sys.exit(f"{member.name} leads outside its archive")
            target.parent.mkdir(parents=True, exist_ok=True)
            with tar.extractfile(member) as source, open(target, "wb") as out:
                shutil.copyfileobj(source, out)


def prepare_conflictbench():
    if folder := prepared("conflictbench", CONFLICTBENCH_COMMIT):
        return folder
    archive = download(CONFLICTBENCH, "conflictbench.tar.gz")
    folder = fresh("conflictbench")
    sides = {"base": "base", "left": "project", "right": "task", "child": "resolved"}

    def place(name):
        match = re.fullmatch(r"[^/]+/Resource/merge_scenarios/([^/]+)/([^/]+)/([^/]+)/(.+)", name)
        if match and match[3] in sides:
            return f"{match[1]}-{match[2][:10]}/{sides[match[3]]}/{match[4]}"

    unpack(archive, folder, place)
    finish("conflictbench", CONFLICTBENCH_COMMIT)
    return folder


def prepare_congra():
    version = f"{CONGRA_MD5} {CONGRA_GROUPS} 2"
    if folder := prepared("congra", version):
        return folder
    archive = download(CONGRA, "congra.tar.gz", "md5", CONGRA_MD5)
    folder = fresh("congra")
    sides = {"base": "base", "a": "project", "b": "task", "resolved": "resolved"}
    seen = {}
    clashes = set()

    def place(name):
        match = re.fullmatch(r"(?:.*/)?raw_datasets/([^/]+)/([^/]+)/([^/]+)/([^/]+)/(.+)", name)
        if not match or match[4] not in sides:
            return None
        language, project, pair, side, path = match.groups()
        # There are 11,234 merges, so each case holds many, in a folder each.
        group = int(hashlib.sha256(f"{project}/{pair}".encode()).hexdigest(), 16) % CONGRA_GROUPS
        path = f"{group:03}/{sides[side]}/{language}-{project}-{pair}/{path}"
        # Some systems cannot hold names that differ only in letter case.
        if seen.setdefault(path.lower(), path) != path:
            clashes.add(path.split("/")[0] + "/{}/" + path.split("/")[2])
            return None
        return path

    unpack(archive, folder, place)
    for clash in sorted(clashes):
        print(f"left out, as names differ only in letter case: {clash.format('*')}", file=sys.stderr)
        for side in sides.values():
            shutil.rmtree(folder / clash.format(side), ignore_errors=True)
    finish("congra", version)
    return folder


def build():
    command = ["cargo", "build", "--release", "--package", "agent-changeset-benchmark", "--features", "fast",
               "--message-format=json-render-diagnostics"]
    out = subprocess.run(command, cwd=HERE, check=True, stdout=subprocess.PIPE, text=True).stdout
    return next(m["executable"] for m in map(json.loads, out.splitlines()) if m.get("executable"))


def run(name, prepare, runner, sample, jobs):
    folder = prepare()
    if sample:
        cases = sorted(path for path in folder.iterdir())
        chosen = random.Random(1).sample(cases, min(sample, len(cases)))
        folder = CACHE / "cases" / f"{name}-sample"
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir()
        for case in chosen:
            (folder / case.name).symlink_to(case, target_is_directory=True)
    start = time.monotonic()
    out = subprocess.run([runner, "cases", folder, str(jobs)], check=True, stdout=subprocess.PIPE, text=True).stdout
    seconds = time.monotonic() - start
    results = sorted((json.loads(line) for line in out.splitlines()), key=lambda result: result["case"])
    if len(results) != sum(1 for _ in folder.iterdir()):
        sys.exit(f"{name}: only {len(results)} cases ran")
    RESULTS.mkdir(exist_ok=True)
    (RESULTS / f"{name}.jsonl").write_text("".join(json.dumps(result, sort_keys=True) + "\n" for result in results))
    failed = [result for result in results if "failed" in result]
    fine = [result for result in results if "failed" not in result]
    kinds = collections.Counter()
    for result in fine:
        kinds.update(result["kinds"])
    total = lambda key: sum(result[key] for result in fine)
    print(f"\n{name}: {len(fine)} of {len(results)} cases passed, in {seconds:.0f} s")
    print(f"  files: {total('files')}, conflicts reported: {total('conflicts')}")
    for kind, count in kinds.most_common():
        print(f"    {kind}: {count}")
    if total("merged_like_developers") + total("merged_unlike_developers"):
        print(f"  merged without asking: {total('merged_like_developers')} files as the developers did, "
              f"{total('merged_unlike_developers')} differently")
    for result in failed[:20]:
        print(f"  FAILED {result['case']}: {result['failed'][:600]}")
    if len(failed) > 20:
        print(f"  ... and {len(failed) - 20} more, in {RESULTS / (name + '.jsonl')}")
    return not failed


def main():
    suites = {"renames": prepare_renames, "conflictbench": prepare_conflictbench, "congra": prepare_congra}
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("suite", choices=[*suites, "all"])
    parser.add_argument("--sample", type=int, metavar="N", help="run only N cases, always the same ones")
    parser.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) // 2), help="cases at a time")
    options = parser.parse_args()
    make_cache()
    runner = build()
    chosen = suites if options.suite == "all" else [options.suite]
    passed = [run(name, suites[name], runner, options.sample, options.jobs) for name in chosen]
    sys.exit(0 if all(passed) else 1)


if __name__ == "__main__":
    main()

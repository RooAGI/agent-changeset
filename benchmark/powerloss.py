#!/usr/bin/env python3
"""Cuts the power at many moments and checks that the library recovers.

Linux records every write of a real file system with dm-log-writes while the
library lands, undoes and edits. The script then rebuilds the disk as it would be
after a power cut: everything flushed before the cut is there, and any part of
what was not flushed may be. Each such disk is mounted and checked.

This is CrashMonkey's method, applied to a library instead of a file system.

Needs Linux with dm-log-writes, and asks for root through sudo. Elsewhere,
--vm runs it in a virtual machine made with Lima (https://lima-vm.io).
"""

import argparse
import concurrent.futures
import json
import os
import pathlib
import platform
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import time

HERE = pathlib.Path(__file__).resolve().parent
RESULTS = HERE / "results"
VM = "changeset-bench"
SIZE = 512 << 20
MAGIC = 0x6A736677736872
FLUSH, FUA, DISCARD, MARK = 1, 2, 4, 8
MAKE = {
    "ext4": ["mkfs.ext4", "-q", "-F", "-E", "nodiscard,lazy_itable_init=0,lazy_journal_init=0"],
    "xfs": ["mkfs.xfs", "-q", "-f", "-K"],
    "btrfs": ["mkfs.btrfs", "-q", "-f", "-K"],
}
MOUNT = {"ext4": "nodiscard", "xfs": "nodiscard,nouuid", "btrfs": "nodiscard"}


def call(*command, **options):
    return subprocess.run([str(part) for part in command], check=True, text=True, stdout=subprocess.PIPE, **options).stdout


def loop(image):
    return call("losetup", "--find", "--show", image).strip()


def record(filesystem, runner, work):
    """Runs the workload, and returns the log of what reached the disk."""
    disk, log = work / "disk", work / "log"
    for path, size in [(disk, SIZE), (log, 4 * SIZE)]:
        with open(path, "wb") as file:
            file.truncate(size)
    device, point = f"changeset-bench-{os.getpid()}", work / "mount"
    point.mkdir()
    loops = [loop(disk)]
    try:
        loops.append(loop(log))
        table = f"0 {SIZE // 512} log-writes {loops[0]} {loops[1]}"
        call("dmsetup", "create", device, "--table", table)
        try:
            call(*MAKE[filesystem], f"/dev/mapper/{device}")
            call("mount", "-t", filesystem, "-o", MOUNT[filesystem], f"/dev/mapper/{device}", point)
            try:
                call(runner, "powerloss-work", point, device)
            finally:
                call("umount", point)
        finally:
            call("dmsetup", "remove", "--retry", device)
    finally:
        for name in loops:
            call("losetup", "--detach", name)
    disk.unlink()
    return log


def entries(log):
    """The writes, flushes and marks, in order. The format is the kernel's."""
    found = []
    with open(log, "rb") as file:
        magic, version, count, sector = struct.unpack("<QQQI", file.read(28))
        if magic != MAGIC or version != 1:
            sys.exit("the log has an unknown format")
        at = sector
        for _ in range(count):
            file.seek(at)
            start, length, flags, data = struct.unpack("<QQQQ", file.read(32))
            name = file.read(data).decode() if flags & MARK else None
            at += sector
            if name == "dm-log-writes-end":
                # The kernel's own mark, when the device is removed.
                continue
            found.append((flags, start * sector, length * sector, at, name))
            if not flags & DISCARD:
                at += length * sector
    return found


def apply(entry, log, image):
    flags, start, length, at, _ = entry
    if flags & MARK or not length:
        return
    image.seek(start)
    if flags & DISCARD:
        image.write(bytes(length))
    else:
        log.seek(at)
        image.write(log.read(length))


def plan(log, points, seed):
    """Moments to cut the power: at flushes, and between them.

    Each is (entry, extra): all entries up to the last flush are on the disk, and
    those of the later ones that are listed in `extra`.
    """
    chooser = random.Random(seed)
    first = next(i for i, entry in enumerate(log) if entry[4] == "begun")
    flushes = [i for i in range(first, len(log)) if log[i][0] & FLUSH]
    cuts = [(i, i, []) for i in chooser.sample(flushes, min(points // 2, len(flushes)))]
    while len(cuts) < points:
        moment = chooser.randrange(first, len(log))
        flushed = max((i for i in range(moment + 1) if log[i][0] & FLUSH), default=0)
        # A FUA write is on the disk once it is complete; the rest is luck.
        luck = chooser.choice([0.0, 0.5, 0.9, 1.0])
        extra = [i for i in range(flushed + 1, moment + 1) if log[i][0] & FUA or chooser.random() < luck]
        cuts.append((moment, flushed, extra))
    return sorted(cuts, key=lambda cut: cut[1]), len(flushes)


def check(filesystem, runner, image, point, reached):
    # The library knows a project by its path, so every copy is mounted at the
    # same one, each in a mount namespace of its own.
    script = 'mount -t "$1" -o "$2" "$3" "$4" || exit 99; "$5" powerloss-check "$4" "$6"; code=$?; umount "$4"; exit $code'
    options = "loop," + MOUNT[filesystem]
    result = subprocess.run(["unshare", "--mount", "sh", "-c", script, "_", filesystem, options, str(image), str(point),
                             str(runner), reached], text=True, stderr=subprocess.PIPE, stdout=subprocess.DEVNULL)
    if result.returncode == 99:
        return f"the file system does not mount: {result.stderr.strip()}"
    return (result.stderr.strip() or "the check ended early") if result.returncode else None


def test(filesystem, runner, options, base):
    start = time.monotonic()
    work = pathlib.Path(tempfile.mkdtemp(prefix=f"changeset-{filesystem}-", dir=base))
    problems = []
    try:
        path = record(filesystem, runner, work)
        log = entries(path)
        cuts, flushes = plan(log, options.points, options.seed)
        # Copies of one btrfs cannot be mounted side by side: they share an id.
        workers = 1 if filesystem == "btrfs" else options.jobs
        disk = work / "replay"
        with open(disk, "wb") as file:
            file.truncate(SIZE)
        done = 0
        waiting = {}

        def collect(wait_for):
            finished, _ = concurrent.futures.wait(waiting, return_when=wait_for)
            for future in finished:
                cut, image = waiting.pop(future)
                image.unlink()
                if future.result():
                    problems.append({"filesystem": filesystem, "entry": cut[0], "flushed": cut[1],
                                     "extra": len(cut[2]), "problem": future.result()})

        with open(path, "rb") as source, concurrent.futures.ThreadPoolExecutor(workers) as pool:
            for number, cut in enumerate(cuts):
                moment, flushed, extra = cut
                with open(disk, "r+b") as image:
                    for entry in log[done:flushed + 1]:
                        apply(entry, source, image)
                done = max(done, flushed + 1)
                copy = work / f"cut-{number}"
                call("cp", "--sparse=always", disk, copy)
                with open(copy, "r+b") as image:
                    for index in extra:
                        apply(log[index], source, image)
                reached = [entry[4] for entry in log[:moment + 1] if entry[4]][-1]
                waiting[pool.submit(check, filesystem, runner, copy, work / "mount", reached)] = (cut, copy)
                if len(waiting) >= workers + 1:
                    collect(concurrent.futures.FIRST_COMPLETED)
            collect(concurrent.futures.ALL_COMPLETED)
    finally:
        shutil.rmtree(work, ignore_errors=True)
    return {"filesystem": filesystem, "cuts": len(cuts), "flushes": flushes, "entries": len(log),
            "seconds": round(time.monotonic() - start), "problems": problems}


def in_vm(options):
    """Runs this script in a virtual machine, on a copy of the sources."""
    if not shutil.which("limactl"):
        sys.exit("--vm needs Lima: https://lima-vm.io")
    names = call("limactl", "list", "--format", "{{.Name}}").split()
    if VM not in names:
        subprocess.run(["limactl", "start", "--tty=false", f"--name={VM}", "--cpus=4", "--memory=4", "--disk=20",
                        "--mount-none", "template:ubuntu-24.04"], check=True)
    elif "Running" not in call("limactl", "list", VM, "--format", "{{.Status}}"):
        subprocess.run(["limactl", "start", "--tty=false", VM], check=True)
    inside = ["limactl", "shell", "--workdir=/", VM, "bash", "-ec"]
    subprocess.run([*inside, """
        extra=linux-modules-extra-$(uname -r)
        if ! dpkg -s $extra gcc git xfsprogs btrfs-progs curl >/dev/null 2>&1; then
            sudo apt-get update -qq
            sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq $extra gcc git xfsprogs btrfs-progs curl >/dev/null
        fi
        test -x ~/.cargo/bin/cargo || curl -fsSL https://sh.rustup.rs | sh -s -- -y -q --profile minimal
        rm -rf ~/source && mkdir ~/source
    """], check=True)
    files = subprocess.run(["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"], cwd=HERE.parent,
                           check=True, stdout=subprocess.PIPE).stdout
    with tempfile.NamedTemporaryFile() as names:
        names.write(files)
        names.flush()
        sources = subprocess.Popen(["tar", "-c", "--no-xattrs", "--null", "-T", names.name], cwd=HERE.parent, stdout=subprocess.PIPE)
        subprocess.run([*inside, "tar -x -C ~/source"], stdin=sources.stdout, check=True)
        if sources.wait():
            sys.exit("the sources could not be copied")
    arguments = [f"--points={options.points}", f"--seed={options.seed}", f"--jobs={min(options.jobs, 4)}",
                 *(["--control"] if options.control else []), *options.filesystem]
    code = subprocess.run([*inside, 'source ~/.cargo/env; cd ~/source; python3 benchmark/powerloss.py "$@"', "_", *arguments]).returncode
    if options.delete_vm:
        subprocess.run(["limactl", "delete", "--force", VM], check=True)
    else:
        print(f"The virtual machine {VM} is still there. Remove it with: limactl delete --force {VM}")
    sys.exit(code)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("filesystem", nargs="*", help="ext4, xfs or btrfs; all if none is given")
    parser.add_argument("--points", type=int, default=300, help="power cuts for each file system (300)")
    parser.add_argument("--seed", type=int, default=1, help="chooses other moments")
    parser.add_argument("--jobs", type=int, default=os.cpu_count() or 1, help="checks at a time")
    parser.add_argument("--control", action="store_true",
                        help="build without disk flushes; this must find problems, or the benchmark is broken")
    parser.add_argument("--vm", action="store_true", help=f"run in a Lima virtual machine named {VM}")
    parser.add_argument("--delete-vm", action="store_true", help="with --vm: delete it afterwards")
    parser.add_argument("--runner", help=argparse.SUPPRESS)
    options = parser.parse_args()
    options.filesystem = options.filesystem or list(MAKE)
    if unknown := set(options.filesystem) - set(MAKE):
        parser.error(f"unknown file system {', '.join(unknown)}")
    if options.vm:
        in_vm(options)
    if platform.system() != "Linux":
        sys.exit("this needs Linux; use --vm to run it in a virtual machine")
    if not options.runner:
        command = ["cargo", "build", "--release", "--package", "agent-changeset-benchmark",
                   "--message-format=json-render-diagnostics", *(["--features", "fast"] if options.control else [])]
        out = subprocess.run(command, cwd=HERE, check=True, stdout=subprocess.PIPE, text=True).stdout
        options.runner = next(m["executable"] for m in map(json.loads, out.splitlines()) if m.get("executable"))
        if os.geteuid():
            os.execvp("sudo", ["sudo", sys.executable, __file__, *sys.argv[1:], "--runner", options.runner])
    call("modprobe", "dm-log-writes")
    base = "/dev/shm" if os.path.isdir("/dev/shm") else None
    # One after another; each uses all the jobs, and memory for its disks.
    results = [test(name, options.runner, options, base) for name in options.filesystem]
    RESULTS.mkdir(exist_ok=True)
    name = "powerloss-control.json" if options.control else "powerloss.json"
    (RESULTS / name).write_text(json.dumps(results, indent=2))
    # Not root's, or the person could not delete them.
    owner = HERE.stat()
    for path in [RESULTS, RESULTS / name]:
        os.chown(path, owner.st_uid, owner.st_gid)
    for result in results:
        problems = result["problems"]
        print(f"\n{result['filesystem']}: {result['cuts'] - len(problems)} of {result['cuts']} power cuts recovered, "
              f"in {result['seconds']} s ({result['entries']} disk operations, {result['flushes']} flushes)")
        for problem in problems[:5]:
            print(f"  FAILED at {problem['entry']}, with {problem['extra']} unflushed writes: {problem['problem'][:700]}")
        if len(problems) > 5:
            print(f"  ... and {len(problems) - 5} more, in {RESULTS / name}")
    broken = any(result["problems"] for result in results)
    if options.control:
        print("\nThe control found problems, as it must." if broken else "\nThe control found nothing: the benchmark is broken.")
        broken = not broken
    sys.exit(1 if broken else 0)


if __name__ == "__main__":
    main()

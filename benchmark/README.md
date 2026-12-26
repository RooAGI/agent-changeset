# Benchmarks

Cases that other people collected, and power cuts. They check the library where
its own tests cannot: on real conflicts, on git's corner cases, and on what a
disk holds after the power fails.

| Suite | What it covers | Command |
| --- | --- | --- |
| Renames | git's own tests of renamed files and folders, both ways round | `python3 benchmark/run.py renames` |
| [ConflictBench](https://github.com/UBOWENVT/ConflictBench) | 180 real conflicts from Java projects | `python3 benchmark/run.py conflictbench` |
| [ConGra](https://github.com/HKU-System-Security-Lab/ConGra) | 11,234 real merges from C, C++, Java and Python projects | `python3 benchmark/run.py congra` |
| Power loss | 300 power cuts each on ext4, XFS and Btrfs | `python3 benchmark/powerloss.py` |

They need Python 3.9, Rust and git. A script exits with an error if any case
fails, and writes the details to `benchmark/results/`.

## Merges

`run.py` downloads the data to `benchmark/cache/`, checks it, and passes every
case through the whole library: begin, merge, resolve, land, undo. It fails if

- the result, or the list of conflicts, is not the same as plain git's;
- the saved copies of a conflicting file are not the versions that went in;
- a line that one side added is missing from the result;
- what lands is not exactly the resolution, or undo is not exact.

It also counts files that were merged without a conflict but not the way the
developers did it. That is information, not a failure: the library reports
conflicts, it does not decide them.

ConGra is large: a download of 2.4 GB, about 5 GB unpacked, and several minutes.
`--sample 30` runs a tenth of it, always the same part. `--jobs` sets how many
cases run at a time.

On Linux and macOS only; the rename suite needs a Unix shell. A few of git's
cases are left out, because they have several merge bases or cannot be set up
outside git's own test suite. On systems that ignore letter case, so are ConGra
merges with names that differ only in case. The script lists all of these.

## Power loss

`powerloss.py` records every disk write with Linux's `dm-log-writes` while the
library lands, undoes and edits. It rebuilds the disk as it could be after a cut:
everything that was flushed, and a random part of what was not. The library must
then open its store and show a project that is whole, no older than what it
reported as done, and explained by its history.

This is the method of [CrashMonkey](https://github.com/utsaslab/crashmonkey),
which itself tests file systems, not programs, and needs an old Linux kernel.

It needs root, for which it calls `sudo`. On other systems, use a virtual machine:

```sh
python3 benchmark/powerloss.py --vm               # needs Lima; keeps the machine
python3 benchmark/powerloss.py --vm --delete-vm   # removes it at the end
python3 benchmark/powerloss.py --vm --control     # without disk flushes: must fail
python3 benchmark/powerloss.py ext4 --seed 2      # other moments
```

Run the control after changing the benchmark. If it finds nothing, the benchmark
is broken. Only Linux file systems are covered, not those of macOS and Windows.

## Licenses

The data is downloaded and never part of this repository. git's tests are GPL-2.0;
`git-renames.sh` only stands in for the functions they call. We found no license
for ConflictBench and ConGra: do not commit or pass on their files.

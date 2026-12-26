# Testing and benchmarks

CI runs the tests on macOS, Linux and Windows.

| Tests | What they check |
| --- | --- |
| Behavior | every operation, with hostile links, pipes and paths |
| Conformance | corner cases and random edits have the same result on every system, with and without git |
| Crash | every operation is stopped at each of its steps, and so is the recovery; the project must be entirely old or entirely new |
| Kill | the same for landings, by ending a real process |
| Bindings | the Python and Node.js packages |

## Benchmarks

The benchmarks use cases that other people collected, and simulated power cuts.
Results for 0.1.0:

| Benchmark | Cases | Passed |
| --- | --- | --- |
| git's own rename tests | 188 | 188 |
| [ConflictBench](https://github.com/UBOWENVT/ConflictBench), conflicts from Java projects | 180 | 180 |
| [ConGra](https://github.com/HKU-System-Security-Lab/ConGra), merges from C, C++, Java and Python projects | 300 groups, 24,755 files | 300 |
| Power cuts on ext4, XFS and Btrfs | 4,500 | 4,500 |

A merge passes if it equals plain git's, reports the same conflicts, loses no
added line, and lands and undoes exactly. It does not measure how good a
resolution is: the library reports conflicts, it does not decide them.

The merge benchmarks ran on macOS and the power cuts on Linux. Some of git's cases
were left out because they cannot be set up outside its test suite, and so were
three ConGra files whose names differ only in letter case. Power loss on macOS and
Windows is not tested.

To run them, see
[`benchmark/`](https://github.com/RooAGI/agent-changeset/tree/main/benchmark).

# Working on this repository

Rules for people and agents who change this code.

- **Priorities, in order:** reliability, security, portability, speed.
- **Never lose user work.** When unsure, stop and report. A change to landing or
  recovery needs a test that interrupts it at every step.
- **No environment variables.** Do not read or set them. Settings belong in
  `StoreOptions`. Inherited `GIT_*` variables are removed for git processes.
- **Treat task files as untrusted.** Reach them only through `fsx::Root`, never
  by joining paths. Never let git open a project or task folder's files.
- **All git commands** go through `src/git.rs`.
- **Changes to storage or flushing** need `benchmark/powerloss.py`; crash tests
  cannot see a missing flush.
- **Never commit benchmark data.** It is under other licenses.
- **Same results everywhere.** If `tests/conformance.txt` changes, explain why.
- **Telemetry** must not contain paths, labels, messages or contents.
- Update `docs/` when the API or a setting changes, and `docs/design.md` when a guarantee or the storage layout changes.
- Commits have no co-author lines for tools.

```sh
cargo test                          # quick
cargo test --all-features           # with crash tests; takes several minutes
cargo clippy --workspace --all-targets --all-features
python3 benchmark/run.py renames    # see benchmark/README.md for the others
cd bindings/node && node build.mjs --debug && npm test
pip install ./bindings/python && python -m unittest discover -s bindings/python/tests   # in a virtual environment
```

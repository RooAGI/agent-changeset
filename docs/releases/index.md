# How to release

1. Set the version in `Cargo.toml`, `bindings/node/Cargo.toml`,
   `bindings/node/package.json`, `bindings/python/Cargo.toml` and
   `bindings/python/pyproject.toml`, and where the documentation names it. Add
   `docs/releases/MAJOR.MINOR.PATCH.md` and list it in `mkdocs.yml`.
2. Push to `main` and wait until CI passes on macOS, Linux and Windows.
3. Tag that commit:

    ```sh
    git tag -a v0.1.1 -m "Agent Changeset v0.1.1"
    git push origin v0.1.1
    ```

The tag starts [`publish.yml`](https://github.com/RooAGI/agent-changeset/blob/main/.github/workflows/publish.yml).
It builds and tests the packages for every system, publishes them to PyPI and
npm, creates the GitHub release, and deploys the documentation. If a step fails,
rerun the failed jobs; versions that are already published are skipped. A
published version cannot be replaced, so a mistake needs a new version.

PyPI trusts this workflow and needs no token. npm uses the repository secret
`NPM_TOKEN`. The crate is not published to crates.io yet.

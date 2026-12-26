# How to release

1. Set the version in `Cargo.toml`, `bindings/node/Cargo.toml`,
   `bindings/node/package.json`, `bindings/python/Cargo.toml` and
   `bindings/python/pyproject.toml`, and where the documentation names it. Add
   `docs/releases/MAJOR.MINOR.PATCH.md` and list it in `mkdocs.yml`.
2. Push to `main` and wait until CI passes on macOS, Linux and Windows.
3. Tag that commit, create the release, and deploy the documentation from the tag:

    ```sh
    git tag -a v0.1.0 -m "Agent Changeset v0.1.0"
    git push origin v0.1.0
    gh release create v0.1.0 --title "Agent Changeset 0.1.0" --notes-file docs/releases/0.1.0.md
    gh workflow run docs.yml --field ref=v0.1.0
    ```

Pushes to `main` only check that the site builds, so the published documentation
always matches the latest release. Packages are not published to crates.io, PyPI
or npm yet.

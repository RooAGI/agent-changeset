#!/usr/bin/env bash
# Runs one test suite, or all of them, one after the other.
set -euo pipefail

suite() {
  case "$1" in
    # With real disk flushes.
    behavior)
      cargo test --locked --no-fail-fast --lib --bins --test changesets --test history --test links
      cargo test --locked --doc
      ;;
    conformance) cargo test --locked --test conformance ;;
    # Interrupts every operation at each of its steps.
    crash) cargo test --locked --no-fail-fast --features failpoints --test crash --test kill ;;
    lint)
      for file in LICENSE NOTICE; do
        cmp "$file" "bindings/node/$file"
        cmp "$file" "bindings/python/$file"
      done
      cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
      ;;
    node) (cd bindings/node && node build.mjs --debug && npm test) ;;
    python)
      python -m pip install ./bindings/python
      python -m unittest discover -s bindings/python/tests -v
      python bindings/python/examples/twelve_agents.py
      ;;
    *) echo "no such suite: $1" >&2; return 2 ;;
  esac
}

if [ "$1" != all ]; then
  suite "$1"
  exit
fi
failed=()
for name in lint behavior node python conformance crash; do
  echo "::group::$name"
  # In its own shell, because `set -e` does not work inside a condition.
  bash "$0" "$name" || failed+=("$name")
  echo "::endgroup::"
done
if [ "${#failed[@]}" -gt 0 ]; then
  echo "::error::failed: ${failed[*]}"
  exit 1
fi

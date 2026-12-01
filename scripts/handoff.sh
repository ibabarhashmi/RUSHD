#!/bin/sh
# Write HANDOFF.md from real state, then prove it passes the hard gate.
#
# Run before a compaction and before a long tool-heavy phase. The Rust binary
# owns the content; this script owns the final gate check.
set -eu
cd "$(dirname "$0")/.."

find_bin() {
  if [ -n "${RUSHD_BIN:-}" ] && [ -x "${RUSHD_BIN}" ]; then
    echo "${RUSHD_BIN}"
    return 0
  fi
  if command -v rushd >/dev/null 2>&1; then
    command -v rushd
    return 0
  fi
  if [ -x target/release/rushd ]; then
    echo "$PWD/target/release/rushd"
    return 0
  fi
  if [ -x "$HOME/.rushd/bin/rushd" ]; then
    echo "$HOME/.rushd/bin/rushd"
    return 0
  fi
  if command -v cargo >/dev/null 2>&1 || [ -x "$HOME/.cargo/bin/cargo" ]; then
    PATH="$HOME/.cargo/bin:$PATH" cargo build --release --quiet
    echo "$PWD/target/release/rushd"
    return 0
  fi
  return 1
}

BIN=$(find_bin) || {
  echo "handoff: no rushd binary and no cargo; cannot write HANDOFF.md" >&2
  exit 1
}

"$BIN" handoff

if "$BIN" handoff --check; then
  echo "handoff: fresh ($(wc -l < HANDOFF.md | tr -d ' ') lines)"
  echo "resume:  cat HANDOFF.md && make check"
else
  echo "handoff: STALE — the gate will fail until this file is newer than the sources" >&2
  exit 1
fi

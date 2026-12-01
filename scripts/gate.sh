#!/bin/sh
# The gate.  Every acceptance command runs here; the log is the evidence.
# Any failure stops the build with a non-zero exit.
set -eu
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"

LOG=target/gate.log
mkdir -p target
: > "$LOG"

BIN=target/release/rushd
if [ ! -x "$BIN" ]; then
  echo "== build" | tee -a "$LOG"
  cargo build --release >>"$LOG" 2>&1 || { tail -40 "$LOG"; exit 1; }
fi

run() {
  name=$1
  shift
  echo "== $name" >>"$LOG"
  if "$@" >>"$LOG" 2>&1; then
    echo "ok   $name"
  else
    # The failure goes in the log too: `rushd aar` reads it to know which step
    # is red, and a step name is stable where its detail is not.
    echo "FAIL $name" | tee -a "$LOG"
    tail -40 "$LOG"
    exit 1
  fi
}

build_steps() {
  run "build" cargo build --release
  run "fmt" cargo fmt --all --check
  run "test" cargo test
  run "clippy" cargo clippy --all-targets -- -D warnings
  run "eval all" "$BIN" eval all
  run "doctor --strict" "$BIN" doctor --strict
}

build_steps
# A fresh clone has no handoff yet; generate one so the gate is runnable
# anywhere. Once it exists, staleness is enforced.
if [ ! -f HANDOFF.md ]; then
  echo "== handoff (first run)" >>"$LOG"
  "$BIN" handoff >>"$LOG" 2>&1
fi
run "handoff --check" "$BIN" handoff --check
./scripts/plugin-proof.sh | tee -a "$LOG"

echo
echo "gates green — log: $LOG"

#!/bin/sh
# The whole-product journey: every surface the product exposes, walked the
# way an operator walks it, with a real brain.
#
#   scripts/e2e-whole.sh [provider]
#
# The provider is RUSHD_E2E_BRAIN, or the first argument.  Default: nvidia.
# The suite is opt-in (every scenario is #[ignore]) because it needs a
# provider, it costs money, and it is not deterministic.
#
# The mock is refused.  A run that quietly fell back to the mock would prove
# nothing, and that is the one failure this script must not allow.  A `cli:`
# harness is refused for the same reason: it is an arbitrary command, which
# is the mock by another name.  A custom endpoint is refused too: a local
# server that answers like a provider proves nothing about the provider.
#
# The run is capped: every scenario has a deadline, and this script has a
# watchdog for the case where the harness itself hangs.  Every path out of
# this script kills the whole process group, so an operator who stops the run
# does not leave a daemon behind: a daemon left behind keeps calling the
# provider, and that costs money.
#
# The guide: docs/004-e2e-testing.md
set -eu

REPO=$(cd "$(dirname "$0")/.." && pwd)
cd "$REPO"

BRAIN=$(printf '%s' "${1:-${RUSHD_E2E_BRAIN:-${RUSHD_BRAIN:-nvidia}}}" | tr -d '[:space:]')
case "$BRAIN" in
  mock|MOCK|"")
    echo "e2e-whole: the mock brain proves nothing here; name a real provider" >&2
    exit 2
    ;;
  cli:*)
    echo "e2e-whole: a cli: harness can be any scripted command, which is the mock by another name; name a provider" >&2
    exit 2
    ;;
  *@*)
    echo "e2e-whole: a custom endpoint ($BRAIN) cannot prove a real model; name a provider" >&2
    exit 2
    ;;
esac

# The provider kind, not the whole spec: a spec may carry a model name or a
# base URL, and the transcript is not the place for a secret.
KIND=$(printf '%s' "$BRAIN" | cut -d: -f1 | cut -d@ -f1)
echo "e2e-whole: the provider is $KIND"
echo "e2e-whole: the model answers in its own words; the assertions are about the system"

MAX_SECONDS=${RUSHD_E2E_MAX_SECONDS:-7200}
# One thread by default: a provider that rate-limits parallel workers makes a
# parallel run flaky, and a flaky run proves nothing.  Raise it with
# RUSHD_E2E_THREADS when the provider can take the load.
THREADS=${RUSHD_E2E_THREADS:-1}
echo "e2e-whole: the run is capped at ${MAX_SECONDS}s, ${THREADS} thread(s)"

# The pre-flight: the product asks the provider, and the product names the
# key it is missing.  This script keeps no table of provider keys — a table
# here could drift from the product's own, and a provider this script does
# not know about would run with no key check at all.  The probe runs in a
# scratch home, so it never touches the operator's store.
PROBE_HOME=$(mktemp -d "${TMPDIR:-/tmp}/rushd-e2e-probe.XXXXXX")
if ! PROBE=$(RUSHD_BRAIN="$BRAIN" RUSHD_HOME="$PROBE_HOME" \
  cargo run --release --locked --quiet -- brain test 2>&1); then
  echo "e2e-whole: the provider cannot answer; the product says:" >&2
  echo "$PROBE" >&2
  rm -rf "$PROBE_HOME"
  exit 2
fi
rm -rf "$PROBE_HOME"

mkdir -p target
LOG=target/e2e-whole.log
: > "$LOG"

START=$(date +%s)

# Job control gives the run its own process group, so one kill takes the
# harness, the test binary and every daemon the test binary started.
set -m
RUSHD_E2E_BRAIN="$BRAIN" cargo test --release --locked --test e2e_whole_product -- \
  --ignored --nocapture --test-threads="$THREADS" >"$LOG" 2>&1 &
CARGO=$!
set +m

# The operator watches the run as it happens; the log is the transcript.
tail -n +1 -f "$LOG" &
TAIL=$!

# The watchdog: if the harness hangs, the operator gets a failure, not a
# terminal that never returns.  It takes the test binary with it.
#
# The watchdog writes to /dev/null on purpose: a background process that keeps
# this script's stdout open keeps the reader waiting, and a run that has
# already finished must not look like a run that hangs.
WATCHDIR=$(mktemp -d "${TMPDIR:-/tmp}/rushd-e2e-watchdog.XXXXXX")
(
  sleep "$MAX_SECONDS" &
  SLEEP=$!
  echo "$SLEEP" > "$WATCHDIR/sleep.pid"
  wait "$SLEEP"
  kill -KILL -"$CARGO" 2>/dev/null || true
) >/dev/null 2>&1 &
WATCH=$!

# The cleanup runs on every path out of this script: the watchdog, its sleep,
# the whole process group and the tail.  Nothing that spends money outlives
# the run.
cleanup() {
  kill "$WATCH" 2>/dev/null || true
  if [ -f "$WATCHDIR/sleep.pid" ]; then
    kill "$(cat "$WATCHDIR/sleep.pid")" 2>/dev/null || true
  fi
  kill -KILL -"$CARGO" 2>/dev/null || true
  kill "$TAIL" 2>/dev/null || true
  wait "$TAIL" 2>/dev/null || true
  rm -rf "$WATCHDIR"
}
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM
trap cleanup EXIT

set +e
wait "$CARGO"
STATUS=$?
set -e

cleanup
trap - INT TERM EXIT

END=$(date +%s)
echo
echo "e2e-whole: what the run cost:"
grep -E '^scenario ' "$LOG" || true
if [ "$STATUS" -ne 0 ]; then
  echo "e2e-whole: the run failed (status $STATUS) after $((END - START))s — transcript: $LOG" >&2
  exit "$STATUS"
fi

echo "e2e-whole: green in $((END - START))s — transcript: $LOG"
echo "e2e-whole: the guide is docs/004-e2e-testing.md"

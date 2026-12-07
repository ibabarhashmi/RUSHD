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
# nothing, and that is the one failure this script must not allow.
#
# The run is capped: every scenario has a deadline, and this script has a
# watchdog for the case where the harness itself hangs.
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
esac
case "$BRAIN" in
  *@*)
    echo "e2e-whole: a custom endpoint ($BRAIN) cannot prove a real model; name a provider" >&2
    exit 2
    ;;
esac

# The key must be in the environment the child will see, not merely set in
# this shell.  Only the presence is checked; the value is never printed.
need_key() {
  if [ -z "$(printenv "$1" 2>/dev/null || true)" ]; then
    echo "e2e-whole: $1 is not set in the environment" >&2
    exit 2
  fi
}
case "$BRAIN" in
  nvidia:*|nvidia) need_key NVIDIA_API_KEY ;;
  openai:*|openai) need_key OPENAI_API_KEY ;;
  anthropic:*|anthropic) need_key ANTHROPIC_API_KEY ;;
  gemini:*|gemini) need_key GEMINI_API_KEY ;;
  ollama:*|ollama|local:*|local|cli:*) ;;
esac

# The provider kind, not the whole spec: a spec may carry a model name or a
# base URL, and the transcript is not the place for a secret.
KIND=$(printf '%s' "$BRAIN" | cut -d: -f1 | cut -d@ -f1)
echo "e2e-whole: the provider is $KIND"
echo "e2e-whole: the model answers in its own words; the assertions are about the system"

MAX_SECONDS=${RUSHD_E2E_MAX_SECONDS:-5400}
# One thread by default: a provider that rate-limits parallel workers makes a
# parallel run flaky, and a flaky run proves nothing.  Raise it with
# RUSHD_E2E_THREADS when the provider can take the load.
THREADS=${RUSHD_E2E_THREADS:-1}
echo "e2e-whole: the run is capped at ${MAX_SECONDS}s, ${THREADS} thread(s)"

mkdir -p target
LOG=target/e2e-whole.log
: > "$LOG"

START=$(date +%s)
RUSHD_E2E_BRAIN="$BRAIN" cargo test --release --locked --test e2e_whole_product -- \
  --ignored --nocapture --test-threads="$THREADS" >"$LOG" 2>&1 &
CARGO=$!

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
  pkill -KILL -P "$CARGO" 2>/dev/null || true
  kill -KILL "$CARGO" 2>/dev/null || true
) >/dev/null 2>&1 &

set +e
wait "$CARGO"
STATUS=$?
set -e

kill "$TAIL" 2>/dev/null || true
# The watchdog's sleep is killed, not the watchdog itself: killing the
# subshell would leave the shell reporting a terminated job.
if [ -f "$WATCHDIR/sleep.pid" ]; then
  kill "$(cat "$WATCHDIR/sleep.pid")" 2>/dev/null || true
fi
rm -rf "$WATCHDIR"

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

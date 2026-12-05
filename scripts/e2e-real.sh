#!/bin/sh
# The real-brain journey: the product as an end user drives it, with a real
# model and no mock.
#
#   scripts/e2e-real.sh [provider]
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
    echo "e2e-real: the mock brain proves nothing here; name a real provider" >&2
    exit 2
    ;;
esac
case "$BRAIN" in
  *@*)
    echo "e2e-real: a custom endpoint ($BRAIN) cannot prove a real model; name a provider" >&2
    exit 2
    ;;
esac

# The key must be in the environment the child will see, not merely set in
# this shell.  Only the presence is checked; the value is never printed.
need_key() {
  if [ -z "$(printenv "$1" 2>/dev/null || true)" ]; then
    echo "e2e-real: $1 is not set in the environment" >&2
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
echo "e2e-real: the provider is $KIND"
echo "e2e-real: the model answers in its own words; the assertions are about the system"

MAX_SECONDS=${RUSHD_E2E_MAX_SECONDS:-3600}
echo "e2e-real: the run is capped at ${MAX_SECONDS}s"

START=$(date +%s)
RUSHD_E2E_BRAIN="$BRAIN" cargo test --release --locked --test e2e_real_brain -- \
  --ignored --nocapture --test-threads=1 &
CARGO=$!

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
# The watchdog's sleep is killed, not the watchdog itself: killing the
# subshell would leave the shell reporting a terminated job.
if [ -f "$WATCHDIR/sleep.pid" ]; then
  kill "$(cat "$WATCHDIR/sleep.pid")" 2>/dev/null || true
fi
rm -rf "$WATCHDIR"

END=$(date +%s)
if [ "$STATUS" -ne 0 ]; then
  echo "e2e-real: the run failed (status $STATUS) after $((END - START))s" >&2
  exit "$STATUS"
fi

echo "e2e-real: green in $((END - START))s — the guide is docs/004-e2e-testing.md"

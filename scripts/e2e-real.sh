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
# The guide: docs/004-e2e-testing.md
set -eu

REPO=$(cd "$(dirname "$0")/.." && pwd)
cd "$REPO"

BRAIN=${1:-${RUSHD_E2E_BRAIN:-${RUSHD_BRAIN:-nvidia}}}
case "$BRAIN" in
  mock|MOCK|"")
    echo "e2e-real: the mock brain proves nothing here; name a real provider" >&2
    exit 2
    ;;
esac

case "$BRAIN" in
  nvidia:*|nvidia)
    [ -n "${NVIDIA_API_KEY:-}" ] || {
      echo "e2e-real: NVIDIA_API_KEY is not set" >&2
      exit 2
    }
    ;;
  openai:*|openai)
    [ -n "${OPENAI_API_KEY:-}" ] || {
      echo "e2e-real: OPENAI_API_KEY is not set" >&2
      exit 2
    }
    ;;
  anthropic:*|anthropic)
    [ -n "${ANTHROPIC_API_KEY:-}" ] || {
      echo "e2e-real: ANTHROPIC_API_KEY is not set" >&2
      exit 2
    }
    ;;
  gemini:*|gemini)
    [ -n "${GEMINI_API_KEY:-}" ] || {
      echo "e2e-real: GEMINI_API_KEY is not set" >&2
      exit 2
    }
    ;;
  ollama:*|ollama|local:*|local|cli:*) ;;
esac

echo "e2e-real: the brain is $BRAIN"
echo "e2e-real: the model answers in its own words; the assertions are about the system"

START=$(date +%s)
RUSHD_E2E_BRAIN="$BRAIN" cargo test --release --locked --test e2e_real_brain -- \
  --ignored --nocapture --test-threads=1
END=$(date +%s)

echo "e2e-real: green in $((END - START))s — the guide is docs/004-e2e-testing.md"

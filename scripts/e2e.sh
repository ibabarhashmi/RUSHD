#!/bin/sh
# End-to-end tests from a user's point of view.
#
#   scripts/e2e.sh            run the suite and print what a user sees
#   scripts/e2e.sh --serial   one scenario at a time (the readable transcript)
#
# The suite lives in tests/e2e_user_journey.rs.  It drives the real binary in
# a scratch RUSHD_HOME with the mock brain, so it needs no network, no key
# and no provider.  The same suite runs in the local gate (./scripts/gate.sh)
# and in CI (cargo test --locked), so this script is the readable face of a
# check that already gates the product.
#
# The guide: docs/004-e2e-testing.md
set -eu

REPO=$(cd "$(dirname "$0")/.." && pwd)
cd "$REPO"

case "${1:-}" in
  --serial) set -- --nocapture --test-threads=1 ;;
  "") set -- --nocapture ;;
  *)
    echo "usage: scripts/e2e.sh [--serial]" >&2
    exit 2
    ;;
esac

echo "e2e: building the binary under test"
cargo build --release --locked

echo "e2e: running the user journey suite"
cargo test --release --locked --test e2e_user_journey -- "$@"

echo "e2e: green — the guide is docs/004-e2e-testing.md"

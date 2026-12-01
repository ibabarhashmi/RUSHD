#!/bin/sh
# Prove the compaction plugin fires: fake harness, real files.
set -eu
cd "$(dirname "$0")/.."
if ! command -v bun >/dev/null 2>&1; then
  echo "plugin proof: bun not found; skipped"
  exit 0
fi
bun harness/opencode/proof.mjs

#!/bin/sh
# Compact state digest.  First command after any compaction.
set -eu
cd "$(dirname "$0")/.."

find_bin() {
  if [ -n "${RUSHD_BIN:-}" ] && [ -x "${RUSHD_BIN}" ]; then echo "${RUSHD_BIN}"; return 0; fi
  if command -v rushd >/dev/null 2>&1; then command -v rushd; return 0; fi
  if [ -x target/release/rushd ]; then echo "$PWD/target/release/rushd"; return 0; fi
  if [ -x "$HOME/.rushd/bin/rushd" ]; then echo "$HOME/.rushd/bin/rushd"; return 0; fi
  return 1
}
BIN=$(find_bin) || BIN=""

echo "== Rushd context =="
echo "branch:  $(git rev-parse --abbrev-ref HEAD 2>/dev/null || echo no-git)"
echo "head:    $(git log --oneline -1 2>/dev/null || echo none)"
echo "changed: $(git status --porcelain 2>/dev/null | wc -l | tr -d ' ') files"
echo

echo "== open TODO =="
grep -E '^\s*[-*] \[ \]' TODO.md 2>/dev/null || echo "(none)"
echo

echo "== handoff gate =="
if [ -n "$BIN" ]; then
  "$BIN" handoff --check || echo "STALE — run ./scripts/handoff.sh"
else
  echo "(no rushd binary)"
fi
echo

echo "== gates =="
tail -20 target/gate.log 2>/dev/null || echo "(no gate run yet: make check)"
echo

echo "== handoff =="
if [ -f HANDOFF.md ]; then
  echo "HANDOFF.md: $(wc -l < HANDOFF.md | tr -d ' ') lines, $(date -r HANDOFF.md -u +%FT%TZ 2>/dev/null || echo unknown)"
else
  echo "MISSING — run ./scripts/handoff.sh"
fi

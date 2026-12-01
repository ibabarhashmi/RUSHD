#!/bin/sh
# Install the Rushd compaction plugin into the OpenCode harness.
#
# Copies the plugin next to the other global plugins and registers it in
# opencode.jsonc.  Existing settings are preserved.
set -eu
cd "$(dirname "$0")/.."
SRC="$PWD/harness/opencode/rushd-compaction.js"
DEST_DIR="$HOME/.config/opencode/plugins/rushd-compaction"
CONFIG="$HOME/.config/opencode/opencode.jsonc"

[ -f "$SRC" ] || { echo "install-plugin: missing $SRC" >&2; exit 1; }
mkdir -p "$DEST_DIR"
cp "$SRC" "$DEST_DIR/plugin.js"

python3 - "$CONFIG" <<'PY'
import json
import os
import re
import sys

config = sys.argv[1]
entry = "./plugins/rushd-compaction/plugin.js"

if not os.path.exists(config):
    print("install-plugin: no opencode.jsonc; copy the plugin manually")
    sys.exit(0)

text = open(config, encoding="utf-8").read()
if entry in text:
    print("install-plugin: already registered")
    sys.exit(0)

# Register inside the "plugin" array when it exists, otherwise create it.
match = re.search(r'("plugin"\s*:\s*\[)(.*?)(\])', text, re.S)
if match:
    inner = match.group(2).rstrip()
    if inner.endswith(","):
        new_inner = inner + "\n    " + json.dumps(entry) + "\n  "
    elif inner.strip() == "":
        new_inner = "\n    " + json.dumps(entry) + "\n  "
    else:
        new_inner = inner + ",\n    " + json.dumps(entry) + "\n  "
    text = text[: match.start(2)] + new_inner + text[match.end(2) :]
else:
    # No plugin array: add one next to "plugins" if present.
    plugins_match = re.search(r'("plugins"\s*:\s*\[)', text)
    if plugins_match:
        insert = '"plugin": [\n    %s\n  ],\n  ' % json.dumps(entry)
        text = text[: plugins_match.start()] + insert + text[plugins_match.start() :]
    else:
        text = text.rstrip().rstrip(",") + ',\n  "plugin": [\n    %s\n  ]\n}\n' % json.dumps(entry)

open(config, "w", encoding="utf-8").write(text)
print("install-plugin: registered", entry)
PY

echo "install-plugin: wrote $DEST_DIR/plugin.js"
echo "install-plugin: reload opencode (or /reload) to load it"

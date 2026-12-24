#!/bin/bash
# Fails when the recorder depends on the window library (Dioxus and the web view
# crates under it). The window is a program of its own, so that a crash while
# drawing cannot stop a recording.
# Usage: scripts/check-recorder-deps.sh [crate]   (default: misa-engine)
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2
crate=${1:-misa-engine}

tree=$(cargo tree --locked -p "$crate" --target aarch64-apple-darwin -e normal,build --prefix none) || exit 2
if found=$(grep -E '^(dioxus|wry|tao)[a-z_-]* ' <<< "$tree" | sort -u); then
  echo "check-recorder-deps: $crate depends on the window library:" >&2
  echo "$found" >&2
  exit 1
fi
echo "check-recorder-deps: ok"

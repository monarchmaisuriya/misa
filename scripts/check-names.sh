#!/bin/bash
# Fails when the name of a project misa was copied from appears in the code or in a file name.
# Those projects are credited only in THIRD_PARTY_LICENSES.md, which is the one file allowed to name them.
# Usage: scripts/check-names.sh [root]   (default: the repo root)
set -uo pipefail
root=${1:-$(cd "$(dirname "$0")/.." && pwd)}
cd "$root" || exit 2

# Matched anywhere, any case.
long='screenpipe|screenpi\.pe|pe\.screenpi|mitsukeru|louis030195|louis.?beaumont|freefall|openinterx|memories\.ai|mediar-ai'
# Short words matched only as whole words, because they occur inside ordinary words
# (for example "EvictMediaResult", "lucid").
short='luci|mediar'
pattern="($long)|\\b($short)\\b"

skip=(--exclude=THIRD_PARTY_LICENSES.md --exclude=check-names.sh --exclude=check-names-test.sh
      --exclude-dir=.git --exclude-dir=target)
found=0

if grep -rIinE "${skip[@]}" "$pattern" . ; then found=1; fi

if find . \( -name .git -o -name target \) -prune -o -print | grep -iE "$pattern"; then found=1; fi

if [ "$found" -ne 0 ]; then
  echo "check-names: a banned name appears above; rename it or move the credit to THIRD_PARTY_LICENSES.md" >&2
  exit 1
fi
echo "check-names: ok"

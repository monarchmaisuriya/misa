#!/bin/bash
# Tests scripts/check-names.sh: a clean tree passes, a banned word in a file or a file name fails,
# and a near-miss word that only contains a short banned word does not fail.
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
check="$here/check-names.sh"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
fail=0

expect() { # expect <exit code> <label> <dir>
  "$check" "$3" >/dev/null 2>&1
  local got=$?
  if [ "$got" -ne "$1" ]; then echo "FAIL $2: expected exit $1, got $got"; fail=1; else echo "ok   $2"; fi
}

mkdir -p "$tmp/clean/src"
echo 'fn main() { println!("misa"); }' > "$tmp/clean/src/main.rs"
expect 0 "clean tree passes" "$tmp/clean"

cp -R "$tmp/clean" "$tmp/word"
echo '// copied from ScreenPipe' >> "$tmp/word/src/main.rs"
expect 1 "banned word in a file fails" "$tmp/word"

cp -R "$tmp/clean" "$tmp/path"
touch "$tmp/path/src/screenpipe_old.rs"
expect 1 "banned word in a file name fails" "$tmp/path"

cp -R "$tmp/clean" "$tmp/near"
echo 'let evict_media_result = lucid_state;' >> "$tmp/near/src/main.rs"
expect 0 "words that only contain a short banned word pass" "$tmp/near"

cp -R "$tmp/clean" "$tmp/short"
echo '// see Luci for details' >> "$tmp/short/src/main.rs"
expect 1 "short banned word on its own fails" "$tmp/short"

exit $fail

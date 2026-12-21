#!/bin/bash
# Tests app/build-bundle.sh with a dummy binary: the bundle holds the licence
# file and a menu-bar-only Info.plist, and a missing signing identity fails.
# Usage: scripts/check-bundle.sh [scratch folder]
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
build="$here/../app/build-bundle.sh"
tmp=$(mktemp -d "${1:-${TMPDIR:-/tmp}}/check-bundle.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
fail=0

result() { # result <passed 0|1> <label>
  if [ "$1" -eq 0 ]; then echo "ok   $2"; else echo "FAIL $2"; fail=1; fi
}

printf '#!/bin/sh\necho dummy\n' > "$tmp/misa"
chmod +x "$tmp/misa"

"$build" --binary "$tmp/misa" --out "$tmp/out" --adhoc >/dev/null 2>"$tmp/err"
result $? "ad-hoc bundle builds"
app="$tmp/out/Misa.app"
test -s "$app/Contents/Resources/THIRD_PARTY_LICENSES.md"
result $? "licence file is in Contents/Resources"
icon=$(plutil -extract CFBundleIconFile raw "$app/Contents/Info.plist" 2>/dev/null)
[ -n "$icon" ] && test -s "$app/Contents/Resources/$icon.icns"
result $? "the icon named in Info.plist is in Contents/Resources"
[ "$(plutil -extract LSUIElement raw "$app/Contents/Info.plist" 2>/dev/null)" = "true" ]
result $? "Info.plist marks a menu-bar-only app"
[ "$(plutil -extract CFBundleIdentifier raw "$app/Contents/Info.plist" 2>/dev/null)" = "dev.misa.app" ]
result $? "bundle id is dev.misa.app"
[ "$(plutil -extract CFBundleDisplayName raw "$app/Contents/Info.plist" 2>/dev/null)" = "Misa" ]
result $? "the app is shown as Misa"
codesign --verify --strict "$app" 2>/dev/null
result $? "bundle signature verifies"

MISA_SIGNING_IDENTITY="misa identity that does not exist" \
  "$build" --binary "$tmp/misa" --out "$tmp/out2" >/dev/null 2>"$tmp/err2"
[ $? -ne 0 ] && grep -q "is not in the keychain" "$tmp/err2" && [ ! -e "$tmp/out2/Misa.app" ]
result $? "missing signing identity fails loudly and builds nothing"

exit $fail

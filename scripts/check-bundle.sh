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
cp "$tmp/misa" "$tmp/misa-timeline"
chmod +x "$tmp/misa" "$tmp/misa-timeline"

"$build" --binary "$tmp/misa" --window-binary "$tmp/misa-timeline" --out "$tmp/out" --adhoc >/dev/null 2>"$tmp/err"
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
codesign --verify --deep --strict "$app" 2>/dev/null
result $? "bundle signature verifies"
test -x "$app/Contents/MacOS/misa-speech" && codesign --verify --strict "$app/Contents/MacOS/misa-speech" 2>/dev/null
result $? "the on-device speech helper is executable and signed"
test -x "$app/Contents/MacOS/misa-model" && codesign --verify --strict "$app/Contents/MacOS/misa-model" 2>/dev/null
result $? "the local model helper is executable and signed"
test -s "$app/Contents/Resources/MODEL_LICENSES.md"
result $? "the model helper includes its licence notices"

window="$app/Contents/Helpers/Misa.app"
name=$(plutil -extract CFBundleExecutable raw "$window/Contents/Info.plist" 2>/dev/null)
[ -n "$name" ] && test -x "$window/Contents/MacOS/$name"
result $? "the window's program is in its own app"
icon=$(plutil -extract CFBundleIconFile raw "$window/Contents/Info.plist" 2>/dev/null)
[ -n "$icon" ] && test -s "$window/Contents/Resources/$icon.icns"
result $? "the window has its icon"
[ "$(plutil -extract CFBundleName raw "$window/Contents/Info.plist" 2>/dev/null)" = "Misa" ]
result $? "the window is named Misa"
[ "$(plutil -extract CFBundleDisplayName raw "$window/Contents/Info.plist" 2>/dev/null)" = "Misa" ]
result $? "the window is shown as Misa in the Dock"
version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist" 2>/dev/null)
[ -n "$version" ] && [ "$(plutil -extract CFBundleShortVersionString raw "$window/Contents/Info.plist" 2>/dev/null)" = "$version" ]
result $? "both apps carry the same version"
codesign --verify --strict "$window" 2>/dev/null
result $? "the window's signature verifies"

"$build" --binary "$tmp/misa" --window-binary "$tmp/absent" --out "$tmp/out3" --adhoc >/dev/null 2>"$tmp/err3"
[ $? -ne 0 ] && grep -q "no binary at $tmp/absent" "$tmp/err3" && [ ! -e "$tmp/out3/Misa.app" ]
result $? "a missing window program fails loudly and builds nothing"

MISA_SIGNING_IDENTITY="misa identity that does not exist" \
  "$build" --binary "$tmp/misa" --window-binary "$tmp/misa-timeline" --out "$tmp/out2" >/dev/null 2>"$tmp/err2"
[ $? -ne 0 ] && grep -q "is not in the keychain" "$tmp/err2" && [ ! -e "$tmp/out2/Misa.app" ]
result $? "missing signing identity fails loudly and builds nothing"

exit $fail

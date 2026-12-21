#!/bin/bash
# Builds misa.app from a release binary and signs it.
#
# Usage: app/build-bundle.sh [--binary PATH] [--out DIR] [--adhoc]
#   --binary  the misa binary (default: target/release/misa)
#   --out     folder that receives misa.app (default: target/release)
#   --adhoc   sign without an identity, for CI and tests. macOS treats each
#             ad-hoc build as a new app, so permissions are asked for again.
#
# Without --adhoc the bundle is signed with the "misa local signing"
# certificate. A stable identity is what lets Screen Recording and
# Microphone grants survive a rebuild, so a missing identity is an error.
# MISA_SIGNING_IDENTITY names a different certificate.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/.." && pwd)
identity="${MISA_SIGNING_IDENTITY:-misa local signing}"
binary="$root/target/release/misa"
out="$root/target/release"
adhoc=0

while [ $# -gt 0 ]; do
  case "$1" in
    --binary) binary="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --adhoc) adhoc=1; shift ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

if [ ! -f "$binary" ]; then
  echo "error: no binary at $binary (build it with: cargo build --release)" >&2
  exit 1
fi

# No -v here: -v lists only identities whose certificate is trusted, and a
# self-signed certificate is not, so -v would hide it. codesign itself fails
# loudly if it refuses the identity.
if [ "$adhoc" -eq 0 ] && ! security find-identity -p codesigning | grep -qF "\"$identity\""; then
  echo "error: the signing identity \"$identity\" is not in the keychain." >&2
  echo "Create a self-signed code-signing certificate with that name in Keychain Access," >&2
  echo "or pass --adhoc to sign a throwaway build (permissions will be asked for again)." >&2
  exit 1
fi

version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$root/Cargo.toml" | head -n 1)
app="$out/misa.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/misa"
cp "$here/Info.plist" "$app/Contents/Info.plist"
cp "$here/misa.icns" "$app/Contents/Resources/"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$version" "$app/Contents/Info.plist"
cp "$root/THIRD_PARTY_LICENSES.md" "$app/Contents/Resources/"
cp "$root/LICENSE" "$app/Contents/Resources/"

if [ "$adhoc" -eq 1 ]; then
  sign_as="-"
else
  sign_as="$identity"
fi
codesign --force --sign "$sign_as" --options runtime --entitlements "$here/misa.entitlements" "$app"
codesign --verify --strict "$app"
echo "built $app"

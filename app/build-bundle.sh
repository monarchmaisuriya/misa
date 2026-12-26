#!/bin/bash
# Builds Misa.app from the release binaries and signs it. The window is
# an app of its own inside it, at Contents/Helpers/Misa.app.
#
# Usage: app/build-bundle.sh [--binary PATH] [--window-binary PATH] [--out DIR] [--adhoc]
#   --binary  the misa binary (default: target/release/misa)
#   --window-binary  the window (default: target/release/misa-timeline)
#   --out     folder that receives Misa.app (default: target/release)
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
window_binary="$root/target/release/misa-timeline"
out="$root/target/release"
adhoc=0

while [ $# -gt 0 ]; do
  case "$1" in
    --binary) binary="$2"; shift 2 ;;
    --window-binary) window_binary="$2"; shift 2 ;;
    --out) out="$2"; shift 2 ;;
    --adhoc) adhoc=1; shift ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

for needed in "$binary" "$window_binary"; do
  if [ ! -f "$needed" ]; then
    echo "error: no binary at $needed (build it with: cargo build --release)" >&2
    exit 1
  fi
done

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
app="$out/Misa.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$binary" "$app/Contents/MacOS/misa"
cp "$here/Info.plist" "$app/Contents/Info.plist"
cp "$here/misa.icns" "$app/Contents/Resources/"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$version" "$app/Contents/Info.plist"
cp "$root/THIRD_PARTY_LICENSES.md" "$app/Contents/Resources/"
cp "$root/LICENSE" "$app/Contents/Resources/"

window="$app/Contents/Helpers/Misa.app"
mkdir -p "$window/Contents/MacOS" "$window/Contents/Resources"
cp "$window_binary" "$window/Contents/MacOS/misa-timeline"
cp "$here/window-Info.plist" "$window/Contents/Info.plist"
cp "$here/misa.icns" "$window/Contents/Resources/"
plutil -replace CFBundleShortVersionString -string "$version" "$window/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$version" "$window/Contents/Info.plist"

if [ "$adhoc" -eq 1 ]; then
  sign_as="-"
else
  sign_as="$identity"
fi
# Keep the native inference libraries in a separate executable. The main
# process links another ggml implementation for Whisper.
model_target="${MISA_MODEL_TARGET_DIR:-$root/target/model-runner}"
cargo build --locked --release --manifest-path "$here/model-runner/Cargo.toml" --target-dir "$model_target"
model="$app/Contents/MacOS/misa-model"
cp "$model_target/release/misa-model" "$model"
cp "$here/model-runner/THIRD_PARTY_LICENSES.md" "$app/Contents/Resources/MODEL_LICENSES.md"
codesign --force --sign "$sign_as" --options runtime "$model"
# Both the window and the recorder use the same signed, on-device recognizer.
speech="$app/Contents/MacOS/misa-speech"
MACOSX_DEPLOYMENT_TARGET=13.0 xcrun swiftc -parse-as-library -O "$here/speech.swift" -o "$speech"
codesign --force --sign "$sign_as" --options runtime "$speech"
# The inner app first: the outer signature covers it. It needs no entitlement,
# because it never records.
codesign --force --sign "$sign_as" --options runtime "$window"
codesign --force --sign "$sign_as" --options runtime --entitlements "$here/misa.entitlements" "$app"
codesign --verify --deep --strict "$app"
echo "built $app"

#!/bin/bash
# Regenerate the Rust dependency licence section of THIRD_PARTY_LICENSES.md.
#
# The section sits between the BEGIN and END marker lines below. Everything
# outside the markers is hand-written and is left as it is. If the markers are
# missing, the section is added at the end of the file.
#
# Usage:
#   scripts/gen-dependency-licences.sh                    generate and update the file
#   scripts/gen-dependency-licences.sh --generate-to FILE only write the section to FILE
#   scripts/gen-dependency-licences.sh --splice FILE      only put FILE between the markers
#
# Needs cargo-about (cargo install cargo-about --locked). It runs offline from
# Cargo.lock and fails if any crate's licence is unknown or not in about.toml.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
target="$repo/THIRD_PARTY_LICENSES.md"
begin='<!-- BEGIN generated dependency licences: scripts/gen-dependency-licences.sh -->'
end='<!-- END generated dependency licences -->'

generate() {
  "${CARGO_ABOUT:-cargo-about}" generate \
    --manifest-path "$repo/Cargo.toml" \
    --config "$repo/about.toml" \
    --workspace --frozen --fail \
    --output-file "$1" \
    "$repo/scripts/about.hbs"
}

splice() {
  local section="$1" begins ends
  begins=$(grep -cxF "$begin" "$target" || true)
  ends=$(grep -cxF "$end" "$target" || true)
  if [ "$begins" = 0 ] && [ "$ends" = 0 ]; then
    { printf '\n%s\n\n' "$begin"; cat "$section"; printf '\n%s\n' "$end"; } >> "$target"
    return
  fi
  if [ "$begins" != 1 ] || [ "$ends" != 1 ]; then
    echo "error: $target must hold exactly one BEGIN and one END marker line" >&2
    exit 1
  fi
  awk -v begin="$begin" -v end="$end" -v section="$section" '
    $0 == begin { print; print ""; while ((getline line < section) > 0) print line; print ""; skip = 1; next }
    $0 == end   { skip = 0 }
    !skip       { print }
  ' "$target" > "$target.new"
  mv "$target.new" "$target"
}

case "${1:-}" in
  --generate-to) generate "$2" ;;
  --splice) splice "$2" ;;
  "")
    tmp="$(mktemp)"
    trap 'rm -f "$tmp"' EXIT
    generate "$tmp"
    splice "$tmp"
    echo "updated $target"
    ;;
  *) echo "usage: $0 [--generate-to FILE | --splice FILE]" >&2; exit 2 ;;
esac

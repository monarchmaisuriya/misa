#!/bin/bash
# Look up every crates.io package in Cargo.lock in the OSV advisory database
# (https://osv.dev) and print each advisory id it finds.
#
# Output lines:
#   advisory: <crate> <version> <id>      read it at https://osv.dev/vulnerability/<id>
#   not checked: <crate> <version> (<reason>)
#
# Git and local path crates are not crates.io packages, so OSV cannot look
# them up by version. They are listed as "not checked" for a manual look.
#
# Exit code: 0 no advisory found, 1 at least one advisory, 2 a lookup failed.
# This script sends crate names and versions to api.osv.dev. Nothing else leaves the Mac.
set -euo pipefail

repo="$(cd "$(dirname "$0")/.." && pwd)"
api="https://api.osv.dev/v1/querybatch"
chunk_size=500

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT

# One line per package: name, version, and where it comes from.
awk '
  function flush() { if (name != "") print name, version, (src == "" ? "local" : src) }
  /^\[\[package\]\]/ { flush(); name = ""; version = ""; src = ""; next }
  /^name = /         { name = $3; gsub(/"/, "", name) }
  /^version = /      { version = $3; gsub(/"/, "", version) }
  /^source = /       { src = $3; gsub(/"/, "", src) }
  END                { flush() }
' "$repo/Cargo.lock" > "$work/all.txt"

grep ' registry+https://github.com/rust-lang/crates.io-index$' "$work/all.txt" | cut -d' ' -f1,2 > "$work/crates.txt" || true
grep -v ' registry+https://github.com/rust-lang/crates.io-index$' "$work/all.txt" | while read -r name version src; do
  echo "not checked: $name $version (not a crates.io package: ${src%%\?*})"
done

found=0
failed=0
split -l "$chunk_size" "$work/crates.txt" "$work/chunk."
for chunk in "$work"/chunk.*; do
  jq -Rn '{queries: [inputs | split(" ") | {package: {ecosystem: "crates.io", name: .[0]}, version: .[1]}]}' \
    < "$chunk" > "$chunk.request"
  if ! curl -sS --fail --max-time 60 -H 'Content-Type: application/json' \
      --data-binary "@$chunk.request" "$api" > "$chunk.response"; then
    failed=1
    sed 's/$/ (OSV lookup failed)/; s/^/not checked: /' "$chunk"
    continue
  fi
  # One line per query, in the same order: "more" if OSV has a further page
  # of results for that package (else "done"), then the advisory ids.
  if ! jq -r '.results[] | [(if .next_page_token then "more" else "done" end), ((.vulns // []) | map(.id) | join(" "))] | @tsv' \
      "$chunk.response" > "$chunk.results" \
      || [ "$(wc -l < "$chunk.results")" -ne "$(wc -l < "$chunk")" ]; then
    failed=1
    sed 's/$/ (OSV answer could not be read)/; s/^/not checked: /' "$chunk"
    continue
  fi
  while IFS=$'\t' read -r crate more ids; do
    for id in $ids; do
      echo "advisory: $crate $id"
      found=1
    done
    if [ "$more" = "more" ]; then
      echo "not checked: $crate (OSV has more results than one page)"
      failed=1
    fi
  done < <(paste "$chunk" "$chunk.results")
done

echo "checked $(wc -l < "$work/crates.txt" | tr -d ' ') crates.io packages"
if [ "$failed" = 1 ]; then exit 2; fi
if [ "$found" = 1 ]; then exit 1; fi
echo "no advisories found"

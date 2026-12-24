#!/bin/sh
# Prints the SHA-256 of everything the CSS is built from: the Tailwind input,
# the pinned tool versions, and every Rust file under src/ in byte order of
# its path. The same sum is computed by the crate's test `the_css_is_built_from_these_inputs`.
set -eu
styles=$(cd "$(dirname "$0")" && pwd)
crate=$(dirname "$styles")
cd "$crate"
{
    cat styles/input.css styles/package-lock.json
    find src -name '*.rs' | LC_ALL=C sort | while IFS= read -r file; do cat "$file"; done
} | shasum -a 256 | cut -d' ' -f1

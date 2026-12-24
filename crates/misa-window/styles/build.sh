#!/bin/sh
# Builds assets/tailwind.css from styles/input.css and the classes used in src/.
#
# Tailwind is code this project did not write, so it runs with the network
# denied, an empty environment, a CPU and file-size limit, and writes allowed
# only in a scratch folder. The result is then copied into assets/.
#
# Install the pinned tools once (this step needs the network):
#   cd crates/misa-window/styles && npm ci --ignore-scripts --no-audit --no-fund
set -eu
styles=$(cd "$(dirname "$0")" && pwd)
crate=$(dirname "$styles")
node=$(command -v node) || { echo "build.sh: node is not installed" >&2; exit 1; }
cli="$styles/node_modules/@tailwindcss/cli/dist/index.mjs"
[ -f "$cli" ] || { echo "build.sh: Tailwind is not installed; run: cd $styles && npm ci --ignore-scripts --no-audit --no-fund" >&2; exit 1; }
# The sandbox rule matches the real path, and macOS temp folders sit behind a link.
out=$(cd "$(mktemp -d)" && pwd -P)
trap 'rm -rf "$out"' EXIT
(
    cd "$styles"
    ulimit -t 120
    ulimit -f 204800
    env -i PATH=/usr/bin:/bin HOME="$out" NODE_OPTIONS=--max-old-space-size=1024 \
        /usr/bin/sandbox-exec -D OUT="$out" -f "$styles/sandbox.sb" \
        "$node" "$cli" -i input.css -o "$out/tailwind.css" --minify
)
[ -s "$out/tailwind.css" ] || { echo "build.sh: Tailwind wrote no CSS" >&2; exit 1; }
mkdir -p "$crate/assets"
cp "$out/tailwind.css" "$crate/assets/tailwind.css"
"$styles/inputs-hash.sh" > "$crate/assets/tailwind.hash"
echo "wrote assets/tailwind.css ($(wc -c < "$crate/assets/tailwind.css" | tr -d ' ') bytes) and assets/tailwind.hash"

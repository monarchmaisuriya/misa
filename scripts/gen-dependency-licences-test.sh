#!/bin/bash
# Tests licence generation and splicing with a synthetic generator only.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d "${TMPDIR:-/tmp}/licence-test.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/scripts"
cp "$here/gen-dependency-licences.sh" "$tmp/scripts/"
script="$tmp/scripts/gen-dependency-licences.sh"
target="$tmp/THIRD_PARTY_LICENSES.md"
begin='<!-- BEGIN generated dependency licences: scripts/gen-dependency-licences.sh -->'
end='<!-- END generated dependency licences -->'
cat > "$tmp/cargo-about" <<'GENERATOR'
#!/bin/bash
set -eu
while [ "$#" -gt 0 ]; do
  if [ "$1" = --output-file ]; then
    cp "$PAYLOAD" "$2"
    exit "${GENERATOR_EXIT:-0}"
  fi
  shift
done
exit 3
GENERATOR
chmod +x "$tmp/cargo-about"
export CARGO_ABOUT="$tmp/cargo-about" PAYLOAD="$tmp/payload"

printf 'alpha\r\nbeta\ngamma\rdelta\nlast\r' > "$PAYLOAD"
printf 'alpha\nbeta\ngamma\rdelta\nlast\r' > "$tmp/expected-section"
bash "$script" --generate-to "$tmp/section"
cmp "$tmp/section" "$tmp/expected-section"
echo 'ok   generated CRLF becomes LF; lone CR is preserved'

printf 'prefix\r\n%s\n\nold\n\n%s\nsuffix without newline' "$begin" "$end" > "$tmp/original"
printf 'new\r\n' > "$PAYLOAD"
printf 'prefix\r\n%s\n\nnew\n\n%s\nsuffix without newline' "$begin" "$end" > "$tmp/expected"
cp "$tmp/original" "$target"
bash "$script" >/dev/null
cmp "$target" "$tmp/expected"
bash "$script" >/dev/null
cmp "$target" "$tmp/expected"
echo 'ok   handwritten bytes are preserved and generation is idempotent'

cp "$tmp/original" "$target"
bash "$script" --generate-to "$tmp/section"
bash "$script" --splice "$tmp/section"
cmp "$target" "$tmp/expected"
echo 'ok   generate-to plus splice equals default generation'

cp "$tmp/original" "$target"
printf 'prefix\r\n%s\n\nnew\r\n\n%s\nsuffix without newline' "$begin" "$end" > "$tmp/expected-raw"
bash "$script" --splice "$PAYLOAD"
cmp "$target" "$tmp/expected-raw"
echo 'ok   explicit splice preserves supplied raw bytes'

cp "$tmp/original" "$target"
if GENERATOR_EXIT=7 bash "$script" >/dev/null 2>&1; then
  echo 'FAIL generator error was accepted'
  exit 1
fi
cmp "$target" "$tmp/original"
echo 'ok   generator failure leaves target unchanged'

cp "$tmp/original" "$target"
if bash "$script" --splice "$tmp/missing-section" >/dev/null 2>&1; then echo 'FAIL missing section accepted'; exit 1; fi
cmp "$target" "$tmp/original"
if bash "$script" --splice "$tmp/scripts" >/dev/null 2>&1; then echo 'FAIL section read error accepted'; exit 1; fi
cmp "$target" "$tmp/original"
rm -f "$target.new"
mkdir "$target.new"
if bash "$script" --splice "$PAYLOAD" >/dev/null 2>&1; then echo 'FAIL output error accepted'; exit 1; fi
cmp "$target" "$tmp/original"
rmdir "$target.new"
echo 'ok   section read and output failures leave target unchanged'

printf 'handwritten only\n' > "$target"
cp "$target" "$tmp/append-original"
if bash "$script" --splice "$tmp/missing-section" >/dev/null 2>&1; then echo 'FAIL append read failure accepted'; exit 1; fi
cmp "$target" "$tmp/append-original"
if bash "$script" --splice "$tmp/scripts" >/dev/null 2>&1; then echo 'FAIL append directory section accepted'; exit 1; fi
cmp "$target" "$tmp/append-original"
rm -f "$target.new"
mkdir "$target.new"
if bash "$script" --splice "$PAYLOAD" >/dev/null 2>&1; then echo 'FAIL append output error accepted'; exit 1; fi
cmp "$target" "$tmp/append-original"
rmdir "$target.new"
echo 'ok   append read failure leaves target unchanged'

printf '%s\n%s\n' "$end" "$begin" > "$target"
cp "$target" "$tmp/bad"
if bash "$script" >/dev/null 2>&1; then echo 'FAIL reversed markers accepted'; exit 1; fi
cmp "$target" "$tmp/bad"
printf '%s\n%s\n%s\n' "$begin" "$begin" "$end" > "$target"
cp "$target" "$tmp/bad"
if bash "$script" >/dev/null 2>&1; then echo 'FAIL duplicate markers accepted'; exit 1; fi
cmp "$target" "$tmp/bad"
printf '%s\n' "$begin" > "$target"
cp "$target" "$tmp/bad"
if bash "$script" >/dev/null 2>&1; then echo 'FAIL missing marker accepted'; exit 1; fi
cmp "$target" "$tmp/bad"
echo 'ok   reversed, duplicate and missing markers leave target unchanged'

printf 'handwritten only\n' > "$target"
printf 'handwritten only\n\n%s\n\nnew\n\n%s\n' "$begin" "$end" > "$tmp/expected-append"
bash "$script" >/dev/null
cmp "$target" "$tmp/expected-append"
echo 'ok   append uses canonical generation and preserves handwritten bytes'

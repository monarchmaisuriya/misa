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
  perl -pi -e 's/\r\n/\n/g' "$1"
}

splice() {
  local section="$1" begins ends
  begins=$(grep -cxF "$begin" "$target" || true)
  ends=$(grep -cxF "$end" "$target" || true)
  if ! { [ "$begins" = 0 ] && [ "$ends" = 0 ]; } &&
     ! { [ "$begins" = 1 ] && [ "$ends" = 1 ]; }; then
    echo "error: $target must hold exactly one BEGIN and one END marker line" >&2
    exit 1
  fi
  perl -e '
    use strict;
    use warnings;
    my ($target, $section, $begin, $end, $begins) = @ARGV;
    -f $section or die "error: licence section must be a regular file\n";
    local $/;
    open my $input, "<:raw", $target or die "$target: $!\n";
    $! = 0;
    my $text = <$input>;
    die "$target: $!\n" if $!;
    close $input or die "$target: $!\n";
    open my $content, "<:raw", $section or die "$section: $!\n";
    $! = 0;
    my $generated = <$content>;
    die "$section: $!\n" if $!;
    $generated = "" unless defined $generated;
    close $content or die "$section: $!\n";
    my ($prefix, $suffix);
    if ($begins == 0) {
      $prefix = $text . "\n" . $begin . "\n";
      $suffix = $end . "\n";
    } else {
      $text =~ /\A(.*?^\Q$begin\E\n).*?(^\Q$end\E(?:\n|\z).*)\z/ms
        or die "error: generated licence markers must be in order\n";
      ($prefix, $suffix) = ($1, $2);
    }
    binmode STDOUT;
    print $prefix, "\n", $generated, "\n", $suffix or die "write: $!\n";
    close STDOUT or die "close: $!\n";
  ' "$target" "$section" "$begin" "$end" "$begins" > "$target.new"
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

#!/bin/bash
# Counts what is still unencrypted in a Misa data folder. Prints counts only,
# never file names or contents, so the output is safe to share.
#   plain databases: files that start with the plain SQLite header
#   unsealed files:  non-empty files in the recording folders (data, notes,
#                    chats) that do not start with MISASEAL, leaving out files
#                    still being written (".tmp" names)
# Exits 1 when either count is above zero.
# Usage: scripts/check-encrypted.sh [data folder, default ~/.misa]
set -uo pipefail
dir=${1:-$HOME/.misa}
[ -d "$dir" ] || { echo "no data folder at the given path"; exit 2; }

plain_databases=0
unsealed_files=0
while IFS= read -r -d '' file; do
  start=$(head -c 15 "$file" | LC_ALL=C tr -d '\0')
  if [ "$start" = "SQLite format 3" ]; then
    plain_databases=$((plain_databases + 1))
  fi
done < <(find "$dir" -type f -size +0 -print0)

while IFS= read -r -d '' file; do
  if [ "$(head -c 8 "$file")" != "MISASEAL" ]; then
    unsealed_files=$((unsealed_files + 1))
  fi
done < <(for folder in data notes chats; do
  [ -d "$dir/$folder" ] && [ ! -L "$dir/$folder" ] && find "$dir/$folder" -type f -size +0 -not -name '*.tmp*' -print0
done)

echo "plain databases: $plain_databases"
echo "unsealed files: $unsealed_files"
[ "$plain_databases" -eq 0 ] && [ "$unsealed_files" -eq 0 ]

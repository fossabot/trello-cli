#!/usr/bin/env bash
# Print the CHANGELOG.md section for a version, such as `0.2.0`, without its
# heading. Fails if the section is missing or empty, so a release cannot be
# published without notes.
#
#   .github/scripts/release-notes.sh 0.2.0 > notes.md
set -euo pipefail

version="${1:?usage: release-notes.sh <version>}"
changelog="${2:-CHANGELOG.md}"

notes=$(awk -v heading="## [${version}]" '
  index($0, heading) == 1 { found = 1; next }
  found && /^## \[/ { exit }
  # Link references at the end of the file belong to no section.
  found && /^\[[^]]+\]: / { exit }
  found { print }
' "$changelog")

# Trim blank lines at both ends.
notes=$(printf '%s\n' "$notes" | sed -e '/./,$!d' | sed -e ':a' -e '/^\n*$/{$d;N;ba' -e '}')

if [ -z "$notes" ]; then
  echo "::error::${changelog} has no notes for ${version}; add a \"## [${version}] - <date>\" section" >&2
  exit 1
fi
printf '%s\n' "$notes"

#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# One release's notes: the "## <version>" section of .github/release-notes.md (or the file given),
# down to the next release's heading. The file keeps every release's notes; a release, and the
# update notice the apps show from it, has only its own.
#
#   .github/scripts/release-notes.sh 1.2.3 [file]
set -euo pipefail

version=${1:?usage: release-notes.sh <version> [file]}
file=${2:-.github/release-notes.md}

notes=$(awk -v want="## $version" '
  /^## / { if (found) exit; if ($0 == want) { found = 1; next } }
  found { print }
' "$file")

# Without its blank lines at either end.
notes=$(printf '%s\n' "$notes" | sed -e '/./,$!d')
if [ -z "${notes//[[:space:]]/}" ]; then
  echo "release-notes.sh: no \"## $version\" section in $file: add the release's notes at its top" >&2
  exit 1
fi
printf '%s\n' "$notes"

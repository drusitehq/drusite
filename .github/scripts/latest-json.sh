#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Prints the desktop updater's manifest for a release: each platform's update bundle and its
# signature, at the release's download address.
#
#   .github/scripts/latest-json.sh v1.2.3 dist owner/repo > dist/latest.json
set -euo pipefail
tag=$1
dir=$2
repo=$3
version=${tag#v}
base="https://github.com/$repo/releases/download/$tag"

entry() {
  local file=$1
  [ -f "$dir/$file" ] && [ -s "$dir/$file.sig" ] || {
    echo "missing $file or its signature" >&2
    exit 1
  }
  jq -n --arg url "$base/$file" --rawfile sig "$dir/$file.sig" '{url: $url, signature: ($sig | rtrimstr("\n"))}'
}

mac=$(entry "Drusite-$version-macos-universal.app.tar.gz")
win=$(entry "Drusite-$version-windows-x64-setup.exe")
linux=$(entry "Drusite-$version-linux-x86_64.AppImage")

jq -n \
  --arg version "$version" \
  --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg notes "https://github.com/$repo/releases/tag/$tag" \
  --argjson mac "$mac" --argjson win "$win" --argjson linux "$linux" \
  '{version: $version, notes: $notes, pub_date: $date, platforms: {
     "darwin-aarch64": $mac, "darwin-x86_64": $mac,
     "windows-x86_64": $win, "linux-x86_64": $linux }}'

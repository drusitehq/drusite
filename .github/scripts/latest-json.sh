#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Prints the desktop updater's manifest for a release: each platform's update bundle and its
# signature, at the release's download address. Linux has one per package: the updater looks for
# `linux-x86_64-<appimage|deb|rpm>` first, by how it was installed.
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
deb=$(entry "drusite_${version}_amd64.deb")
rpm=$(entry "drusite-$version.x86_64.rpm")

jq -n \
  --arg version "$version" \
  --arg date "$(date -u +%Y-%m-%dT%H:%M:%SZ)" \
  --arg notes "https://github.com/$repo/releases/tag/$tag" \
  --argjson mac "$mac" --argjson win "$win" --argjson linux "$linux" --argjson deb "$deb" --argjson rpm "$rpm" \
  '{version: $version, notes: $notes, pub_date: $date, platforms: {
     "darwin-aarch64": $mac, "darwin-x86_64": $mac,
     "windows-x86_64": $win, "linux-x86_64": $linux,
     "linux-x86_64-appimage": $linux, "linux-x86_64-deb": $deb, "linux-x86_64-rpm": $rpm }}'

#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Installs Ubuntu packages on a CI runner. The distribution's mirrors sometimes stall a download
# for good (a clippy job once waited 30 minutes on one), so every request times out, and the whole
# install is tried again from the start, three times in all, before the job fails.
#
#   .github/scripts/apt-install.sh <package>...
set -euo pipefail

apt=(sudo apt-get -o Acquire::Retries=3 -o Acquire::http::Timeout=30 -o Acquire::https::Timeout=30)
for try in 1 2 3; do
  if timeout 300 "${apt[@]}" update &&
    timeout 300 "${apt[@]}" install -y --no-install-recommends "$@"; then
    exit 0
  fi
  echo "::warning::apt-get failed or stalled (try $try of 3)"
  sudo dpkg --configure -a || true
done
exit 1

#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-or-later
#
# Installs the toolchain rust-toolchain.toml pins and uninstalls every other one. The runner image
# comes with its own stable, and rust-cache puts every installed toolchain in its cache key: when
# a new image rolls out (runner by runner) with a newer stable, the key changes and a pull request
# finds no cache. With only the pinned toolchain, the key changes when rust-toolchain.toml does.
#
#   .github/scripts/pinned-rust.sh
set -euo pipefail
cd "$(dirname "$0")/../.."

rustc -vV >/dev/null # rustup installs the pinned toolchain on first use
pinned=$(rustup show active-toolchain | awk '{ print $1 }')
rustup toolchain list --quiet | while read -r toolchain; do
  if [[ -n "$toolchain" && "$toolchain" != "$pinned" ]]; then
    rustup toolchain uninstall "$toolchain"
  fi
done
rustup toolchain list

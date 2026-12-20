#!/bin/bash
# check-release-build.sh <program> <version>: what a build must be before it is released.
set -euo pipefail
program=$1
version=$2

# The development-only offline login (PLAN D3) never reaches a player.
if grep -q -a RUTHENIUM-DEV-OFFLINE-BUILD "$program"; then
  echo "::error::the build contains the dev-offline login"
  exit 1
fi
# The jar is stored uncompressed, so its entries' names can be read in the program.
if ! grep -q -a dev/ruthenium/exporters/Main.class "$program"; then
  echo "::error::the build has no exporter bundle"
  exit 1
fi
# With an argument it neither installs itself nor opens a window. The updater asks a new
# build the same question before it lets it in.
if [[ -n "${RUTHENIUM_CHECK_NO_RUN:-}" ]]; then
  echo "::warning::$program was not run: this machine can't"
else
  said=$("$program" version | tr -d '\r')
  said=${said%%$'\n'*}
  if [[ "$said" != "Ruthenium $version" ]]; then
    echo "::error::it says \"$said\", not \"Ruthenium $version\""
    exit 1
  fi
fi
# Players download this, and again with every update: debugging tables left in by
# mistake would make it four times the size.
bytes=$(wc -c < "$program")
echo "$bytes bytes"
if (( bytes > 64 << 20 )); then
  echo "::error::the build is $bytes bytes, more than 64 MiB: is it stripped?"
  exit 1
fi
if command -v sha256sum > /dev/null; then
  sha256sum "$program"
else
  shasum -a 256 "$program"
fi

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
# Windows does not come with the Visual C++ runtime: a build that asks for its DLLs does
# not start on a PC where nothing has installed them (an import's name is plain text).
if asks=$(grep -a -o -i -E '(vcruntime|msvcp)[0-9]+(_[0-9a-z]+)*\.dll' "$program" | sort -u); then
  echo "::error::the build asks for" $asks
  exit 1
fi
if [[ -n "${RUTHENIUM_CHECK_NO_RUN:-}" ]]; then
  echo "::warning::$program was not run: this machine can't"
else
  # The licences of what is in it go where it goes.
  licences=$("$program" licences | tr -d '\r')
  for text in 'GNU GENERAL PUBLIC LICENSE' 'SIL OPEN FONT LICENSE' 'The Rust standard library' 'sdl3-src'; do
    if [[ "$licences" != *"$text"* ]]; then
      echo "::error::the build's licences lack \"$text\""
      exit 1
    fi
  done
  # With an argument it neither installs itself nor opens a window. The updater asks a new
  # build the same question before it lets it in.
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

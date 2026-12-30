#!/bin/sh
# Puts old Tyts, exactly as of the reference commit, into reference/ (not in git) to read and port from.
set -eu
cd "$(dirname "$0")/.."
REV=82ba526
LOCAL=/Users/mykola/PROGECT/TYTS
[ -f reference/package.json ] && exit 0
mkdir -p reference
if git -C "$LOCAL" cat-file -e "$REV^{commit}" 2>/dev/null; then
  git -C "$LOCAL" archive "$REV" -o "$PWD/reference/old.tar"
  tar -xf reference/old.tar -C reference && rm reference/old.tar
else
  rmdir reference
  git clone -q https://github.com/designmakc/tyts reference
  git -C reference checkout -q "$REV"
fi

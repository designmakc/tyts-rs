#!/bin/sh
# Builds release/Tyts-RS-<version>-x64-setup.exe, in Git Bash on Windows with NSIS 3.
# The models must be there: ./scripts/fetch-models.sh
set -eu
cd "$(dirname "$0")/../.."
for model in en-ru-uk.tzf silero_vad.onnx tinylid.bin; do
  [ -s "models/$model" ] || { echo "no models/$model: run ./scripts/fetch-models.sh" >&2; exit 1; }
done
# Before the long build: the licenses must be of what is built. Windows may have a "python3" that
# only opens the Store.
for python in python3 python; do
  if "$python" -c '' 2>/dev/null; then break; fi
done
"$python" scripts/third-party.py --check
makensis=$(command -v makensis || echo "/c/Program Files (x86)/NSIS/makensis.exe")
[ -x "$makensis" ] || { echo "no NSIS 3: get it from nsis.sourceforge.io" >&2; exit 1; }

# The C library goes inside: a clean Windows has no Visual C++ Runtime, and Tyts would not start.
export RUSTFLAGS="-C target-feature=+crt-static"
target=x86_64-pc-windows-msvc
cargo build --release --locked -p tyts-app --target "$target"
version=$(cargo pkgid -p tyts-app | sed 's/.*[#@]//')

mkdir -p release
# The script finds its files from its own folder; "-D" and not "/D", which Git Bash takes for a path.
# NSIS on Windows finds no file by a path with "/".
cd packaging/win
program=$(cygpath -w "${CARGO_TARGET_DIR:-../../target}/$target/release/tyts.exe")
"$makensis" -V2 -WX -INPUTCHARSET UTF8 "-DVERSION=$version" "-DPROGRAM=$program" "-DOUTPUT=../../release/Tyts-RS-$version-x64-setup.exe" installer.nsi
echo "release/Tyts-RS-$version-x64-setup.exe"

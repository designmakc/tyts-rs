#!/bin/sh
# Downloads the speech models into models/, pinned by commit, size and SHA-256.
set -eu
cd "$(dirname "$0")/.."
REV=c2e03f26442ab2e4b9e14c3919a85eede2f86d84
mkdir -p models
sum() { if command -v shasum >/dev/null; then shasum -a 256 "$1"; else sha256sum "$1"; fi | cut -d' ' -f1; }
get() { # name, sha256 of the .gz
  [ -f "models/$1" ] && return
  gz="models/$1.gz.part"
  curl -fsSL --proto '=https' "https://raw.githubusercontent.com/dkaraush/tinyasr/$REV/models/$1.gz" -o "$gz"
  [ "$(sum "$gz")" = "$2" ] || { echo "$1: wrong SHA-256: $(sum "$gz")" >&2; rm -f "$gz"; exit 1; }
  gunzip -c "$gz" > "models/$1.part" && mv "models/$1.part" "models/$1" && rm -f "$gz"
}
get en-ru-uk.tzf 5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53
get silero_vad.onnx 4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13
get tinylid.bin 3c5a84e8ef21c8245f07a9fe1f3ea2c0bf1366b2a2db7ecc26668d491ecf8e79

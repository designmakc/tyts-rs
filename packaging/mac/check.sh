#!/bin/sh
# Checks a finished dmg as a person would get it: ./packaging/mac/check.sh release/Tyts-RS-….dmg
# Tyts is started from it for a few seconds with a data folder of its own.
set -eu
cd "$(dirname "$0")/../.."
fail() { echo "check: $1" >&2; exit 1; }
[ -f "${1:-}" ] || fail "no dmg: ${1:-name one}"
tmp=$(mktemp -d)
pid=
clean() {
  [ -z "$pid" ] || kill "$pid" 2>/dev/null || true
  hdiutil detach -quiet "$tmp/dmg" 2>/dev/null || hdiutil detach -quiet -force "$tmp/dmg" 2>/dev/null || true
  rm -rf "$tmp"
}
trap clean EXIT
trap 'exit 1' INT TERM

mkdir "$tmp/dmg" "$tmp/data"
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$tmp/dmg" "$1"
app="$tmp/dmg/Tyts RS.app"
[ "$(readlink "$tmp/dmg/Applications")" = /Applications ] || fail "no link to Applications"

plist="$app/Contents/Info.plist"
plutil -lint -s "$plist" || fail "Info.plist is broken"
is() { [ "$(plutil -extract "$1" raw "$plist")" = "$2" ] || fail "Info.plist: $1 is not $2"; }
version=$(basename "$1" | sed 's/^Tyts-RS-\(.*\)-arm64\.dmg$/\1/')
is CFBundleIdentifier com.tyts.rs
is CFBundleShortVersionString "$version"
is CFBundleVersion "$version"
is LSUIElement true
is LSMinimumSystemVersion 14.2
for word in NSMicrophoneUsageDescription NSAudioCaptureUsageDescription; do
  plutil -extract "$word" raw "$plist" >/dev/null || fail "no $word"
  said=$(for lang in en uk ru; do
    plutil -extract "$word" raw "$app/Contents/Resources/$lang.lproj/InfoPlist.strings"
  done | sort -u | wc -l)
  [ "$said" -eq 3 ] || fail "$word is not in three languages"
done

for model in en-ru-uk.tzf silero_vad.onnx tinylid.bin; do
  cmp -s "models/$model" "$app/Contents/Resources/models/$model" || fail "$model differs or is missing"
done
for text in LICENSE NOTICE Inter-OFL.txt JetBrainsMono-OFL.txt; do
  [ -s "$app/Contents/Resources/$text" ] || fail "no $text"
done
[ -s "$app/Contents/Resources/tyts.icns" ] || fail "no icon"

program="$app/Contents/MacOS/tyts"
[ "$(lipo -archs "$program")" = arm64 ] || fail "not for arm64"
[ "$(vtool -show-build "$program" | awk '$1 == "minos" { print $2 }')" = 14.2 ] || fail "not built for macOS 14.2"
codesign --verify --strict --deep "$app" || fail "the signature is broken"

# With settings there it starts by the clock, without a window where the keys are allowed.
echo '{}' > "$tmp/data/settings.json"
TYTS_RS_HOME="$tmp/data" "$program" & pid=$!
sleep 5
kill -0 "$pid" 2>/dev/null || { pid=; fail "Tyts did not stay running"; }
[ -e "$tmp/data/tyts.lock" ] || fail "Tyts did not take its data folder"

echo "ok: $1, $(($(stat -f %z "$1") / 1000000)) MB"

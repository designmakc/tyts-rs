#!/bin/sh
# Installs, starts and uninstalls Tyts: ./packaging/win/check.sh release/Tyts-RS-….exe
# For CI: it refuses to run where Tyts RS is installed or has data.
set -eu
cd "$(dirname "$0")/../.."
fail() { echo "check: $1" >&2; exit 1; }
[ -f "${1:-}" ] || fail "no installer: ${1:-name one}"
# Git Bash would take /S and /v for paths.
export MSYS_NO_PATHCONV=1
folder="$(cygpath "$LOCALAPPDATA")/Programs/Tyts RS"
data="$(cygpath "$APPDATA")/Tyts RS"
shortcut="$(cygpath "$APPDATA")/Microsoft/Windows/Start Menu/Programs/Tyts RS.lnk"
listed='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\com.tyts.rs'
[ ! -e "$folder" ] && [ ! -e "$data" ] || fail "Tyts RS is on this computer already"

# Somebody else's folder, named to the installer: Tyts goes to its own all the same.
other=$(mktemp -d)
echo theirs > "$other/LICENSE"
"$1" /S "/D=$(cygpath -w "$other")" || fail "the installer failed"
[ "$(ls -A "$other")" = LICENSE ] && [ "$(cat "$other/LICENSE")" = theirs ] || fail "touched the folder named by /D="
rm -r "$other"
for model in en-ru-uk.tzf silero_vad.onnx tinylid.bin; do
  cmp -s "models/$model" "$folder/models/$model" || fail "$model differs or is missing"
done
for file in tyts.exe tyts.ico LICENSE NOTICE Inter-OFL.txt JetBrainsMono-OFL.txt uninstall.exe; do
  [ -s "$folder/$file" ] || fail "no $file"
done
[ -e "$shortcut" ] || fail "no shortcut in the Start menu"
reg query "$listed" /v DisplayVersion >/dev/null || fail "not listed among the installed apps"
if grep -aqi 'vcruntime140\|msvcp140' "$folder/tyts.exe"; then fail "needs the Visual C++ Runtime"; fi

mkdir "$data"
echo '{}' > "$data/settings.json"
"$folder/tyts.exe" & pid=$!
sleep 5
kill -0 "$pid" 2>/dev/null || fail "Tyts did not stay running"
[ -e "$data/tyts.lock" ] || fail "Tyts did not take its data folder"
if "$1" /S; then fail "installed over a running Tyts"; fi
# By its number: the old Tyts has the same file name.
taskkill /F /PID "$(cat "/proc/$pid/winpid")" >/dev/null || fail "could not stop Tyts"
wait "$pid" || true
sleep 1
"$1" /S || fail "did not install over itself"

echo mine > "$folder/mine.txt"
# The uninstaller goes on from a copy of itself, and the one started here ends at once.
"$folder/uninstall.exe" /S || fail "the uninstaller failed"
for _ in $(seq 30); do
  reg query "$listed" >/dev/null 2>&1 || break
  sleep 1
done
[ "$(ls -A "$folder")" = mine.txt ] || fail "left behind: $(ls -A "$folder")"
[ ! -e "$shortcut" ] || fail "the shortcut is left"
if reg query "$listed" >/dev/null 2>&1; then fail "still listed among the installed apps"; fi
[ -s "$data/settings.json" ] || fail "the data folder is gone"
rm -r "$folder" "$data"

echo "ok: $1, $(($(stat -c %s "$1") / 1000000)) MB"

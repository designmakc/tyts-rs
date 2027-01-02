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
windows='HKCU\Software\Microsoft\Windows\CurrentVersion'
listed='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\com.tyts.rs'
[ ! -e "$folder" ] && [ ! -e "$data" ] || fail "Tyts RS is on this computer already"
for name in 'Tyts RS' 'Somebody else'; do
  for place in "$windows\Run" "$windows\Explorer\StartupApproved\Run"; do
    if reg query "$place" /v "$name" >/dev/null 2>&1; then fail "$name starts with Windows already"; fi
  done
done

# A link where Tyts keeps its files: what is behind it is somebody else's. Windows' own
# commands make and remove it: those of Git Bash may take it for what is behind.
behind=$(mktemp -d)
link() { cmd /c mklink /J "$(cygpath -w "$1")" "$(cygpath -w "$behind")" >/dev/null || fail "no link made"; }
unlink() { cmd /c rmdir "$(cygpath -w "$1")" || fail "the link is not there"; }
echo theirs > "$behind/en.txt"
echo theirs > "$behind/tinylid.bin"
theirs() { [ "$(cat "$behind/en.txt" "$behind/tinylid.bin")" = "theirs
theirs" ] && [ "$(ls "$behind" | wc -l)" -eq 2 ] || fail "touched what is behind a link: $1"; }
mkdir -p "$(dirname "$folder")"
link "$folder"
if "$1" /S; then fail "installed into a link"; fi
theirs "the folder"
unlink "$folder"
for part in models layout translate; do
  mkdir "$folder"
  link "$folder/$part"
  if "$1" /S; then fail "installed with a link for $part"; fi
  theirs "$part"
  [ "$(ls -A "$folder")" = "$part" ] || fail "wrote before it refused"
  unlink "$folder/$part"
  rmdir "$folder"
done

# Somebody else's folder, named to the installer: Tyts goes to its own all the same.
other=$(mktemp -d)
echo theirs > "$other/LICENSE"
"$1" /S "/D=$(cygpath -w "$other")" || fail "the installer failed"
[ "$(ls -A "$other")" = LICENSE ] && [ "$(cat "$other/LICENSE")" = theirs ] || fail "touched the folder named by /D="
rm -r "$other"
for model in en-ru-uk.tzf silero_vad.onnx tinylid.bin; do
  cmp -s "models/$model" "$folder/models/$model" || fail "$model differs or is missing"
done
diff -r assets/layout "$folder/layout" >/dev/null || fail "the word lists of the layouts differ or are missing"
[ "$(ls -A "$folder/translate")" = bergamot.wasm ] || fail "the translator is missing, or not alone"
[ "$(sha256sum < "$folder/translate/bergamot.wasm" | cut -c1-64)" = a3a89d9ad0a4ed8f27bf3e403701b23f5709816f6376438503f2fa5b0182c2dc ] ||
  fail "the translator is not the known one"
cmp -s THIRD-PARTY.txt "$folder/THIRD-PARTY.txt" || fail "THIRD-PARTY.txt differs or is missing"
for file in tyts.exe tyts.ico LICENSE NOTICE Inter-OFL.txt JetBrainsMono-OFL.txt uninstall.exe; do
  [ -s "$folder/$file" ] || fail "no $file"
done
[ -e "$shortcut" ] || fail "no shortcut in the Start menu"
reg query "$listed" /v DisplayVersion >/dev/null || fail "not listed among the installed apps"
if grep -aqi 'vcruntime140\|msvcp140' "$folder/tyts.exe"; then fail "needs the Visual C++ Runtime"; fi

mkdir "$data"
echo '{}' > "$data/settings.json"
# timeout: a program that does not know the question would start and stay.
said=$(timeout 60 "$folder/tyts.exe" --check-models) || fail "the program cannot load its models"
[ "$(echo "$said" | tr -d '\r')" = 3 ] || fail "the program loaded other than 3 models"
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
rm -r "$folder/models"
link "$folder/models"
for name in 'Tyts RS' 'Somebody else'; do
  reg add "$windows\Run" /v "$name" /d x /f >/dev/null
  reg add "$windows\Explorer\StartupApproved\Run" /v "$name" /d x /f >/dev/null
done
# The uninstaller goes on from a copy of itself, and the one started here ends at once.
"$folder/uninstall.exe" /S || fail "the uninstaller failed"
for _ in $(seq 30); do
  # What it takes away last.
  reg query "$windows\Explorer\StartupApproved\Run" /v 'Tyts RS' >/dev/null 2>&1 || break
  sleep 1
done
[ "$(ls -A "$folder")" = "mine.txt
models" ] || fail "left behind: $(ls -A "$folder")"
[ ! -e "$shortcut" ] || fail "the shortcut is left"
if reg query "$listed" >/dev/null 2>&1; then fail "still listed among the installed apps"; fi
theirs "uninstalling"
unlink "$folder/models"
for place in "$windows\Run" "$windows\Explorer\StartupApproved\Run"; do
  if reg query "$place" /v 'Tyts RS' >/dev/null 2>&1; then fail "still starts with Windows"; fi
  reg query "$place" /v 'Somebody else' >/dev/null || fail "took somebody else's start with Windows"
  reg delete "$place" /v 'Somebody else' /f >/dev/null
done
[ -s "$data/settings.json" ] || fail "the data folder is gone"
rm -r "$folder" "$data" "$behind"

echo "ok: $1, $(($(stat -c %s "$1") / 1000000)) MB"

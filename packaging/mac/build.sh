#!/bin/sh
# Builds release/Tyts-RS-<version>-arm64.dmg. The models must be there: ./scripts/fetch-models.sh
# TYTS_RS_SIGN: the name of a certificate in the Keychain. Without it the signature is ad hoc.
set -eu
cd "$(dirname "$0")/../.."
for model in en-ru-uk.tzf silero_vad.onnx tinylid.bin; do
  [ -s "models/$model" ] || { echo "no models/$model: run ./scripts/fetch-models.sh" >&2; exit 1; }
done

export MACOSX_DEPLOYMENT_TARGET=14.0
target=aarch64-apple-darwin
cargo build --release --locked -p tyts-app --target "$target"
version=$(cargo pkgid -p tyts-app | sed 's/.*[#@]//')

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' INT TERM
app="$tmp/dmg/Tyts RS.app"
resources="$app/Contents/Resources"
mkdir -p "$app/Contents/MacOS" "$resources/models" "$tmp/tyts.iconset" release

cp "${CARGO_TARGET_DIR:-target}/$target/release/tyts" "$app/Contents/MacOS/tyts"
cp packaging/mac/Info.plist "$app/Contents/Info.plist"
plutil -replace CFBundleShortVersionString -string "$version" "$app/Contents/Info.plist"
plutil -replace CFBundleVersion -string "$version" "$app/Contents/Info.plist"
cp -R packaging/mac/en.lproj packaging/mac/uk.lproj packaging/mac/ru.lproj "$resources/"
cp models/en-ru-uk.tzf models/silero_vad.onnx models/tinylid.bin "$resources/models/"
cp LICENSE NOTICE crates/tyts-app/assets/fonts/*-OFL.txt "$resources/"
for size in 16 32 128 256; do
  sips -z $size $size crates/tyts-app/assets/icon.png --out "$tmp/tyts.iconset/icon_${size}x$size.png" >/dev/null
  sips -z $((size * 2)) $((size * 2)) crates/tyts-app/assets/icon.png --out "$tmp/tyts.iconset/icon_${size}x$size@2x.png" >/dev/null
done
iconutil -c icns "$tmp/tyts.iconset" -o "$resources/tyts.icns"

if [ -n "${TYTS_RS_SIGN:-}" ]; then
  codesign --force --sign "$TYTS_RS_SIGN" "$app"
else
  echo "warning: TYTS_RS_SIGN is not set, the signature is ad hoc: macOS takes every build for a new program and forgets what it was allowed" >&2
  codesign --force --sign - "$app"
fi

ln -s /Applications "$tmp/dmg/Applications"
dmg="release/Tyts-RS-$version-arm64.dmg"
hdiutil create -quiet -ov -format ULMO -volname "Tyts RS" -srcfolder "$tmp/dmg" "$dmg"
echo "$dmg"

#!/bin/sh
# Crea dist/fucina-VERSIONE-macos.dmg per Apple Silicon e Intel. I due programmi devono
# essere già compilati, con `--target`.
set -eu
cd "$(dirname "$0")/../.."
version="$1"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
app="$work/dmg/Fucina.app/Contents"
mkdir -p dist "$app/MacOS" "$app/Resources"

lipo -create -output "$app/MacOS/fucina" \
    target/aarch64-apple-darwin/release/fucina \
    target/x86_64-apple-darwin/release/fucina

icons="$work/fucina.iconset"
mkdir "$icons"
for size in 16 32 128 256 512; do
    sips -z $size $size packaging/macos/fucina.png --out "$icons/icon_${size}x${size}.png" > /dev/null
    double=$((size * 2))
    sips -z $double $double packaging/macos/fucina.png --out "$icons/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil -c icns -o "$app/Resources/fucina.icns" "$icons"
cp LICENSE crates/app/assets/JetBrainsMono-OFL.txt "$app/Resources/"
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist > "$app/Info.plist"
plutil -lint "$app/Info.plist"

# Firma senza certificato: Apple Silicon non avvia programmi del tutto privi di firma.
codesign --force --sign - "$work/dmg/Fucina.app"
codesign --verify --strict "$work/dmg/Fucina.app"
ln -s /Applications "$work/dmg/Applications"
hdiutil create -volname Fucina -srcfolder "$work/dmg" -format UDZO -ov \
    "dist/fucina-$version-macos-universal.dmg"

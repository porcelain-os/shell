#!/bin/sh
# Makes "Porcelain Gallery.app", to open with a double click on a Mac.
#
#   crates/porcelain-gallery/mac-app.sh <the design repo> <where to put the app>
#
# The wallpapers and the logo come from the private design repo and go into the app only. The app
# is for looking at the kit, not for passing on.
set -eu
design=$1
to=$2
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../.."
cargo build --locked --release -p porcelain-gallery

app="$to/Porcelain Gallery.app"
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources/wallpapers"
cp "${CARGO_TARGET_DIR:-target}/release/porcelain-gallery" "$app/Contents/MacOS/"
cp "$design"/kit/wallpapers/*.png "$app/Contents/Resources/wallpapers/"

icons=$(mktemp -d)/Porcelain.iconset
mkdir "$icons"
for size in 16 32 128 256 512; do
    sips -z $size $size "$design/kit/logo.png" --out "$icons/icon_${size}x${size}.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/Porcelain.icns"

cat > "$app/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Porcelain Gallery</string>
    <key>CFBundleIdentifier</key><string>org.porcelain-os.gallery</string>
    <key>CFBundleExecutable</key><string>porcelain-gallery</string>
    <key>CFBundleIconFile</key><string>Porcelain</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>1.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
codesign --force --sign - "$app"
echo "$app"

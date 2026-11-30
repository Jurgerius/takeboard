#!/bin/sh
# Builds TakeBoard.app (universal: Apple Silicon and Intel) and a DMG to install it from.
# Uses only Cargo and tools that come with macOS (lipo, codesign, hdiutil); no tauri-cli.
#
#   scripts/build-dmg.sh        ->  target/dmg/TakeBoard-<version>.dmg
#
# The app is signed ad hoc, not with an Apple Developer ID and not notarised: on another
# Mac, the first start needs right click → Open (or System Settings → Privacy & Security
# → Open Anyway).
set -eu

cd "$(dirname "$0")/.."
NAME=TakeBoard
BIN=takeboard
ID=cz.takeboard.app
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
OUT=target/dmg
APP="$OUT/$NAME.app"
DMG="$OUT/$NAME-$VERSION.dmg"

for t in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release -p app --features custom-protocol --target "$t"
done

rm -rf "$OUT"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
lipo -create -output "$APP/Contents/MacOS/$BIN" \
  "target/aarch64-apple-darwin/release/$BIN" \
  "target/x86_64-apple-darwin/release/$BIN"
cp crates/app/icons/icon.icns "$APP/Contents/Resources/icon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleExecutable</key><string>$BIN</string>
  <key>CFBundleIconFile</key><string>icon.icns</string>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>TakeBoard shows the take number on iPads in your local network.</string>
</dict>
</plist>
PLIST

codesign --force --sign - "$APP"

# The DMG: the app and a link to Applications to drag it onto. LZMA (ULMO, macOS 10.15+)
# is about 30 % smaller than the default zlib.
STAGE="$OUT/stage"
mkdir -p "$STAGE"
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -quiet -volname "$NAME $VERSION" -srcfolder "$STAGE" -fs HFS+ -format ULMO -ov "$DMG"
rm -rf "$STAGE"

echo "$DMG"

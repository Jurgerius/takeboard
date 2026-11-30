#!/bin/sh
# Builds TakeBoard.app and a DMG to install it from, one per Mac type (a universal app
# would make each download twice as big):
#
#   scripts/build-dmg.sh  ->  target/dmg/TakeBoard-<version>-apple-silicon.dmg
#                             target/dmg/TakeBoard-<version>-intel.dmg
#
# Uses only Cargo and tools that come with macOS (codesign, hdiutil); no tauri-cli.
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

rm -rf "$OUT"
mkdir -p "$OUT"

# dmg <rust target> <name suffix>
dmg() {
  cargo build --release -p app --features custom-protocol --target "$1"

  work="$OUT/$2"
  app="$work/$NAME.app"
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
  cp "target/$1/release/$BIN" "$app/Contents/MacOS/$BIN"
  cp crates/app/icons/icon.icns "$app/Contents/Resources/icon.icns"
  cat > "$app/Contents/Info.plist" <<PLIST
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
  codesign --force --sign - "$app"

  # The app and a link to Applications to drag it onto. LZMA (ULMO, macOS 10.15+) is about
  # 30 % smaller than the default zlib.
  ln -s /Applications "$work/Applications"
  hdiutil create -quiet -volname "$NAME $VERSION" -srcfolder "$work" -fs HFS+ -format ULMO \
    -ov "$OUT/$NAME-$VERSION-$2.dmg"
  rm -rf "$work"
  echo "$OUT/$NAME-$VERSION-$2.dmg"
}

dmg aarch64-apple-darwin apple-silicon
dmg x86_64-apple-darwin intel

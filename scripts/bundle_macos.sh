#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="DocChecker TH"
APP_BUNDLE="$ROOT_DIR/target/bundle/${APP_NAME}.app"
DMG_PATH="$ROOT_DIR/target/bundle/${APP_NAME}_5.8.0_aarch64.dmg"

export PATH="$HOME/.cargo/bin:$PATH"
cd "$ROOT_DIR"

echo "==> Building 100% Pure Rust release binary..."
cargo build --release

echo "==> Assembling macOS .app bundle..."
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$ROOT_DIR/target/release/doc-checker-th" "$APP_BUNDLE/Contents/MacOS/doc-checker-th"
cp "$ROOT_DIR/Info.plist" "$APP_BUNDLE/Contents/Info.plist"
cp "$ROOT_DIR/icons/icon.icns" "$APP_BUNDLE/Contents/Resources/icon.icns"
cp "$ROOT_DIR/resources/master_profile.example.json" "$APP_BUNDLE/Contents/Resources/master_profile.example.json"

echo "==> Ad-hoc signing .app bundle..."
codesign --force --deep --sign - "$APP_BUNDLE"
codesign --verify --deep --strict "$APP_BUNDLE"

echo "==> Creating DMG installer..."
DMG_STAGE="$(mktemp -d)"
cp -R "$APP_BUNDLE" "$DMG_STAGE/"
ln -s /Applications "$DMG_STAGE/Applications"
rm -f "$DMG_PATH"
hdiutil create -volname "$APP_NAME" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_PATH" >/dev/null
rm -rf "$DMG_STAGE"

echo "==> Installing to /Applications/${APP_NAME}.app..."
pkill -x doc-checker-th 2>/dev/null || true
sleep 0.5
rm -rf "/Applications/${APP_NAME}.app"
cp -R "$APP_BUNDLE" "/Applications/${APP_NAME}.app"
codesign --verify --deep --strict "/Applications/${APP_NAME}.app"

echo "==> Done!"
du -sh "/Applications/${APP_NAME}.app" "$DMG_PATH"

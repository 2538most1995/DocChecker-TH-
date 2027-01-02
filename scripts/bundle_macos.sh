#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
APP_NAME="DocChecker TH"
cd "$ROOT_DIR"
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
mkdir -p "$TARGET_DIR"
TARGET_DIR="$(cd "$TARGET_DIR" && pwd)"
VERSION="$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)"
APP_BUNDLE="$TARGET_DIR/bundle/${APP_NAME}.app"
DMG_PATH="$TARGET_DIR/bundle/${APP_NAME}_${VERSION}_aarch64.dmg"

export PATH="$HOME/.cargo/bin:$PATH"
cd "$ROOT_DIR"

echo "==> Building 100% Pure Rust release binary..."
cargo build --release --locked

echo "==> Assembling macOS .app bundle..."
rm -rf "$APP_BUNDLE"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

cp "$TARGET_DIR/release/doc-checker-th" "$APP_BUNDLE/Contents/MacOS/doc-checker-th"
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

hdiutil verify "$DMG_PATH" >/dev/null
du -sh "$APP_BUNDLE" "$DMG_PATH"
if [[ "${1:-}" == "--no-install" ]]; then
  exit 0
fi

DEST="/Applications/${APP_NAME}.app"
if pgrep -x doc-checker-th >/dev/null; then
  echo "Quit DocChecker TH before replacing its app bundle." >&2
  exit 1
fi
# Verify the staged copy before moving the old application. Keep a rollback
# bundle in the build folder and leave Application Support untouched.
STAGE="$(mktemp -d /Applications/.docchecker.XXXXXXXX)"
trap 'rm -rf "$STAGE"' EXIT
ditto "$APP_BUNDLE" "$STAGE/new.app"
codesign --verify --deep --strict "$STAGE/new.app"
if [[ -e "$DEST" ]]; then
  BACKUP="$(mktemp -d "$TARGET_DIR/bundle/previous.XXXXXXXX")"
  ditto "$DEST" "$BACKUP/${APP_NAME}.app"
  echo "Previous version backed up at $BACKUP"
  mv "$DEST" "$STAGE/old.app"
fi
if ! mv "$STAGE/new.app" "$DEST" || ! codesign --verify --deep --strict "$DEST"; then
  if [[ -e "$DEST" ]]; then mv "$DEST" "$STAGE/failed.app"; fi
  if [[ -e "$STAGE/old.app" ]]; then mv "$STAGE/old.app" "$DEST"; fi
  exit 1
fi
echo "Installed $DEST"

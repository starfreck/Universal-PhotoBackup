#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
MACOS_DIR="$ROOT_DIR/apps/macos"
APP_DIR="$MACOS_DIR/build/iPhoneRawBackup.app"

cargo build --manifest-path "$ROOT_DIR/Cargo.toml" -p backup-worker
swift build --package-path "$MACOS_DIR"

rm -rf "$APP_DIR"
mkdir -p "$APP_DIR/Contents/MacOS" "$APP_DIR/Contents/Resources"

cp "$MACOS_DIR/.build/debug/iPhoneRawBackup" "$APP_DIR/Contents/MacOS/iPhoneRawBackup"
cp "$ROOT_DIR/target/debug/backup-worker" "$APP_DIR/Contents/MacOS/backup-worker"
cp "$ROOT_DIR/assets/icon.svg" "$APP_DIR/Contents/Resources/icon.svg"

# Generate AppIcon.icns from assets/icon.svg using macOS built-in qlmanage + sips + iconutil
TMP_ICON_DIR="$(mktemp -d)"
if qlmanage -t -s 1024 -o "$TMP_ICON_DIR" "$ROOT_DIR/assets/icon.svg" >/dev/null 2>&1 && [[ -f "$TMP_ICON_DIR/icon.svg.png" ]]; then
  ICONSET="$TMP_ICON_DIR/AppIcon.iconset"
  mkdir -p "$ICONSET"
  for sz in 16 32 128 256 512; do
    sips -z "$sz" "$sz" "$TMP_ICON_DIR/icon.svg.png" --out "$ICONSET/icon_${sz}x${sz}.png" >/dev/null
    sz2=$((sz * 2))
    sips -z "$sz2" "$sz2" "$TMP_ICON_DIR/icon.svg.png" --out "$ICONSET/icon_${sz}x${sz}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP_DIR/Contents/Resources/AppIcon.icns"
fi
rm -rf "$TMP_ICON_DIR"

cat > "$APP_DIR/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleExecutable</key>
    <string>iPhoneRawBackup</string>
    <key>CFBundleIconFile</key>
    <string>AppIcon</string>
    <key>CFBundleIdentifier</key>
    <string>dev.universalphotobackup.macOS</string>
    <key>CFBundleName</key>
    <string>Universal PhotoBackup</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>0.1.0</string>
    <key>LSMinimumSystemVersion</key>
    <string>26.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
</dict>
</plist>
PLIST

echo "Bundled: $APP_DIR"

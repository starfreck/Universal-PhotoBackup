#!/usr/bin/env bash
set -euo pipefail

# Packages either `gnome` or `kde` Linux flavor into .deb, .rpm, and .AppImage.
FLAVOR="${1:?Usage: package_linux.sh <gnome|kde> <version>}"
VERSION="${2:-0.1.0}"
ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
DIST_DIR="$ROOT_DIR/dist/linux-$FLAVOR"
PKG_NAME="universal-photobackup-$FLAVOR"
WORKER_BIN="$ROOT_DIR/target/release/backup-worker"

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

if [[ "$FLAVOR" == "gnome" ]]; then
  cargo build --manifest-path "$ROOT_DIR/apps/linux/Cargo.toml" --release
  APP_BIN="$ROOT_DIR/apps/linux/target/release/universal-photobackup-gnome"
  EXEC_NAME="universal-photobackup-gnome"
  DISPLAY_NAME="Universal PhotoBackup (GNOME)"
elif [[ "$FLAVOR" == "kde" ]]; then
  cmake -S "$ROOT_DIR/apps/linux-kde" -B "$ROOT_DIR/apps/linux-kde/build" -DCMAKE_BUILD_TYPE=Release -DAPP_VERSION_OVERRIDE="$VERSION"
  cmake --build "$ROOT_DIR/apps/linux-kde/build" -j"$(nproc)"
  APP_BIN="$ROOT_DIR/apps/linux-kde/build/universal-photobackup-kde"
  EXEC_NAME="universal-photobackup-kde"
  DISPLAY_NAME="Universal PhotoBackup (KDE)"
else
  echo "Unknown flavor: $FLAVOR" >&2
  exit 1
fi

# 1. Stage AppDir (shared base for .deb, .rpm, and .AppImage)
APPDIR="$DIST_DIR/${PKG_NAME}.AppDir"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/share/applications" "$APPDIR/usr/share/icons/hicolor/scalable/apps"

cp "$APP_BIN" "$APPDIR/usr/bin/$EXEC_NAME"
cp "$WORKER_BIN" "$APPDIR/usr/bin/backup-worker"
chmod +x "$APPDIR/usr/bin/$EXEC_NAME" "$APPDIR/usr/bin/backup-worker"

cat > "$APPDIR/usr/share/applications/${PKG_NAME}.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=$DISPLAY_NAME
Exec=$EXEC_NAME
Icon=$PKG_NAME
Categories=Utility;Photography;
Terminal=false
DESKTOP
cp "$APPDIR/usr/share/applications/${PKG_NAME}.desktop" "$APPDIR/${PKG_NAME}.desktop"

cp "$ROOT_DIR/assets/icon.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/${PKG_NAME}.svg"
cp "$APPDIR/usr/share/icons/hicolor/scalable/apps/${PKG_NAME}.svg" "$APPDIR/${PKG_NAME}.svg"

cat > "$APPDIR/AppRun" <<APPRUN
#!/usr/bin/env bash
HERE="\$(cd "\$(dirname "\$0")" && pwd)"
export PATH="\$HERE/usr/bin:\$PATH"
exec "\$HERE/usr/bin/$EXEC_NAME" "\$@"
APPRUN
chmod +x "$APPDIR/AppRun"

# 2. Build .deb
DEB_ROOT="$DIST_DIR/deb-root"
mkdir -p "$DEB_ROOT/DEBIAN"
cp -a "$APPDIR/usr" "$DEB_ROOT/"
cat > "$DEB_ROOT/DEBIAN/control" <<CONTROL
Package: $PKG_NAME
Version: $VERSION
Section: utils
Priority: optional
Architecture: amd64
Depends: usbmuxd
Maintainer: iPhone Raw Backup Contributors
Description: $DISPLAY_NAME - incremental raw iPhone photo backup
CONTROL
dpkg-deb --build "$DEB_ROOT" "$DIST_DIR/${PKG_NAME}_${VERSION}_amd64.deb"

# 3. Build .rpm (via fpm if available, or rpmbuild)
if command -v fpm >/dev/null 2>&1; then
  fpm -s dir -t rpm -n "$PKG_NAME" -v "$VERSION" -a x86_64 -d usbmuxd \
    -C "$APPDIR" -p "$DIST_DIR/${PKG_NAME}-${VERSION}-1.x86_64.rpm" usr
fi

# 4. Build .AppImage (via appimagetool if available)
if command -v appimagetool >/dev/null 2>&1; then
  ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 appimagetool "$APPDIR" "$DIST_DIR/${PKG_NAME}-${VERSION}-x86_64.AppImage"
fi

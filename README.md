<p align="center">
  <img src="assets/icon.svg" width="112" alt="Universal PhotoBackup Icon" />
</p>

<h1 align="center">Universal PhotoBackup</h1>

<p align="center">
  <strong>Fast, memory-safe, incremental raw photo &amp; video backup from iPhone to macOS, Windows, and Linux. No photo libraries, no subfolders.</strong>
</p>

---

## Why Universal PhotoBackup?

macOS has Image Capture, but Windows and Linux lack a fast, reliable equivalent that exports **raw originals** (`HEIC`, `JPG`, `DNG`, `MOV`) flat into a folder with **incremental backups**. Universal PhotoBackup solves this with a shared memory-safe Rust engine (`backup-core` + `backup-worker`) and native desktop UIs for every platform.

## Key Features

- **Pure Raw Files, Flat Folder:** Exports photos and videos directly into your chosen folder: zero Apple Photo Libraries, zero `100APPLE` subfolders.
- **1-Device = 1-Folder Lock:** Locks each backup folder to a single device hardware UDID via a hidden `.uphotobackup/` metadata directory (`udid` + portable `index.db`), safe for external SSDs across macOS, Windows, and Linux.
- **BLAKE3 Deduplication & Integrity Verification:** Content-addressed BLAKE3 hashing prevents duplicate files across DCIM re-indexing or imported manual backups, and **Verify** detects silent disk corruption or missing files.
- **Multi-iPhone, Multi-Process:** Each connected iPhone runs in its own isolated `backup-worker` process with persistent `usbmuxd`/AFC connection pooling, pipelined 4 MiB USB-to-SSD streaming, and folder-level scan caching.
- **Grid & Table Views + Inspector:** Apple Photos-style 1:1 grid and native table view with `All`, `Pending`, `Backed Up`, and `On Disk Only` filters, plus `Reveal in Finder/Files` and safe deletion.
- **Import Existing Backups & Orphan `.AAE` Pruning:** Import old manual backup folders with automatic deduplication, and optionally auto-prune dangling `.AAE` edit sidecars when photos are deleted from disk.

---

## Important iPhone Setting (Disable Conversion)

To ensure your iPhone transfers unmodified raw originals (and avoids slow on-the-fly transcoding):

1. Open **Settings** on your iPhone.
2. Go to **Photos**.
3. Scroll to **Transfer to Mac or PC**.
4. Select **Keep Originals** *(instead of Automatic)*.

---

## Architecture

```text
┌──────────────────────────── Native Desktop UIs ────────────────────────────┐
│  macOS (SwiftUI)   │  Linux GNOME (GTK4/Adwaita)  │  Linux KDE (Qt6)  │ WinUI 3  │
└─────────┬──────────┴──────────────┬───────────────┴─────────┬─────────┴────┬─────┘
          └─────────────────────────┴────── JSON-line IPC ────┴──────────────┘
                                            │
                                   ┌────────▼────────┐
                                   │  backup-worker  │  (1 isolated process per iPhone)
                                   └────────┬────────┘
                                            │
                                   ┌────────▼────────┐
                                   │   backup-core   │  (idevice AFC, BLAKE3, SQLite, rayon)
                                   └─────────────────┘
```

---

## Prerequisites

- **macOS:** Built-in `usbmuxd` (no extra driver needed).
- **Linux:** Install and start `usbmuxd` (`sudo apt install usbmuxd` on Debian/Ubuntu, or `sudo dnf install usbmuxd` on Fedora/RHEL).
- **Windows:** Install **Apple Devices** (Microsoft Store) or iTunes so Apple Mobile Device Service (`usbmuxd`) is running.

---

## Build & Run

### Rust Core & Worker
```sh
cargo test --workspace
cargo build --release -p backup-worker
```

### macOS (SwiftUI Native App)
```sh
./apps/macos/bundle_app.sh --release
open "apps/macos/build/Universal PhotoBackup.app"
# Or preview with dummy photos:
open "apps/macos/build/Universal PhotoBackup.app" --args --demo
```

### Linux (GNOME & KDE)
```sh
# GNOME (GTK4 + Libadwaita)
cargo build --manifest-path apps/linux/Cargo.toml --release

# KDE (Qt6)
cmake -S apps/linux-kde -B apps/linux-kde/build -DCMAKE_BUILD_TYPE=Release
cmake --build apps/linux-kde/build

# Package .deb, .rpm, and .AppImage:
./scripts/package_linux.sh gnome 0.1.0
./scripts/package_linux.sh kde 0.1.0
```

### Windows (WinUI 3)
```powershell
cargo build --release -p backup-worker
dotnet build apps/windows/UniversalPhotoBackup.csproj -c Release -p:Platform=x64
```

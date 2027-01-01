use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::BackupError;

/// Hidden metadata folder stored inside each device's backup directory.
pub const META_DIR_NAME: &str = ".uphotobackup";
/// Legacy metadata folder name automatically migrated to `.uphotobackup`.
pub const LEGACY_META_DIR_NAME: &str = ".iphone-backup";
pub const UDID_FILE_NAME: &str = "udid";
pub const INDEX_DB_NAME: &str = "index.db";

/// Returns true if `name` matches the current or legacy backup metadata folder name.
pub fn is_meta_dir_name(name: &str) -> bool {
    name == META_DIR_NAME || name == LEGACY_META_DIR_NAME
}

/// Ensures `backup_dir` is exclusively locked to `udid` via `.uphotobackup/udid`.
///
/// If a legacy `.iphone-backup/` folder exists and `.uphotobackup/` does not, it is
/// atomically renamed to `.uphotobackup/` in-place. Creates `.uphotobackup/` and writes
/// `udid` on first use. Returns an error if the folder already belongs to a different device UDID.
pub fn ensure_folder_lock(backup_dir: &Path, udid: &str) -> Result<PathBuf, BackupError> {
    let udid = udid.trim();
    if udid.is_empty() || udid.contains(['/', '\\', '\0']) {
        return Err(BackupError::InvalidUdid(udid.to_string()));
    }

    if !backup_dir.exists() {
        fs::create_dir_all(backup_dir)?;
    }

    let meta_dir = backup_dir.join(META_DIR_NAME);
    let legacy_dir = backup_dir.join(LEGACY_META_DIR_NAME);
    if legacy_dir.exists() {
        if !meta_dir.exists() {
            fs::rename(&legacy_dir, &meta_dir)?;
            hide_on_windows(&meta_dir);
            let moved_udid = meta_dir.join(UDID_FILE_NAME);
            if moved_udid.exists() {
                hide_on_windows(&moved_udid);
            }
        } else {
            eprintln!(
                "warning: both '{META_DIR_NAME}' and '{LEGACY_META_DIR_NAME}' exist in '{}'; using '{META_DIR_NAME}' and leaving '{LEGACY_META_DIR_NAME}' untouched",
                backup_dir.display()
            );
        }
    }

    if !meta_dir.exists() {
        fs::create_dir_all(&meta_dir)?;
        hide_on_windows(&meta_dir);
    }

    // Prevent macOS Spotlight (mds) from thrashing SQLite DBs and tmp_* staging files on external drives.
    let no_index = meta_dir.join(".metadata_never_index");
    if !no_index.exists() {
        let _ = fs::write(&no_index, b"");
    }

    let udid_path = meta_dir.join(UDID_FILE_NAME);
    if udid_path.exists() {
        let found = fs::read_to_string(&udid_path)?.trim().to_string();
        if found != udid {
            return Err(BackupError::FolderOwnedByOtherDevice {
                path: backup_dir.display().to_string(),
                expected: udid.to_string(),
                found,
            });
        }
    } else {
        // Use create_new so two processes cannot race to claim the same new folder.
        match OpenOptions::new().write(true).create_new(true).open(&udid_path) {
            Ok(mut file) => {
                file.write_all(udid.as_bytes())?;
                file.sync_all()?;
                hide_on_windows(&udid_path);
            }
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                let found = fs::read_to_string(&udid_path)?.trim().to_string();
                if found != udid {
                    return Err(BackupError::FolderOwnedByOtherDevice {
                        path: backup_dir.display().to_string(),
                        expected: udid.to_string(),
                        found,
                    });
                }
            }
            Err(err) => return Err(err.into()),
        }
    }

    Ok(meta_dir)
}

#[cfg(windows)]
fn hide_on_windows(path: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_HIDDEN, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
    };

    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    unsafe {
        let attrs = GetFileAttributesW(wide.as_ptr());
        if attrs != INVALID_FILE_ATTRIBUTES {
            SetFileAttributesW(wide.as_ptr(), attrs | FILE_ATTRIBUTE_HIDDEN);
        }
    }
}

#[cfg(not(windows))]
fn hide_on_windows(_path: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_lock_writes_udid_and_spotlight_sentinel() {
        let tmp = tempfile::tempdir().unwrap();
        let meta = ensure_folder_lock(tmp.path(), "UDID_EXT_1").unwrap();
        assert!(meta.join(UDID_FILE_NAME).exists());
        assert!(meta.join(".metadata_never_index").exists());
    }
}

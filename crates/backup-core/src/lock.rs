use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::BackupError;

/// Hidden metadata folder stored inside each iPhone's backup directory.
pub const META_DIR_NAME: &str = ".iphone-backup";
pub const UDID_FILE_NAME: &str = "udid";
pub const INDEX_DB_NAME: &str = "index.db";

/// Ensures `backup_dir` is exclusively locked to `udid` via `.iphone-backup/udid`.
///
/// Creates `.iphone-backup/` and writes `udid` on first use. Returns an error
/// if the folder already belongs to a different iPhone UDID.
pub fn ensure_folder_lock(backup_dir: &Path, udid: &str) -> Result<PathBuf, BackupError> {
    let udid = udid.trim();
    if udid.is_empty() || udid.contains(['/', '\\', '\0']) {
        return Err(BackupError::InvalidUdid(udid.to_string()));
    }

    if !backup_dir.exists() {
        fs::create_dir_all(backup_dir)?;
    }

    let meta_dir = backup_dir.join(META_DIR_NAME);
    if !meta_dir.exists() {
        fs::create_dir_all(&meta_dir)?;
        hide_on_windows(&meta_dir);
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

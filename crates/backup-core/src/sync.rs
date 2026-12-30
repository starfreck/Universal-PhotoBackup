use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::fs::File;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use crate::BackupError;
use crate::device::{MediaSource, RemoteMediaFile};
use crate::index::{BackedUpEntry, BackupIndex, KnownFile};
use crate::ipc::{FileStatus, MediaItemInfo, WorkerEvent};
use crate::lock::ensure_folder_lock;

const COPY_CHUNK_BYTES: usize = 1024 * 1024; // 1 MiB sequential chunks
const DB_COMMIT_BATCH_SIZE: usize = 50;

/// Controls which media types are included during scan and backup.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MediaFilter {
    pub include_videos: bool,
    pub include_aae: bool,
}

impl Default for MediaFilter {
    fn default() -> Self {
        Self {
            include_videos: true,
            include_aae: false,
        }
    }
}

/// Returns true if `file_name` matches the active `MediaFilter`.
pub fn is_supported_media(file_name: &str, filter: MediaFilter) -> bool {
    let Some(ext) = Path::new(file_name).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" | "heic" | "heif" | "png" | "dng" | "raw" | "gif" | "tiff" | "tif" => true,
        "mov" | "mp4" => filter.include_videos,
        "aae" => filter.include_aae,
        _ => false,
    }
}

/// Returns free bytes available on the filesystem containing `path`.
pub fn available_disk_bytes(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let check = if path.exists() {
            path
        } else {
            path.parent().filter(|p| p.exists())?
        };
        let c_path = CString::new(check.as_os_str().as_bytes()).ok()?;
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
        if rc == 0 {
            Some((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
        } else {
            None
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

        let check = if path.exists() {
            path
        } else {
            path.parent().filter(|p| p.exists())?
        };
        let wide: Vec<u16> = check.as_os_str().encode_wide().chain(Some(0)).collect();
        let mut free_avail: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut free_avail,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(free_avail)
    }
}

/// Formats `original` with an opt-in `YYYY-MM-DD_` capture date prefix in flat storage.
pub fn format_date_prefix(mtime_secs: i64, original: &str) -> String {
    if original.len() >= 11
        && original.as_bytes()[4] == b'-'
        && original.as_bytes()[7] == b'-'
        && original.as_bytes()[10] == b'_'
    {
        return original.to_string();
    }
    let days = mtime_secs.div_euclid(86_400);
    // Howard Hinnant civil-from-days algorithm (Gregorian calendar).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}_{original}")
}

/// Computes a non-colliding flat destination filename inside `backup_dir`.
pub fn resolve_dest_filename(
    backup_dir: &Path,
    desired_name: &str,
    blake3_hex: &str,
    mtime_secs: i64,
) -> String {
    if !backup_dir.join(desired_name).exists() {
        return desired_name.to_string();
    }

    let path = Path::new(desired_name);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(desired_name);
    let ext = path.extension().and_then(|e| e.to_str());
    let short_hash = &blake3_hex[..blake3_hex.len().min(8)];

    let mut attempt = 0u32;
    loop {
        let suffix = if attempt == 0 {
            format!("{mtime_secs}_{short_hash}")
        } else {
            format!("{mtime_secs}_{short_hash}_{attempt}")
        };
        let candidate = match ext {
            Some(e) => format!("{stem}_{suffix}.{e}"),
            None => format!("{stem}_{suffix}"),
        };
        if !backup_dir.join(&candidate).exists() {
            return candidate;
        }
        attempt += 1;
    }
}

/// Streams `reader` through a bounded 4 MiB pipeline into `.iphone-backup/`,
/// overlapping USB reads with BLAKE3 hashing and SSD writes, then atomically renames.
pub async fn atomic_copy_and_hash<R, F, H>(
    reader: &mut R,
    backup_dir: &Path,
    meta_dir: &Path,
    udid: &str,
    desired_name: &str,
    mtime_secs: i64,
    find_existing_by_hash: H,
    mut on_progress: F,
) -> Result<(String, String, u64), BackupError>
where
    R: AsyncRead + Unpin,
    F: FnMut(u64),
    H: FnOnce(&str) -> Option<String>,
{
    let short_udid: String = udid.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    let tmp_name = format!("tmp_{short_udid}_{desired_name}");
    let tmp_path = meta_dir.join(tmp_name);

    let result = async {
        let mut tmp_file = File::create(&tmp_path).await?;
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);

        let read_fut = async {
            loop {
                let mut chunk = vec![0u8; COPY_CHUNK_BYTES];
                let mut filled = 0usize;
                while filled < COPY_CHUNK_BYTES {
                    let n = reader.read(&mut chunk[filled..]).await?;
                    if n == 0 {
                        break;
                    }
                    filled += n;
                }
                if filled == 0 {
                    break;
                }
                chunk.truncate(filled);
                if tx.send(chunk).await.is_err() {
                    break;
                }
            }
            drop(tx);
            Ok::<_, BackupError>(())
        };

        let write_fut = async {
            let mut hasher = blake3::Hasher::new();
            let mut total_written = 0u64;
            while let Some(chunk) = rx.recv().await {
                hasher.update(&chunk);
                tmp_file.write_all(&chunk).await?;
                total_written += chunk.len() as u64;
                on_progress(total_written);
            }
            Ok::<_, BackupError>((hasher, total_written))
        };

        let (read_res, write_res) = tokio::join!(read_fut, write_fut);
        read_res?;
        let (hasher, total_written) = write_res?;

        let blake3_hex = hasher.finalize().to_hex().to_string();

        // Deduplicate: if identical content already exists in backup_dir, keep existing file.
        if let Some(existing_dest) = find_existing_by_hash(&blake3_hex)
            && backup_dir.join(&existing_dest).exists()
        {
            drop(tmp_file);
            let _ = tokio::fs::remove_file(&tmp_path).await;
            return Ok((existing_dest, blake3_hex, total_written));
        }

        tmp_file.sync_all().await?;
        let std_file = tmp_file.into_std().await;
        if mtime_secs > 0 {
            let captured = UNIX_EPOCH + std::time::Duration::from_secs(mtime_secs as u64);
            let _ = std_file.set_modified(captured);
        }
        drop(std_file);

        let dest_name = resolve_dest_filename(backup_dir, desired_name, &blake3_hex, mtime_secs);
        let dest_path = backup_dir.join(&dest_name);
        tokio::fs::rename(&tmp_path, &dest_path).await?;

        Ok::<_, BackupError>((dest_name, blake3_hex, total_written))
    }
    .await;

    if result.is_err() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
    }
    result
}

/// Checks whether a remote file is already backed up and present on disk.
fn is_already_backed_up(
    remote: &RemoteMediaFile,
    known: &HashMap<String, KnownFile>,
    backup_dir: &Path,
) -> Option<String> {
    let entry = known.get(&remote.remote_path)?;
    if entry.file_size == remote.size
        && entry.mtime_secs == remote.mtime_secs
        && backup_dir.join(&entry.dest_name).exists()
    {
        Some(entry.dest_name.clone())
    } else {
        None
    }
}

/// Scans `source` against `backup_dir`'s locked index and returns per-file status.
pub async fn scan_device<S: MediaSource + ?Sized>(
    source: &S,
    udid: &str,
    backup_dir: &Path,
    filter: MediaFilter,
) -> Result<(PathBuf, Vec<MediaItemInfo>), BackupError> {
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let mut index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;
    let dir_cache = index.load_dir_cache()?;

    let (remote_files, updated_dirs) = source.list_media_cached(filter, &known, &dir_cache).await?;
    index.upsert_dir_cache(&updated_dirs)?;
    let mut on_device = HashSet::with_capacity(remote_files.len());
    let mut items: Vec<MediaItemInfo> = remote_files
        .into_iter()
        .map(|rf| {
            on_device.insert(rf.remote_path.clone());
            let dest_name = is_already_backed_up(&rf, &known, backup_dir);
            let status = if dest_name.is_some() {
                FileStatus::BackedUp
            } else {
                FileStatus::Pending
            };
            MediaItemInfo {
                remote_path: rf.remote_path,
                file_name: rf.file_name,
                size: rf.size,
                mtime_secs: rf.mtime_secs,
                status,
                dest_name,
            }
        })
        .collect();

    // Include archived items: present in backup folder + index.db, but removed from iPhone.
    for (remote_path, entry) in &known {
        if !on_device.contains(remote_path) && backup_dir.join(&entry.dest_name).exists() {
            items.push(MediaItemInfo {
                remote_path: remote_path.clone(),
                file_name: entry.dest_name.clone(),
                size: entry.file_size,
                mtime_secs: entry.mtime_secs,
                status: FileStatus::Archived,
                dest_name: Some(entry.dest_name.clone()),
            });
        }
    }

    Ok((meta_dir, items))
}

/// Runs an incremental flat backup of all pending files from `source` to `backup_dir`.
pub async fn run_backup<S, E>(
    source: &S,
    udid: &str,
    backup_dir: &Path,
    filter: MediaFilter,
    cancel: Arc<AtomicBool>,
    emit: E,
) -> Result<(usize, usize, usize), BackupError>
where
    S: MediaSource + ?Sized,
    E: FnMut(WorkerEvent),
{
    run_backup_with_options(source, udid, backup_dir, filter, None, false, cancel, emit).await
}

/// Incremental flat backup with optional selective path filter and `YYYY-MM-DD_` prefix naming.
#[allow(clippy::too_many_arguments)]
pub async fn run_backup_with_options<S, E>(
    source: &S,
    udid: &str,
    backup_dir: &Path,
    filter: MediaFilter,
    only_remote_paths: Option<&HashSet<String>>,
    date_prefix: bool,
    cancel: Arc<AtomicBool>,
    mut emit: E,
) -> Result<(usize, usize, usize), BackupError>
where
    S: MediaSource + ?Sized,
    E: FnMut(WorkerEvent),
{
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let mut index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;
    let dir_cache = index.load_dir_cache()?;
    let (remote_files, updated_dirs) = source.list_media_cached(filter, &known, &dir_cache).await?;
    index.upsert_dir_cache(&updated_dirs)?;

    let free_space_bytes = available_disk_bytes(backup_dir);
    let mut scan_items = Vec::with_capacity(remote_files.len());
    let mut pending_files = 0usize;
    let mut backed_up_files = 0usize;
    let mut pending_bytes = 0u64;
    for rf in &remote_files {
        let dest = is_already_backed_up(rf, &known, backup_dir);
        let included = only_remote_paths.is_none_or(|set| set.contains(&rf.remote_path));
        let status = if dest.is_some() {
            backed_up_files += 1;
            FileStatus::BackedUp
        } else {
            pending_files += 1;
            if included {
                pending_bytes += rf.size;
            }
            FileStatus::Pending
        };
        scan_items.push(MediaItemInfo {
            remote_path: rf.remote_path.clone(),
            file_name: rf.file_name.clone(),
            size: rf.size,
            mtime_secs: rf.mtime_secs,
            status,
            dest_name: dest,
        });
    }
    emit(WorkerEvent::ScanComplete {
        udid: udid.to_string(),
        total_files: scan_items.len(),
        pending_files,
        backed_up_files,
        archived_files: 0,
        total_pending_bytes: pending_bytes,
        free_space_bytes,
        items: scan_items,
    });
    if let Some(free) = free_space_bytes
        && pending_bytes > free
    {
        return Err(BackupError::Device(format!(
            "insufficient free disk space: need {:.1} MB, {:.1} MB available",
            pending_bytes as f64 / (1024.0 * 1024.0),
            free as f64 / (1024.0 * 1024.0),
        )));
    }

    let mut copied_count = 0usize;
    let mut skipped_count = 0usize;
    let mut failed_count = 0usize;
    let mut pending_batch = Vec::with_capacity(DB_COMMIT_BATCH_SIZE);
    let mut known_hashes: HashMap<String, String> = known
        .values()
        .map(|k| (k.blake3_hex.clone(), k.dest_name.clone()))
        .collect();

    for rf in remote_files {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Some(only) = only_remote_paths
            && !only.contains(&rf.remote_path)
        {
            continue;
        }

        if is_already_backed_up(&rf, &known, backup_dir).is_some() {
            skipped_count += 1;
            continue;
        }

        let mut reader = match source.open_reader(&rf.remote_path).await {
            Ok(r) => r,
            Err(err) => {
                failed_count += 1;
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: format!("failed to open {}: {err}", rf.remote_path),
                });
                continue;
            }
        };

        let remote_path_clone = rf.remote_path.clone();
        let desired_name = if date_prefix {
            format_date_prefix(rf.mtime_secs, &rf.file_name)
        } else {
            rf.file_name.clone()
        };
        let total_bytes = rf.size;
        let udid_str = udid.to_string();

        let copy_res = atomic_copy_and_hash(
            &mut reader,
            backup_dir,
            &meta_dir,
            udid,
            &desired_name,
            rf.mtime_secs,
            |hash| {
                known_hashes
                    .get(hash)
                    .cloned()
                    .or_else(|| index.find_by_hash(hash).ok().flatten())
            },
            |bytes_written| {
                emit(WorkerEvent::FileProgress {
                    udid: udid_str.clone(),
                    remote_path: remote_path_clone.clone(),
                    dest_name: desired_name.clone(),
                    bytes_written,
                    total_bytes,
                });
            },
        )
        .await;

        match copy_res {
            Ok((dest_name, blake3_hex, actual_size)) => {
                known_hashes.insert(blake3_hex.clone(), dest_name.clone());
                copied_count += 1;
                let now_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);

                emit(WorkerEvent::FileCompleted {
                    udid: udid.to_string(),
                    remote_path: rf.remote_path.clone(),
                    dest_name: dest_name.clone(),
                    blake3_hex: blake3_hex.clone(),
                });

                pending_batch.push(BackedUpEntry {
                    remote_path: rf.remote_path,
                    file_size: actual_size,
                    mtime_secs: rf.mtime_secs,
                    blake3_hex,
                    dest_name,
                    backed_up_at: now_secs,
                });

                if pending_batch.len() >= DB_COMMIT_BATCH_SIZE {
                    index.insert_batch(&pending_batch)?;
                    pending_batch.clear();
                }
            }
            Err(err) => {
                failed_count += 1;
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: format!("failed to copy {}: {err}", rf.remote_path),
                });
            }
        }
    }

    if !pending_batch.is_empty() {
        index.insert_batch(&pending_batch)?;
    }

    Ok((copied_count, skipped_count, failed_count))
}

/// Re-hashes all backed-up files in `backup_dir` against `index.db` in parallel using BLAKE3.
/// Missing or corrupted entries are removed from the index so the next scan marks them Pending.
/// When `prune_orphan_aae_files` is true, `.AAE` sidecars with no matching media stem are deleted.
pub async fn verify_backup(
    udid: &str,
    backup_dir: &Path,
    prune_orphan_aae_files: bool,
    cancel: Arc<AtomicBool>,
) -> Result<(usize, usize, usize, usize), BackupError> {
    verify_backup_with_progress(udid, backup_dir, prune_orphan_aae_files, cancel, |_| {}).await
}

/// Same as `verify_backup`, emitting `WorkerEvent::FileProgress` as files finish hashing.
pub async fn verify_backup_with_progress<E>(
    udid: &str,
    backup_dir: &Path,
    prune_orphan_aae_files: bool,
    cancel: Arc<AtomicBool>,
    mut emit: E,
) -> Result<(usize, usize, usize, usize), BackupError>
where
    E: FnMut(WorkerEvent),
{
    use rayon::prelude::*;

    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let mut index = BackupIndex::open(&meta_dir)?;
    let entries: Vec<(String, crate::index::KnownFile)> = index.load_known_map()?.into_iter().collect();
    let total_files = entries.len() as u64;

    let backup_owned = backup_dir.to_path_buf();
    let cancel_worker = Arc::clone(&cancel);
    let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel::<(String, String)>();

    let hash_task = tokio::task::spawn_blocking(move || {
        enum VerifyOutcome {
            Verified,
            Missing(String),
            Corrupted(String),
        }

        let outcomes: Vec<VerifyOutcome> = entries
            .into_par_iter()
            .filter_map(|(remote_path, entry)| {
                if cancel_worker.load(Ordering::Relaxed) {
                    return None;
                }
                let disk_path = backup_owned.join(&entry.dest_name);
                let _ = prog_tx.send((remote_path.clone(), entry.dest_name.clone()));

                let Ok(mut file) = std::fs::File::open(&disk_path) else {
                    return Some(VerifyOutcome::Missing(remote_path));
                };
                let mut hasher = blake3::Hasher::new();
                if hasher.update_reader(&mut file).is_err() {
                    return Some(VerifyOutcome::Missing(remote_path));
                }
                if hasher.finalize().to_hex().to_string() == entry.blake3_hex {
                    Some(VerifyOutcome::Verified)
                } else {
                    Some(VerifyOutcome::Corrupted(remote_path))
                }
            })
            .collect();

        let mut verified_count = 0usize;
        let mut missing_count = 0usize;
        let mut corrupted_count = 0usize;
        let mut invalid_paths = Vec::new();
        for o in outcomes {
            match o {
                VerifyOutcome::Verified => verified_count += 1,
                VerifyOutcome::Missing(p) => {
                    missing_count += 1;
                    invalid_paths.push(p);
                }
                VerifyOutcome::Corrupted(p) => {
                    corrupted_count += 1;
                    invalid_paths.push(p);
                }
            }
        }
        (verified_count, missing_count, corrupted_count, invalid_paths)
    });

    let mut done = 0u64;
    while let Some((remote_path, dest_name)) = prog_rx.recv().await {
        done += 1;
        if done % 8 == 0 || done == total_files {
            emit(WorkerEvent::FileProgress {
                udid: udid.to_string(),
                remote_path,
                dest_name,
                bytes_written: done,
                total_bytes: total_files.max(1),
            });
        }
    }

    let (verified_count, missing_count, corrupted_count, invalid_paths) =
        hash_task.await.map_err(|e| BackupError::Device(e.to_string()))?;

    index.remove_paths(&invalid_paths)?;
    let orphan_aae_removed = if prune_orphan_aae_files && !cancel.load(Ordering::Relaxed) {
        prune_orphan_aae(backup_dir, &mut index)?
    } else {
        0
    };

    Ok((
        verified_count,
        missing_count,
        corrupted_count,
        orphan_aae_removed,
    ))
}

/// Normalizes a media or sidecar stem so `.AAE` matching survives `YYYY-MM-DD_`
/// date prefixes, collision suffixes (`_<mtime>_<hash>[_<n>]`), and iOS `IMG_E`/`IMG_O` pairs.
fn canonical_media_stem(stem: &str) -> String {
    let mut s = stem.to_ascii_lowercase();

    // Strip leading YYYY-MM-DD_ prefix if present.
    let bytes = s.as_bytes();
    if bytes.len() > 11
        && bytes[0..4].iter().all(|b| b.is_ascii_digit())
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(|b| b.is_ascii_digit())
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(|b| b.is_ascii_digit())
        && bytes[10] == b'_'
    {
        s = s[11..].to_string();
    }

    // Strip optional trailing collision suffix: _<digits>_<8 hex>[_<digits>].
    let parts: Vec<&str> = s.rsplitn(4, '_').collect();
    let trimmed = if parts.len() == 4
        && !parts[0].is_empty()
        && parts[0].bytes().all(|b| b.is_ascii_digit())
        && parts[1].len() == 8
        && parts[1].bytes().all(|b| b.is_ascii_hexdigit())
        && !parts[2].is_empty()
        && parts[2].bytes().all(|b| b.is_ascii_digit())
    {
        parts[3].to_string()
    } else if parts.len() >= 3
        && parts[0].len() == 8
        && parts[0].bytes().all(|b| b.is_ascii_hexdigit())
        && !parts[1].is_empty()
        && parts[1].bytes().all(|b| b.is_ascii_digit())
    {
        s.rsplitn(3, '_').nth(2).unwrap_or(&s).to_string()
    } else {
        s
    };

    // Map iOS edited/original prefixes (IMG_E1234 / IMG_O1234 -> img_1234).
    if let Some(rest) = trimmed
        .strip_prefix("img_e")
        .or_else(|| trimmed.strip_prefix("img_o"))
        && rest.bytes().all(|b| b.is_ascii_digit())
        && !rest.is_empty()
    {
        format!("img_{rest}")
    } else {
        trimmed
    }
}

/// Removes `.AAE` sidecar files in `backup_dir` that no longer have a matching media file stem.
pub fn prune_orphan_aae(backup_dir: &Path, index: &mut BackupIndex) -> Result<usize, BackupError> {
    let mut media_stems = HashSet::new();
    let mut aae_files = Vec::new();

    for entry in std::fs::read_dir(backup_dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let canonical = canonical_media_stem(stem);
        if ext.eq_ignore_ascii_case("aae") {
            aae_files.push((path.clone(), canonical));
        } else {
            media_stems.insert(canonical);
        }
    }

    let orphan_names: HashSet<String> = aae_files
        .into_iter()
        .filter(|(_, stem)| !media_stems.contains(stem))
        .filter_map(|(path, _)| {
            let name = path.file_name()?.to_string_lossy().to_string();
            std::fs::remove_file(&path).ok().map(|_| name)
        })
        .collect();

    if orphan_names.is_empty() {
        return Ok(0);
    }

    let known = index.load_known_map()?;
    let to_remove: Vec<String> = known
        .into_iter()
        .filter(|(_, k)| orphan_names.contains(&k.dest_name))
        .map(|(rp, _)| rp)
        .collect();
    index.remove_paths(&to_remove)?;

    Ok(orphan_names.len())
}

/// Deletes `dest_name` from `backup_dir` and unindexes `remote_path`.
/// If `remove_orphan_aae` is true, also removes any orphaned `.AAE` sidecars.
pub fn delete_photo_from_disk(
    udid: &str,
    backup_dir: &Path,
    remote_path: &str,
    dest_name: &str,
    remove_orphan_aae: bool,
) -> Result<usize, BackupError> {
    let valid_single_name = Path::new(dest_name)
        .file_name()
        .is_some_and(|n| n == std::ffi::OsStr::new(dest_name));
    if !valid_single_name || dest_name.is_empty() {
        return Err(BackupError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("invalid backup filename: {dest_name}"),
        )));
    }
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let mut index = BackupIndex::open(&meta_dir)?;

    let target = backup_dir.join(dest_name);
    if target.exists() {
        std::fs::remove_file(&target)?;
    }
    index.remove_paths(&[remote_path.to_string()])?;

    if remove_orphan_aae {
        prune_orphan_aae(backup_dir, &mut index)
    } else {
        Ok(0)
    }
}

/// Imports manually backed-up photos from `source_dir` flat into `backup_dir`.
///
/// Deduplicates by BLAKE3 hash against `index.db` by default, resolves filename
/// collisions, and indexes imported files so future iPhone backups skip duplicates.
pub async fn import_existing_backup<E>(
    udid: &str,
    backup_dir: &Path,
    source_dir: &Path,
    filter: MediaFilter,
    cancel: Arc<AtomicBool>,
    emit: E,
) -> Result<(usize, usize, usize), BackupError>
where
    E: FnMut(WorkerEvent),
{
    import_existing_backup_with_options(udid, backup_dir, source_dir, filter, false, cancel, emit)
        .await
}

/// Imports manually backed-up photos with optional `YYYY-MM-DD_` flat filename prefix.
pub async fn import_existing_backup_with_options<E>(
    udid: &str,
    backup_dir: &Path,
    source_dir: &Path,
    filter: MediaFilter,
    date_prefix: bool,
    cancel: Arc<AtomicBool>,
    mut emit: E,
) -> Result<(usize, usize, usize), BackupError>
where
    E: FnMut(WorkerEvent),
{
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    if source_dir == backup_dir {
        return Ok((0, 0, 0));
    }
    let mut index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;

    let mut known_hashes: HashMap<String, String> = known
        .values()
        .map(|k| (k.blake3_hex.clone(), k.dest_name.clone()))
        .collect();

    let mut imported_count = 0usize;
    let mut deduped_count = 0usize;
    let mut failed_count = 0usize;
    let mut pending_batch = Vec::with_capacity(DB_COMMIT_BATCH_SIZE);

    // Direct .zip file import.
    if source_dir.is_file() {
        let is_zip = source_dir
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        if !is_zip {
            return Ok((0, 0, 0));
        }
        import_zip_archive(
            source_dir,
            udid,
            backup_dir,
            &meta_dir,
            filter,
            date_prefix,
            &cancel,
            &mut index,
            &mut known_hashes,
            &mut pending_batch,
            &mut imported_count,
            &mut deduped_count,
            &mut failed_count,
            &mut emit,
        )?;
        if !pending_batch.is_empty() {
            index.insert_batch(&pending_batch)?;
        }
        return Ok((imported_count, deduped_count, failed_count));
    }

    let mut zip_paths = Vec::new();
    collect_zip_paths(source_dir, &mut zip_paths);
    zip_paths.sort();

    let source = crate::device::LocalMockSource::new(source_dir);
    let files: Vec<RemoteMediaFile> = source
        .list_media(filter)
        .await?
        .into_iter()
        .filter(|rf| !rf.remote_path.split('/').any(|seg| seg == ".iphone-backup"))
        .collect();

    // Parallel BLAKE3 pre-hash in-place so duplicates skip temp copies altogether.
    let src_root = source_dir.to_path_buf();
    let hashed_files: Vec<(RemoteMediaFile, Result<String, std::io::Error>)> =
        tokio::task::spawn_blocking(move || {
            use rayon::prelude::*;
            files
                .into_par_iter()
                .map(|rf| {
                    let full = src_root.join(rf.remote_path.trim_start_matches('/'));
                    let hash_res = std::fs::File::open(&full).and_then(|mut f| {
                        let mut hasher = blake3::Hasher::new();
                        hasher.update_reader(&mut f)?;
                        Ok(hasher.finalize().to_hex().to_string())
                    });
                    (rf, hash_res)
                })
                .collect()
        })
        .await
        .map_err(|e| BackupError::Device(e.to_string()))?;

    for (rf, hash_res) in hashed_files {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let remote_key = format!("imported://{}", rf.remote_path.trim_start_matches('/'));
        let blake3_hex = match hash_res {
            Ok(h) => h,
            Err(err) => {
                failed_count += 1;
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: format!("failed to read {}: {err}", rf.remote_path),
                });
                continue;
            }
        };

        let existing = known_hashes
            .get(&blake3_hex)
            .cloned()
            .or_else(|| index.find_by_hash(&blake3_hex).ok().flatten());
        if let Some(existing_dest) = existing
            && backup_dir.join(&existing_dest).exists()
        {
            deduped_count += 1;
            continue;
        }

        let mut reader = match source.open_reader(&rf.remote_path).await {
            Ok(r) => r,
            Err(err) => {
                failed_count += 1;
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: format!("failed to open {}: {err}", rf.remote_path),
                });
                continue;
            }
        };

        let desired_name = if date_prefix {
            format_date_prefix(rf.mtime_secs, &rf.file_name)
        } else {
            rf.file_name.clone()
        };
        let udid_str = udid.to_string();
        let total_bytes = rf.size;

        let copy_res = atomic_copy_and_hash(
            &mut reader,
            backup_dir,
            &meta_dir,
            udid,
            &desired_name,
            rf.mtime_secs,
            |hash| {
                known_hashes
                    .get(hash)
                    .cloned()
                    .or_else(|| index.find_by_hash(hash).ok().flatten())
            },
            |bytes_written| {
                emit(WorkerEvent::FileProgress {
                    udid: udid_str.clone(),
                    remote_path: remote_key.clone(),
                    dest_name: desired_name.clone(),
                    bytes_written,
                    total_bytes,
                });
            },
        )
        .await;

        match copy_res {
            Ok((dest_name, blake3_hex, actual_size)) => {
                imported_count += 1;
                known_hashes.insert(blake3_hex.clone(), dest_name.clone());
                let now_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);

                pending_batch.push(BackedUpEntry {
                    remote_path: remote_key,
                    file_size: actual_size,
                    mtime_secs: rf.mtime_secs,
                    blake3_hex,
                    dest_name,
                    backed_up_at: now_secs,
                });

                if pending_batch.len() >= DB_COMMIT_BATCH_SIZE {
                    index.insert_batch(&pending_batch)?;
                    pending_batch.clear();
                }
            }
            Err(err) => {
                failed_count += 1;
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: format!("failed to import {}: {err}", rf.remote_path),
                });
            }
        }
    }

    for zip_path in zip_paths {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Err(err) = import_zip_archive(
            &zip_path,
            udid,
            backup_dir,
            &meta_dir,
            filter,
            date_prefix,
            &cancel,
            &mut index,
            &mut known_hashes,
            &mut pending_batch,
            &mut imported_count,
            &mut deduped_count,
            &mut failed_count,
            &mut emit,
        ) {
            failed_count += 1;
            emit(WorkerEvent::Error {
                udid: udid.to_string(),
                message: format!("failed to import zip {}: {err}", zip_path.display()),
            });
        }
    }

    if !pending_batch.is_empty() {
        index.insert_batch(&pending_batch)?;
    }

    Ok((imported_count, deduped_count, failed_count))
}

fn collect_zip_paths(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name == ".iphone-backup" {
            continue;
        }
        if path.is_dir() {
            collect_zip_paths(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
        {
            out.push(path);
        }
    }
}

fn civil_to_unix_secs(year: i64, month: u8, day: u8, hour: u8, min: u8, sec: u8) -> i64 {
    // Howard Hinnant's days_from_civil (UTC).
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = month as i64;
    let d = day as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days * 86_400 + hour as i64 * 3_600 + min as i64 * 60 + sec as i64
}

#[allow(clippy::too_many_arguments)]
fn import_zip_archive<E>(
    zip_path: &Path,
    udid: &str,
    backup_dir: &Path,
    meta_dir: &Path,
    filter: MediaFilter,
    date_prefix: bool,
    cancel: &AtomicBool,
    index: &mut BackupIndex,
    known_hashes: &mut HashMap<String, String>,
    pending_batch: &mut Vec<BackedUpEntry>,
    imported_count: &mut usize,
    deduped_count: &mut usize,
    failed_count: &mut usize,
    emit: &mut E,
) -> Result<(), BackupError>
where
    E: FnMut(WorkerEvent),
{
    use std::io::{Read, Write};

    let file = std::fs::File::open(zip_path)?;
    let mut archive = zip::ZipArchive::new(file)
        .map_err(|e| BackupError::Device(format!("invalid zip archive: {e}")))?;
    let zip_label = zip_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "archive.zip".to_string());
    let short_udid: String = udid
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(8)
        .collect();

    for i in 0..archive.len() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut entry = match archive.by_index(i) {
            Ok(e) => e,
            Err(err) => {
                *failed_count += 1;
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: format!("failed to read entry {i} in {zip_label}: {err}"),
                });
                continue;
            }
        };
        if entry.is_dir() {
            continue;
        }
        let entry_name = entry.name().replace('\\', "/");
        if entry_name
            .split('/')
            .any(|seg| seg == "__MACOSX" || seg == ".iphone-backup" || seg == "..")
        {
            continue;
        }
        let Some(base_name) = Path::new(&entry_name).file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_supported_media(base_name, filter) {
            continue;
        }

        let mtime_secs = entry
            .last_modified()
            .map(|dt| {
                civil_to_unix_secs(
                    dt.year() as i64,
                    dt.month(),
                    dt.day(),
                    dt.hour(),
                    dt.minute(),
                    dt.second(),
                )
            })
            .filter(|t| *t > 0)
            .unwrap_or(0);
        let desired_name = if date_prefix {
            format_date_prefix(mtime_secs, base_name)
        } else {
            base_name.to_string()
        };
        let remote_key = format!("imported-zip://{zip_label}!/{entry_name}");
        let total_bytes = entry.size();
        let tmp_path = meta_dir.join(format!("tmp_{short_udid}_zip_{i}_{desired_name}"));

        let stream_res: Result<(String, u64), std::io::Error> = (|| {
            let mut tmp_file = std::fs::File::create(&tmp_path)?;
            let mut hasher = blake3::Hasher::new();
            let mut buf = vec![0u8; COPY_CHUNK_BYTES];
            let mut written = 0u64;
            loop {
                let n = entry.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                hasher.update(&buf[..n]);
                tmp_file.write_all(&buf[..n])?;
                written += n as u64;
                emit(WorkerEvent::FileProgress {
                    udid: udid.to_string(),
                    remote_path: remote_key.clone(),
                    dest_name: desired_name.clone(),
                    bytes_written: written,
                    total_bytes,
                });
            }
            tmp_file.sync_all()?;
            if mtime_secs > 0 {
                let captured = UNIX_EPOCH + std::time::Duration::from_secs(mtime_secs as u64);
                let _ = tmp_file.set_modified(captured);
            }
            Ok((hasher.finalize().to_hex().to_string(), written))
        })();

        let (blake3_hex, actual_size) = match stream_res {
            Ok(pair) => pair,
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                *failed_count += 1;
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: format!("failed to extract {entry_name} from {zip_label}: {err}"),
                });
                continue;
            }
        };

        let existing = known_hashes
            .get(&blake3_hex)
            .cloned()
            .or_else(|| index.find_by_hash(&blake3_hex).ok().flatten());
        if let Some(existing_dest) = existing
            && backup_dir.join(&existing_dest).exists()
        {
            let _ = std::fs::remove_file(&tmp_path);
            *deduped_count += 1;
            continue;
        }

        let dest_name = resolve_dest_filename(backup_dir, &desired_name, &blake3_hex, mtime_secs);
        let dest_path = backup_dir.join(&dest_name);
        if let Err(err) = std::fs::rename(&tmp_path, &dest_path) {
            let _ = std::fs::remove_file(&tmp_path);
            *failed_count += 1;
            emit(WorkerEvent::Error {
                udid: udid.to_string(),
                message: format!("failed to move {entry_name} from {zip_label}: {err}"),
            });
            continue;
        }

        *imported_count += 1;
        known_hashes.insert(blake3_hex.clone(), dest_name.clone());
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        pending_batch.push(BackedUpEntry {
            remote_path: remote_key,
            file_size: actual_size,
            mtime_secs,
            blake3_hex,
            dest_name,
            backed_up_at: now_secs,
        });

        if pending_batch.len() >= DB_COMMIT_BATCH_SIZE {
            index.insert_batch(pending_batch)?;
            pending_batch.clear();
        }
    }

    Ok(())
}

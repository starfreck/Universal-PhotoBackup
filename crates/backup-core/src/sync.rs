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
        "jpg" | "jpeg" | "heic" | "heif" | "png" | "webp" | "dng" | "raw" | "gif" | "tiff"
        | "tif" => true,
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

fn civil_from_unix_secs(mtime_secs: i64) -> (i64, u8, u8) {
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
    (y, m as u8, d as u8)
}

fn current_utc_year() -> i64 {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    civil_from_unix_secs(secs).0
}

fn is_plausible_capture_year(year: i64) -> bool {
    let max_year = current_utc_year().max(2026) + 1;
    year >= 2000 && year <= max_year
}

/// Uses metadata capture date when plausible (`2000..=current+1`); otherwise falls back
/// to `fallback_ts` if plausible, or current import time.
pub fn resolve_effective_mtime(meta_ts: Option<i64>, fallback_ts: i64) -> i64 {
    if let Some(ts) = meta_ts
        && ts > 0
        && is_plausible_capture_year(civil_from_unix_secs(ts).0)
    {
        return ts;
    }
    if fallback_ts > 0 && is_plausible_capture_year(civil_from_unix_secs(fallback_ts).0) {
        return fallback_ts;
    }
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(fallback_ts)
}

/// Strips one or more leading `YYYY-MM-DD_` date prefixes from a filename.
pub fn strip_date_prefixes(original: &str) -> &str {
    let mut s = original;
    loop {
        let b = s.as_bytes();
        if b.len() >= 11
            && b[0..4].iter().all(|c| c.is_ascii_digit())
            && b[4] == b'-'
            && b[5..7].iter().all(|c| c.is_ascii_digit())
            && b[7] == b'-'
            && b[8..10].iter().all(|c| c.is_ascii_digit())
            && b[10] == b'_'
        {
            s = &s[11..];
        } else {
            break;
        }
    }
    s
}

/// Formats `original` with a `YYYY-MM-DD_` capture date prefix (stripping any stale prefix first).
pub fn format_date_prefix(mtime_secs: i64, original: &str) -> String {
    let clean = strip_date_prefixes(original);
    let (y, m, d) = civil_from_unix_secs(mtime_secs);
    format!("{y:04}-{m:02}-{d:02}_{clean}")
}

/// Formats desired relative destination path (`file` or `YYYY/MM/file`, plus optional date prefix).
pub fn format_dest_rel_path(
    mtime_secs: i64,
    original: &str,
    date_prefix: bool,
    organize_by_month: bool,
) -> String {
    let base = if date_prefix {
        format_date_prefix(mtime_secs, original)
    } else {
        original.to_string()
    };
    if organize_by_month && mtime_secs > 0 {
        let (y, m, _) = civil_from_unix_secs(mtime_secs);
        format!("{y:04}/{m:02}/{base}")
    } else {
        base
    }
}

/// Appends a timestamped log line into `.iphone-backup/backup.log` (rotates above 5 MiB).
pub fn append_backup_log(meta_dir: &Path, line: &str) {
    use std::io::Write;
    let log_path = meta_dir.join("backup.log");
    if let Ok(meta) = std::fs::metadata(&log_path)
        && meta.len() > 5 * 1024 * 1024
    {
        let _ = std::fs::rename(&log_path, meta_dir.join("backup.log.1"));
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
    {
        let _ = writeln!(f, "[{ts}] {line}");
    }
}

/// Computes a non-colliding relative destination path inside `backup_dir` (POSIX forward slashes).
pub fn resolve_dest_filename(
    backup_dir: &Path,
    desired_name: &str,
    blake3_hex: &str,
    mtime_secs: i64,
) -> String {
    let normalized = desired_name.replace('\\', "/");
    if !backup_dir.join(&normalized).exists() {
        return normalized;
    }

    let path = Path::new(&normalized);
    let parent_prefix = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| format!("{}/", p.to_string_lossy().replace('\\', "/")))
        .unwrap_or_default();
    let base_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(&normalized);
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(base_name);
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
            Some(e) => format!("{parent_prefix}{stem}_{suffix}.{e}"),
            None => format!("{parent_prefix}{stem}_{suffix}"),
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
    on_progress: F,
) -> Result<(String, String, u64), BackupError>
where
    R: AsyncRead + Unpin,
    F: FnMut(u64),
    H: FnOnce(&str) -> Option<String>,
{
    let never_cancel = AtomicBool::new(false);
    let (dest, hex, written, _) = atomic_copy_and_hash_with_dedup(
        reader,
        backup_dir,
        meta_dir,
        udid,
        desired_name,
        mtime_secs,
        &never_cancel,
        find_existing_by_hash,
        on_progress,
    )
    .await?;
    Ok((dest, hex, written))
}

#[allow(clippy::too_many_arguments)]
async fn atomic_copy_and_hash_with_dedup<R, F, H>(
    reader: &mut R,
    backup_dir: &Path,
    meta_dir: &Path,
    udid: &str,
    desired_name: &str,
    mtime_secs: i64,
    cancel: &AtomicBool,
    find_existing_by_hash: H,
    mut on_progress: F,
) -> Result<(String, String, u64, bool), BackupError>
where
    R: AsyncRead + Unpin,
    F: FnMut(u64),
    H: FnOnce(&str) -> Option<String>,
{
    let short_udid: String = udid.chars().filter(|c| c.is_ascii_alphanumeric()).take(8).collect();
    let flat_tmp_leaf = Path::new(desired_name)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tmpfile");
    let tmp_name = format!("tmp_{short_udid}_{flat_tmp_leaf}");
    let tmp_path = meta_dir.join(tmp_name);

    let result = async {
        let mut tmp_file = File::create(&tmp_path).await?;
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(4);

        let read_fut = async {
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(BackupError::Device("cancelled".into()));
                }
                let mut chunk = vec![0u8; COPY_CHUNK_BYTES];
                let mut filled = 0usize;
                while filled < COPY_CHUNK_BYTES {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(BackupError::Device("cancelled".into()));
                    }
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
            return Ok((existing_dest, blake3_hex, total_written, true));
        }

        tmp_file.flush().await?;
        let std_file = tmp_file.into_std().await;
        if mtime_secs > 0 {
            let captured = UNIX_EPOCH + std::time::Duration::from_secs(mtime_secs as u64);
            let _ = std_file.set_modified(captured);
        }
        drop(std_file);

        let dest_name = resolve_dest_filename(backup_dir, desired_name, &blake3_hex, mtime_secs);
        let dest_path = backup_dir.join(&dest_name);
        if let Some(parent) = dest_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::rename(&tmp_path, &dest_path).await?;

        Ok::<_, BackupError>((dest_name, blake3_hex, total_written, false))
    }
    .await;

    if result.is_err() {
        let _ = tokio::fs::remove_file(&tmp_path).await;
    }
    result
}

/// Checks whether a remote file is already backed up and present in the pre-scanned directory set.
fn is_already_backed_up(
    remote: &RemoteMediaFile,
    known: &HashMap<String, KnownFile>,
    existing_files: &HashSet<String>,
) -> Option<String> {
    let entry = known.get(&remote.remote_path)?;
    if entry.file_size == remote.size
        && entry.mtime_secs == remote.mtime_secs
        && existing_files.contains(&entry.dest_name.replace('\\', "/"))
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

    let bdir_clone = backup_dir.to_path_buf();
    let existing_fut = tokio::task::spawn_blocking(move || collect_existing_rel_paths(&bdir_clone));
    let (media_res, existing_res) =
        tokio::join!(source.list_media_cached(filter, &known, &dir_cache), existing_fut);
    let (remote_files, updated_dirs) = media_res?;
    let existing_files = existing_res.unwrap_or_default();

    index.upsert_dir_cache(&updated_dirs)?;
    let loc_map = index.load_locations_by_hash().unwrap_or_default();
    let mut on_device = HashSet::with_capacity(remote_files.len());
    let mut items: Vec<MediaItemInfo> = remote_files
        .into_iter()
        .map(|rf| {
            on_device.insert(rf.remote_path.clone());
            let dest_name = is_already_backed_up(&rf, &known, &existing_files);
            let status = if dest_name.is_some() {
                FileStatus::BackedUp
            } else {
                FileStatus::Pending
            };
            let location = known
                .get(&rf.remote_path)
                .and_then(|k| loc_map.get(&k.blake3_hex))
                .cloned();
            MediaItemInfo {
                remote_path: rf.remote_path,
                file_name: rf.file_name,
                size: rf.size,
                mtime_secs: rf.mtime_secs,
                status,
                dest_name,
                is_live_photo: false,
                live_video_path: None,
                is_screenshot: false,
                year_month: None,
                location,
            }
        })
        .collect();

    // Include archived items: present in backup folder + index.db, but removed from iPhone.
    for (remote_path, entry) in &known {
        if !on_device.contains(remote_path)
            && existing_files.contains(&entry.dest_name.replace('\\', "/"))
        {
            let location = loc_map.get(&entry.blake3_hex).cloned();
            items.push(MediaItemInfo {
                remote_path: remote_path.clone(),
                file_name: entry.dest_name.clone(),
                size: entry.file_size,
                mtime_secs: entry.mtime_secs,
                status: FileStatus::Archived,
                dest_name: Some(entry.dest_name.clone()),
                is_live_photo: false,
                live_video_path: None,
                is_screenshot: false,
                year_month: None,
                location,
            });
        }
    }

    annotate_media_metadata(&mut items);
    Ok((meta_dir, items))
}

/// Scans an already-locked backup folder offline (when no physical device is connected)
/// using `.uphotobackup/index.db` and a single-pass directory walk.
pub fn scan_offline_folder(
    udid: &str,
    backup_dir: &Path,
    filter: MediaFilter,
) -> Result<(PathBuf, Vec<MediaItemInfo>), BackupError> {
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;
    let loc_map = index.load_locations_by_hash().unwrap_or_default();
    let existing_files = collect_existing_rel_paths(backup_dir);
    let mut items = Vec::with_capacity(known.len());

    for (remote_path, entry) in known {
        if !is_supported_media(&entry.dest_name, filter) {
            continue;
        }
        if !existing_files.contains(&entry.dest_name.replace('\\', "/")) {
            continue;
        }
        let leaf = Path::new(&entry.dest_name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&entry.dest_name)
            .to_string();
        let location = loc_map.get(&entry.blake3_hex).cloned();
        items.push(MediaItemInfo {
            remote_path,
            file_name: leaf,
            size: entry.file_size,
            mtime_secs: entry.mtime_secs,
            status: FileStatus::Archived,
            dest_name: Some(entry.dest_name),
            is_live_photo: false,
            live_video_path: None,
            is_screenshot: false,
            year_month: None,
            location,
        });
    }

    items.sort_by(|a, b| a.file_name.cmp(&b.file_name));
    annotate_media_metadata(&mut items);
    Ok((meta_dir, items))
}

/// Incrementally parses EXIF GPS headers on un-scanned backed-up photos and maps them to nearest offline city.
pub fn index_backup_places(udid: &str, backup_dir: &Path) -> Result<Vec<(String, usize)>, BackupError> {
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let mut index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;
    let scanned = index.scanned_location_hashes().unwrap_or_default();
    let mut seen = HashSet::new();
    let mut batch: Vec<(String, f64, f64, String, String)> = Vec::new();

    for entry in known.values() {
        if scanned.contains(&entry.blake3_hex) || !seen.insert(entry.blake3_hex.clone()) {
            continue;
        }
        let lower = entry.dest_name.to_ascii_lowercase();
        let is_media = lower.ends_with(".jpg")
            || lower.ends_with(".jpeg")
            || lower.ends_with(".heic")
            || lower.ends_with(".heif")
            || lower.ends_with(".tiff")
            || lower.ends_with(".tif")
            || lower.ends_with(".webp")
            || lower.ends_with(".mov")
            || lower.ends_with(".mp4")
            || lower.ends_with(".m4v")
            || lower.ends_with(".3gp");
        if !is_media {
            continue;
        }
        let full = backup_dir.join(&entry.dest_name);
        if let Some((lat, lon)) = crate::geo::parse_exif_gps_from_path(&full) {
            if let Some((city, country)) = crate::geo::nearest_city(lat, lon) {
                batch.push((entry.blake3_hex.clone(), lat, lon, city.to_string(), country.to_string()));
            } else {
                batch.push((entry.blake3_hex.clone(), lat, lon, String::new(), String::new()));
            }
        } else {
            batch.push((entry.blake3_hex.clone(), 0.0, 0.0, String::new(), String::new()));
        }
        if batch.len() >= 250 {
            let _ = index.upsert_locations_batch(&batch);
            batch.clear();
        }
    }
    if !batch.is_empty() {
        index.upsert_locations_batch(&batch)?;
    }
    index.list_places()
}

/// Annotates Live Photo pairs (`IMG_1234.HEIC` + sibling `.MOV`), screenshot heuristic, and `YYYY-MM`.
pub fn annotate_media_metadata(items: &mut [MediaItemInfo]) {
    let mut mov_by_stem: HashMap<String, String> = HashMap::new();
    for it in items.iter() {
        let lower = it.file_name.to_ascii_lowercase();
        if lower.ends_with(".mov") {
            let key = live_pair_key(&it.remote_path);
            mov_by_stem.entry(key).or_insert_with(|| it.remote_path.clone());
        }
    }
    for it in items.iter_mut() {
        let lower = it.file_name.to_ascii_lowercase();
        it.is_screenshot = lower.ends_with(".png")
            || lower.contains("screenshot")
            || lower.contains("screen_shot");
        if it.mtime_secs > 0 {
            let (y, m, _) = civil_from_unix_secs(it.mtime_secs);
            it.year_month = Some(format!("{y:04}-{m:02}"));
        }
        if lower.ends_with(".heic") || lower.ends_with(".heif") || lower.ends_with(".jpg") || lower.ends_with(".jpeg") {
            let key = live_pair_key(&it.remote_path);
            if let Some(mov_rp) = mov_by_stem.get(&key) {
                it.is_live_photo = true;
                it.live_video_path = Some(mov_rp.clone());
            }
        }
    }
}

fn live_pair_key(remote_path: &str) -> String {
    let p = Path::new(remote_path);
    let parent = p.parent().and_then(|d| d.to_str()).unwrap_or("").to_ascii_lowercase();
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    format!("{parent}/{stem}")
}

/// Incrementally mirrors backed-up files from `source_dir` into a secondary `dest_dir` (3-2-1 backup).
pub fn mirror_backup_folder(
    udid: &str,
    source_dir: &Path,
    dest_dir: &Path,
) -> Result<(usize, usize, usize), BackupError> {
    let src_meta = ensure_folder_lock(source_dir, udid)?;
    std::fs::create_dir_all(dest_dir)?;
    let dst_meta = ensure_folder_lock(dest_dir, udid)?;
    let src_idx = BackupIndex::open(&src_meta)?;
    let mut dst_idx = BackupIndex::open(&dst_meta)?;
    let src_known = src_idx.load_known_map()?;
    let dst_known = dst_idx.load_known_map()?;
    let dst_hashes: HashSet<String> = dst_known.values().map(|k| k.blake3_hex.clone()).collect();

    let mut copied = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut new_entries = Vec::new();
    let now_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    for (rp, entry) in src_known {
        if dst_hashes.contains(&entry.blake3_hex) {
            skipped += 1;
            continue;
        }
        let src_file = source_dir.join(&entry.dest_name);
        if !src_file.exists() {
            failed += 1;
            continue;
        }
        let dst_file = dest_dir.join(&entry.dest_name);
        if let Some(parent) = dst_file.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::copy(&src_file, &dst_file) {
            Ok(_) => {
                copied += 1;
                new_entries.push(crate::index::BackedUpEntry {
                    remote_path: rp,
                    file_size: entry.file_size,
                    mtime_secs: entry.mtime_secs,
                    blake3_hex: entry.blake3_hex,
                    dest_name: entry.dest_name,
                    backed_up_at: now_secs,
                });
            }
            Err(_) => failed += 1,
        }
    }
    if !new_entries.is_empty() {
        dst_idx.insert_batch(&new_entries)?;
    }
    Ok((copied, skipped, failed))
}

/// Copies selected backed-up files into `dest_dir` with collision-safe filenames.
pub fn export_backed_up_files(
    udid: &str,
    backup_dir: &Path,
    dest_dir: &Path,
    remote_paths: &[String],
) -> Result<(usize, usize), BackupError> {
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let idx = BackupIndex::open(&meta_dir)?;
    let known = idx.load_known_map()?;
    std::fs::create_dir_all(dest_dir)?;
    let mut exported = 0usize;
    let mut failed = 0usize;
    for rp in remote_paths {
        let Some(entry) = known.get(rp) else {
            failed += 1;
            continue;
        };
        let src = backup_dir.join(&entry.dest_name);
        if !src.exists() {
            failed += 1;
            continue;
        }
        let base_name = Path::new(&entry.dest_name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("photo");
        let mut target = dest_dir.join(base_name);
        if target.exists() {
            let stem = Path::new(base_name).file_stem().and_then(|s| s.to_str()).unwrap_or("photo");
            let ext = Path::new(base_name).extension().and_then(|e| e.to_str()).unwrap_or("");
            let short = &entry.blake3_hex[..entry.blake3_hex.len().min(8)];
            target = if ext.is_empty() {
                dest_dir.join(format!("{stem}_{short}"))
            } else {
                dest_dir.join(format!("{stem}_{short}.{ext}"))
            };
        }
        if std::fs::copy(&src, &target).is_ok() {
            exported += 1;
        } else {
            failed += 1;
        }
    }
    Ok((exported, failed))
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

/// Incremental flat/organized backup with optional selective path filter and `YYYY-MM-DD_` prefix.
#[allow(clippy::too_many_arguments)]
pub async fn run_backup_with_options<S, E>(
    source: &S,
    udid: &str,
    backup_dir: &Path,
    filter: MediaFilter,
    only_remote_paths: Option<&HashSet<String>>,
    date_prefix: bool,
    cancel: Arc<AtomicBool>,
    emit: E,
) -> Result<(usize, usize, usize), BackupError>
where
    S: MediaSource + ?Sized,
    E: FnMut(WorkerEvent),
{
    run_backup_with_layout(
        source,
        udid,
        backup_dir,
        filter,
        only_remote_paths,
        date_prefix,
        false,
        cancel,
        emit,
    )
    .await
}

/// Incremental backup with 2-stream read prefetch, optional `YYYY/MM/` layout, failure tracking,
/// dedup savings tracking, and persistent `.iphone-backup/backup.log`.
#[allow(clippy::too_many_arguments)]
pub async fn run_backup_with_layout<S, E>(
    source: &S,
    udid: &str,
    backup_dir: &Path,
    filter: MediaFilter,
    only_remote_paths: Option<&HashSet<String>>,
    date_prefix: bool,
    organize_by_month: bool,
    cancel: Arc<AtomicBool>,
    mut emit: E,
) -> Result<(usize, usize, usize), BackupError>
where
    S: MediaSource + ?Sized,
    E: FnMut(WorkerEvent),
{
    let started_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let mut index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;
    let stats = index.load_summary_stats()?;
    let dir_cache = index.load_dir_cache()?;
    let bdir_clone = backup_dir.to_path_buf();
    let existing_fut = tokio::task::spawn_blocking(move || collect_existing_rel_paths(&bdir_clone));
    let (media_res, existing_res) =
        tokio::join!(source.list_media_cached(filter, &known, &dir_cache), existing_fut);
    let (remote_files, updated_dirs) = media_res?;
    let existing_files = existing_res.unwrap_or_default();
    index.upsert_dir_cache(&updated_dirs)?;

    let free_space_bytes = available_disk_bytes(backup_dir);
    let mut scan_items = Vec::with_capacity(remote_files.len());
    let mut pending_files = 0usize;
    let mut backed_up_files = 0usize;
    let mut pending_bytes = 0u64;
    for rf in &remote_files {
        let dest = is_already_backed_up(rf, &known, &existing_files);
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
            is_live_photo: false,
            live_video_path: None,
            is_screenshot: false,
            year_month: None,
            location: None,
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
        dedup_saved_bytes: stats.dedup_saved_bytes,
        dedup_saved_count: stats.dedup_saved_count,
        last_backup_at: stats.last_backup_at,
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
    let mut total_bytes_copied = 0u64;
    let mut dedup_count_run = 0u64;
    let mut dedup_bytes_run = 0u64;
    let mut pending_batch = Vec::with_capacity(DB_COMMIT_BATCH_SIZE);
    let mut known_hashes: HashMap<String, String> = known
        .values()
        .map(|k| (k.blake3_hex.clone(), k.dest_name.clone()))
        .collect();

    // Filter down to actionable items so the 1-ahead prefetch knows the exact next file.
    let mut queue = Vec::new();
    for rf in remote_files {
        if let Some(only) = only_remote_paths
            && !only.contains(&rf.remote_path)
        {
            continue;
        }
        if is_already_backed_up(&rf, &known, &existing_files).is_some() {
            skipped_count += 1;
            continue;
        }
        queue.push(rf);
    }

    let mut prefetched_reader: Option<Result<crate::device::BoxedAsyncRead, BackupError>> = None;
    for i in 0..queue.len() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let rf = &queue[i];
        let reader_res = match prefetched_reader.take() {
            Some(r) => r,
            None => source.open_reader(&rf.remote_path).await,
        };

        let mut reader = match reader_res {
            Ok(r) => r,
            Err(err) => {
                failed_count += 1;
                let msg = format!("failed to open {}: {err}", rf.remote_path);
                append_backup_log(&meta_dir, &msg);
                emit(WorkerEvent::FileFailed {
                    udid: udid.to_string(),
                    remote_path: rf.remote_path.clone(),
                    file_name: rf.file_name.clone(),
                    size: rf.size,
                    mtime_secs: rf.mtime_secs,
                    error: msg.clone(),
                });
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: msg,
                });
                continue;
            }
        };

        let remote_path_clone = rf.remote_path.clone();
        let desired_name =
            format_dest_rel_path(rf.mtime_secs, &rf.file_name, date_prefix, organize_by_month);
        let total_bytes = rf.size;
        let udid_str = udid.to_string();

        let copy_fut = atomic_copy_and_hash_with_dedup(
            &mut reader,
            backup_dir,
            &meta_dir,
            udid,
            &desired_name,
            rf.mtime_secs,
            cancel.as_ref(),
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
        );

        let next_remote = queue.get(i + 1).map(|n| n.remote_path.as_str());
        let copy_res = if let Some(next_path) = next_remote
            && !cancel.load(Ordering::Relaxed)
        {
            let (c_res, next_res) = tokio::join!(copy_fut, source.open_reader(next_path));
            prefetched_reader = Some(next_res);
            c_res
        } else {
            copy_fut.await
        };

        match copy_res {
            Ok((dest_name, blake3_hex, actual_size, was_deduped)) => {
                known_hashes.insert(blake3_hex.clone(), dest_name.clone());
                copied_count += 1;
                if was_deduped {
                    dedup_count_run += 1;
                    dedup_bytes_run += actual_size;
                } else {
                    total_bytes_copied += actual_size;
                }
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
                    remote_path: rf.remote_path.clone(),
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
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                failed_count += 1;
                let msg = format!("failed to copy {}: {err}", rf.remote_path);
                append_backup_log(&meta_dir, &msg);
                emit(WorkerEvent::FileFailed {
                    udid: udid.to_string(),
                    remote_path: rf.remote_path.clone(),
                    file_name: rf.file_name.clone(),
                    size: rf.size,
                    mtime_secs: rf.mtime_secs,
                    error: msg.clone(),
                });
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: msg,
                });
            }
        }
    }

    if !pending_batch.is_empty() {
        index.insert_batch(&pending_batch)?;
    }
    let finished_at = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    index.record_dedup_savings(dedup_count_run, dedup_bytes_run)?;
    index.record_backup_run(
        started_at,
        finished_at,
        copied_count,
        skipped_count,
        failed_count,
        total_bytes_copied,
    )?;
    append_backup_log(
        &meta_dir,
        &format!(
            "backup finished: copied={copied_count} skipped={skipped_count} failed={failed_count} dedup_saved_bytes={dedup_bytes_run}"
        ),
    );
    let bdir_clean = backup_dir.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || cleanup_os_metadata_files(&bdir_clean)).await;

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
    emit: E,
) -> Result<(usize, usize, usize, usize), BackupError>
where
    E: FnMut(WorkerEvent),
{
    verify_backup_sampled_with_progress(udid, backup_dir, prune_orphan_aae_files, None, cancel, emit).await
}

/// Fast/full BLAKE3 verifier. When `sample_limit` is `Some(n)`, checks the `n` newest files.
pub async fn verify_backup_sampled_with_progress<E>(
    udid: &str,
    backup_dir: &Path,
    prune_orphan_aae_files: bool,
    sample_limit: Option<usize>,
    cancel: Arc<AtomicBool>,
    mut emit: E,
) -> Result<(usize, usize, usize, usize), BackupError>
where
    E: FnMut(WorkerEvent),
{
    use rayon::prelude::*;

    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let mut index = BackupIndex::open(&meta_dir)?;
    let mut entries: Vec<(String, crate::index::KnownFile)> = index.load_known_map()?.into_iter().collect();
    if let Some(n) = sample_limit
        && entries.len() > n
    {
        entries.sort_by(|a, b| b.1.mtime_secs.cmp(&a.1.mtime_secs));
        entries.truncate(n);
    }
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
    let bdir_clean = backup_dir.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || cleanup_os_metadata_files(&bdir_clean)).await;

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

fn is_os_metadata_junk(name: &str) -> bool {
    name == ".DS_Store" || name.starts_with("._")
}

fn collect_backup_files_recursive(
    base: &Path,
    dir: &Path,
    mut out: Option<&mut Vec<(PathBuf, String)>>,
) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let fname_os = entry.file_name();
        let fname = fname_os.to_str();
        if fname.is_some_and(crate::lock::is_meta_dir_name) {
            continue;
        }
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if ft.is_dir() {
            removed += collect_backup_files_recursive(base, &path, out.as_deref_mut());
        } else if ft.is_file() {
            if fname.is_some_and(is_os_metadata_junk) {
                if std::fs::remove_file(&path).is_ok() {
                    removed += 1;
                }
                continue;
            }
            if let Some(vec) = out.as_deref_mut()
                && let Ok(rel) = path.strip_prefix(base)
            {
                let rel_str = rel.to_string_lossy().replace('\\', "/");
                vec.push((path, rel_str));
            }
        }
    }
    removed
}

/// Removes macOS AppleDouble (`._*`) and `.DS_Store` files inside `backup_dir` (excluding `.uphotobackup`).
pub fn cleanup_os_metadata_files(backup_dir: &Path) -> usize {
    collect_backup_files_recursive(backup_dir, backup_dir, None)
}

/// Single-pass set of existing normalized relative paths in `backup_dir` (excludes metadata dirs, prunes `._*`/`.DS_Store`).
pub(crate) fn collect_existing_rel_paths(backup_dir: &Path) -> HashSet<String> {
    let mut all_files = Vec::new();
    collect_backup_files_recursive(backup_dir, backup_dir, Some(&mut all_files));
    all_files.into_iter().map(|(_, rel)| rel).collect()
}

/// Removes `.AAE` sidecar files in `backup_dir` (including subfolders) that no longer have a matching media file stem.
pub fn prune_orphan_aae(backup_dir: &Path, index: &mut BackupIndex) -> Result<usize, BackupError> {
    let mut all_files = Vec::new();
    collect_backup_files_recursive(backup_dir, backup_dir, Some(&mut all_files));
    let mut media_stems = HashSet::new();
    let mut aae_files = Vec::new();

    for (path, rel_name) in all_files {
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let canonical = canonical_media_stem(stem);
        if ext.eq_ignore_ascii_case("aae") {
            aae_files.push((path, rel_name, canonical));
        } else {
            media_stems.insert(canonical);
        }
    }

    let orphan_names: HashSet<String> = aae_files
        .into_iter()
        .filter(|(_, _, stem)| !media_stems.contains(stem))
        .filter_map(|(path, rel_name, _)| std::fs::remove_file(&path).ok().map(|_| rel_name))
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

/// Deletes `dest_name` from `backup_dir` (flat or safe `YYYY/MM/` subpath) and unindexes `remote_path`.
/// If `remove_orphan_aae` is true, also removes any orphaned `.AAE` sidecars.
pub fn delete_photo_from_disk(
    udid: &str,
    backup_dir: &Path,
    remote_path: &str,
    dest_name: &str,
    remove_orphan_aae: bool,
) -> Result<usize, BackupError> {
    let valid_rel_path = !dest_name.is_empty()
        && Path::new(dest_name)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
    if !valid_rel_path {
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

/// Safely frees space on the device by deleting ONLY items whose local backup copy exists
/// and passes live BLAKE3 verification against `index.db`. Local files remain intact (`On Disk Only`).
pub async fn delete_from_device_verified<S, E>(
    source: &S,
    udid: &str,
    backup_dir: &Path,
    remote_paths: &[String],
    cancel: Arc<AtomicBool>,
    mut emit: E,
) -> Result<(usize, usize, u64), BackupError>
where
    S: MediaSource + ?Sized,
    E: FnMut(WorkerEvent),
{
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;

    let mut deleted_count = 0usize;
    let mut failed_count = 0usize;
    let mut freed_bytes = 0u64;
    let total = remote_paths.len().max(1) as u64;

    for (idx, rp) in remote_paths.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Some(entry) = known.get(rp) else {
            failed_count += 1;
            continue;
        };
        let local_path = backup_dir.join(&entry.dest_name);
        let verified_ok = tokio::task::spawn_blocking({
            let local_path = local_path.clone();
            let expected_hex = entry.blake3_hex.clone();
            move || -> bool {
                let Ok(mut f) = std::fs::File::open(&local_path) else {
                    return false;
                };
                let mut hasher = blake3::Hasher::new();
                if hasher.update_reader(&mut f).is_err() {
                    return false;
                }
                hasher.finalize().to_hex().to_string() == expected_hex
            }
        })
        .await
        .unwrap_or(false);

        if !verified_ok {
            failed_count += 1;
            let msg = format!("refused phone delete for {rp}: local backup failed BLAKE3 check");
            append_backup_log(&meta_dir, &msg);
            emit(WorkerEvent::Error {
                udid: udid.to_string(),
                message: msg,
            });
            continue;
        }

        emit(WorkerEvent::FileProgress {
            udid: udid.to_string(),
            remote_path: rp.clone(),
            dest_name: entry.dest_name.clone(),
            bytes_written: (idx + 1) as u64,
            total_bytes: total,
        });

        match source.delete_remote_file(rp).await {
            Ok(()) => {
                deleted_count += 1;
                freed_bytes += entry.file_size;
            }
            Err(err) => {
                failed_count += 1;
                let msg = format!("failed to remove {rp} from device: {err}");
                append_backup_log(&meta_dir, &msg);
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: msg,
                });
            }
        }
    }

    append_backup_log(
        &meta_dir,
        &format!(
            "free_phone_space: deleted={deleted_count} failed={failed_count} freed_bytes={freed_bytes}"
        ),
    );
    Ok((deleted_count, failed_count, freed_bytes))
}

/// Safely migrates existing backed-up files on disk between `Flat` and `YYYY/MM/` layouts,
/// updating `index.db` atomically and resolving any collisions without overwriting data.
pub fn migrate_backup_layout(
    udid: &str,
    backup_dir: &Path,
    organize_by_month: bool,
    date_prefix: bool,
) -> Result<usize, BackupError> {
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    let mut index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;
    let mut updates = Vec::new();
    let mut moved_by_dest: HashMap<String, (String, i64)> = HashMap::new();

    for (rp, entry) in known {
        let src = backup_dir.join(&entry.dest_name);
        if !src.exists() {
            updates.push((rp, entry.dest_name, entry.mtime_secs));
            continue;
        }
        if let Some((new_dest, new_mtime)) = moved_by_dest.get(&entry.dest_name) {
            updates.push((rp, new_dest.clone(), *new_mtime));
            continue;
        }
        let meta_ts = read_media_capture_unix_secs_from_path(&src);
        let effective_mtime = resolve_effective_mtime(meta_ts, entry.mtime_secs);
        let leaf = Path::new(&entry.dest_name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&entry.dest_name);
        let clean_leaf = strip_date_prefixes(leaf);
        let desired =
            format_dest_rel_path(effective_mtime, clean_leaf, date_prefix, organize_by_month);
        let mtime_changed = effective_mtime != entry.mtime_secs;
        let path_changed = desired != entry.dest_name;
        if !path_changed && !mtime_changed {
            continue;
        }
        let target_rel = if path_changed {
            let rel = resolve_dest_filename(backup_dir, &desired, &entry.blake3_hex, effective_mtime);
            let target_abs = backup_dir.join(&rel);
            if let Some(parent) = target_abs.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::rename(&src, &target_abs)?;
            if mtime_changed && effective_mtime > 0 {
                if let Ok(f) = std::fs::File::options().write(true).open(&target_abs) {
                    let captured = UNIX_EPOCH + std::time::Duration::from_secs(effective_mtime as u64);
                    let _ = f.set_modified(captured);
                }
            }
            rel
        } else {
            if mtime_changed && effective_mtime > 0 {
                if let Ok(f) = std::fs::File::options().write(true).open(&src) {
                    let captured = UNIX_EPOCH + std::time::Duration::from_secs(effective_mtime as u64);
                    let _ = f.set_modified(captured);
                }
            }
            entry.dest_name.clone()
        };
        moved_by_dest.insert(entry.dest_name, (target_rel.clone(), effective_mtime));
        updates.push((rp, target_rel, effective_mtime));
    }

    let count = moved_by_dest.len();
    index.update_dest_names_and_mtimes(&updates)?;
    append_backup_log(
        &meta_dir,
        &format!("layout_migration: organize_by_month={organize_by_month} date_prefix={date_prefix} updated={count}"),
    );
    Ok(count)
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

/// Imports manually backed-up photos with optional `YYYY-MM-DD_` filename prefix.
pub async fn import_existing_backup_with_options<E>(
    udid: &str,
    backup_dir: &Path,
    source_dir: &Path,
    filter: MediaFilter,
    date_prefix: bool,
    cancel: Arc<AtomicBool>,
    emit: E,
) -> Result<(usize, usize, usize), BackupError>
where
    E: FnMut(WorkerEvent),
{
    import_existing_backup_with_layout(
        udid,
        backup_dir,
        source_dir,
        filter,
        date_prefix,
        false,
        cancel,
        emit,
    )
    .await
}

/// Imports manually backed-up photos and `.zip` archives with optional date prefix and `YYYY/MM/` layout.
#[allow(clippy::too_many_arguments)]
pub async fn import_existing_backup_with_layout<E>(
    udid: &str,
    backup_dir: &Path,
    source_dir: &Path,
    filter: MediaFilter,
    date_prefix: bool,
    organize_by_month: bool,
    cancel: Arc<AtomicBool>,
    emit: E,
) -> Result<(usize, usize, usize), BackupError>
where
    E: FnMut(WorkerEvent),
{
    let (imported, deduped, failed, _deleted) = import_existing_backup_with_delete(
        udid,
        backup_dir,
        source_dir,
        filter,
        date_prefix,
        organize_by_month,
        false,
        cancel,
        emit,
    )
    .await?;
    Ok((imported, deduped, failed))
}

/// Summary returned by `import_existing_backup_with_report`.
#[derive(Debug, Clone, Default)]
pub struct ImportReport {
    pub imported_count: usize,
    pub deduped_count: usize,
    pub failed_count: usize,
    pub deleted_source_count: usize,
    pub errors: Vec<String>,
}

fn verify_dest_blake3(dest_path: &Path, expected_hash: &str) -> Result<bool, std::io::Error> {
    let mut f = std::fs::File::open(dest_path)?;
    let mut hasher = blake3::Hasher::new();
    hasher.update_reader(&mut f)?;
    Ok(hasher.finalize().to_hex().as_str() == expected_hash)
}

/// Imports manually backed-up photos and `.zip` archives, optionally deleting verified loose source files and clean `.zip` archives.
#[allow(clippy::too_many_arguments)]
pub async fn import_existing_backup_with_delete<E>(
    udid: &str,
    backup_dir: &Path,
    source_dir: &Path,
    filter: MediaFilter,
    date_prefix: bool,
    organize_by_month: bool,
    delete_source: bool,
    cancel: Arc<AtomicBool>,
    emit: E,
) -> Result<(usize, usize, usize, usize), BackupError>
where
    E: FnMut(WorkerEvent),
{
    let report = import_existing_backup_with_report(
        udid,
        backup_dir,
        source_dir,
        filter,
        date_prefix,
        organize_by_month,
        delete_source,
        cancel,
        emit,
    )
    .await?;
    Ok((
        report.imported_count,
        report.deduped_count,
        report.failed_count,
        report.deleted_source_count,
    ))
}

/// Imports manually backed-up photos and `.zip` archives, returning detailed counts and clear error reasons.
/// Loose source files are deleted only after `index.db` commit and destination BLAKE3 re-verification.
/// A `.zip` archive is deleted only when `delete_source` is true, 0 entries failed, 0 non-media/filtered files exist inside,
/// import was not cancelled, and every extracted/deduped entry passes destination BLAKE3 verification.
#[allow(clippy::too_many_arguments)]
pub async fn import_existing_backup_with_report<E>(
    udid: &str,
    backup_dir: &Path,
    source_dir: &Path,
    filter: MediaFilter,
    date_prefix: bool,
    organize_by_month: bool,
    delete_source: bool,
    cancel: Arc<AtomicBool>,
    mut emit: E,
) -> Result<ImportReport, BackupError>
where
    E: FnMut(WorkerEvent),
{
    let meta_dir = ensure_folder_lock(backup_dir, udid)?;
    if source_dir == backup_dir {
        return Ok(ImportReport::default());
    }
    let mut index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;

    let mut known_hashes: HashMap<String, String> = known
        .values()
        .map(|k| (k.blake3_hex.clone(), k.dest_name.clone()))
        .collect();

    let mut imported_count = 0usize;
    let mut deduped_count = 0usize;
    let mut dedup_bytes = 0u64;
    let mut failed_count = 0usize;
    let mut deleted_source_count = 0usize;
    let mut import_errors: Vec<String> = Vec::new();
    let mut pending_batch = Vec::with_capacity(DB_COMMIT_BATCH_SIZE);
    let mut verified_deletes: Vec<(PathBuf, PathBuf, String)> = Vec::new();

    let source_label = source_dir
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "source".to_string());
    emit(WorkerEvent::StageProgress {
        udid: udid.to_string(),
        stage: "Scanning".to_string(),
        detail: format!("Scanning {source_label}..."),
        progress: Some(0.01),
    });

    // Direct .zip file import.
    if source_dir.is_file() {
        let is_zip = source_dir
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        if !is_zip {
            let msg = format!("Skipped '{}': only folders and .zip archives can be imported.", source_label);
            emit(WorkerEvent::Error {
                udid: udid.to_string(),
                message: msg.clone(),
            });
            import_errors.push(msg);
            return Ok(ImportReport {
                failed_count: 1,
                errors: import_errors,
                ..ImportReport::default()
            });
        }
        let mut dummy_processed = 0u64;
        if let Err(err) = import_zip_archive(
            source_dir,
            udid,
            backup_dir,
            &meta_dir,
            filter,
            date_prefix,
            organize_by_month,
            delete_source,
            0,
            &mut dummy_processed,
            &cancel,
            &mut index,
            &mut known_hashes,
            &mut pending_batch,
            &mut imported_count,
            &mut deduped_count,
            &mut dedup_bytes,
            &mut failed_count,
            &mut deleted_source_count,
            &mut import_errors,
            &mut emit,
        ) {
            failed_count += 1;
            let msg = format!("Failed to import {source_label}: {err}");
            emit(WorkerEvent::Error {
                udid: udid.to_string(),
                message: msg.clone(),
            });
            import_errors.push(msg);
        }
        if !pending_batch.is_empty() {
            index.insert_batch(&pending_batch)?;
        }
        index.record_dedup_savings(deduped_count as u64, dedup_bytes)?;
        return Ok(ImportReport {
            imported_count,
            deduped_count,
            failed_count,
            deleted_source_count,
            errors: import_errors,
        });
    }

    let mut zip_paths = Vec::new();
    collect_zip_paths(source_dir, &mut zip_paths);
    zip_paths.sort();

    let source = crate::device::LocalMockSource::new(source_dir);
    let files: Vec<RemoteMediaFile> = source
        .list_media(filter)
        .await?
        .into_iter()
        .filter(|rf| {
            !rf.file_name.starts_with("._")
                && !rf.remote_path.split('/').any(|seg| crate::lock::is_meta_dir_name(seg) || seg == "__MACOSX")
        })
        .collect();

    if !files.is_empty() {
        emit(WorkerEvent::StageProgress {
            udid: udid.to_string(),
            stage: "Hashing".to_string(),
            detail: format!("Checking BLAKE3 hashes for {} file(s)...", files.len()),
            progress: Some(0.03),
        });
    }

    let total_import_bytes: u64 = files.iter().map(|f| f.size).sum::<u64>()
        + zip_paths
            .iter()
            .filter_map(|zp| std::fs::File::open(zp).ok().and_then(|f| zip::ZipArchive::new(f).ok()))
            .map(|mut a| {
                (0..a.len())
                    .filter_map(|i| a.by_index(i).ok().map(|e| if e.is_dir() { 0 } else { e.size() }))
                    .sum::<u64>()
            })
            .sum::<u64>();
    let mut processed_import_bytes: u64 = 0;

    // Parallel BLAKE3 pre-hash in-place and recover EXIF capture timestamp when file mtime was reset.
    let src_root = source_dir.to_path_buf();
    let hashed_files: Vec<(RemoteMediaFile, Result<(String, Option<i64>), std::io::Error>)> =
        tokio::task::spawn_blocking(move || {
            use rayon::prelude::*;
            files
                .into_par_iter()
                .map(|rf| {
                    let full = src_root.join(rf.remote_path.trim_start_matches('/'));
                    let hash_res = std::fs::File::open(&full).and_then(|mut f| {
                        let mut prefix = [0u8; 64 * 1024];
                        let n = std::io::Read::read(&mut f, &mut prefix)?;
                        let exif_ts = read_exif_capture_unix_secs(&prefix[..n])
                            .or_else(|| read_media_capture_unix_secs_from_path(&full));
                        let mut hasher = blake3::Hasher::new();
                        hasher.update(&prefix[..n]);
                        hasher.update_reader(&mut f)?;
                        Ok((hasher.finalize().to_hex().to_string(), exif_ts))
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
        let (blake3_hex, exif_ts) = match hash_res {
            Ok(pair) => pair,
            Err(err) => {
                failed_count += 1;
                processed_import_bytes += rf.size;
                let msg = format!("Failed to read {}: {err}", rf.remote_path);
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: msg.clone(),
                });
                import_errors.push(msg);
                continue;
            }
        };
        let src_full = source_dir.join(rf.remote_path.trim_start_matches('/'));
        let effective_mtime = resolve_effective_mtime(exif_ts, rf.mtime_secs);
        let short_hash = &blake3_hex[..blake3_hex.len().min(8)];
        let remote_key = format!(
            "imported://{short_hash}/{}",
            rf.remote_path.trim_start_matches('/')
        );

        let existing = known_hashes
            .get(&blake3_hex)
            .cloned()
            .or_else(|| index.find_by_hash(&blake3_hex).ok().flatten());
        if let Some(existing_dest) = existing
            && backup_dir.join(&existing_dest).exists()
        {
            deduped_count += 1;
            dedup_bytes += rf.size;
            processed_import_bytes += rf.size;
            if delete_source {
                verified_deletes.push((src_full, backup_dir.join(&existing_dest), blake3_hex));
            }
            if total_import_bytes > 0 {
                emit(WorkerEvent::FileProgress {
                    udid: udid.to_string(),
                    remote_path: remote_key,
                    dest_name: rf.file_name.clone(),
                    bytes_written: processed_import_bytes,
                    total_bytes: total_import_bytes,
                });
            }
            continue;
        }

        let mut reader = match source.open_reader(&rf.remote_path).await {
            Ok(r) => r,
            Err(err) => {
                failed_count += 1;
                processed_import_bytes += rf.size;
                let msg = format!("Failed to open {}: {err}", rf.remote_path);
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: msg.clone(),
                });
                import_errors.push(msg);
                continue;
            }
        };

        let desired_name =
            format_dest_rel_path(effective_mtime, &rf.file_name, date_prefix, organize_by_month);
        let udid_str = udid.to_string();
        let agg_base = processed_import_bytes;
        let agg_total = total_import_bytes.max(1);

        let copy_res = atomic_copy_and_hash_with_dedup(
            &mut reader,
            backup_dir,
            &meta_dir,
            udid,
            &desired_name,
            effective_mtime,
            cancel.as_ref(),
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
                    bytes_written: agg_base + bytes_written,
                    total_bytes: agg_total,
                });
            },
        )
        .await;

        match copy_res {
            Ok((dest_name, copied_hash, actual_size, _)) => {
                imported_count += 1;
                processed_import_bytes += actual_size;
                known_hashes.insert(copied_hash.clone(), dest_name.clone());
                let now_secs = SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);

                if delete_source && copied_hash == blake3_hex {
                    verified_deletes.push((src_full, backup_dir.join(&dest_name), blake3_hex));
                }

                pending_batch.push(BackedUpEntry {
                    remote_path: remote_key,
                    file_size: actual_size,
                    mtime_secs: effective_mtime,
                    blake3_hex: copied_hash,
                    dest_name,
                    backed_up_at: now_secs,
                });

                if pending_batch.len() >= DB_COMMIT_BATCH_SIZE {
                    index.insert_batch(&pending_batch)?;
                    pending_batch.clear();
                }
            }
            Err(err) => {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                failed_count += 1;
                processed_import_bytes += rf.size;
                let msg = format!("Failed to import {}: {err}", rf.remote_path);
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: msg.clone(),
                });
                import_errors.push(msg);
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
            organize_by_month,
            delete_source,
            total_import_bytes,
            &mut processed_import_bytes,
            &cancel,
            &mut index,
            &mut known_hashes,
            &mut pending_batch,
            &mut imported_count,
            &mut deduped_count,
            &mut dedup_bytes,
            &mut failed_count,
            &mut deleted_source_count,
            &mut import_errors,
            &mut emit,
        ) {
            failed_count += 1;
            let msg = format!("Failed to import zip {}: {err}", zip_path.display());
            emit(WorkerEvent::Error {
                udid: udid.to_string(),
                message: msg.clone(),
            });
            import_errors.push(msg);
        }
    }

    if !pending_batch.is_empty() {
        index.insert_batch(&pending_batch)?;
    }
    index.record_dedup_savings(deduped_count as u64, dedup_bytes)?;

    // Only delete loose source files after index.db is committed and each destination re-hashes to exact BLAKE3.
    if delete_source && !verified_deletes.is_empty() {
        emit(WorkerEvent::StageProgress {
            udid: udid.to_string(),
            stage: "Verifying".to_string(),
            detail: format!(
                "Verifying BLAKE3 hashes before removing {} source file(s)...",
                verified_deletes.len()
            ),
            progress: Some(0.98),
        });
        let delete_results = tokio::task::spawn_blocking(move || {
            let mut deleted = 0usize;
            let mut errors: Vec<String> = Vec::new();
            for (src_path, dest_path, expected_hash) in verified_deletes {
                if src_path == dest_path {
                    continue;
                }
                match verify_dest_blake3(&dest_path, &expected_hash) {
                    Ok(true) => match std::fs::remove_file(&src_path) {
                        Ok(()) => deleted += 1,
                        Err(err) => {
                            errors.push(format!("Failed to delete source {}: {err}", src_path.display()));
                        }
                    },
                    Ok(false) => {
                        errors.push(format!(
                            "Kept source {}: destination BLAKE3 hash mismatch",
                            src_path.display()
                        ));
                    }
                    Err(err) => {
                        errors.push(format!(
                            "Kept source {}: could not verify destination ({err})",
                            src_path.display()
                        ));
                    }
                }
            }
            (deleted, errors)
        })
        .await
        .map_err(|e| BackupError::Device(e.to_string()))?;

        deleted_source_count += delete_results.0;
        for msg in delete_results.1 {
            emit(WorkerEvent::Error {
                udid: udid.to_string(),
                message: msg.clone(),
            });
            import_errors.push(msg);
        }
    }

    let bdir_clean = backup_dir.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || cleanup_os_metadata_files(&bdir_clean)).await;

    Ok(ImportReport {
        imported_count,
        deduped_count,
        failed_count,
        deleted_source_count,
        errors: import_errors,
    })
}

fn collect_zip_paths(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name.to_str().is_some_and(crate::lock::is_meta_dir_name) {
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

fn read_exif_capture_unix_secs(prefix: &[u8]) -> Option<i64> {
    let exif = exif::Reader::new()
        .read_from_container(&mut std::io::Cursor::new(prefix))
        .ok()?;
    let field = exif
        .get_field(exif::Tag::DateTimeOriginal, exif::In::PRIMARY)
        .or_else(|| exif.get_field(exif::Tag::DateTimeDigitized, exif::In::PRIMARY))
        .or_else(|| exif.get_field(exif::Tag::DateTime, exif::In::PRIMARY))?;
    let exif::Value::Ascii(ref vals) = field.value else {
        return None;
    };
    let s = std::str::from_utf8(vals.first()?).ok()?.trim();
    // "YYYY:MM:DD HH:MM:SS"
    if s.len() < 19 {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: u8 = s[5..7].parse().ok()?;
    let d: u8 = s[8..10].parse().ok()?;
    let hh: u8 = s[11..13].parse().ok()?;
    let mm: u8 = s[14..16].parse().ok()?;
    let ss: u8 = s[17..19].parse().ok()?;
    if !is_plausible_capture_year(y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    Some(civil_to_unix_secs(y, m, d, hh, mm, ss))
}

/// Parses QuickTime/MP4 `mvhd` atom creation time (1904-01-01 epoch -> Unix epoch).
pub fn read_quicktime_creation_unix_secs(bytes: &[u8]) -> Option<i64> {
    const QT_EPOCH_OFFSET: i64 = 2_082_844_800;
    let mut i = 0;
    while i + 20 <= bytes.len() {
        if &bytes[i..i + 4] == b"mvhd" {
            let version = bytes[i + 4];
            let created_qt = if version == 0 && i + 12 <= bytes.len() {
                u32::from_be_bytes([bytes[i + 8], bytes[i + 9], bytes[i + 10], bytes[i + 11]]) as i64
            } else if version == 1 && i + 16 <= bytes.len() {
                u64::from_be_bytes([
                    bytes[i + 8], bytes[i + 9], bytes[i + 10], bytes[i + 11],
                    bytes[i + 12], bytes[i + 13], bytes[i + 14], bytes[i + 15],
                ]) as i64
            } else {
                0
            };
            if created_qt > QT_EPOCH_OFFSET {
                let unix = created_qt - QT_EPOCH_OFFSET;
                let (y, _, _) = civil_from_unix_secs(unix);
                if is_plausible_capture_year(y) {
                    return Some(unix);
                }
            }
        }
        i += 1;
    }
    None
}

/// Extracts a plausible capture timestamp (`year 2000..=current+1`) from an image or video file.
pub fn read_media_capture_unix_secs_from_path(path: &Path) -> Option<i64> {
    use std::io::{Read, Seek, SeekFrom};
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(ext.as_str(), "mov" | "mp4" | "m4v" | "3gp") {
        let mut f = std::fs::File::open(path).ok()?;
        let len = f.metadata().ok()?.len() as usize;
        let window = 2 * 1024 * 1024;
        let head_len = len.min(window);
        let mut buf = vec![0u8; head_len];
        f.read_exact(&mut buf).ok()?;
        if let Some(ts) = read_quicktime_creation_unix_secs(&buf) {
            return Some(ts);
        }
        if len > window {
            let tail_start = len.saturating_sub(window);
            f.seek(SeekFrom::Start(tail_start as u64)).ok()?;
            let mut tail = vec![0u8; len - tail_start];
            f.read_exact(&mut tail).ok()?;
            return read_quicktime_creation_unix_secs(&tail);
        }
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    let mut buf = vec![0u8; 128 * 1024];
    let n = f.read(&mut buf).ok()?;
    read_exif_capture_unix_secs(&buf[..n])
}

#[allow(clippy::too_many_arguments)]
fn import_zip_archive<E>(
    zip_path: &Path,
    udid: &str,
    backup_dir: &Path,
    meta_dir: &Path,
    filter: MediaFilter,
    date_prefix: bool,
    organize_by_month: bool,
    delete_source: bool,
    total_import_bytes: u64,
    processed_import_bytes: &mut u64,
    cancel: &AtomicBool,
    index: &mut BackupIndex,
    known_hashes: &mut HashMap<String, String>,
    pending_batch: &mut Vec<BackedUpEntry>,
    imported_count: &mut usize,
    deduped_count: &mut usize,
    dedup_bytes: &mut u64,
    failed_count: &mut usize,
    deleted_source_count: &mut usize,
    import_errors: &mut Vec<String>,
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
    let archive_total_bytes: u64 = if total_import_bytes > 0 {
        total_import_bytes
    } else {
        (0..archive.len())
            .filter_map(|idx| archive.by_index(idx).ok().map(|e| if e.is_dir() { 0 } else { e.size() }))
            .sum::<u64>()
            .max(1)
    };
    let total_entries = archive.len();
    let mut zip_imported = 0usize;
    let mut zip_deduped = 0usize;
    let mut zip_failed = 0usize;
    let mut zip_skipped_other = 0usize;
    let mut zip_verified_dests: Vec<(PathBuf, String)> = Vec::new();

    emit(WorkerEvent::StageProgress {
        udid: udid.to_string(),
        stage: "Unzipping".to_string(),
        detail: format!("Unzipping {zip_label} ({total_entries} entries)..."),
        progress: Some((*processed_import_bytes as f64 / archive_total_bytes as f64).min(0.95)),
    });

    for i in 0..total_entries {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let mut entry = match archive.by_index(i) {
            Ok(e) => e,
            Err(err) => {
                *failed_count += 1;
                zip_failed += 1;
                let msg = format!("Failed to read entry {i} in {zip_label}: {err}");
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: msg.clone(),
                });
                import_errors.push(msg);
                continue;
            }
        };
        if entry.is_dir() {
            continue;
        }
        let entry_name = entry.name().replace('\\', "/");
        if entry_name
            .split('/')
            .any(|seg| seg == "__MACOSX" || crate::lock::is_meta_dir_name(seg) || seg == "..")
        {
            continue;
        }
        let Some(base_name) = Path::new(&entry_name).file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if base_name.starts_with("._") || base_name == ".DS_Store" || base_name.eq_ignore_ascii_case("Thumbs.db") {
            continue;
        }
        if !is_supported_media(base_name, filter) {
            zip_skipped_other += 1;
            continue;
        }

        emit(WorkerEvent::StageProgress {
            udid: udid.to_string(),
            stage: "Unzipping".to_string(),
            detail: format!("Unzipping {zip_label}: {base_name} ({}/{})", i + 1, total_entries),
            progress: Some((*processed_import_bytes as f64 / archive_total_bytes as f64).min(0.98)),
        });

        let zip_mtime = entry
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
        let tmp_path = meta_dir.join(format!("tmp_{short_udid}_zip_{i}_{base_name}"));
        let agg_base = *processed_import_bytes;

        let stream_res: Result<(String, u64, Option<i64>, bool), std::io::Error> = (|| {
            let mut tmp_file = std::fs::File::create(&tmp_path)?;
            let mut hasher = blake3::Hasher::new();
            let mut buf = vec![0u8; COPY_CHUNK_BYTES];
            let mut header_buf = Vec::new();
            let mut written = 0u64;
            let mut was_cancelled = false;
            loop {
                if cancel.load(Ordering::Relaxed) {
                    was_cancelled = true;
                    break;
                }
                let n = entry.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                if header_buf.len() < 64 * 1024 {
                    let take = (64 * 1024 - header_buf.len()).min(n);
                    header_buf.extend_from_slice(&buf[..take]);
                }
                hasher.update(&buf[..n]);
                tmp_file.write_all(&buf[..n])?;
                written += n as u64;
                emit(WorkerEvent::FileProgress {
                    udid: udid.to_string(),
                    remote_path: format!("imported-zip://{zip_label}!/{entry_name}"),
                    dest_name: format!("{zip_label}: {base_name}"),
                    bytes_written: agg_base + written,
                    total_bytes: archive_total_bytes,
                });
            }
            if was_cancelled {
                return Ok((String::new(), written, None, true));
            }
            tmp_file.sync_all()?;
            let exif_ts = read_exif_capture_unix_secs(&header_buf)
                .or_else(|| read_media_capture_unix_secs_from_path(&tmp_path));
            let effective_ts = resolve_effective_mtime(exif_ts, zip_mtime);
            if effective_ts > 0 {
                let captured = UNIX_EPOCH + std::time::Duration::from_secs(effective_ts as u64);
                let _ = tmp_file.set_modified(captured);
            }
            Ok((hasher.finalize().to_hex().to_string(), written, exif_ts, false))
        })();

        let (blake3_hex, actual_size, exif_ts, was_cancelled) = match stream_res {
            Ok(tuple) => tuple,
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                *failed_count += 1;
                zip_failed += 1;
                let msg = format!("Failed to extract {entry_name} from {zip_label}: {err}");
                emit(WorkerEvent::Error {
                    udid: udid.to_string(),
                    message: msg.clone(),
                });
                import_errors.push(msg);
                continue;
            }
        };

        if was_cancelled {
            let _ = std::fs::remove_file(&tmp_path);
            break;
        }

        *processed_import_bytes += actual_size;
        let effective_mtime = resolve_effective_mtime(exif_ts, zip_mtime);
        let short_hash = &blake3_hex[..blake3_hex.len().min(8)];
        let remote_key = format!("imported-zip://{short_hash}/{zip_label}!/{entry_name}");

        let existing = known_hashes
            .get(&blake3_hex)
            .cloned()
            .or_else(|| index.find_by_hash(&blake3_hex).ok().flatten());
        if let Some(existing_dest) = existing
            && backup_dir.join(&existing_dest).exists()
        {
            let _ = std::fs::remove_file(&tmp_path);
            *deduped_count += 1;
            zip_deduped += 1;
            *dedup_bytes += actual_size;
            if delete_source {
                zip_verified_dests.push((backup_dir.join(&existing_dest), blake3_hex));
            }
            continue;
        }

        let desired_name =
            format_dest_rel_path(effective_mtime, base_name, date_prefix, organize_by_month);
        let dest_name = resolve_dest_filename(backup_dir, &desired_name, &blake3_hex, effective_mtime);
        let dest_path = backup_dir.join(&dest_name);
        if let Some(parent) = dest_path.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            let _ = std::fs::remove_file(&tmp_path);
            *failed_count += 1;
            zip_failed += 1;
            let msg = format!("Failed to prepare folder for {entry_name} ({zip_label}): {err}");
            emit(WorkerEvent::Error {
                udid: udid.to_string(),
                message: msg.clone(),
            });
            import_errors.push(msg);
            continue;
        }
        if let Err(err) = std::fs::rename(&tmp_path, &dest_path) {
            let _ = std::fs::remove_file(&tmp_path);
            *failed_count += 1;
            zip_failed += 1;
            let msg = format!("Failed to save {entry_name} from {zip_label}: {err}");
            emit(WorkerEvent::Error {
                udid: udid.to_string(),
                message: msg.clone(),
            });
            import_errors.push(msg);
            continue;
        }

        *imported_count += 1;
        zip_imported += 1;
        known_hashes.insert(blake3_hex.clone(), dest_name.clone());
        if delete_source {
            zip_verified_dests.push((dest_path, blake3_hex.clone()));
        }
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        pending_batch.push(BackedUpEntry {
            remote_path: remote_key,
            file_size: actual_size,
            mtime_secs: effective_mtime,
            blake3_hex,
            dest_name,
            backed_up_at: now_secs,
        });

        if pending_batch.len() >= DB_COMMIT_BATCH_SIZE {
            index.insert_batch(pending_batch)?;
            pending_batch.clear();
        }
    }

    if delete_source {
        if cancel.load(Ordering::Relaxed) {
            import_errors.push(format!(
                "Kept {zip_label}: import was paused/cancelled before completion."
            ));
        } else if zip_failed > 0 {
            import_errors.push(format!(
                "Kept {zip_label}: {zip_failed} file(s) failed to import."
            ));
        } else if zip_skipped_other > 0 {
            import_errors.push(format!(
                "Kept {zip_label}: contains {zip_skipped_other} non-media or filter-excluded file(s)."
            ));
        } else if zip_imported + zip_deduped == 0 {
            import_errors.push(format!(
                "Kept {zip_label}: no supported media files found inside archive."
            ));
        } else {
            if !pending_batch.is_empty() {
                index.insert_batch(pending_batch)?;
                pending_batch.clear();
            }
            emit(WorkerEvent::StageProgress {
                udid: udid.to_string(),
                stage: "Verifying".to_string(),
                detail: format!(
                    "Verifying {} extracted file(s) before deleting {zip_label}...",
                    zip_verified_dests.len()
                ),
                progress: Some(0.98),
            });
            let mut all_ok = true;
            for (dest_path, expected_hash) in &zip_verified_dests {
                match verify_dest_blake3(dest_path, expected_hash) {
                    Ok(true) => {}
                    Ok(false) => {
                        all_ok = false;
                        import_errors.push(format!(
                            "Kept {zip_label}: BLAKE3 verification failed for {}.",
                            dest_path.display()
                        ));
                        break;
                    }
                    Err(err) => {
                        all_ok = false;
                        import_errors.push(format!(
                            "Kept {zip_label}: could not verify {} ({err}).",
                            dest_path.display()
                        ));
                        break;
                    }
                }
            }
            if all_ok {
                match std::fs::remove_file(zip_path) {
                    Ok(()) => *deleted_source_count += 1,
                    Err(err) => import_errors.push(format!(
                        "Imported {zip_label} cleanly, but failed to delete archive: {err}"
                    )),
                }
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_removes_appledouble_and_ds_store_keeps_media_and_meta() {
        let tmp = tempfile::tempdir().unwrap();
        let meta = crate::lock::ensure_folder_lock(tmp.path(), "TEST_CLEANUP").unwrap();
        let sub = tmp.path().join("2025").join("01");
        std::fs::create_dir_all(&sub).unwrap();

        std::fs::write(tmp.path().join("._IMG_0001.JPG"), b"junk1").unwrap();
        std::fs::write(tmp.path().join(".DS_Store"), b"junk2").unwrap();
        std::fs::write(tmp.path().join("IMG_0001.JPG"), b"photo1").unwrap();
        std::fs::write(sub.join("._IMG_0002.HEIC"), b"junk3").unwrap();
        std::fs::write(sub.join(".DS_Store"), b"junk4").unwrap();
        std::fs::write(sub.join("IMG_0002.HEIC"), b"photo2").unwrap();

        let removed = cleanup_os_metadata_files(tmp.path());
        assert_eq!(removed, 4);
        assert!(!tmp.path().join("._IMG_0001.JPG").exists());
        assert!(!tmp.path().join(".DS_Store").exists());
        assert!(!sub.join("._IMG_0002.HEIC").exists());
        assert!(!sub.join(".DS_Store").exists());
        assert!(tmp.path().join("IMG_0001.JPG").exists());
        assert!(sub.join("IMG_0002.HEIC").exists());
        assert!(meta.join(crate::lock::UDID_FILE_NAME).exists());
        assert!(meta.join(".metadata_never_index").exists());
    }

    #[test]
    fn date_prefix_strips_stale_and_rejects_pre_2000() {
        assert_eq!(strip_date_prefixes("2026-12-31_2019-07-04_IMG_1234.JPG"), "IMG_1234.JPG");
        let ts_2021 = civil_to_unix_secs(2021, 5, 10, 12, 0, 0);
        assert_eq!(format_date_prefix(ts_2021, "2026-12-31_IMG_1234.JPG"), "2021-05-10_IMG_1234.JPG");

        let ts_1970 = civil_to_unix_secs(1970, 1, 2, 0, 0, 0);
        let ts_1980 = civil_to_unix_secs(1980, 3, 4, 0, 0, 0);
        let ts_2025 = civil_to_unix_secs(2025, 6, 15, 8, 30, 0);
        assert_eq!(resolve_effective_mtime(Some(ts_1970), ts_2025), ts_2025);
        assert_eq!(resolve_effective_mtime(Some(ts_1980), ts_2025), ts_2025);
        assert_eq!(resolve_effective_mtime(Some(ts_2021), ts_2025), ts_2021);
    }

    #[test]
    fn quicktime_mvhd_parses_valid_and_rejects_epoch_reset() {
        let ts_2023 = civil_to_unix_secs(2023, 8, 19, 14, 22, 0);
        let qt_2023 = (ts_2023 + 2_082_844_800) as u32;
        let mut atom = Vec::new();
        atom.extend_from_slice(b"mvhd");
        atom.extend_from_slice(&[0u8, 0, 0, 0]);
        atom.extend_from_slice(&qt_2023.to_be_bytes());
        atom.extend_from_slice(&[0u8; 8]);
        assert_eq!(read_quicktime_creation_unix_secs(&atom), Some(ts_2023));

        let mut bad_atom = Vec::new();
        bad_atom.extend_from_slice(b"mvhd");
        bad_atom.extend_from_slice(&[0u8, 0, 0, 0]);
        bad_atom.extend_from_slice(&2_082_844_800u32.to_be_bytes()); // 1970-01-01
        bad_atom.extend_from_slice(&[0u8; 8]);
        assert_eq!(read_quicktime_creation_unix_secs(&bad_atom), None);
    }
}

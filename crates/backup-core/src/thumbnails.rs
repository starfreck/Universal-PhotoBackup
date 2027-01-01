use std::fs;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::process::Command;

use image::ImageFormat;
use rayon::prelude::*;
use tokio::io::AsyncReadExt;

use crate::BackupError;
use crate::device::MediaSource;

const THUMB_MAX_DIM: u32 = 256;
const PREFIX_READ_BYTES: usize = 128 * 1024;
const MAX_REMOTE_IMAGE_THUMB_BYTES: u64 = 50 * 1024 * 1024;
pub const DEFAULT_THUMB_CACHE_MAX_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB

/// Batch-generates thumbnails: fetches remote bytes over the persistent USB connection,
/// then decodes and resizes images in parallel across CPU cores via `rayon`.
pub async fn generate_thumbnails_batch<S: MediaSource + ?Sized>(
    source: &S,
    cache_dir: &Path,
    backup_dir: Option<&Path>,
    items: &[(String, u64, i64, Option<String>)],
) -> Result<Vec<(String, PathBuf)>, BackupError> {
    let results = std::sync::Mutex::new(Vec::new());
    generate_thumbnails_streaming(source, cache_dir, backup_dir, items, |rp, tp| {
        if let Ok(mut guard) = results.lock() {
            guard.push((rp, tp));
        }
    })
    .await?;
    Ok(results.into_inner().unwrap_or_default())
}

/// Streams cached and decoded thumbnails immediately via `on_ready` as each item finishes.
pub async fn generate_thumbnails_streaming<S: MediaSource + ?Sized, F>(
    source: &S,
    cache_dir: &Path,
    backup_dir: Option<&Path>,
    items: &[(String, u64, i64, Option<String>)],
    on_ready: F,
) -> Result<(), BackupError>
where
    F: Fn(String, PathBuf) + Send + Sync,
{
    generate_thumbnails_with_opt_source(Some(source), cache_dir, backup_dir, items, on_ready).await
}

/// Streams thumbnails strictly from local cache/backup files without touching any device source.
pub async fn generate_local_thumbnails_streaming<F>(
    cache_dir: &Path,
    backup_dir: &Path,
    items: &[(String, u64, i64, Option<String>)],
    on_ready: F,
) -> Result<(), BackupError>
where
    F: Fn(String, PathBuf) + Send + Sync,
{
    generate_thumbnails_with_opt_source::<crate::device::AfcMediaSource, _>(
        None,
        cache_dir,
        Some(backup_dir),
        items,
        on_ready,
    )
    .await
}

async fn generate_thumbnails_with_opt_source<S: MediaSource + ?Sized, F>(
    source: Option<&S>,
    cache_dir: &Path,
    backup_dir: Option<&Path>,
    items: &[(String, u64, i64, Option<String>)],
    on_ready: F,
) -> Result<(), BackupError>
where
    F: Fn(String, PathBuf) + Send + Sync,
{
    fs::create_dir_all(cache_dir)?;

    enum DecodeJob {
        Local {
            remote_path: String,
            local_path: PathBuf,
            out_path: PathBuf,
            ext: String,
        },
        Bytes {
            remote_path: String,
            bytes: Vec<u8>,
            out_path: PathBuf,
            ext: String,
            is_prefix_only: bool,
        },
    }

    let mut jobs = Vec::new();

    for (remote_path, size, mtime_secs, dest_name) in items {
        let out_path = thumb_cache_path(cache_dir, remote_path, *size, *mtime_secs);
        if out_path.exists() {
            on_ready(remote_path.clone(), out_path);
            continue;
        }

        let ext = Path::new(remote_path)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();

        if let Some(dir) = backup_dir
            && let Some(dn) = dest_name
        {
            let local_path = dir.join(dn);
            if local_path.exists() {
                jobs.push(DecodeJob::Local {
                    remote_path: remote_path.clone(),
                    local_path,
                    out_path,
                    ext,
                });
                continue;
            }
        }

        let Some(src) = source else {
            continue;
        };

        // Fetch 128 KiB EXIF prefix over USB; only download full image (<= 50 MiB) when EXIF thumbnail missing.
        // Never stream multi-GB .MOV/.MP4 videos over USB just to generate a thumbnail.
        let prefix = src.read_prefix(remote_path, PREFIX_READ_BYTES).await?;
        if extract_exif_thumbnail(&prefix).is_some()
            && read_exif_thumbnail_orientation(&prefix).is_some()
        {
            jobs.push(DecodeJob::Bytes {
                remote_path: remote_path.clone(),
                bytes: prefix,
                out_path,
                ext,
                is_prefix_only: true,
            });
        } else if *size <= MAX_REMOTE_IMAGE_THUMB_BYTES
            && matches!(
                ext.as_str(),
                "jpg" | "jpeg" | "png" | "gif" | "tiff" | "tif" | "webp" | "heic" | "heif"
            )
        {
            let mut reader = src.open_reader(remote_path).await?;
            let mut full = Vec::with_capacity((*size).min(16 * 1024 * 1024) as usize);
            reader.read_to_end(&mut full).await?;
            jobs.push(DecodeJob::Bytes {
                remote_path: remote_path.clone(),
                bytes: full,
                out_path,
                ext,
                is_prefix_only: false,
            });
        }
    }

    if jobs.is_empty() {
        return Ok(());
    }

    let cache_dir_owned = cache_dir.to_path_buf();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, PathBuf)>();
    let worker_handle = tokio::task::spawn_blocking(move || {
        jobs.into_par_iter().for_each(|job| {
            let ready_opt = match job {
                DecodeJob::Local {
                    remote_path,
                    local_path,
                    out_path,
                    ext,
                } => thumbnail_from_local_file(&local_path, &out_path, &ext)
                    .then_some((remote_path, out_path)),
                DecodeJob::Bytes {
                    remote_path,
                    bytes,
                    out_path,
                    ext,
                    is_prefix_only,
                } => {
                    let orientation = read_exif_orientation(&bytes[..bytes.len().min(PREFIX_READ_BYTES)]);
                    if is_prefix_only
                        && let Some(t_orient) = read_exif_thumbnail_orientation(&bytes[..bytes.len().min(PREFIX_READ_BYTES)])
                        && let Some(exif_bytes) = extract_exif_thumbnail(&bytes)
                        && resize_and_save_jpeg_oriented(&exif_bytes, &out_path, t_orient).is_ok()
                    {
                        Some((remote_path, out_path))
                    } else if matches!(
                        ext.as_str(),
                        "jpg" | "jpeg" | "png" | "gif" | "tiff" | "tif" | "webp"
                    ) {
                        resize_and_save_jpeg_oriented(&bytes, &out_path, orientation)
                            .is_ok()
                            .then_some((remote_path, out_path))
                    } else if matches!(ext.as_str(), "heic" | "heif" | "mov" | "mp4") {
                        let tmp_in = cache_dir_owned.join(format!(
                            "tmp_par_{}_{}.{ext}",
                            std::process::id(),
                            rayon::current_thread_index().unwrap_or(0)
                        ));
                        let mut out_pair = None;
                        if fs::write(&tmp_in, &bytes).is_ok() {
                            let ok = os_thumbnail_for_media_dim(&tmp_in, &out_path, &ext, THUMB_MAX_DIM);
                            let _ = fs::remove_file(&tmp_in);
                            if ok && out_path.exists() {
                                out_pair = Some((remote_path, out_path));
                            }
                        }
                        out_pair
                    } else {
                        None
                    }
                }
            };
            if let Some(pair) = ready_opt {
                let _ = tx.send(pair);
            }
        });
    });

    while let Some((remote_path, thumb_path)) = rx.recv().await {
        on_ready(remote_path, thumb_path);
    }
    worker_handle
        .await
        .map_err(|e| BackupError::Device(format!("rayon thumbnail task panicked: {e}")))?;

    Ok(())
}

/// Evicts oldest cached thumbnails in `cache_dir` when total size exceeds `max_bytes`.
pub fn prune_thumb_cache(cache_dir: &Path, max_bytes: u64) -> Result<usize, BackupError> {
    if !cache_dir.exists() {
        return Ok(0);
    }
    let mut entries = Vec::new();
    let mut total_size = 0u64;
    for entry in fs::read_dir(cache_dir)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if !meta.is_file() {
            continue;
        }
        let len = meta.len();
        total_size += len;
        let modified = meta.modified().ok();
        entries.push((entry.path(), len, modified));
    }
    if total_size <= max_bytes {
        return Ok(0);
    }

    // Oldest first.
    entries.sort_by_key(|(_, _, m)| *m);
    let mut removed = 0usize;
    for (path, len, _) in entries {
        if total_size <= max_bytes {
            break;
        }
        if fs::remove_file(path).is_ok() {
            total_size = total_size.saturating_sub(len);
            removed += 1;
        }
    }
    Ok(removed)
}

/// Returns the local OS cache directory for a device's thumbnails.
pub fn device_thumb_cache_dir(udid: &str) -> PathBuf {
    let base = dirs::cache_dir().unwrap_or_else(std::env::temp_dir);
    let safe_udid: String = udid
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' })
        .collect();
    base.join("iphone-backup").join("thumbs_v3").join(safe_udid)
}

/// Computes a deterministic cache file path for a remote media item.
pub fn thumb_cache_path(cache_dir: &Path, remote_path: &str, size: u64, mtime_secs: i64) -> PathBuf {
    let mut hasher = blake3::Hasher::new();
    hasher.update(remote_path.as_bytes());
    hasher.update(&size.to_le_bytes());
    hasher.update(&mtime_secs.to_le_bytes());
    let key = hasher.finalize().to_hex();
    cache_dir.join(format!("{}.jpg", &key[..24]))
}

/// Ensures a 256px JPEG thumbnail exists in `cache_dir` for `remote_path`.
///
/// Uses `local_copy` when already backed up (zero USB transfer), otherwise tries
/// a 128 KiB EXIF prefix read, pure-Rust decode, or OS-native HEIC/video thumbnailers.
pub async fn ensure_thumbnail<S: MediaSource + ?Sized>(
    source: &S,
    cache_dir: &Path,
    remote_path: &str,
    size: u64,
    mtime_secs: i64,
    local_copy: Option<&Path>,
) -> Result<Option<PathBuf>, BackupError> {
    let out_path = thumb_cache_path(cache_dir, remote_path, size, mtime_secs);
    if out_path.exists() {
        return Ok(Some(out_path));
    }

    fs::create_dir_all(cache_dir)?;

    let ext = Path::new(remote_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    // Fast path 1: If already backed up locally, thumbnail directly from disk.
    if let Some(local_path) = local_copy
        && local_path.exists()
    {
        let local_clone = local_path.to_path_buf();
        let out_clone = out_path.clone();
        let ext_clone = ext.clone();
        let ok = tokio::task::spawn_blocking(move || {
            thumbnail_from_local_file(&local_clone, &out_clone, &ext_clone)
        })
        .await
        .unwrap_or(false);
        if ok {
            return Ok(Some(out_path));
        }
    }

    // Fast path 2: Fetch first 128 KiB over USB for embedded EXIF JPEG thumbnail when orientation is unambiguous.
    let prefix = source.read_prefix(remote_path, PREFIX_READ_BYTES).await?;
    if let Some(t_orient) = read_exif_thumbnail_orientation(&prefix)
        && let Some(thumb_bytes) = extract_exif_thumbnail(&prefix)
        && resize_and_save_jpeg_oriented(&thumb_bytes, &out_path, t_orient).is_ok()
    {
        return Ok(Some(out_path));
    }

    // Path 3: Pure-Rust decode for standard image formats.
    if matches!(
        ext.as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "tiff" | "tif" | "webp"
    ) {
        let mut reader = source.open_reader(remote_path).await?;
        let mut full_bytes = Vec::with_capacity(size.min(16 * 1024 * 1024) as usize);
        reader.read_to_end(&mut full_bytes).await?;

        let out_clone = out_path.clone();
        let res = tokio::task::spawn_blocking(move || {
            let orient = read_exif_orientation(&full_bytes[..full_bytes.len().min(PREFIX_READ_BYTES)]);
            resize_and_save_jpeg_oriented(&full_bytes, &out_clone, orient)
        })
        .await
        .map_err(|e| BackupError::Device(format!("thumbnail task panicked: {e}")))?;
        return Ok(res.ok().map(|_| out_path));
    }

    // Path 4: Remote still HEIC/HEIF (<= 50 MiB) via OS-native tools; skip downloading multi-GB videos.
    if size <= MAX_REMOTE_IMAGE_THUMB_BYTES && matches!(ext.as_str(), "heic" | "heif") {
        let tmp_in = cache_dir.join(format!("tmp_in_{}.{ext}", std::process::id()));
        let mut reader = source.open_reader(remote_path).await?;
        let mut file = tokio::fs::File::create(&tmp_in).await?;
        tokio::io::copy(&mut reader, &mut file).await?;
        drop(file);

        let tmp_clone = tmp_in.clone();
        let out_clone = out_path.clone();
        let ok = tokio::task::spawn_blocking(move || {
            let res = os_thumbnail_for_media_dim(&tmp_clone, &out_clone, &ext, THUMB_MAX_DIM);
            let _ = fs::remove_file(&tmp_clone);
            res
        })
        .await
        .unwrap_or(false);

        if ok && out_path.exists() {
            return Ok(Some(out_path));
        }
    }

    Ok(None)
}

fn read_file_prefix(path: &Path, limit: usize) -> Option<Vec<u8>> {
    let f = fs::File::open(path).ok()?;
    let mut buf = vec![0u8; limit];
    let n = f.take(limit as u64).read(&mut buf).ok()?;
    buf.truncate(n);
    Some(buf)
}

fn thumbnail_from_local_file(local_path: &Path, out_path: &Path, ext: &str) -> bool {
    if matches!(
        ext,
        "jpg" | "jpeg" | "png" | "gif" | "tiff" | "tif" | "webp"
    ) {
        if let Some(head) = read_file_prefix(local_path, PREFIX_READ_BYTES) {
            let orient = read_exif_orientation(&head);
            if let Some(t_orient) = read_exif_thumbnail_orientation(&head)
                && let Some(exif_thumb) = extract_exif_thumbnail(&head)
                && resize_and_save_jpeg_oriented(&exif_thumb, out_path, t_orient).is_ok()
            {
                return true;
            }
            if let Ok(bytes) = fs::read(local_path)
                && resize_and_save_jpeg_oriented(&bytes, out_path, orient).is_ok()
            {
                return true;
            }
        }
    }
    os_thumbnail_for_media_dim(local_path, out_path, ext, THUMB_MAX_DIM)
}

fn os_thumbnail_for_media_dim(input: &Path, output: &Path, ext: &str, max_dim: u32) -> bool {
    let dim_str = max_dim.to_string();
    // macOS built-in `sips` handles HEIC/HEIF cleanly with zero external deps.
    if cfg!(target_os = "macos") && matches!(ext, "heic" | "heif") {
        let status = Command::new("sips")
            .args(["-Z", &dim_str, "-s", "format", "jpeg"])
            .arg(input)
            .arg("--out")
            .arg(output)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if status && output.exists() {
            return true;
        }
    }

    // Windows built-in WIC via PowerShell BitmapDecoder for HEIC/HEIF (when HEIF extension installed).
    if cfg!(target_os = "windows") && matches!(ext, "heic" | "heif") {
        let script = format!(
            "Add-Type -AssemblyName PresentationCore; \
             $dec = [System.Windows.Media.Imaging.BitmapDecoder]::Create([Uri]'{}', 'None', 'Default'); \
             $frame = $dec.Frames[0]; \
             $scale = {max_dim}.0 / [Math]::Max($frame.PixelWidth, $frame.PixelHeight); \
             if ($scale -gt 1.0) {{ $scale = 1.0 }}; \
             $tb = New-Object System.Windows.Media.Imaging.TransformedBitmap($frame, (New-Object System.Windows.Media.ScaleTransform($scale, $scale))); \
             $enc = New-Object System.Windows.Media.Imaging.JpegBitmapEncoder; \
             $enc.Frames.Add([System.Windows.Media.Imaging.BitmapFrame]::Create($tb)); \
             $fs = [System.IO.File]::OpenWrite('{}'); $enc.Save($fs); $fs.Close()",
            input.display(),
            output.display()
        );
        let ok = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &script])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok && output.exists() {
            return true;
        }
    }

    // `ffmpeg` (cross-platform if installed) handles both MOV/MP4 video frames and HEIC.
    let mut ffmpeg_cmd = Command::new("ffmpeg");
    ffmpeg_cmd.args(["-y", "-loglevel", "error"]);
    if matches!(ext, "mov" | "mp4") {
        ffmpeg_cmd.args(["-ss", "0.5"]);
    }
    let scale_arg = format!("scale={max_dim}:-1");
    let ffmpeg_ok = ffmpeg_cmd
        .arg("-i")
        .arg(input)
        .args(["-vframes", "1", "-vf", &scale_arg])
        .arg(output)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    if ffmpeg_ok && output.exists() {
        return true;
    }

    // macOS `qlmanage` handles local videos without ffmpeg (sips already handles valid HEIC).
    if cfg!(target_os = "macos")
        && matches!(ext, "mov" | "mp4")
        && let Some(parent) = output.parent()
    {
        let ql_ok = Command::new("qlmanage")
            .args(["-t", "-s", &dim_str, "-o"])
            .arg(parent)
            .arg(input)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ql_ok && let Some(name) = input.file_name().and_then(|n| n.to_str()) {
            let generated = parent.join(format!("{name}.png"));
            if generated.exists() {
                let ok = fs::read(&generated)
                    .ok()
                    .and_then(|b| resize_and_save_jpeg(&b, output).ok())
                    .is_some();
                let _ = fs::remove_file(&generated);
                if ok {
                    return true;
                }
            }
        }
    }

    // Linux `ffmpegthumbnailer` fallback for local MOV/MP4 videos.
    if matches!(ext, "mov" | "mp4")
        && Command::new("ffmpegthumbnailer")
            .arg("-i")
            .arg(input)
            .arg("-o")
            .arg(output)
            .args(["-s", &dim_str])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
        && output.exists()
    {
        return true;
    }

    // Linux `heif-thumbnailer` / `heif-convert` fallback for HEIC/HEIF.
    if matches!(ext, "heic" | "heif") {
        let tmp_png = output.with_extension("thumb.png");
        if Command::new("heif-thumbnailer")
            .arg(input)
            .arg(&tmp_png)
            .args(["-s", &dim_str])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
            && tmp_png.exists()
        {
            let ok = fs::read(&tmp_png)
                .ok()
                .and_then(|b| resize_and_save_jpeg(&b, output).ok())
                .is_some();
            let _ = fs::remove_file(&tmp_png);
            if ok {
                return true;
            }
        }
        let tmp_jpg = output.with_extension("full.jpg");
        let converted = Command::new("heif-convert")
            .arg(input)
            .arg(&tmp_jpg)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if converted && tmp_jpg.exists() {
            let ok = fs::read(&tmp_jpg)
                .ok()
                .and_then(|b| resize_and_save_jpeg(&b, output).ok())
                .is_some();
            let _ = fs::remove_file(&tmp_jpg);
            return ok;
        }
    }

    false
}

fn extract_exif_thumbnail(prefix: &[u8]) -> Option<Vec<u8>> {
    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(prefix))
        .ok()?;
    let offset = exif
        .get_field(exif::Tag::JPEGInterchangeFormat, exif::In::THUMBNAIL)?
        .value
        .get_uint(0)? as usize;
    let len = exif
        .get_field(exif::Tag::JPEGInterchangeFormatLength, exif::In::THUMBNAIL)?
        .value
        .get_uint(0)? as usize;

    let buf = exif.buf();
    let end = offset.checked_add(len)?;
    if end <= buf.len() && len > 0 {
        Some(buf[offset..end].to_vec())
    } else {
        None
    }
}

fn read_exif_orientation(prefix: &[u8]) -> u32 {
    exif::Reader::new()
        .read_from_container(&mut Cursor::new(prefix))
        .ok()
        .and_then(|e| e.get_field(exif::Tag::Orientation, exif::In::PRIMARY).and_then(|f| f.value.get_uint(0)))
        .unwrap_or(1)
}

fn read_exif_thumbnail_orientation(prefix: &[u8]) -> Option<u32> {
    let exif = exif::Reader::new()
        .read_from_container(&mut Cursor::new(prefix))
        .ok()?;
    let primary = exif
        .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .unwrap_or(1);
    if let Some(thumb) = exif
        .get_field(exif::Tag::Orientation, exif::In::THUMBNAIL)
        .and_then(|f| f.value.get_uint(0))
    {
        return Some(thumb);
    }
    (primary == 1).then_some(1)
}

fn apply_exif_orientation(img: image::DynamicImage, orientation: u32) -> image::DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

fn resize_and_save_jpeg(bytes: &[u8], out_path: &Path) -> Result<(), image::ImageError> {
    resize_and_save_jpeg_oriented(bytes, out_path, 1)
}

fn resize_and_save_jpeg_oriented(
    bytes: &[u8],
    out_path: &Path,
    orientation: u32,
) -> Result<(), image::ImageError> {
    let img = apply_exif_orientation(image::load_from_memory(bytes)?, orientation);
    let thumb = img.thumbnail(THUMB_MAX_DIM, THUMB_MAX_DIM);
    let mut out = fs::File::create(out_path)?;
    thumb.write_to(&mut out, ImageFormat::Jpeg)
}

/// Decodes a backed-up local image into an EXIF-oriented `DynamicImage` for AI indexing or face crops.
pub fn decode_local_image_for_ai(local_path: &Path, scratch_dir: &Path) -> Option<image::DynamicImage> {
    decode_local_image_max_dim(local_path, scratch_dir, THUMB_MAX_DIM)
}

fn decode_local_image_max_dim(
    local_path: &Path,
    scratch_dir: &Path,
    heic_max_dim: u32,
) -> Option<image::DynamicImage> {
    let ext = local_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "gif" | "tiff" | "tif" | "webp") {
        if let Ok(bytes) = fs::read(local_path) {
            let head = &bytes[..bytes.len().min(PREFIX_READ_BYTES)];
            let orient = read_exif_orientation(head);
            if let Ok(img) = image::load_from_memory(&bytes) {
                return Some(apply_exif_orientation(img, orient));
            }
        }
    }

    if matches!(
        ext.as_str(),
        "heic" | "heif" | "jpg" | "jpeg" | "png" | "gif" | "tiff" | "tif" | "webp"
    ) {
        let _ = fs::create_dir_all(scratch_dir);
        let tmp_out = scratch_dir.join(format!("ai_dec_{:?}.jpg", std::thread::current().id()));
        let ok = os_thumbnail_for_media_dim(local_path, &tmp_out, &ext, heic_max_dim);
        let decoded = if ok {
            fs::read(&tmp_out).ok().and_then(|bytes| {
                let head = &bytes[..bytes.len().min(PREFIX_READ_BYTES)];
                let orient = read_exif_orientation(head);
                image::load_from_memory(&bytes)
                    .ok()
                    .map(|img| apply_exif_orientation(img, orient))
            })
        } else {
            None
        };
        let _ = fs::remove_file(&tmp_out);
        return decoded;
    }

    None
}

/// Generates and caches a 192x192 JPEG cropped face portrait from a local backed-up image.
pub fn ensure_face_avatar(
    backup_dir: &Path,
    cache_dir: &Path,
    cluster_id: i64,
    dest_name: &str,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> Option<PathBuf> {
    let faces_dir = cache_dir.join("faces");
    let _ = fs::create_dir_all(&faces_dir);
    let mut hasher = blake3::Hasher::new();
    hasher.update(dest_name.as_bytes());
    hasher.update(&x.to_le_bytes());
    hasher.update(&y.to_le_bytes());
    hasher.update(&w.to_le_bytes());
    hasher.update(&h.to_le_bytes());
    let key = &hasher.finalize().to_hex()[..16];
    let out_path = faces_dir.join(format!("c{cluster_id}_{key}.jpg"));
    if out_path.exists() {
        return Some(out_path);
    }
    let local_path = backup_dir.join(dest_name);
    if !local_path.exists() {
        return None;
    }
    let img = decode_local_image_max_dim(&local_path, &faces_dir, 768)?;
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    if iw < 1.0 || ih < 1.0 {
        return None;
    }
    // Crop square around normalized face center with 45% head/shoulder padding.
    let cx = (x + w * 0.5).clamp(0.0, 1.0) * iw;
    let cy = (y + h * 0.5).clamp(0.0, 1.0) * ih;
    let side_px = ((w * iw).max(h * ih) * 1.9).clamp(64.0, iw.min(ih));
    let crop_x = (cx - side_px * 0.5).clamp(0.0, (iw - side_px).max(0.0)).round() as u32;
    let crop_y = (cy - side_px * 0.5).clamp(0.0, (ih - side_px).max(0.0)).round() as u32;
    let crop_w = (side_px.round() as u32).min(img.width().saturating_sub(crop_x)).max(1);
    let crop_h = (side_px.round() as u32).min(img.height().saturating_sub(crop_y)).max(1);
    let cropped = img.crop_imm(crop_x, crop_y, crop_w, crop_h);
    let avatar = cropped.thumbnail(192, 192);
    let mut f = fs::File::create(&out_path).ok()?;
    avatar.write_to(&mut f, ImageFormat::Jpeg).ok()?;
    Some(out_path)
}

/// Generates cropped square face avatars in parallel via `rayon`, invoking `on_ready` per avatar.
pub fn generate_face_avatars_streaming<F>(
    backup_dir: &Path,
    cache_dir: &Path,
    items: Vec<(i64, String, f32, f32, f32, f32)>,
    on_ready: F,
) where
    F: Fn(i64, PathBuf) + Send + Sync,
{
    items.into_par_iter().for_each(|(cid, dest, x, y, w, h)| {
        if let Some(path) = ensure_face_avatar(backup_dir, cache_dir, cid, &dest, x, y, w, h) {
            on_ready(cid, path);
        }
    });
}

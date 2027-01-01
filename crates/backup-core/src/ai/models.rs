//! On-demand verified downloader & Opt-Out cleaner for MobileCLIP2 ONNX models and ONNX Runtime.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use tar::Archive;
use zip::ZipArchive;

use crate::BackupError;

pub const MODEL_ID: &str = "mobileclip2-s0-onnx";
pub const VISION_MODEL_FILE: &str = "vision_model.onnx";
pub const TEXT_MODEL_FILE: &str = "text_model_quantized.onnx";
pub const TOKENIZER_FILE: &str = "tokenizer.json";
pub const FACE_DET_MODEL_FILE: &str = "det_500m.onnx";
pub const FACE_REC_MODEL_FILE: &str = "w600k_mbf.onnx";
const PENDING_DELETE_MARKER: &str = ".pending_delete";

#[derive(Clone, Copy)]
struct ModelAsset {
    filename: &'static str,
    url: &'static str,
    expected_bytes: u64,
    sha256: &'static str,
}

const MODEL_ASSETS: &[ModelAsset] = &[
    ModelAsset {
        filename: VISION_MODEL_FILE,
        url: "https://huggingface.co/felixhrdyn/mobileclip2-s0-onnx/resolve/main/vision_model.onnx",
        expected_bytes: 45_555_784,
        sha256: "13d20ebfa8a8f63890eb2727fe4dc63009ff970f43e0f7d9d2ed999659f70c8a",
    },
    ModelAsset {
        filename: TEXT_MODEL_FILE,
        url: "https://huggingface.co/felixhrdyn/mobileclip2-s0-onnx/resolve/main/text_model_quantized.onnx",
        expected_bytes: 64_326_073,
        sha256: "4eac03c0dde9e1ed782b91ce9e50f2819e1f062eed0f19b9d4ca72154026cfee",
    },
    ModelAsset {
        filename: TOKENIZER_FILE,
        url: "https://huggingface.co/felixhrdyn/mobileclip2-s0-onnx/resolve/main/tokenizer.json",
        expected_bytes: 2_224_041,
        sha256: "b556ac8c99757ffb677208af34bc8c6721572114111a6e0aaf5fa69ff0b8d842",
    },
    ModelAsset {
        filename: FACE_DET_MODEL_FILE,
        url: "https://huggingface.co/WePrompt/buffalo_sc/resolve/main/det_500m.onnx",
        expected_bytes: 2_524_817,
        sha256: "5e4447f50245bbd7966bd6c0fa52938c61474a04ec7def48753668a9d8b4ea3a",
    },
    ModelAsset {
        filename: FACE_REC_MODEL_FILE,
        url: "https://huggingface.co/WePrompt/buffalo_sc/resolve/main/w600k_mbf.onnx",
        expected_bytes: 13_616_099,
        sha256: "9cc6e4a75f0e2bf0b1aed94578f144d15175f357bdc05e815e5c4a02b319eb4f",
    },
];

#[derive(Clone, Copy)]
struct OrtArchiveSpec {
    url: &'static str,
    expected_bytes: u64,
    sha256: &'static str,
    is_zip: bool,
    primary_lib_name: &'static str,
}

fn current_ort_spec() -> Option<OrtArchiveSpec> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(OrtArchiveSpec {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-osx-arm64-1.31.0.tgz",
            expected_bytes: 36_549_009,
            sha256: "1031b36dd3bdaa8d976a6130d9cf2a05e9be320b93ae804f8427b91dc3432afc",
            is_zip: false,
            primary_lib_name: "libonnxruntime.dylib",
        })
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        Some(OrtArchiveSpec {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-win-x64-1.31.0.zip",
            expected_bytes: 82_887_349,
            sha256: "3958d8a4498c6b5b557f4160692c1b4ffd0de3cb48f8c39f9d34bb31e433db06",
            is_zip: true,
            primary_lib_name: "onnxruntime.dll",
        })
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        Some(OrtArchiveSpec {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-win-arm64-1.31.0.zip",
            expected_bytes: 85_806_468,
            sha256: "ef6206fa8d6975878d93a97035d280240ce5764c126a7430e5427e18923316d5",
            is_zip: true,
            primary_lib_name: "onnxruntime.dll",
        })
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(OrtArchiveSpec {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-linux-x64-1.31.0.tgz",
            expected_bytes: 11_408_003,
            sha256: "cc5c72baf5ae5c8238a6841f0897227be2d02826b9cf98eaf02fdefaeeb03a57",
            is_zip: false,
            primary_lib_name: "libonnxruntime.so",
        })
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(OrtArchiveSpec {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-linux-aarch64-1.31.0.tgz",
            expected_bytes: 10_331_104,
            sha256: "c5b8b3cca31f3d643a3b313b8f42e2d0f16a4fcefd02cda343d97bd5306afaab",
            is_zip: false,
            primary_lib_name: "libonnxruntime.so",
        })
    } else {
        None
    }
}

/// Returns `<cache_dir>/uphotobackup/ai`, never inside the app bundle or backup folder.
pub fn ai_cache_dir() -> PathBuf {
    dirs::cache_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("uphotobackup")
        .join("ai")
}

pub fn vision_model_path(dir: &Path) -> PathBuf {
    dir.join(VISION_MODEL_FILE)
}

pub fn text_model_path(dir: &Path) -> PathBuf {
    dir.join(TEXT_MODEL_FILE)
}

pub fn tokenizer_path(dir: &Path) -> PathBuf {
    dir.join(TOKENIZER_FILE)
}

pub fn face_det_model_path(dir: &Path) -> PathBuf {
    dir.join(FACE_DET_MODEL_FILE)
}

pub fn face_rec_model_path(dir: &Path) -> PathBuf {
    dir.join(FACE_REC_MODEL_FILE)
}

pub fn ort_library_path(dir: &Path) -> Option<PathBuf> {
    current_ort_spec().map(|s| dir.join(s.primary_lib_name))
}

/// True when core CLIP + ORT exist on disk (use `is_face_ai_ready_in` for face models).
pub fn is_ai_ready_in(dir: &Path) -> bool {
    if dir.join(PENDING_DELETE_MARKER).exists() {
        return false;
    }
    let Some(ort_path) = ort_library_path(dir) else {
        return false;
    };
    vision_model_path(dir).exists()
        && text_model_path(dir).exists()
        && tokenizer_path(dir).exists()
        && ort_path.exists()
}

pub fn is_face_ai_ready_in(dir: &Path) -> bool {
    is_ai_ready_in(dir)
        && face_det_model_path(dir).exists()
        && face_rec_model_path(dir).exists()
}

pub fn is_ai_ready() -> bool {
    is_ai_ready_in(&ai_cache_dir())
}

pub fn is_face_ai_ready() -> bool {
    is_face_ai_ready_in(&ai_cache_dir())
}

/// Total bytes currently used in `dir` by downloaded AI models & runtime.
pub fn ai_disk_usage_bytes_in(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(|e| e.ok())
        .filter_map(|e| e.metadata().ok())
        .filter(|m| m.is_file())
        .map(|m| m.len())
        .sum()
}

pub fn ai_disk_usage_bytes() -> u64 {
    ai_disk_usage_bytes_in(&ai_cache_dir())
}

/// Deletes any files left over from a prior Windows opt-out where DLL unload waited for exit.
pub fn cleanup_pending_deletes() {
    let dir = ai_cache_dir();
    if dir.join(PENDING_DELETE_MARKER).exists() {
        let _ = fs::remove_dir_all(&dir);
    }
}

/// Removes downloaded AI models and ONNX Runtime for clean Opt-Out.
///
/// On Windows, if `onnxruntime.dll` is currently memory-mapped by this worker process,
/// all `.onnx`/`.json` weights are deleted immediately and a `.pending_delete` marker
/// finishes removing the DLL on next startup.
pub fn delete_ai_assets_in(dir: &Path) -> Result<u64, BackupError> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut deferred_dll = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            if fs::remove_dir_all(&path).is_err() {
                deferred_dll = true;
            }
        } else if fs::remove_file(&path).is_err() {
            deferred_dll = true;
        }
    }
    if deferred_dll {
        let _ = fs::write(dir.join(PENDING_DELETE_MARKER), b"1");
    } else {
        let _ = fs::remove_dir(dir);
    }
    Ok(ai_disk_usage_bytes_in(dir))
}

pub fn delete_ai_assets() -> Result<u64, BackupError> {
    delete_ai_assets_in(&ai_cache_dir())
}

/// Downloads missing models and ONNX Runtime into `ai_cache_dir()`, verifying SHA-256 checksums.
pub async fn ensure_ai_assets_downloaded<F>(
    on_progress: F,
    cancel: &tokio::sync::watch::Receiver<bool>,
) -> Result<PathBuf, BackupError>
where
    F: Fn(u64, u64, String) + Send + Sync,
{
    let spec = current_ort_spec().ok_or_else(|| {
        BackupError::Device("On-device AI runtime is not supported on this CPU/OS architecture".into())
    })?;
    let dir = ai_cache_dir();
    if dir.join(PENDING_DELETE_MARKER).exists() {
        let _ = fs::remove_file(dir.join(PENDING_DELETE_MARKER));
    }
    fs::create_dir_all(&dir)?;

    let mut total_bytes: u64 = MODEL_ASSETS
        .iter()
        .filter(|a| !dir.join(a.filename).exists())
        .map(|a| a.expected_bytes)
        .sum();
    let need_ort = !dir.join(spec.primary_lib_name).exists();
    if need_ort {
        total_bytes += spec.expected_bytes;
    }

    if total_bytes == 0 {
        return Ok(dir);
    }

    let client = reqwest::Client::builder()
        .user_agent("UniversalPhotoBackup/0.1")
        .build()
        .map_err(|e| BackupError::Device(format!("HTTP client init failed: {e}")))?;

    let mut downloaded_so_far: u64 = 0;

    for asset in MODEL_ASSETS {
        let dest = dir.join(asset.filename);
        if dest.exists() {
            continue;
        }
        let tmp = dir.join(format!("{}.part", asset.filename));
        download_verified_file(
            &client,
            asset.url,
            &tmp,
            asset.sha256,
            asset.filename,
            downloaded_so_far,
            total_bytes,
            &on_progress,
            cancel,
        )
        .await?;
        fs::rename(&tmp, &dest)?;
        downloaded_so_far += asset.expected_bytes;
    }

    if need_ort {
        let archive_ext = if spec.is_zip { "zip" } else { "tgz" };
        let archive_tmp = dir.join(format!("onnxruntime.{archive_ext}.part"));
        download_verified_file(
            &client,
            spec.url,
            &archive_tmp,
            spec.sha256,
            "onnxruntime",
            downloaded_so_far,
            total_bytes,
            &on_progress,
            cancel,
        )
        .await?;

        let extract_dir = dir.clone();
        let archive_clone = archive_tmp.clone();
        tokio::task::spawn_blocking(move || extract_ort_libraries(&archive_clone, &extract_dir, spec))
            .await
            .map_err(|e| BackupError::Device(format!("ORT extraction task panicked: {e}")))??;
        let _ = fs::remove_file(&archive_tmp);
    }

    Ok(dir)
}

#[allow(clippy::too_many_arguments)]
async fn download_verified_file<F>(
    client: &reqwest::Client,
    url: &str,
    tmp_path: &Path,
    expected_sha256: &str,
    label: &str,
    base_downloaded: u64,
    total_bytes: u64,
    on_progress: &F,
    cancel: &tokio::sync::watch::Receiver<bool>,
) -> Result<(), BackupError>
where
    F: Fn(u64, u64, String) + Send + Sync,
{
    let mut resp = client
        .get(url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| BackupError::Device(format!("Failed downloading {label}: {e}")))?;

    let mut file = fs::File::create(tmp_path)?;
    let mut hasher = Sha256::new();
    let mut file_bytes: u64 = 0;

    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| BackupError::Device(format!("Download interrupted for {label}: {e}")))?
    {
        if *cancel.borrow() {
            drop(file);
            let _ = fs::remove_file(tmp_path);
            return Err(BackupError::Device("AI download cancelled".into()));
        }
        file.write_all(&chunk)?;
        hasher.update(&chunk);
        file_bytes += chunk.len() as u64;
        on_progress(base_downloaded + file_bytes, total_bytes, label.to_string());
    }
    file.flush()?;
    drop(file);

    let digest = hasher.finalize();
    let actual_sha: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
        let _ = fs::remove_file(tmp_path);
        return Err(BackupError::Device(format!(
            "Checksum mismatch for {label}: expected {expected_sha256}, got {actual_sha}"
        )));
    }
    Ok(())
}

fn extract_ort_libraries(
    archive_path: &Path,
    out_dir: &Path,
    spec: OrtArchiveSpec,
) -> Result<(), BackupError> {
    if spec.is_zip {
        let file = fs::File::open(archive_path)?;
        let mut zip = ZipArchive::new(file)
            .map_err(|e| BackupError::Device(format!("Invalid ONNX Runtime zip: {e}")))?;
        for i in 0..zip.len() {
            let mut entry = zip
                .by_index(i)
                .map_err(|e| BackupError::Device(format!("Zip entry error: {e}")))?;
            if entry.is_dir() {
                continue;
            }
            let norm_path = entry.name().replace('\\', "/");
            if norm_path.contains(".dSYM/") || !norm_path.contains("/lib/") {
                continue;
            }
            let Some(name) = Path::new(&norm_path).file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_runtime_shared_lib(name) {
                let target_name = canonical_lib_filename(name, spec.primary_lib_name).to_string();
                let tmp = out_dir.join(format!("{target_name}.tmp"));
                let mut out = fs::File::create(&tmp)?;
                std::io::copy(&mut entry, &mut out)?;
                out.flush()?;
                fs::rename(&tmp, out_dir.join(&target_name))?;
            }
        }
    } else {
        let file = fs::File::open(archive_path)?;
        let gz = GzDecoder::new(file);
        let mut tar = Archive::new(gz);
        let entries = tar
            .entries()
            .map_err(|e| BackupError::Device(format!("Invalid ONNX Runtime tgz: {e}")))?;
        for entry_res in entries {
            let mut entry = entry_res?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path()?.into_owned();
            let norm_path = path.to_string_lossy().replace('\\', "/");
            if norm_path.contains(".dSYM/") || !norm_path.contains("/lib/") {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_runtime_shared_lib(name) {
                let target_name = canonical_lib_filename(name, spec.primary_lib_name);
                let tmp = out_dir.join(format!("{target_name}.tmp"));
                let mut out = fs::File::create(&tmp)?;
                std::io::copy(&mut entry, &mut out)?;
                out.flush()?;
                fs::rename(&tmp, out_dir.join(target_name))?;
            }
        }
    }

    if !out_dir.join(spec.primary_lib_name).exists() {
        return Err(BackupError::Device(format!(
            "Extracted ONNX Runtime archive did not contain {}",
            spec.primary_lib_name
        )));
    }
    Ok(())
}

fn is_runtime_shared_lib(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.starts_with("libonnxruntime") && (lower.ends_with(".dylib") || lower.ends_with(".so") || lower.contains(".so.")))
        || (lower.starts_with("onnxruntime") && lower.ends_with(".dll"))
}

fn canonical_lib_filename<'a>(name: &'a str, primary_lib_name: &'a str) -> &'a str {
    if name.starts_with("libonnxruntime.") && (name.ends_with(".dylib") || name.contains(".so")) {
        primary_lib_name
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_and_delete_roundtrip_in_temp_dir() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_ai_ready_in(tmp.path()));

        if let Some(ort_path) = ort_library_path(tmp.path()) {
            fs::write(vision_model_path(tmp.path()), b"vision").unwrap();
            fs::write(text_model_path(tmp.path()), b"text").unwrap();
            fs::write(tokenizer_path(tmp.path()), b"tok").unwrap();
            fs::write(ort_path, b"ort").unwrap();

            assert!(is_ai_ready_in(tmp.path()));
            assert!(!is_face_ai_ready_in(tmp.path()));
            fs::write(face_det_model_path(tmp.path()), b"det").unwrap();
            fs::write(face_rec_model_path(tmp.path()), b"rec").unwrap();
            assert!(is_face_ai_ready_in(tmp.path()));

            assert!(ai_disk_usage_bytes_in(tmp.path()) > 0);
            let remaining = delete_ai_assets_in(tmp.path()).unwrap();
            assert_eq!(remaining, 0);
            assert!(!is_ai_ready_in(tmp.path()));
        }
    }
}

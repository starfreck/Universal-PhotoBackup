//! On-demand verified downloader & Opt-Out cleaner for dual AI model packs and ONNX Runtime.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tar::Archive;
use zip::ZipArchive;

use crate::BackupError;

pub const MODEL_ID: &str = "mobileclip2-s0-onnx";
const PENDING_DELETE_MARKER: &str = ".pending_delete";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelPack {
    #[default]
    Light,
    Accurate,
    Ultra,
}

impl ModelPack {
    pub fn id(self) -> &'static str {
        match self {
            ModelPack::Light => "light",
            ModelPack::Accurate => "accurate",
            ModelPack::Ultra => "ultra",
        }
    }

    pub fn from_id(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "accurate" => ModelPack::Accurate,
            "ultra" => ModelPack::Ultra,
            _ => ModelPack::Light,
        }
    }

    pub fn model_id(self) -> &'static str {
        match self {
            ModelPack::Light => "mobileclip2-s0-onnx",
            ModelPack::Accurate => "mobileclip2-s2-onnx",
            ModelPack::Ultra => "mobileclip2-l-14-onnx",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ModelPack::Light => "Light / Fast",
            ModelPack::Accurate => "Accurate",
            ModelPack::Ultra => "Ultra",
        }
    }

    pub fn image_size(self) -> u32 {
        match self {
            ModelPack::Ultra => 224,
            _ => 256,
        }
    }

    pub fn image_norm(self) -> ([f32; 3], [f32; 3]) {
        match self {
            ModelPack::Ultra => (
                [0.48145466, 0.4578275, 0.40821073],
                [0.26862954, 0.26130258, 0.27577711],
            ),
            _ => ([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]),
        }
    }

    pub fn vision_file(self) -> &'static str {
        match self {
            ModelPack::Ultra => "vision_model_int8.onnx",
            _ => "vision_model.onnx",
        }
    }

    pub fn text_file(self) -> &'static str {
        match self {
            ModelPack::Light => "text_model_quantized.onnx",
            ModelPack::Accurate | ModelPack::Ultra => "text_model_int8.onnx",
        }
    }

    pub fn tokenizer_file(self) -> &'static str {
        "tokenizer.json"
    }

    pub fn face_det_file(self) -> &'static str {
        match self {
            ModelPack::Light => "det_500m.onnx",
            ModelPack::Accurate => "det_10g.onnx",
            ModelPack::Ultra => "scrfd_10g_bnkps.onnx",
        }
    }

    pub fn face_rec_file(self) -> &'static str {
        match self {
            ModelPack::Light => "w600k_mbf.onnx",
            ModelPack::Accurate => "w600k_r50.onnx",
            ModelPack::Ultra => "glintr100.onnx",
        }
    }

    pub fn assets(self) -> &'static [ModelAsset] {
        match self {
            ModelPack::Light => LIGHT_ASSETS,
            ModelPack::Accurate => ACCURATE_ASSETS,
            ModelPack::Ultra => ULTRA_ASSETS,
        }
    }
}

#[derive(Clone, Copy)]
pub struct ModelAsset {
    pub filename: &'static str,
    pub url: &'static str,
    pub expected_bytes: u64,
    pub sha256: &'static str,
}

const LIGHT_ASSETS: &[ModelAsset] = &[
    ModelAsset {
        filename: "vision_model.onnx",
        url: "https://huggingface.co/felixhrdyn/mobileclip2-s0-onnx/resolve/main/vision_model.onnx",
        expected_bytes: 45_555_784,
        sha256: "13d20ebfa8a8f63890eb2727fe4dc63009ff970f43e0f7d9d2ed999659f70c8a",
    },
    ModelAsset {
        filename: "text_model_quantized.onnx",
        url: "https://huggingface.co/felixhrdyn/mobileclip2-s0-onnx/resolve/main/text_model_quantized.onnx",
        expected_bytes: 64_326_073,
        sha256: "4eac03c0dde9e1ed782b91ce9e50f2819e1f062eed0f19b9d4ca72154026cfee",
    },
    ModelAsset {
        filename: "tokenizer.json",
        url: "https://huggingface.co/felixhrdyn/mobileclip2-s0-onnx/resolve/main/tokenizer.json",
        expected_bytes: 2_224_041,
        sha256: "b556ac8c99757ffb677208af34bc8c6721572114111a6e0aaf5fa69ff0b8d842",
    },
    ModelAsset {
        filename: "det_500m.onnx",
        url: "https://huggingface.co/WePrompt/buffalo_sc/resolve/main/det_500m.onnx",
        expected_bytes: 2_524_817,
        sha256: "5e4447f50245bbd7966bd6c0fa52938c61474a04ec7def48753668a9d8b4ea3a",
    },
    ModelAsset {
        filename: "w600k_mbf.onnx",
        url: "https://huggingface.co/WePrompt/buffalo_sc/resolve/main/w600k_mbf.onnx",
        expected_bytes: 13_616_099,
        sha256: "9cc6e4a75f0e2bf0b1aed94578f144d15175f357bdc05e815e5c4a02b319eb4f",
    },
];

const ACCURATE_ASSETS: &[ModelAsset] = &[
    ModelAsset {
        filename: "vision_model.onnx",
        url: "https://huggingface.co/AX1Y2JP/MobileCLIP2-S2-ONNX/resolve/main/onnx/vision_model.onnx",
        expected_bytes: 142_938_086,
        sha256: "b3ecb48756590b0330baf3bdb4a6a88aff6aaafbfa6ca914d3baeec49443b719",
    },
    ModelAsset {
        filename: "text_model_int8.onnx",
        url: "https://huggingface.co/AX1Y2JP/MobileCLIP2-S2-ONNX/resolve/main/onnx/text_model_int8.onnx",
        expected_bytes: 95_943_959,
        sha256: "48ac4170a98da836cfe1b3a845f88ca780a4f1f96f396a59248d10faf2b9dae4",
    },
    ModelAsset {
        filename: "tokenizer.json",
        url: "https://huggingface.co/AX1Y2JP/MobileCLIP2-S2-ONNX/resolve/main/tokenizer.json",
        expected_bytes: 1_878_452,
        sha256: "d297d752c67fbf7a1248a461dc4c0505a92cc131a92142fd5b61dfa8911913ab",
    },
    ModelAsset {
        filename: "det_10g.onnx",
        url: "https://huggingface.co/WePrompt/buffalo_l/resolve/main/det_10g.onnx",
        expected_bytes: 16_923_827,
        sha256: "5838f7fe053675b1c7a08b633df49e7af5495cee0493c7dcf6697200b85b5b91",
    },
    ModelAsset {
        filename: "w600k_r50.onnx",
        url: "https://huggingface.co/WePrompt/buffalo_l/resolve/main/w600k_r50.onnx",
        expected_bytes: 174_383_860,
        sha256: "4c06341c33c2ca1f86781dab0e829f88ad5b64be9fba56e56bc9ebdefc619e43",
    },
];

const ULTRA_ASSETS: &[ModelAsset] = &[
    ModelAsset {
        filename: "vision_model_int8.onnx",
        url: "https://huggingface.co/AX1Y2JP/MobileCLIP2-L-14-ONNX/resolve/main/onnx/vision_model_int8.onnx",
        expected_bytes: 347_764_569,
        sha256: "f5b2652eaceab44b61922a15cbb4d69797cbe66a400376d767fe6f45c900ec89",
    },
    ModelAsset {
        filename: "text_model_int8.onnx",
        url: "https://huggingface.co/AX1Y2JP/MobileCLIP2-L-14-ONNX/resolve/main/onnx/text_model_int8.onnx",
        expected_bytes: 196_200_776,
        sha256: "596ab12dfbc3597f9fde0f7dc6eda54e7f155fc423ef76cfc912a16aee4c956b",
    },
    ModelAsset {
        filename: "tokenizer.json",
        url: "https://huggingface.co/AX1Y2JP/MobileCLIP2-L-14-ONNX/resolve/main/tokenizer.json",
        expected_bytes: 1_878_452,
        sha256: "d297d752c67fbf7a1248a461dc4c0505a92cc131a92142fd5b61dfa8911913ab",
    },
    ModelAsset {
        filename: "scrfd_10g_bnkps.onnx",
        url: "https://huggingface.co/DIAMONIK7777/antelopev2/resolve/main/scrfd_10g_bnkps.onnx",
        expected_bytes: 16_923_827,
        sha256: "5838f7fe053675b1c7a08b633df49e7af5495cee0493c7dcf6697200b85b5b91",
    },
    ModelAsset {
        filename: "glintr100.onnx",
        url: "https://huggingface.co/DIAMONIK7777/antelopev2/resolve/main/glintr100.onnx",
        expected_bytes: 260_665_334,
        sha256: "4ab1d6435d639628a6f3e5008dd4f929edf4c4124b1a7169e1048f9fef534cdf",
    },
];

#[derive(Clone, Copy)]
struct OrtArchiveSpec {
    url: &'static str,
    expected_bytes: u64,
    sha256: &'static str,
    is_zip: bool,
    primary_lib_name: &'static str,
    extract_prefix: &'static str,
}

fn current_ort_spec() -> Option<OrtArchiveSpec> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        Some(OrtArchiveSpec {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-osx-arm64-1.31.0.tgz",
            expected_bytes: 36_549_009,
            sha256: "1031b36dd3bdaa8d976a6130d9cf2a05e9be320b93ae804f8427b91dc3432afc",
            is_zip: false,
            primary_lib_name: "libonnxruntime.dylib",
            extract_prefix: "/lib/",
        })
    } else if cfg!(all(target_os = "windows", target_arch = "x86_64")) {
        // DirectML-enabled ONNX Runtime DLLs from Microsoft's official NuGet package.
        Some(OrtArchiveSpec {
            url: "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.directml/1.24.4/microsoft.ml.onnxruntime.directml.1.24.4.nupkg",
            expected_bytes: 12_458_649,
            sha256: "57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681",
            is_zip: true,
            primary_lib_name: "onnxruntime.dll",
            extract_prefix: "runtimes/win-x64/native/",
        })
    } else if cfg!(all(target_os = "windows", target_arch = "aarch64")) {
        Some(OrtArchiveSpec {
            url: "https://api.nuget.org/v3-flatcontainer/microsoft.ml.onnxruntime.directml/1.24.4/microsoft.ml.onnxruntime.directml.1.24.4.nupkg",
            expected_bytes: 12_458_649,
            sha256: "57e9f11b73437bef7a309496135d4c1f96b1a8e9ddba60013fa27bfc1d788681",
            is_zip: true,
            primary_lib_name: "onnxruntime.dll",
            extract_prefix: "runtimes/win-arm64/native/",
        })
    } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        Some(OrtArchiveSpec {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-linux-x64-1.31.0.tgz",
            expected_bytes: 11_408_003,
            sha256: "cc5c72baf5ae5c8238a6841f0897227be2d02826b9cf98eaf02fdefaeeb03a57",
            is_zip: false,
            primary_lib_name: "libonnxruntime.so",
            extract_prefix: "/lib/",
        })
    } else if cfg!(all(target_os = "linux", target_arch = "aarch64")) {
        Some(OrtArchiveSpec {
            url: "https://github.com/microsoft/onnxruntime/releases/download/v1.31.0/onnxruntime-linux-aarch64-1.31.0.tgz",
            expected_bytes: 10_331_104,
            sha256: "c5b8b3cca31f3d643a3b313b8f42e2d0f16a4fcefd02cda343d97bd5306afaab",
            is_zip: false,
            primary_lib_name: "libonnxruntime.so",
            extract_prefix: "/lib/",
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

/// Returns `<ai_root>/<pack_id>`.
pub fn pack_dir_in(ai_root: &Path, pack: ModelPack) -> PathBuf {
    ai_root.join(pack.id())
}

pub fn vision_model_path_for(ai_root: &Path, pack: ModelPack) -> PathBuf {
    pack_dir_in(ai_root, pack).join(pack.vision_file())
}

pub fn text_model_path_for(ai_root: &Path, pack: ModelPack) -> PathBuf {
    pack_dir_in(ai_root, pack).join(pack.text_file())
}

pub fn tokenizer_path_for(ai_root: &Path, pack: ModelPack) -> PathBuf {
    pack_dir_in(ai_root, pack).join(pack.tokenizer_file())
}

pub fn face_det_model_path_for(ai_root: &Path, pack: ModelPack) -> PathBuf {
    pack_dir_in(ai_root, pack).join(pack.face_det_file())
}

pub fn face_rec_model_path_for(ai_root: &Path, pack: ModelPack) -> PathBuf {
    pack_dir_in(ai_root, pack).join(pack.face_rec_file())
}

pub fn ort_library_path(ai_root: &Path) -> Option<PathBuf> {
    current_ort_spec().map(|s| ai_root.join(s.primary_lib_name))
}

/// Moves legacy root-level `light` model weights into `<ai_root>/light/` once without re-downloading.
pub fn migrate_legacy_light_assets_in(ai_root: &Path) {
    let dest_dir = pack_dir_in(ai_root, ModelPack::Light);
    let mut need_dir = false;
    for asset in LIGHT_ASSETS {
        let old = ai_root.join(asset.filename);
        let new = dest_dir.join(asset.filename);
        if old.is_file() && !new.exists() {
            if !need_dir {
                if fs::create_dir_all(&dest_dir).is_err() {
                    return;
                }
                need_dir = true;
            }
            let _ = fs::rename(&old, &new);
        }
    }
}

pub fn migrate_legacy_light_assets() {
    migrate_legacy_light_assets_in(&ai_cache_dir());
}

/// True when core CLIP + shared ORT exist for `pack`.
pub fn is_pack_ready_in(ai_root: &Path, pack: ModelPack) -> bool {
    if ai_root.join(PENDING_DELETE_MARKER).exists() {
        return false;
    }
    let Some(ort_path) = ort_library_path(ai_root) else {
        return false;
    };
    vision_model_path_for(ai_root, pack).exists()
        && text_model_path_for(ai_root, pack).exists()
        && tokenizer_path_for(ai_root, pack).exists()
        && ort_path.exists()
}

pub fn is_pack_face_ready_in(ai_root: &Path, pack: ModelPack) -> bool {
    is_pack_ready_in(ai_root, pack)
        && face_det_model_path_for(ai_root, pack).exists()
        && face_rec_model_path_for(ai_root, pack).exists()
}

pub fn is_pack_ready(pack: ModelPack) -> bool {
    is_pack_ready_in(&ai_cache_dir(), pack)
}

pub fn is_pack_face_ready(pack: ModelPack) -> bool {
    is_pack_face_ready_in(&ai_cache_dir(), pack)
}

pub fn is_ai_ready() -> bool {
    is_pack_ready(ModelPack::Light)
        || is_pack_ready(ModelPack::Accurate)
        || is_pack_ready(ModelPack::Ultra)
}

pub fn is_face_ai_ready() -> bool {
    is_pack_face_ready(ModelPack::Light)
        || is_pack_face_ready(ModelPack::Accurate)
        || is_pack_face_ready(ModelPack::Ultra)
}

fn dir_files_bytes(dir: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut sum = 0u64;
    for entry in entries.filter_map(|e| e.ok()) {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            sum += meta.len();
        } else if meta.is_dir() {
            sum += dir_files_bytes(&entry.path());
        }
    }
    sum
}

pub fn pack_disk_usage_bytes_in(ai_root: &Path, pack: ModelPack) -> u64 {
    dir_files_bytes(&pack_dir_in(ai_root, pack))
}

pub fn pack_disk_usage_bytes(pack: ModelPack) -> u64 {
    pack_disk_usage_bytes_in(&ai_cache_dir(), pack)
}

/// Total bytes currently used across all packs and shared ONNX Runtime libraries.
pub fn ai_disk_usage_bytes_in(ai_root: &Path) -> u64 {
    dir_files_bytes(ai_root)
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

/// Deletes only the specified model pack subfolder, keeping shared ORT if the other pack exists.
pub fn delete_pack_assets_in(ai_root: &Path, pack: ModelPack) -> Result<u64, BackupError> {
    let pdir = pack_dir_in(ai_root, pack);
    if pdir.exists() {
        fs::remove_dir_all(&pdir)?;
    }
    Ok(ai_disk_usage_bytes_in(ai_root))
}

pub fn delete_pack_assets(pack: ModelPack) -> Result<u64, BackupError> {
    delete_pack_assets_in(&ai_cache_dir(), pack)
}

/// Removes all downloaded AI model packs and ONNX Runtime for clean Opt-Out.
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

/// Downloads missing models for `pack` into `<ai_cache_dir>/<pack>/` and shared ONNX Runtime into `<ai_cache_dir>/`.
pub async fn ensure_pack_assets_downloaded<F>(
    pack: ModelPack,
    on_progress: F,
    cancel: &tokio::sync::watch::Receiver<bool>,
) -> Result<PathBuf, BackupError>
where
    F: Fn(u64, u64, String) + Send + Sync,
{
    let spec = current_ort_spec().ok_or_else(|| {
        BackupError::Device("On-device AI runtime is not supported on this CPU/OS architecture".into())
    })?;
    let ai_root = ai_cache_dir();
    if ai_root.join(PENDING_DELETE_MARKER).exists() {
        let _ = fs::remove_file(ai_root.join(PENDING_DELETE_MARKER));
    }
    migrate_legacy_light_assets_in(&ai_root);

    let pdir = pack_dir_in(&ai_root, pack);
    fs::create_dir_all(&pdir)?;

    let assets = pack.assets();
    let mut total_bytes: u64 = assets
        .iter()
        .filter(|a| !pdir.join(a.filename).exists())
        .map(|a| a.expected_bytes)
        .sum();
    let need_ort = !ai_root.join(spec.primary_lib_name).exists();
    if need_ort {
        total_bytes += spec.expected_bytes;
    }

    if total_bytes == 0 {
        return Ok(ai_root);
    }

    let client = reqwest::Client::builder()
        .user_agent("UniversalPhotoBackup/0.2")
        .build()
        .map_err(|e| BackupError::Device(format!("HTTP client init failed: {e}")))?;

    let mut downloaded_so_far: u64 = 0;

    for asset in assets {
        let dest = pdir.join(asset.filename);
        if dest.exists() {
            continue;
        }
        let tmp = pdir.join(format!("{}.part", asset.filename));
        download_verified_file(
            &client,
            asset.url,
            &tmp,
            asset.expected_bytes,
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
        let archive_tmp = ai_root.join(format!("onnxruntime.{archive_ext}.part"));
        download_verified_file(
            &client,
            spec.url,
            &archive_tmp,
            spec.expected_bytes,
            spec.sha256,
            "onnxruntime",
            downloaded_so_far,
            total_bytes,
            &on_progress,
            cancel,
        )
        .await?;

        let extract_dir = ai_root.clone();
        let archive_clone = archive_tmp.clone();
        tokio::task::spawn_blocking(move || extract_ort_libraries(&archive_clone, &extract_dir, spec))
            .await
            .map_err(|e| BackupError::Device(format!("ORT extraction task panicked: {e}")))??;
        let _ = fs::remove_file(&archive_tmp);
    }

    Ok(ai_root)
}

#[allow(clippy::too_many_arguments)]
async fn download_verified_file<F>(
    client: &reqwest::Client,
    url: &str,
    tmp_path: &Path,
    expected_bytes: u64,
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

    if expected_bytes > 0 && file_bytes != expected_bytes {
        let _ = fs::remove_file(tmp_path);
        return Err(BackupError::Device(format!(
            "Size mismatch for {label}: expected {expected_bytes} bytes, got {file_bytes}"
        )));
    }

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
            .map_err(|e| BackupError::Device(format!("Invalid ONNX Runtime archive: {e}")))?;
        for i in 0..zip.len() {
            let mut entry = zip
                .by_index(i)
                .map_err(|e| BackupError::Device(format!("Zip entry error: {e}")))?;
            if entry.is_dir() {
                continue;
            }
            let norm_path = entry.name().replace('\\', "/");
            if norm_path.contains(".dSYM/") || !norm_path.contains(spec.extract_prefix) {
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
            if norm_path.contains(".dSYM/") || !norm_path.contains(spec.extract_prefix) {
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
    fn pack_subfolders_ready_migrate_and_delete() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!is_pack_ready_in(tmp.path(), ModelPack::Light));
        assert!(!is_pack_ready_in(tmp.path(), ModelPack::Accurate));

        if let Some(ort_path) = ort_library_path(tmp.path()) {
            // Simulate legacy root-level light weights and migrate into <ai>/light/.
            fs::write(tmp.path().join("vision_model.onnx"), b"vision").unwrap();
            fs::write(tmp.path().join("text_model_quantized.onnx"), b"text").unwrap();
            fs::write(tmp.path().join("tokenizer.json"), b"tok").unwrap();
            fs::write(tmp.path().join("det_500m.onnx"), b"det").unwrap();
            fs::write(tmp.path().join("w600k_mbf.onnx"), b"rec").unwrap();
            fs::write(&ort_path, b"ort").unwrap();

            migrate_legacy_light_assets_in(tmp.path());
            assert!(is_pack_ready_in(tmp.path(), ModelPack::Light));
            assert!(is_pack_face_ready_in(tmp.path(), ModelPack::Light));
            assert!(!is_pack_ready_in(tmp.path(), ModelPack::Accurate));

            // Simulate accurate pack in its own subfolder without touching light.
            let acc_dir = pack_dir_in(tmp.path(), ModelPack::Accurate);
            fs::create_dir_all(&acc_dir).unwrap();
            fs::write(vision_model_path_for(tmp.path(), ModelPack::Accurate), b"v2").unwrap();
            fs::write(text_model_path_for(tmp.path(), ModelPack::Accurate), b"t2").unwrap();
            fs::write(tokenizer_path_for(tmp.path(), ModelPack::Accurate), b"k2").unwrap();
            assert!(is_pack_ready_in(tmp.path(), ModelPack::Accurate));
            assert!(!is_pack_face_ready_in(tmp.path(), ModelPack::Accurate));

            delete_pack_assets_in(tmp.path(), ModelPack::Accurate).unwrap();
            assert!(!is_pack_ready_in(tmp.path(), ModelPack::Accurate));
            assert!(is_pack_ready_in(tmp.path(), ModelPack::Light));

            let remaining = delete_ai_assets_in(tmp.path()).unwrap();
            assert_eq!(remaining, 0);
            assert!(!is_pack_ready_in(tmp.path(), ModelPack::Light));
        }
    }
}

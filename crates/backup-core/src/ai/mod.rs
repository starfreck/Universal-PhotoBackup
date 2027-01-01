//! Local On-Device AI pipeline (Opt-In semantic search, face clustering, and video keyframes).

pub mod clip;
pub mod db;
pub mod faces;
pub mod models;
pub mod ocr;
pub mod video;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub use clip::MobileClipEngine;
pub use db::{
    AI_DB_NAME, AiDatabase, AiSearchMatch, PersonClusterSummary, ai_db_size_bytes, delete_ai_db,
};
pub use faces::FaceEngine;
pub use models::{
    MODEL_ID, ModelPack, ai_cache_dir, ai_disk_usage_bytes, cleanup_pending_deletes,
    delete_ai_assets, delete_pack_assets, ensure_pack_assets_downloaded, is_ai_ready,
    is_face_ai_ready, is_pack_face_ready, is_pack_ready, migrate_legacy_light_assets,
    pack_disk_usage_bytes,
};
pub use ocr::extract_ocr_text;
pub use video::extract_video_keyframes;

use crate::BackupError;
use crate::index::BackupIndex;
use crate::lock::{INDEX_DB_NAME, META_DIR_NAME};
use crate::thumbnails::decode_local_image_for_ai;

pub const DEFAULT_SEARCH_MIN_SCORE: f32 = 0.10;

pub fn is_indexable_image_ext(path_or_name: &str) -> bool {
    let Some(ext) = Path::new(path_or_name).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "tiff" | "tif" | "heic" | "heif"
    )
}

pub fn is_indexable_video_ext(path_or_name: &str) -> bool {
    let Some(ext) = Path::new(path_or_name).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(ext.to_ascii_lowercase().as_str(), "mov" | "mp4" | "m4v")
}

/// Fast heuristic for OS OCR: scans PNG screenshots and likely document/receipt images without slowing down all RAW/JPEG portraits.
pub fn is_likely_text_image(path_or_name: &str) -> bool {
    let lower = path_or_name.to_ascii_lowercase();
    lower.ends_with(".png")
        || lower.contains("screenshot")
        || lower.contains("screen_shot")
        || lower.contains("receipt")
        || lower.contains("invoice")
        || lower.contains("scan")
}

#[derive(Debug, Clone, Default)]
pub struct FolderAiCounts {
    pub indexed_photos: usize,
    pub total_photos: usize,
    pub indexed_videos: usize,
    pub total_videos: usize,
    pub people_count: usize,
    pub db_pack_id: Option<String>,
}

/// Counts unique indexable photos, videos, already-indexed items, and discovered people in `backup_dir`.
pub fn folder_ai_counts(backup_dir: &Path) -> Result<FolderAiCounts, BackupError> {
    folder_ai_counts_for_pack(backup_dir, ModelPack::Light)
}

pub fn folder_ai_counts_for_pack(
    backup_dir: &Path,
    pack: ModelPack,
) -> Result<FolderAiCounts, BackupError> {
    let meta_dir = backup_dir.join(META_DIR_NAME);
    if !meta_dir.join(INDEX_DB_NAME).exists() {
        return Ok(FolderAiCounts::default());
    }
    let idx = BackupIndex::open(&meta_dir)?;
    let known = idx.load_known_map()?;
    let mut photo_hashes = HashSet::new();
    let mut video_hashes = HashSet::new();

    for (rp, info) in known {
        if is_indexable_image_ext(&rp) || is_indexable_image_ext(&info.dest_name) {
            photo_hashes.insert(info.blake3_hex);
        } else if is_indexable_video_ext(&rp) || is_indexable_video_ext(&info.dest_name) {
            video_hashes.insert(info.blake3_hex);
        }
    }
    let total_photos = photo_hashes.len();
    let total_videos = video_hashes.len();

    let ai_db_path = meta_dir.join(AI_DB_NAME);
    if !ai_db_path.exists() {
        return Ok(FolderAiCounts {
            indexed_photos: 0,
            total_photos,
            indexed_videos: 0,
            total_videos,
            people_count: 0,
            db_pack_id: None,
        });
    }
    let db = AiDatabase::open_path(&ai_db_path)?;
    let db_pack_id = db.active_pack_id()?;
    let count_model = db_pack_id
        .as_deref()
        .map(ModelPack::from_id)
        .unwrap_or(pack)
        .model_id();
    let skipped = db.skipped_hashes().unwrap_or_default();
    let eff_photos = total_photos.saturating_sub(photo_hashes.intersection(&skipped).count());
    let eff_videos = total_videos.saturating_sub(video_hashes.intersection(&skipped).count());
    Ok(FolderAiCounts {
        indexed_photos: db.count_embeddings(count_model)?.min(eff_photos),
        total_photos: eff_photos,
        indexed_videos: db.count_video_embeddings(count_model)?.min(eff_videos),
        total_videos: eff_videos,
        people_count: db.count_visible_people()?,
        db_pack_id,
    })
}

#[derive(Debug, Clone)]
pub struct AiIndexSummary {
    pub indexed: usize,
    pub total: usize,
    pub video_indexed: usize,
    pub video_total: usize,
    pub people_count: usize,
    pub failed: usize,
    pub failed_samples: Vec<String>,
    pub cancelled: bool,
}

/// Incrementally indexes unindexed backed-up photos (MobileCLIP2 + optional SCRFD/MobileFaceNet)
/// and optional video keyframes into `.uphotobackup/ai.db`.
pub fn index_backup_folder<F>(
    backup_dir: &Path,
    clip_engine: &MobileClipEngine,
    face_engine: Option<&FaceEngine>,
    index_videos: bool,
    cancel: &tokio::sync::watch::Receiver<bool>,
    on_progress: F,
) -> Result<AiIndexSummary, BackupError>
where
    F: Fn(usize, usize),
{
    let meta_dir = backup_dir.join(META_DIR_NAME);
    if !meta_dir.join(INDEX_DB_NAME).exists() {
        return Ok(AiIndexSummary {
            indexed: 0,
            total: 0,
            video_indexed: 0,
            video_total: 0,
            people_count: 0,
            failed: 0,
            failed_samples: Vec::new(),
            cancelled: false,
        });
    }

    let idx = BackupIndex::open(&meta_dir)?;
    let known = idx.load_known_map()?;
    let existing_files = crate::sync::collect_existing_rel_paths(backup_dir);
    let mut ai_db = AiDatabase::open_for_backup(backup_dir)?;

    let pack = clip_engine.pack();
    let model_id = pack.model_id();
    if let Some(existing_pack) = ai_db.active_pack_id()?
        && existing_pack != pack.id()
    {
        return Err(BackupError::Device(format!(
            "Folder AI index uses pack '{existing_pack}'. Clear and re-index before switching to '{}'.",
            pack.id()
        )));
    }
    ai_db.set_active_pack_id(pack.id())?;

    let already_clip = ai_db.indexed_hashes(model_id)?;
    let already_ocr = ai_db.ocr_scanned_hashes()?;
    let already_skipped = ai_db.skipped_hashes()?;
    let already_faces = if face_engine.is_some() {
        ai_db.scanned_face_hashes()?
    } else {
        HashSet::new()
    };
    let already_videos = if index_videos {
        ai_db.indexed_video_hashes(model_id)?
    } else {
        HashSet::new()
    };

    struct PhotoJob {
        hash: String,
        rel_path: String,
        path: PathBuf,
        need_clip: bool,
        need_faces: bool,
        need_ocr: bool,
    }

    let mut photo_jobs: Vec<PhotoJob> = Vec::new();
    let mut video_jobs: Vec<(String, PathBuf, String)> = Vec::new();
    let mut seen_photo_hashes = HashSet::new();
    let mut seen_video_hashes = HashSet::new();
    let mut total_photos = 0usize;
    let mut total_videos = 0usize;
    let mut failed = 0usize;
    let mut failed_samples: Vec<String> = Vec::new();
    let mut new_skipped: Vec<(String, String, String)> = Vec::new();

    for (remote_path, info) in known {
        let rel_norm = info.dest_name.replace('\\', "/");
        if is_indexable_image_ext(&remote_path) || is_indexable_image_ext(&info.dest_name) {
            if !seen_photo_hashes.insert(info.blake3_hex.clone()) {
                continue;
            }
            if already_skipped.contains(&info.blake3_hex) {
                continue;
            }
            total_photos += 1;
            let need_clip = !already_clip.contains(&info.blake3_hex);
            let need_faces = face_engine.is_some() && !already_faces.contains(&info.blake3_hex);
            let need_ocr = !already_ocr.contains(&info.blake3_hex)
                && is_likely_text_image(&info.dest_name);
            if need_clip || need_faces || need_ocr {
                if existing_files.contains(&rel_norm) {
                    photo_jobs.push(PhotoJob {
                        hash: info.blake3_hex,
                        rel_path: rel_norm,
                        path: backup_dir.join(&info.dest_name),
                        need_clip,
                        need_faces,
                        need_ocr,
                    });
                } else {
                    failed += 1;
                    if failed_samples.len() < 5 {
                        failed_samples.push(format!("{rel_norm}: missing on disk"));
                    }
                }
            }
        } else if index_videos
            && (is_indexable_video_ext(&remote_path) || is_indexable_video_ext(&info.dest_name))
        {
            if !seen_video_hashes.insert(info.blake3_hex.clone()) {
                continue;
            }
            if already_skipped.contains(&info.blake3_hex) {
                continue;
            }
            total_videos += 1;
            if !already_videos.contains(&info.blake3_hex) {
                if existing_files.contains(&rel_norm) {
                    video_jobs.push((info.blake3_hex, backup_dir.join(&info.dest_name), rel_norm));
                } else {
                    failed += 1;
                    if failed_samples.len() < 5 {
                        failed_samples.push(format!("{rel_norm}: missing on disk"));
                    }
                }
            }
        }
    }

    let total_units = total_photos + if index_videos { total_videos } else { 0 };
    let mut done_units = total_units.saturating_sub(photo_jobs.len() + video_jobs.len());
    on_progress(done_units, total_units);

    let scratch_dir = ai_cache_dir();
    let mut cancelled = false;
    let mut pending_clip_batch: Vec<(String, Vec<f32>)> = Vec::with_capacity(8);

    if !photo_jobs.is_empty() {
        let (tx, rx) = std::sync::mpsc::sync_channel::<(PhotoJob, Option<image::DynamicImage>)>(4);
        std::thread::scope(|scope| {
            scope.spawn(move || {
                for job in photo_jobs {
                    if *cancel.borrow() {
                        break;
                    }
                    let decoded = decode_local_image_for_ai(&job.path, &scratch_dir);
                    if tx.send((job, decoded)).is_err() {
                        break;
                    }
                }
            });

            while let Ok((job, decoded)) = rx.recv() {
                if *cancel.borrow() {
                    cancelled = true;
                    break;
                }
                let Some(img) = decoded else {
                    failed += 1;
                    new_skipped.push((
                        job.hash,
                        job.rel_path.clone(),
                        "unreadable or corrupt image".to_string(),
                    ));
                    if failed_samples.len() < 5 {
                        failed_samples.push(format!("{}: unreadable or corrupt image", job.rel_path));
                    }
                    done_units += 1;
                    continue;
                };

                if job.need_clip {
                    match clip_engine.embed_image(&img) {
                        Ok(vec) => {
                            pending_clip_batch.push((job.hash.clone(), vec));
                            if pending_clip_batch.len() >= 8 {
                                let _ = ai_db.upsert_batch(model_id, &pending_clip_batch);
                                pending_clip_batch.clear();
                            }
                        }
                        Err(err) => {
                            failed += 1;
                            if failed_samples.len() < 5 {
                                failed_samples.push(format!("{}: {err}", job.rel_path));
                            }
                        }
                    }
                }

                if job.need_faces
                    && let Some(fe) = face_engine
                    && let Ok(detected) = fe.detect_and_embed(&img)
                {
                    let _ = ai_db.record_faces_and_cluster(&job.hash, &detected);
                }

                if job.need_ocr {
                    let text = extract_ocr_text(&job.path);
                    let _ = ai_db.upsert_ocr_text(&job.hash, text.as_deref());
                }

                done_units += 1;
                if done_units % 4 == 0 {
                    on_progress(done_units, total_units);
                }
            }
        });
    }

    if !pending_clip_batch.is_empty() {
        ai_db.upsert_batch(model_id, &pending_clip_batch)?;
    }

    if !cancelled && index_videos && !video_jobs.is_empty() {
        let scratch = ai_cache_dir();
        for (hash, vpath, rel_path) in video_jobs {
            if *cancel.borrow() {
                cancelled = true;
                break;
            }
            let frames = extract_video_keyframes(&vpath, &scratch);
            if frames.is_empty() {
                failed += 1;
                new_skipped.push((
                    hash,
                    rel_path.clone(),
                    "unreadable video or no keyframes".to_string(),
                ));
                if failed_samples.len() < 5 {
                    failed_samples.push(format!("{rel_path}: unreadable video"));
                }
                done_units += 1;
                continue;
            }
            let mut embs = Vec::with_capacity(frames.len());
            for (ts_ms, img) in frames {
                if *cancel.borrow() {
                    cancelled = true;
                    break;
                }
                if let Ok(vec) = clip_engine.embed_image(&img) {
                    embs.push((ts_ms, vec));
                }
            }
            if !embs.is_empty() {
                ai_db.upsert_video_frames(model_id, &hash, &embs)?;
            }
            done_units += 1;
            on_progress(done_units, total_units);
        }
    }

    if !new_skipped.is_empty() {
        ai_db.record_skipped(&new_skipped)?;
        for (h, _, _) in &new_skipped {
            if seen_photo_hashes.contains(h) {
                total_photos = total_photos.saturating_sub(1);
            } else if seen_video_hashes.contains(h) {
                total_videos = total_videos.saturating_sub(1);
            }
        }
    }

    if !cancelled && face_engine.is_some() {
        let _ = ai_db.merge_similar_clusters(0.62);
    }

    if *cancel.borrow() {
        cancelled = true;
    }
    on_progress(done_units, total_units);

    let indexed_photos = ai_db.count_embeddings(model_id)?.min(total_photos);
    let indexed_videos = ai_db.count_video_embeddings(model_id)?.min(total_videos);
    let people_count = ai_db.count_visible_people()?;

    Ok(AiIndexSummary {
        indexed: indexed_photos,
        total: total_photos,
        video_indexed: indexed_videos,
        video_total: total_videos,
        people_count,
        failed,
        failed_samples,
        cancelled,
    })
}

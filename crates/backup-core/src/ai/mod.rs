//! Local On-Device AI pipeline (Opt-In semantic search via MobileCLIP2-S0 ONNX).

pub mod clip;
pub mod db;
pub mod models;

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub use clip::MobileClipEngine;
pub use db::{AI_DB_NAME, AiDatabase, AiSearchMatch, ai_db_size_bytes, delete_ai_db};
pub use models::{
    MODEL_ID, ai_cache_dir, ai_disk_usage_bytes, cleanup_pending_deletes, delete_ai_assets,
    ensure_ai_assets_downloaded, is_ai_ready,
};

use crate::BackupError;
use crate::index::BackupIndex;
use crate::lock::{INDEX_DB_NAME, META_DIR_NAME};
use crate::thumbnails::decode_local_image_for_ai;

pub const DEFAULT_SEARCH_MIN_SCORE: f32 = 0.10;

/// Checks whether a filename extension is an indexable still image.
pub fn is_indexable_image_ext(path_or_name: &str) -> bool {
    let Some(ext) = Path::new(path_or_name).extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "jpg" | "jpeg" | "png" | "webp" | "gif" | "tiff" | "tif" | "heic" | "heif"
    )
}

/// Counts total unique indexable still images and already-indexed embeddings in `backup_dir`.
pub fn folder_ai_counts(backup_dir: &Path) -> Result<(usize, usize), BackupError> {
    let meta_dir = backup_dir.join(META_DIR_NAME);
    if !meta_dir.join(INDEX_DB_NAME).exists() {
        return Ok((0, 0));
    }
    let idx = BackupIndex::open(&meta_dir)?;
    let known = idx.load_known_map()?;
    let unique_hashes: HashSet<String> = known
        .into_iter()
        .filter(|(rp, info)| is_indexable_image_ext(rp) || is_indexable_image_ext(&info.dest_name))
        .map(|(_, info)| info.blake3_hex)
        .collect();
    let total = unique_hashes.len();

    let ai_db = backup_dir.join(META_DIR_NAME).join(AI_DB_NAME);
    let indexed = if ai_db.exists() {
        AiDatabase::open_path(&ai_db)?.count_embeddings(MODEL_ID)?
    } else {
        0
    };
    Ok((indexed.min(total), total))
}

#[derive(Debug, Clone, Copy)]
pub struct AiIndexSummary {
    pub indexed: usize,
    pub total: usize,
    pub failed: usize,
    pub cancelled: bool,
}

/// Incrementally embeds unindexed backed-up photos inside `backup_dir` into `.uphotobackup/ai.db`.
///
/// Deduplicates identical `blake3_hex` hashes and commits every 8 photos so pause/cancel is instant.
pub fn index_backup_folder<F>(
    backup_dir: &Path,
    engine: &MobileClipEngine,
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
            failed: 0,
            cancelled: false,
        });
    }

    let idx = BackupIndex::open(&meta_dir)?;
    let known = idx.load_known_map()?;
    let mut ai_db = AiDatabase::open_for_backup(backup_dir)?;
    let already_done = ai_db.indexed_hashes(MODEL_ID)?;

    // Deduplicate work by blake3_hex so duplicate/renamed files are embedded once.
    let mut unique_work: Vec<(String, PathBuf)> = Vec::new();
    let mut seen_hashes: HashSet<String> = HashSet::new();
    let mut total_indexable = 0usize;

    for (remote_path, info) in known {
        if !is_indexable_image_ext(&remote_path) && !is_indexable_image_ext(&info.dest_name) {
            continue;
        }
        if !seen_hashes.insert(info.blake3_hex.clone()) {
            continue;
        }
        total_indexable += 1;
        if already_done.contains(&info.blake3_hex) {
            continue;
        }
        let local_path = backup_dir.join(&info.dest_name);
        if local_path.exists() {
            unique_work.push((info.blake3_hex, local_path));
        }
    }

    let mut done_count = total_indexable.saturating_sub(unique_work.len());
    on_progress(done_count, total_indexable);

    if unique_work.is_empty() {
        return Ok(AiIndexSummary {
            indexed: done_count,
            total: total_indexable,
            failed: 0,
            cancelled: false,
        });
    }

    let scratch_dir = ai_cache_dir();
    let mut failed = 0usize;
    let mut cancelled = false;
    let mut pending_batch: Vec<(String, Vec<f32>)> = Vec::with_capacity(8);

    for (hash, local_path) in unique_work {
        if *cancel.borrow() {
            cancelled = true;
            break;
        }

        let Some(img) = decode_local_image_for_ai(&local_path, &scratch_dir) else {
            failed += 1;
            continue;
        };

        match engine.embed_image(&img) {
            Ok(vec) => {
                pending_batch.push((hash, vec));
                done_count += 1;
                if pending_batch.len() >= 8 {
                    ai_db.upsert_batch(MODEL_ID, &pending_batch)?;
                    pending_batch.clear();
                    on_progress(done_count, total_indexable);
                }
            }
            Err(_) => {
                failed += 1;
            }
        }
    }

    if !pending_batch.is_empty() {
        ai_db.upsert_batch(MODEL_ID, &pending_batch)?;
        on_progress(done_count, total_indexable);
    }

    Ok(AiIndexSummary {
        indexed: done_count,
        total: total_indexable,
        failed,
        cancelled,
    })
}

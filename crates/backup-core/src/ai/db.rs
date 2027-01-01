//! Local SQLite vector & face cluster storage (`.uphotobackup/ai.db`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};

use crate::BackupError;
use crate::ai::faces::DetectedFace;
use crate::index::BackupIndex;
use crate::lock::{INDEX_DB_NAME, META_DIR_NAME};

pub const AI_DB_NAME: &str = "ai.db";
pub const AI_SCHEMA_VERSION: u32 = 5;
const FACE_CLUSTER_COSINE_THRESHOLD: f32 = 0.42;

/// One semantic search result matched against `.uphotobackup/index.db`.
#[derive(Debug, Clone, PartialEq)]
pub struct AiSearchMatch {
    pub remote_path: String,
    pub dest_name: String,
    pub score: f32,
    pub timestamp_ms: Option<u64>,
}

/// Summary of a discovered person cluster in `.uphotobackup/ai.db`.
#[derive(Debug, Clone, PartialEq)]
pub struct PersonClusterSummary {
    pub cluster_id: i64,
    pub name: String,
    pub photo_count: usize,
    pub cover_dest_name: Option<String>,
    pub cover_x: f32,
    pub cover_y: f32,
    pub cover_w: f32,
    pub cover_h: f32,
    pub hidden: bool,
}

/// Persistent handle to `.uphotobackup/ai.db`.
pub struct AiDatabase {
    conn: Connection,
}

impl AiDatabase {
    /// Opens or creates `ai.db` inside `<backup_dir>/.uphotobackup/` using portable `DELETE` journal mode.
    pub fn open_for_backup(backup_dir: &Path) -> Result<Self, BackupError> {
        let meta_dir = backup_dir.join(META_DIR_NAME);
        fs::create_dir_all(&meta_dir)?;
        Self::open_path(&meta_dir.join(AI_DB_NAME))
    }

    pub fn open_path(db_path: &Path) -> Result<Self, BackupError> {
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=DELETE;
             PRAGMA synchronous=NORMAL;
             PRAGMA cache_size=-16384;
             PRAGMA temp_store=MEMORY;
             PRAGMA busy_timeout=5000;",
        )?;
        let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < 1 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS image_embeddings (
                    blake3_hex TEXT PRIMARY KEY,
                    model_id   TEXT NOT NULL,
                    dim        INTEGER NOT NULL,
                    vector     BLOB NOT NULL,
                    updated_at INTEGER NOT NULL
                );
                CREATE INDEX IF NOT EXISTS idx_ai_model ON image_embeddings(model_id);",
            )?;
        }
        if version < 2 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS video_frame_embeddings (
                    blake3_hex   TEXT NOT NULL,
                    timestamp_ms INTEGER NOT NULL,
                    model_id     TEXT NOT NULL,
                    dim          INTEGER NOT NULL,
                    vector       BLOB NOT NULL,
                    updated_at   INTEGER NOT NULL,
                    PRIMARY KEY (blake3_hex, timestamp_ms)
                );
                CREATE INDEX IF NOT EXISTS idx_video_ai_model ON video_frame_embeddings(model_id);

                CREATE TABLE IF NOT EXISTS face_clusters (
                    cluster_id    INTEGER PRIMARY KEY AUTOINCREMENT,
                    name          TEXT NOT NULL DEFAULT '',
                    cover_face_id INTEGER,
                    hidden        INTEGER NOT NULL DEFAULT 0
                );

                CREATE TABLE IF NOT EXISTS faces (
                    id         INTEGER PRIMARY KEY AUTOINCREMENT,
                    blake3_hex TEXT NOT NULL,
                    x          REAL NOT NULL,
                    y          REAL NOT NULL,
                    w          REAL NOT NULL,
                    h          REAL NOT NULL,
                    confidence REAL NOT NULL,
                    vector     BLOB NOT NULL,
                    cluster_id INTEGER
                );
                CREATE INDEX IF NOT EXISTS idx_faces_hash ON faces(blake3_hex);
                CREATE INDEX IF NOT EXISTS idx_faces_cluster ON faces(cluster_id);

                CREATE TABLE IF NOT EXISTS face_scanned (
                    blake3_hex TEXT PRIMARY KEY,
                    face_count INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL
                );",
            )?;
        }
        if version < 3 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS ai_skipped (
                    blake3_hex TEXT PRIMARY KEY,
                    rel_path   TEXT NOT NULL,
                    reason     TEXT NOT NULL,
                    updated_at INTEGER NOT NULL
                );",
            )?;
        }
        if version < 4 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS ai_meta (
                    key   TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );",
            )?;
        }
        if version < 5 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS ocr_scanned (
                    blake3_hex TEXT PRIMARY KEY,
                    char_count INTEGER NOT NULL,
                    updated_at INTEGER NOT NULL
                );
                CREATE VIRTUAL TABLE IF NOT EXISTS image_ocr_fts USING fts5(
                    blake3_hex UNINDEXED,
                    text
                );",
            )?;
        }
        if version < AI_SCHEMA_VERSION {
            conn.execute_batch(&format!("PRAGMA user_version = {AI_SCHEMA_VERSION};"))?;
        }
        Ok(Self { conn })
    }

    pub fn get_meta(&self, key: &str) -> Result<Option<String>, BackupError> {
        let mut stmt = self
            .conn
            .prepare("SELECT value FROM ai_meta WHERE key = ?1")?;
        let mut rows = stmt.query(params![key])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }

    pub fn set_meta(&mut self, key: &str, value: &str) -> Result<(), BackupError> {
        self.conn.execute(
            "INSERT INTO ai_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    /// Returns the active pack id stored in `ai.db`, inferring legacy `light` if pre-v4 embeddings exist.
    pub fn active_pack_id(&self) -> Result<Option<String>, BackupError> {
        if let Some(p) = self.get_meta("pack_id")? {
            return Ok(Some(p));
        }
        let existing_model: Option<String> = self
            .conn
            .prepare("SELECT model_id FROM image_embeddings LIMIT 1")?
            .query_row([], |r| r.get(0))
            .ok();
        Ok(existing_model.map(|m| {
            if m.contains("l-14") || m.contains("l14") {
                "ultra".to_string()
            } else if m.contains("s2") {
                "accurate".to_string()
            } else {
                "light".to_string()
            }
        }))
    }

    pub fn set_active_pack_id(&mut self, pack_id: &str) -> Result<(), BackupError> {
        self.set_meta("pack_id", pack_id)
    }

    /// Conservative centroid merge pass to collapse obvious duplicate person clusters.
    pub fn merge_similar_clusters(&mut self, cosine_threshold: f32) -> Result<usize, BackupError> {
        let mut centroids: Vec<(i64, Vec<f32>, usize)> = {
            let mut stmt = self.conn.prepare(
                "SELECT f.cluster_id, f.vector FROM faces f
                 JOIN face_clusters c ON f.cluster_id = c.cluster_id
                 WHERE c.hidden = 0 AND f.cluster_id IS NOT NULL",
            )?;
            let mut sums: HashMap<i64, (Vec<f32>, usize)> = HashMap::new();
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let cid: i64 = row.get(0)?;
                let blob: Vec<u8> = row.get(1)?;
                let mut vec = Vec::new();
                if blob.len() % 4 == 0 && !blob.is_empty() {
                    let dim = blob.len() / 4;
                    if le_bytes_into_f32(&blob, dim, &mut vec) {
                        let entry = sums.entry(cid).or_insert_with(|| (vec![0.0f32; dim], 0));
                        if entry.0.len() == dim {
                            for (a, b) in entry.0.iter_mut().zip(vec.iter()) {
                                *a += *b;
                            }
                            entry.1 += 1;
                        }
                    }
                }
            }
            let mut out: Vec<(i64, Vec<f32>, usize)> = sums
                .into_iter()
                .map(|(cid, (mut sum, cnt))| {
                    l2_normalize(&mut sum);
                    (cid, sum, cnt)
                })
                .collect();
            out.sort_by(|a, b| b.2.cmp(&a.2));
            out
        };

        let mut merged_count = 0usize;
        let mut retired: HashSet<i64> = HashSet::new();
        for i in 0..centroids.len() {
            if retired.contains(&centroids[i].0) {
                continue;
            }
            for j in (i + 1)..centroids.len() {
                if retired.contains(&centroids[j].0) {
                    continue;
                }
                if centroids[i].1.len() != centroids[j].1.len() {
                    continue;
                }
                let sim = dot_product(&centroids[i].1, &centroids[j].1);
                if sim >= cosine_threshold {
                    let target_id = centroids[i].0;
                    let source_id = centroids[j].0;
                    let _ = self.merge_people(source_id, target_id);
                    retired.insert(source_id);
                    merged_count += 1;
                }
            }
        }
        let _ = &mut centroids;
        Ok(merged_count)
    }

    pub fn indexed_hashes(&self, model_id: &str) -> Result<HashSet<String>, BackupError> {
        let mut stmt = self
            .conn
            .prepare("SELECT blake3_hex FROM image_embeddings WHERE model_id = ?1")?;
        let rows = stmt.query_map(params![model_id], |row| row.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    pub fn count_embeddings(&self, model_id: &str) -> Result<usize, BackupError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM image_embeddings WHERE model_id = ?1",
            params![model_id],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    pub fn skipped_hashes(&self) -> Result<HashSet<String>, BackupError> {
        let mut stmt = self.conn.prepare("SELECT blake3_hex FROM ai_skipped")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    pub fn list_skipped(&self) -> Result<Vec<(String, String, String)>, BackupError> {
        let mut stmt = self
            .conn
            .prepare("SELECT blake3_hex, rel_path, reason FROM ai_skipped ORDER BY rel_path ASC")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn ocr_scanned_hashes(&self) -> Result<HashSet<String>, BackupError> {
        let mut stmt = self.conn.prepare("SELECT blake3_hex FROM ocr_scanned")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    pub fn upsert_ocr_text(&mut self, blake3_hex: &str, text: Option<&str>) -> Result<(), BackupError> {
        let now = unix_now();
        let trimmed = text.map(str::trim).unwrap_or("");
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM image_ocr_fts WHERE blake3_hex = ?1", params![blake3_hex])?;
        if !trimmed.is_empty() {
            tx.execute(
                "INSERT INTO image_ocr_fts (blake3_hex, text) VALUES (?1, ?2)",
                params![blake3_hex, trimmed],
            )?;
        }
        tx.execute(
            "INSERT INTO ocr_scanned (blake3_hex, char_count, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(blake3_hex) DO UPDATE SET
                char_count = excluded.char_count,
                updated_at = excluded.updated_at",
            params![blake3_hex, trimmed.len() as i64, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Searches indexed OCR text via SQLite FTS5, matching against `.uphotobackup/index.db`.
    pub fn search_ocr_text(
        &self,
        backup_dir: &Path,
        query: &str,
        limit: usize,
    ) -> Result<Vec<AiSearchMatch>, BackupError> {
        let tokens: Vec<String> = query
            .split_whitespace()
            .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
            .filter(|t| t.len() >= 2)
            .collect();
        if tokens.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let fts_query = tokens
            .iter()
            .map(|t| format!("\"{t}\"*"))
            .collect::<Vec<_>>()
            .join(" AND ");
        let by_hash = load_hash_to_files(backup_dir)?;
        if by_hash.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = match self
            .conn
            .prepare("SELECT blake3_hex FROM image_ocr_fts WHERE image_ocr_fts MATCH ?1 LIMIT ?2")
        {
            Ok(s) => s,
            Err(_) => return Ok(Vec::new()),
        };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        if let Ok(rows) = stmt.query_map(params![fts_query, limit as i64], |r| r.get::<_, String>(0)) {
            for row in rows.flatten() {
                if !seen.insert(row.clone()) {
                    continue;
                }
                if let Some(files) = by_hash.get(&row) {
                    for (rp, dn) in files {
                        out.push(AiSearchMatch {
                            remote_path: rp.clone(),
                            dest_name: dn.clone(),
                            score: 1.0,
                            timestamp_ms: None,
                        });
                    }
                }
            }
        }
        Ok(out)
    }

    /// Finds visually near-duplicate / burst photo groups from existing embeddings within `max_window_secs`.
    pub fn find_near_duplicates(
        &self,
        backup_dir: &Path,
        model_id: &str,
        min_similarity: f32,
        max_window_secs: i64,
    ) -> Result<Vec<crate::ipc::AiDuplicateGroupDto>, BackupError> {
        let idx_path = backup_dir.join(META_DIR_NAME).join(INDEX_DB_NAME);
        if !idx_path.exists() {
            return Ok(Vec::new());
        }
        struct Entry {
            remote_path: String,
            dest_name: String,
            file_size: u64,
            mtime_secs: i64,
            vec: Vec<f32>,
        }
        let mut entries: Vec<Entry> = {
            let _guard = AttachedIndex::attach(&self.conn, &idx_path)?;
            let mut stmt = self.conn.prepare(
                "SELECT b.remote_path, b.dest_name, b.file_size, b.mtime_secs, e.dim, e.vector
                 FROM image_embeddings e
                 JOIN idx_db.backed_up_files b ON b.blake3_hex = e.blake3_hex
                 WHERE e.model_id = ?1
                 ORDER BY b.mtime_secs ASC",
            )?;
            let mut out = Vec::new();
            let mut rows = stmt.query(params![model_id])?;
            while let Some(row) = rows.next()? {
                let dim: i64 = row.get(4)?;
                let blob: Vec<u8> = row.get(5)?;
                if dim <= 0 {
                    continue;
                }
                let mut vec = Vec::new();
                if le_bytes_into_f32(&blob, dim as usize, &mut vec) {
                    out.push(Entry {
                        remote_path: row.get(0)?,
                        dest_name: row.get(1)?,
                        file_size: row.get::<_, i64>(2)?.max(0) as u64,
                        mtime_secs: row.get(3)?,
                        vec,
                    });
                }
            }
            out
        };
        entries.sort_by_key(|e| e.mtime_secs);
        let mut used = vec![false; entries.len()];
        let mut groups = Vec::new();
        for i in 0..entries.len() {
            if used[i] {
                continue;
            }
            let mut group = vec![crate::ipc::AiDuplicateItemDto {
                remote_path: entries[i].remote_path.clone(),
                dest_name: entries[i].dest_name.clone(),
                file_size: entries[i].file_size,
                mtime_secs: entries[i].mtime_secs,
                similarity: 1.0,
            }];
            for j in (i + 1)..entries.len() {
                if entries[j].mtime_secs.saturating_sub(entries[i].mtime_secs) > max_window_secs {
                    break;
                }
                if used[j] || entries[j].vec.len() != entries[i].vec.len() {
                    continue;
                }
                let sim = dot_product(&entries[i].vec, &entries[j].vec);
                if sim >= min_similarity {
                    used[j] = true;
                    group.push(crate::ipc::AiDuplicateItemDto {
                        remote_path: entries[j].remote_path.clone(),
                        dest_name: entries[j].dest_name.clone(),
                        file_size: entries[j].file_size,
                        mtime_secs: entries[j].mtime_secs,
                        similarity: sim,
                    });
                }
            }
            if group.len() > 1 {
                used[i] = true;
                group.sort_by(|a, b| b.file_size.cmp(&a.file_size));
                groups.push(crate::ipc::AiDuplicateGroupDto { items: group });
            }
        }
        Ok(groups)
    }

    pub fn record_skipped(&mut self, items: &[(String, String, String)]) -> Result<(), BackupError> {
        if items.is_empty() {
            return Ok(());
        }
        let now = unix_now();
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO ai_skipped (blake3_hex, rel_path, reason, updated_at)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(blake3_hex) DO UPDATE SET
                    rel_path   = excluded.rel_path,
                    reason     = excluded.reason,
                    updated_at = excluded.updated_at",
            )?;
            for (hash, rel_path, reason) in items {
                stmt.execute(params![hash, rel_path, reason, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn indexed_video_hashes(&self, model_id: &str) -> Result<HashSet<String>, BackupError> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT blake3_hex FROM video_frame_embeddings WHERE model_id = ?1")?;
        let rows = stmt.query_map(params![model_id], |row| row.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    pub fn count_video_embeddings(&self, model_id: &str) -> Result<usize, BackupError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT blake3_hex) FROM video_frame_embeddings WHERE model_id = ?1",
            params![model_id],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    pub fn upsert_batch(
        &mut self,
        model_id: &str,
        items: &[(String, Vec<f32>)],
    ) -> Result<(), BackupError> {
        if items.is_empty() {
            return Ok(());
        }
        let now = unix_now();
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO image_embeddings (blake3_hex, model_id, dim, vector, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(blake3_hex) DO UPDATE SET
                    model_id   = excluded.model_id,
                    dim        = excluded.dim,
                    vector     = excluded.vector,
                    updated_at = excluded.updated_at",
            )?;
            for (hash, vec) in items {
                let bytes = f32_slice_to_le_bytes(vec);
                stmt.execute(params![hash, model_id, vec.len() as i64, bytes, now])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn upsert_video_frames(
        &mut self,
        model_id: &str,
        blake3_hex: &str,
        frames: &[(u64, Vec<f32>)],
    ) -> Result<(), BackupError> {
        if frames.is_empty() {
            return Ok(());
        }
        let now = unix_now();
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO video_frame_embeddings (blake3_hex, timestamp_ms, model_id, dim, vector, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(blake3_hex, timestamp_ms) DO UPDATE SET
                    model_id   = excluded.model_id,
                    dim        = excluded.dim,
                    vector     = excluded.vector,
                    updated_at = excluded.updated_at",
            )?;
            for (ts_ms, vec) in frames {
                let bytes = f32_slice_to_le_bytes(vec);
                stmt.execute(params![
                    blake3_hex,
                    *ts_ms as i64,
                    model_id,
                    vec.len() as i64,
                    bytes,
                    now
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Scans both `image_embeddings` and `video_frame_embeddings`, joining against `.uphotobackup/index.db`.
    pub fn search_similar(
        &self,
        backup_dir: &Path,
        query_vec: &[f32],
        model_id: &str,
        limit: usize,
        min_score: f32,
    ) -> Result<Vec<AiSearchMatch>, BackupError> {
        if query_vec.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        let by_hash = load_hash_to_files(backup_dir)?;
        if by_hash.is_empty() {
            return Ok(Vec::new());
        }

        let mut best_by_hash: HashMap<String, (f32, Option<u64>)> = HashMap::new();
        let mut tmp_vec = Vec::with_capacity(query_vec.len());

        {
            let mut stmt = self
                .conn
                .prepare("SELECT blake3_hex, vector FROM image_embeddings WHERE model_id = ?1")?;
            let mut rows = stmt.query(params![model_id])?;
            while let Some(row) = rows.next()? {
                let hash: String = row.get(0)?;
                if !by_hash.contains_key(&hash) {
                    continue;
                }
                let blob: Vec<u8> = row.get(1)?;
                if !le_bytes_into_f32(&blob, query_vec.len(), &mut tmp_vec) {
                    continue;
                }
                let score = dot_product(query_vec, &tmp_vec);
                if score >= min_score {
                    best_by_hash
                        .entry(hash)
                        .and_modify(|e| {
                            if score > e.0 {
                                *e = (score, None);
                            }
                        })
                        .or_insert((score, None));
                }
            }
        }

        {
            let mut stmt = self.conn.prepare(
                "SELECT blake3_hex, timestamp_ms, vector FROM video_frame_embeddings WHERE model_id = ?1",
            )?;
            let mut rows = stmt.query(params![model_id])?;
            while let Some(row) = rows.next()? {
                let hash: String = row.get(0)?;
                if !by_hash.contains_key(&hash) {
                    continue;
                }
                let ts_ms: i64 = row.get(1)?;
                let blob: Vec<u8> = row.get(2)?;
                if !le_bytes_into_f32(&blob, query_vec.len(), &mut tmp_vec) {
                    continue;
                }
                let score = dot_product(query_vec, &tmp_vec);
                if score >= min_score {
                    let ts_opt = Some(ts_ms.max(0) as u64);
                    best_by_hash
                        .entry(hash)
                        .and_modify(|e| {
                            if score > e.0 {
                                *e = (score, ts_opt);
                            }
                        })
                        .or_insert((score, ts_opt));
                }
            }
        }

        let mut scored = Vec::new();
        for (hash, (score, timestamp_ms)) in best_by_hash {
            if let Some(targets) = by_hash.get(&hash) {
                for (remote_path, dest_name) in targets {
                    scored.push(AiSearchMatch {
                        remote_path: remote_path.clone(),
                        dest_name: dest_name.clone(),
                        score,
                        timestamp_ms,
                    });
                }
            }
        }

        scored.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        scored.truncate(limit);
        Ok(scored)
    }

    pub fn scanned_face_hashes(&self) -> Result<HashSet<String>, BackupError> {
        let mut stmt = self.conn.prepare("SELECT blake3_hex FROM face_scanned")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    /// Saves detected faces for `blake3_hex`, incrementally assigns each face to an existing cluster
    /// centroid (or spawns a new cluster), and records `blake3_hex` in `face_scanned`.
    pub fn record_faces_and_cluster(
        &mut self,
        blake3_hex: &str,
        faces: &[DetectedFace],
    ) -> Result<(), BackupError> {
        let now = unix_now();
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM faces WHERE blake3_hex = ?1", params![blake3_hex])?;

        // Build current in-tx cluster centroids (average L2-normalized vector per cluster).
        let mut centroids: Vec<(i64, Vec<f32>)> = {
            let mut stmt = tx.prepare(
                "SELECT f.cluster_id, f.vector FROM faces f
                 JOIN face_clusters c ON f.cluster_id = c.cluster_id
                 WHERE c.hidden = 0 AND f.cluster_id IS NOT NULL",
            )?;
            let mut sums: HashMap<i64, Vec<f32>> = HashMap::new();
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let cid: i64 = row.get(0)?;
                let blob: Vec<u8> = row.get(1)?;
                let mut vec = Vec::new();
                if blob.len() % 4 == 0 && !blob.is_empty() {
                    let dim = blob.len() / 4;
                    if le_bytes_into_f32(&blob, dim, &mut vec) {
                        let entry = sums.entry(cid).or_insert_with(|| vec![0.0f32; dim]);
                        if entry.len() == dim {
                            for (a, b) in entry.iter_mut().zip(vec.iter()) {
                                *a += *b;
                            }
                        }
                    }
                }
            }
            sums.into_iter()
                .map(|(cid, mut sum)| {
                    l2_normalize(&mut sum);
                    (cid, sum)
                })
                .collect()
        };

        for face in faces {
            let mut best_cid: Option<i64> = None;
            let mut best_sim = FACE_CLUSTER_COSINE_THRESHOLD;
            for (cid, centroid) in &centroids {
                if centroid.len() == face.embedding.len() {
                    let sim = dot_product(&face.embedding, centroid);
                    if sim >= best_sim {
                        best_sim = sim;
                        best_cid = Some(*cid);
                    }
                }
            }

            let assigned_cid = match best_cid {
                Some(cid) => {
                    if let Some((_, cvec)) = centroids.iter_mut().find(|(id, _)| *id == cid) {
                        for (a, b) in cvec.iter_mut().zip(face.embedding.iter()) {
                            *a += *b;
                        }
                        l2_normalize(cvec);
                    }
                    cid
                }
                None => {
                    tx.execute("INSERT INTO face_clusters (name, hidden) VALUES ('', 0)", [])?;
                    let new_cid = tx.last_insert_rowid();
                    centroids.push((new_cid, face.embedding.clone()));
                    new_cid
                }
            };

            let vec_bytes = f32_slice_to_le_bytes(&face.embedding);
            tx.execute(
                "INSERT INTO faces (blake3_hex, x, y, w, h, confidence, vector, cluster_id)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    blake3_hex,
                    face.x as f64,
                    face.y as f64,
                    face.w as f64,
                    face.h as f64,
                    face.confidence as f64,
                    vec_bytes,
                    assigned_cid
                ],
            )?;
            let face_id = tx.last_insert_rowid();
            tx.execute(
                "UPDATE face_clusters SET cover_face_id = COALESCE(cover_face_id, ?1) WHERE cluster_id = ?2",
                params![face_id, assigned_cid],
            )?;
        }

        tx.execute(
            "INSERT INTO face_scanned (blake3_hex, face_count, updated_at)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(blake3_hex) DO UPDATE SET
                face_count = excluded.face_count,
                updated_at = excluded.updated_at",
            params![blake3_hex, faces.len() as i64, now],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn count_visible_people(&self) -> Result<usize, BackupError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(DISTINCT c.cluster_id)
             FROM face_clusters c
             JOIN faces f ON f.cluster_id = c.cluster_id
             WHERE c.hidden = 0",
            [],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    /// Lists non-hidden person clusters sorted by named first, then photo count descending.
    pub fn list_people(&self, backup_dir: &Path) -> Result<Vec<PersonClusterSummary>, BackupError> {
        let idx_path = backup_dir.join(META_DIR_NAME).join(INDEX_DB_NAME);
        if !idx_path.exists() {
            return Ok(Vec::new());
        }
        let _guard = AttachedIndex::attach(&self.conn, &idx_path)?;
        let mut stmt = self.conn.prepare(
            "SELECT c.cluster_id,
                    c.name,
                    COUNT(DISTINCT f.blake3_hex) AS cnt,
                    b.dest_name,
                    f.x,
                    f.y,
                    f.w,
                    f.h,
                    MAX((CASE WHEN f.id = c.cover_face_id THEN 1000000 ELSE 0 END) + CAST(f.confidence * 1000 AS INTEGER))
             FROM face_clusters c
             JOIN faces f ON f.cluster_id = c.cluster_id
             JOIN idx_db.backed_up_files b ON b.blake3_hex = f.blake3_hex
             WHERE c.hidden = 0
             GROUP BY c.cluster_id
             ORDER BY (CASE WHEN TRIM(c.name) != '' THEN 1 ELSE 0 END) DESC, cnt DESC, c.cluster_id ASC",
        )?;
        let mut rows = stmt.query([])?;
        let mut list = Vec::new();
        while let Some(row) = rows.next()? {
            list.push(PersonClusterSummary {
                cluster_id: row.get(0)?,
                name: row.get(1)?,
                photo_count: row.get::<_, i64>(2)?.max(0) as usize,
                cover_dest_name: row.get(3)?,
                cover_x: row.get::<_, f64>(4)? as f32,
                cover_y: row.get::<_, f64>(5)? as f32,
                cover_w: row.get::<_, f64>(6)? as f32,
                cover_h: row.get::<_, f64>(7)? as f32,
                hidden: false,
            });
        }
        Ok(list)
    }

    pub fn rename_person(&mut self, cluster_id: i64, name: &str) -> Result<(), BackupError> {
        self.conn.execute(
            "UPDATE face_clusters SET name = ?1 WHERE cluster_id = ?2",
            params![name.trim(), cluster_id],
        )?;
        Ok(())
    }

    pub fn hide_person(&mut self, cluster_id: i64, hidden: bool) -> Result<(), BackupError> {
        self.conn.execute(
            "UPDATE face_clusters SET hidden = ?1 WHERE cluster_id = ?2",
            params![if hidden { 1i64 } else { 0i64 }, cluster_id],
        )?;
        Ok(())
    }

    pub fn merge_people(&mut self, source_cluster_id: i64, target_cluster_id: i64) -> Result<(), BackupError> {
        if source_cluster_id == target_cluster_id {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE faces SET cluster_id = ?1 WHERE cluster_id = ?2",
            params![target_cluster_id, source_cluster_id],
        )?;
        // Preserve target's name if non-empty; otherwise inherit source's name.
        tx.execute(
            "UPDATE face_clusters
             SET name = COALESCE(
                NULLIF(TRIM(name), ''),
                (SELECT name FROM face_clusters WHERE cluster_id = ?2),
                ''
             )
             WHERE cluster_id = ?1",
            params![target_cluster_id, source_cluster_id],
        )?;
        tx.execute(
            "DELETE FROM face_clusters WHERE cluster_id = ?1",
            params![source_cluster_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn unassign_photos_from_person(
        &mut self,
        backup_dir: &Path,
        cluster_id: i64,
        remote_paths: &[String],
    ) -> Result<usize, BackupError> {
        self.update_faces_for_remote_paths(backup_dir, cluster_id, None, remote_paths)
    }

    pub fn reassign_photos_person(
        &mut self,
        backup_dir: &Path,
        source_cluster_id: i64,
        target_cluster_id: i64,
        remote_paths: &[String],
    ) -> Result<usize, BackupError> {
        if source_cluster_id == target_cluster_id {
            return Ok(0);
        }
        self.update_faces_for_remote_paths(
            backup_dir,
            source_cluster_id,
            Some(target_cluster_id),
            remote_paths,
        )
    }

    fn update_faces_for_remote_paths(
        &mut self,
        backup_dir: &Path,
        source_cluster_id: i64,
        target_cluster_id: Option<i64>,
        remote_paths: &[String],
    ) -> Result<usize, BackupError> {
        if remote_paths.is_empty() {
            return Ok(0);
        }
        let idx_path = backup_dir.join(META_DIR_NAME).join(INDEX_DB_NAME);
        if !idx_path.exists() {
            return Ok(0);
        }
        let hashes: Vec<String> = {
            let _guard = AttachedIndex::attach(&self.conn, &idx_path)?;
            let mut stmt = self
                .conn
                .prepare("SELECT blake3_hex FROM idx_db.backed_up_files WHERE remote_path = ?1")?;
            let mut out = Vec::with_capacity(remote_paths.len());
            for rp in remote_paths {
                if let Ok(h) = stmt.query_row(params![rp], |r| r.get::<_, String>(0)) {
                    out.push(h);
                }
            }
            out
        };
        if hashes.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let mut updated = 0usize;
        {
            let mut stmt = tx.prepare(
                "UPDATE faces SET cluster_id = ?1 WHERE cluster_id = ?2 AND blake3_hex = ?3",
            )?;
            for hash in &hashes {
                updated += stmt.execute(params![target_cluster_id, source_cluster_id, hash])?;
            }
        }
        tx.execute(
            "UPDATE face_clusters
             SET cover_face_id = (SELECT id FROM faces WHERE cluster_id = ?1 ORDER BY confidence DESC LIMIT 1)
             WHERE cluster_id = ?1",
            params![source_cluster_id],
        )?;
        tx.execute(
            "DELETE FROM face_clusters
             WHERE cluster_id = ?1 AND NOT EXISTS (SELECT 1 FROM faces WHERE cluster_id = ?1)",
            params![source_cluster_id],
        )?;
        if let Some(target_cid) = target_cluster_id {
            tx.execute(
                "UPDATE face_clusters
                 SET cover_face_id = COALESCE(
                     cover_face_id,
                     (SELECT id FROM faces WHERE cluster_id = ?1 ORDER BY confidence DESC LIMIT 1)
                 )
                 WHERE cluster_id = ?1",
                params![target_cid],
            )?;
        }
        tx.commit()?;
        Ok(updated)
    }

    pub fn remote_paths_for_person(
        &self,
        backup_dir: &Path,
        cluster_id: i64,
    ) -> Result<Vec<String>, BackupError> {
        let idx_path = backup_dir.join(META_DIR_NAME).join(INDEX_DB_NAME);
        if !idx_path.exists() {
            return Ok(Vec::new());
        }
        let _guard = AttachedIndex::attach(&self.conn, &idx_path)?;
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT b.remote_path
             FROM faces f
             JOIN idx_db.backed_up_files b ON b.blake3_hex = f.blake3_hex
             WHERE f.cluster_id = ?1",
        )?;
        let mut rows = stmt.query(params![cluster_id])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            out.push(row.get(0)?);
        }
        Ok(out)
    }
}

struct AttachedIndex<'a> {
    conn: &'a Connection,
}

impl<'a> AttachedIndex<'a> {
    fn attach(conn: &'a Connection, idx_path: &Path) -> Result<Self, BackupError> {
        conn.execute("ATTACH DATABASE ?1 AS idx_db", params![idx_path.to_string_lossy().as_ref()])?;
        Ok(Self { conn })
    }
}

impl Drop for AttachedIndex<'_> {
    fn drop(&mut self) {
        let _ = self.conn.execute("DETACH DATABASE idx_db", []);
    }
}

fn load_hash_to_files(
    backup_dir: &Path,
) -> Result<HashMap<String, Vec<(String, String)>>, BackupError> {
    let meta_dir = backup_dir.join(META_DIR_NAME);
    if !meta_dir.join(INDEX_DB_NAME).exists() {
        return Ok(HashMap::new());
    }
    let index = BackupIndex::open(&meta_dir)?;
    let known = index.load_known_map()?;
    let mut by_hash: HashMap<String, Vec<(String, String)>> = HashMap::new();
    for (remote_path, info) in known {
        by_hash
            .entry(info.blake3_hex)
            .or_default()
            .push((remote_path, info.dest_name));
    }
    Ok(by_hash)
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn ai_db_path(backup_dir: &Path) -> PathBuf {
    backup_dir.join(META_DIR_NAME).join(AI_DB_NAME)
}

pub fn ai_db_size_bytes(backup_dir: &Path) -> u64 {
    fs::metadata(ai_db_path(backup_dir))
        .map(|m| m.len())
        .unwrap_or(0)
}

/// Deletes `<backup_dir>/.uphotobackup/ai.db` (and any leftover SQLite journal files) for Opt-Out.
pub fn delete_ai_db(backup_dir: &Path) -> Result<bool, BackupError> {
    let db = ai_db_path(backup_dir);
    let mut deleted = false;
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let p = PathBuf::from(format!("{}{}", db.display(), suffix));
        if p.exists() {
            fs::remove_file(&p)?;
            if suffix.is_empty() {
                deleted = true;
            }
        }
    }
    Ok(deleted)
}

fn f32_slice_to_le_bytes(vals: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vals.len() * 4);
    for &v in vals {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

fn le_bytes_into_f32(blob: &[u8], expected_len: usize, out: &mut Vec<f32>) -> bool {
    if blob.len() != expected_len * 4 {
        return false;
    }
    out.clear();
    for chunk in blob.chunks_exact(4) {
        out.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
    }
    true
}

pub fn l2_normalize(v: &mut [f32]) {
    let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm > 1e-12 {
        for x in v.iter_mut() {
            *x /= norm;
        }
    }
}

pub fn dot_product(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| x * y).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::BackedUpEntry;

    #[test]
    fn ai_db_store_search_and_opt_out_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let meta = tmp.path().join(META_DIR_NAME);
        fs::create_dir_all(&meta).unwrap();

        let mut idx = BackupIndex::open(&meta).unwrap();
        idx.insert_batch(&[
            BackedUpEntry {
                remote_path: "/DCIM/100APPLE/IMG_0001.JPG".into(),
                file_size: 100,
                mtime_secs: 10,
                blake3_hex: "hash_beach".into(),
                dest_name: "IMG_0001.JPG".into(),
                backed_up_at: 10,
            },
            BackedUpEntry {
                remote_path: "/DCIM/100APPLE/IMG_0002.JPG".into(),
                file_size: 100,
                mtime_secs: 10,
                blake3_hex: "hash_dog".into(),
                dest_name: "IMG_0002.JPG".into(),
                backed_up_at: 10,
            },
            BackedUpEntry {
                remote_path: "/DCIM/100APPLE/VID_0003.MOV".into(),
                file_size: 500,
                mtime_secs: 12,
                blake3_hex: "hash_vid".into(),
                dest_name: "VID_0003.MOV".into(),
                backed_up_at: 12,
            },
        ])
        .unwrap();

        let mut v1 = vec![1.0f32, 0.0, 0.0, 0.0];
        let mut v2 = vec![0.1f32, 0.99, 0.0, 0.0];
        let mut v_vid = vec![0.95f32, 0.31, 0.0, 0.0];
        l2_normalize(&mut v1);
        l2_normalize(&mut v2);
        l2_normalize(&mut v_vid);

        let mut db = AiDatabase::open_for_backup(tmp.path()).unwrap();
        db.upsert_batch(
            "test-model",
            &[("hash_beach".into(), v1.clone()), ("hash_dog".into(), v2.clone())],
        )
        .unwrap();
        db.upsert_video_frames("test-model", "hash_vid", &[(3500, v_vid)])
            .unwrap();
        assert_eq!(db.count_embeddings("test-model").unwrap(), 2);
        assert_eq!(db.count_video_embeddings("test-model").unwrap(), 1);

        let hits = db
            .search_similar(tmp.path(), &v1, "test-model", 5, 0.5)
            .unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].remote_path, "/DCIM/100APPLE/IMG_0001.JPG");
        assert_eq!(hits[1].remote_path, "/DCIM/100APPLE/VID_0003.MOV");
        assert_eq!(hits[1].timestamp_ms, Some(3500));

        // Face clustering, rename, merge, filter paths.
        let mut f1 = vec![1.0f32, 0.0, 0.0, 0.0];
        let mut f2 = vec![0.98f32, 0.15, 0.0, 0.0];
        let mut f3 = vec![0.0f32, 1.0, 0.0, 0.0];
        l2_normalize(&mut f1);
        l2_normalize(&mut f2);
        l2_normalize(&mut f3);
        db.record_faces_and_cluster(
            "hash_beach",
            &[
                DetectedFace { x: 0.1, y: 0.1, w: 0.2, h: 0.2, confidence: 0.9, embedding: f1 },
                DetectedFace { x: 0.5, y: 0.1, w: 0.2, h: 0.2, confidence: 0.85, embedding: f3 },
            ],
        )
        .unwrap();
        db.record_faces_and_cluster(
            "hash_dog",
            &[DetectedFace { x: 0.2, y: 0.2, w: 0.2, h: 0.2, confidence: 0.92, embedding: f2 }],
        )
        .unwrap();
        let people = db.list_people(tmp.path()).unwrap();
        assert_eq!(people.len(), 2);
        db.rename_person(people[0].cluster_id, "Alice").unwrap();
        let paths = db.remote_paths_for_person(tmp.path(), people[0].cluster_id).unwrap();
        assert!(!paths.is_empty());

        // Test per-photo unassign & reassign without deleting the other person's face in a shared photo.
        let p0_id = people[0].cluster_id;
        let p1_id = people[1].cluster_id;
        let p1_paths = db.remote_paths_for_person(tmp.path(), p1_id).unwrap();
        assert_eq!(p1_paths.len(), 1);
        db.reassign_photos_person(tmp.path(), p1_id, p0_id, &p1_paths).unwrap();
        assert_eq!(db.list_people(tmp.path()).unwrap().len(), 1);
        assert_eq!(db.unassign_photos_from_person(tmp.path(), p0_id, &["/DCIM/100APPLE/IMG_0001.JPG".into()]).unwrap(), 2);

        let merged = db.list_people(tmp.path()).unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "Alice");
        assert_eq!(merged[0].photo_count, 1);

        // Recording a skipped corrupt image excludes it from folder_ai_counts total_photos.
        assert_eq!(crate::ai::folder_ai_counts(tmp.path()).unwrap().total_photos, 2);
        db.record_skipped(&[("hash_dog".into(), "IMG_0002.JPG".into(), "corrupt".into())]).unwrap();
        assert!(db.skipped_hashes().unwrap().contains("hash_dog"));
        assert_eq!(db.list_skipped().unwrap().len(), 1);
        let counts = crate::ai::folder_ai_counts(tmp.path()).unwrap();
        assert_eq!(counts.total_photos, 1);
        assert_eq!(counts.total_videos, 1);

        // OCR FTS5 indexing & exact text search.
        db.upsert_ocr_text("hash_beach", Some("Electric Bill Invoice 2026 Total $142.50")).unwrap();
        let ocr_hits = db.search_ocr_text(tmp.path(), "invoice 2026", 10).unwrap();
        assert_eq!(ocr_hits.len(), 1);
        assert_eq!(ocr_hits[0].remote_path, "/DCIM/100APPLE/IMG_0001.JPG");

        // Near-duplicate grouping finds identical vectors inside same time window.
        db.upsert_batch(
            "dup-model",
            &[("hash_beach".into(), v1.clone()), ("hash_dog".into(), v1.clone())],
        )
        .unwrap();
        let dups = db.find_near_duplicates(tmp.path(), "dup-model", 0.96, 60).unwrap();
        assert_eq!(dups.len(), 1);
        assert_eq!(dups[0].items.len(), 2);

        drop(db);
        assert!(delete_ai_db(tmp.path()).unwrap());
        assert!(!ai_db_path(tmp.path()).exists());
    }
}

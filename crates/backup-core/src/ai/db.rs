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
pub const AI_SCHEMA_VERSION: u32 = 2;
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
        if version < AI_SCHEMA_VERSION {
            conn.execute_batch(&format!("PRAGMA user_version = {AI_SCHEMA_VERSION};"))?;
        }
        Ok(Self { conn })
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
        let by_hash = load_hash_to_files(backup_dir)?;
        let mut stmt = self.conn.prepare(
            "SELECT c.cluster_id, c.name, c.hidden, f.blake3_hex
             FROM face_clusters c
             JOIN faces f ON f.cluster_id = c.cluster_id
             WHERE c.hidden = 0
             ORDER BY c.cluster_id ASC, f.confidence DESC",
        )?;

        struct Accum {
            name: String,
            hidden: bool,
            hashes: HashSet<String>,
            cover_dest: Option<String>,
        }
        let mut map: HashMap<i64, Accum> = HashMap::new();
        let mut rows = stmt.query([])?;
        while let Some(row) = rows.next()? {
            let cid: i64 = row.get(0)?;
            let name: String = row.get(1)?;
            let hidden: i64 = row.get(2)?;
            let hash: String = row.get(3)?;
            if !by_hash.contains_key(&hash) {
                continue;
            }
            let entry = map.entry(cid).or_insert_with(|| Accum {
                name,
                hidden: hidden != 0,
                hashes: HashSet::new(),
                cover_dest: by_hash.get(&hash).and_then(|v| v.first()).map(|p| p.1.clone()),
            });
            entry.hashes.insert(hash);
        }

        let mut list: Vec<PersonClusterSummary> = map
            .into_iter()
            .map(|(cluster_id, acc)| PersonClusterSummary {
                cluster_id,
                name: acc.name,
                photo_count: acc.hashes.len(),
                cover_dest_name: acc.cover_dest,
                hidden: acc.hidden,
            })
            .collect();

        list.sort_by(|a, b| {
            let a_named = !a.name.trim().is_empty();
            let b_named = !b.name.trim().is_empty();
            b_named
                .cmp(&a_named)
                .then_with(|| b.photo_count.cmp(&a.photo_count))
                .then_with(|| a.cluster_id.cmp(&b.cluster_id))
        });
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

    pub fn remote_paths_for_person(
        &self,
        backup_dir: &Path,
        cluster_id: i64,
    ) -> Result<Vec<String>, BackupError> {
        let by_hash = load_hash_to_files(backup_dir)?;
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT blake3_hex FROM faces WHERE cluster_id = ?1")?;
        let mut rows = stmt.query(params![cluster_id])?;
        let mut out = Vec::new();
        while let Some(row) = rows.next()? {
            let hash: String = row.get(0)?;
            if let Some(files) = by_hash.get(&hash) {
                for (rp, _) in files {
                    out.push(rp.clone());
                }
            }
        }
        Ok(out)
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
        db.merge_people(people[1].cluster_id, people[0].cluster_id).unwrap();
        let merged = db.list_people(tmp.path()).unwrap();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].name, "Alice");
        assert_eq!(merged[0].photo_count, 2);

        drop(db);
        assert!(delete_ai_db(tmp.path()).unwrap());
        assert!(!ai_db_path(tmp.path()).exists());
    }
}

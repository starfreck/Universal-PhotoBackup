//! Local SQLite vector storage (`.uphotobackup/ai.db`) for on-device semantic AI search.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};

use crate::BackupError;
use crate::index::BackupIndex;
use crate::lock::{INDEX_DB_NAME, META_DIR_NAME};

pub const AI_DB_NAME: &str = "ai.db";
pub const AI_SCHEMA_VERSION: u32 = 1;

/// One semantic search result matched against `.uphotobackup/index.db`.
#[derive(Debug, Clone, PartialEq)]
pub struct AiSearchMatch {
    pub remote_path: String,
    pub dest_name: String,
    pub score: f32,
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
        let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version == 0 {
            conn.execute_batch(&format!("PRAGMA user_version = {AI_SCHEMA_VERSION};"))?;
        }
        Ok(Self { conn })
    }

    /// Returns all `blake3_hex` hashes already indexed for `model_id`.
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

    /// Returns total number of stored embeddings for `model_id`.
    pub fn count_embeddings(&self, model_id: &str) -> Result<usize, BackupError> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM image_embeddings WHERE model_id = ?1",
            params![model_id],
            |row| row.get(0),
        )?;
        Ok(count.max(0) as usize)
    }

    /// Inserts or updates a batch of L2-normalized embeddings in one transaction.
    pub fn upsert_batch(
        &mut self,
        model_id: &str,
        items: &[(String, Vec<f32>)],
    ) -> Result<(), BackupError> {
        if items.is_empty() {
            return Ok(());
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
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

    /// Computes exact cosine top-K matches joining embeddings against `<backup_dir>/.uphotobackup/index.db`.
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

        let meta_dir = backup_dir.join(META_DIR_NAME);
        if !meta_dir.join(INDEX_DB_NAME).exists() {
            return Ok(Vec::new());
        }
        let index = BackupIndex::open(&meta_dir)?;
        let known = index.load_known_map()?;
        if known.is_empty() {
            return Ok(Vec::new());
        }

        let mut by_hash: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (remote_path, info) in known {
            by_hash
                .entry(info.blake3_hex)
                .or_default()
                .push((remote_path, info.dest_name));
        }

        let mut stmt = self
            .conn
            .prepare("SELECT blake3_hex, vector FROM image_embeddings WHERE model_id = ?1")?;
        let mut rows = stmt.query(params![model_id])?;
        let mut scored: Vec<AiSearchMatch> = Vec::new();
        let mut tmp_vec = Vec::with_capacity(query_vec.len());

        while let Some(row) = rows.next()? {
            let hash: String = row.get(0)?;
            let Some(targets) = by_hash.get(&hash) else {
                continue;
            };
            let blob: Vec<u8> = row.get(1)?;
            if !le_bytes_into_f32(&blob, query_vec.len(), &mut tmp_vec) {
                continue;
            }
            let score = dot_product(query_vec, &tmp_vec);
            if score >= min_score {
                for (remote_path, dest_name) in targets {
                    scored.push(AiSearchMatch {
                        remote_path: remote_path.clone(),
                        dest_name: dest_name.clone(),
                        score,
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
}

/// Returns the `.uphotobackup/ai.db` path for `backup_dir`.
pub fn ai_db_path(backup_dir: &Path) -> PathBuf {
    backup_dir.join(META_DIR_NAME).join(AI_DB_NAME)
}

/// Returns the size on disk of `.uphotobackup/ai.db`, or `0` if absent.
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
        ])
        .unwrap();

        let mut v1 = vec![1.0f32, 0.0, 0.0, 0.0];
        let mut v2 = vec![0.1f32, 0.99, 0.0, 0.0];
        l2_normalize(&mut v1);
        l2_normalize(&mut v2);

        let mut db = AiDatabase::open_for_backup(tmp.path()).unwrap();
        db.upsert_batch(
            "test-model",
            &[("hash_beach".into(), v1.clone()), ("hash_dog".into(), v2)],
        )
        .unwrap();
        assert_eq!(db.count_embeddings("test-model").unwrap(), 2);

        let hits = db
            .search_similar(tmp.path(), &v1, "test-model", 5, 0.5)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].remote_path, "/DCIM/100APPLE/IMG_0001.JPG");
        assert!((hits[0].score - 1.0).abs() < 1e-4);

        drop(db);
        assert!(delete_ai_db(tmp.path()).unwrap());
        assert!(!ai_db_path(tmp.path()).exists());
    }
}

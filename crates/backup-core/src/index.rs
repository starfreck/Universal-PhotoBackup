use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, params};

use crate::BackupError;
use crate::lock::INDEX_DB_NAME;

/// Record of a file already backed up into the folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownFile {
    pub file_size: u64,
    pub mtime_secs: i64,
    pub blake3_hex: String,
    pub dest_name: String,
}

/// Entry to insert or update in the incremental index.
#[derive(Debug, Clone)]
pub struct BackedUpEntry {
    pub remote_path: String,
    pub file_size: u64,
    pub mtime_secs: i64,
    pub blake3_hex: String,
    pub dest_name: String,
    pub backed_up_at: i64,
}

/// Per-device SQLite index stored inside `.iphone-backup/index.db`.
pub struct BackupIndex {
    conn: Connection,
}

impl BackupIndex {
    /// Opens or initializes `index.db` in `DELETE` journal mode for exFAT/SMB portability.
    pub fn open(meta_dir: &Path) -> Result<Self, BackupError> {
        let db_path = meta_dir.join(INDEX_DB_NAME);
        let conn = Connection::open(db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=DELETE;
             PRAGMA synchronous=NORMAL;
             PRAGMA busy_timeout=5000;
             CREATE TABLE IF NOT EXISTS backed_up_files (
                 remote_path  TEXT PRIMARY KEY,
                 file_size    INTEGER NOT NULL,
                 mtime_secs   INTEGER NOT NULL,
                 blake3_hex   TEXT NOT NULL,
                 dest_name    TEXT NOT NULL,
                 backed_up_at INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS idx_backed_up_hash ON backed_up_files(blake3_hex);
             CREATE TABLE IF NOT EXISTS dcim_dir_cache (
                 dir_path    TEXT PRIMARY KEY,
                 mtime_secs  INTEGER NOT NULL,
                 entry_count INTEGER NOT NULL
             );",
        )?;
        Ok(Self { conn })
    }

    /// Loads all indexed files into memory for O(1) incremental diffing.
    pub fn load_known_map(&self) -> Result<HashMap<String, KnownFile>, BackupError> {
        let mut stmt = self.conn.prepare(
            "SELECT remote_path, file_size, mtime_secs, blake3_hex, dest_name FROM backed_up_files",
        )?;
        let rows = stmt.query_map([], |row| {
            let remote_path: String = row.get(0)?;
            let file_size: i64 = row.get(1)?;
            let mtime_secs: i64 = row.get(2)?;
            let blake3_hex: String = row.get(3)?;
            let dest_name: String = row.get(4)?;
            Ok((
                remote_path,
                KnownFile {
                    file_size: file_size.max(0) as u64,
                    mtime_secs,
                    blake3_hex,
                    dest_name,
                },
            ))
        })?;

        let mut map = HashMap::new();
        for row in rows {
            let (k, v) = row?;
            map.insert(k, v);
        }
        Ok(map)
    }

    /// Commits a batch of backed-up file records in a single SQLite transaction.
    pub fn insert_batch(&mut self, entries: &[BackedUpEntry]) -> Result<(), BackupError> {
        if entries.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO backed_up_files
                    (remote_path, file_size, mtime_secs, blake3_hex, dest_name, backed_up_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(remote_path) DO UPDATE SET
                    file_size    = excluded.file_size,
                    mtime_secs   = excluded.mtime_secs,
                    blake3_hex   = excluded.blake3_hex,
                    dest_name    = excluded.dest_name,
                    backed_up_at = excluded.backed_up_at",
            )?;
            for entry in entries {
                stmt.execute(params![
                    entry.remote_path,
                    entry.file_size as i64,
                    entry.mtime_secs,
                    entry.blake3_hex,
                    entry.dest_name,
                    entry.backed_up_at,
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Finds an existing `dest_name` with matching `blake3_hex` to avoid duplicate files.
    pub fn find_by_hash(&self, blake3_hex: &str) -> Result<Option<String>, BackupError> {
        let mut stmt = self
            .conn
            .prepare("SELECT dest_name FROM backed_up_files WHERE blake3_hex = ?1 LIMIT 1")?;
        let mut rows = stmt.query(params![blake3_hex])?;
        if let Some(row) = rows.next()? {
            Ok(Some(row.get(0)?))
        } else {
            Ok(None)
        }
    }

    /// Loads cached DCIM subfolder `(mtime_secs, entry_count)` snapshots.
    pub fn load_dir_cache(&self) -> Result<HashMap<String, (i64, usize)>, BackupError> {
        let mut stmt = self
            .conn
            .prepare("SELECT dir_path, mtime_secs, entry_count FROM dcim_dir_cache")?;
        let rows = stmt.query_map([], |row| {
            let dir_path: String = row.get(0)?;
            let mtime_secs: i64 = row.get(1)?;
            let entry_count: i64 = row.get(2)?;
            Ok((dir_path, (mtime_secs, entry_count.max(0) as usize)))
        })?;
        let mut map = HashMap::new();
        for row in rows {
            let (k, v) = row?;
            map.insert(k, v);
        }
        Ok(map)
    }

    /// Updates cached DCIM subfolder snapshots in a single transaction.
    pub fn upsert_dir_cache(&mut self, dirs: &[(String, i64, usize)]) -> Result<(), BackupError> {
        if dirs.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO dcim_dir_cache (dir_path, mtime_secs, entry_count)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(dir_path) DO UPDATE SET
                    mtime_secs  = excluded.mtime_secs,
                    entry_count = excluded.entry_count",
            )?;
            for (path, mtime, count) in dirs {
                stmt.execute(params![path, mtime, *count as i64])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Removes entries (e.g. missing or corrupted files) so the next scan marks them Pending.
    pub fn remove_paths(&mut self, remote_paths: &[String]) -> Result<(), BackupError> {
        if remote_paths.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare("DELETE FROM backed_up_files WHERE remote_path = ?1")?;
            for path in remote_paths {
                stmt.execute(params![path])?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

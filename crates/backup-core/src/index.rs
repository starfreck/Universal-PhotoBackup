use std::collections::HashMap;
use std::path::Path;

use rusqlite::{Connection, params};

use crate::BackupError;
use crate::lock::INDEX_DB_NAME;

const CURRENT_SCHEMA_VERSION: i64 = 4;

/// Summary metrics persisted in `.iphone-backup/index.db`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct BackupSummaryStats {
    pub dedup_saved_bytes: u64,
    pub dedup_saved_count: u64,
    pub last_backup_at: Option<i64>,
}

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
    /// Opens or initializes `index.db` in `DELETE` journal mode for exFAT/SMB portability,
    /// backing up pre-migration databases before applying additive schema upgrades.
    pub fn open(meta_dir: &Path) -> Result<Self, BackupError> {
        let db_path = meta_dir.join(INDEX_DB_NAME);
        let existed = db_path.exists() && db_path.metadata().is_ok_and(|m| m.len() > 0);
        let conn = Connection::open(&db_path)?;
        conn.execute_batch(
            "PRAGMA journal_mode=DELETE;
             PRAGMA synchronous=NORMAL;
             PRAGMA cache_size=-16384;
             PRAGMA temp_store=MEMORY;
             PRAGMA busy_timeout=5000;",
        )?;

        let current_ver: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if existed && current_ver < CURRENT_SCHEMA_VERSION {
            let bak_path = meta_dir.join(format!("index.db.bak-v{current_ver}"));
            if !bak_path.exists() {
                let _ = std::fs::copy(&db_path, &bak_path);
            }
        }

        if current_ver < 1 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS backed_up_files (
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
        }

        if current_ver < 2 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS backup_stats (
                     key       TEXT PRIMARY KEY,
                     value_int INTEGER NOT NULL DEFAULT 0
                 );
                 CREATE TABLE IF NOT EXISTS backup_runs (
                     id           INTEGER PRIMARY KEY AUTOINCREMENT,
                     started_at   INTEGER NOT NULL,
                     finished_at  INTEGER NOT NULL,
                     copied_count INTEGER NOT NULL,
                     skipped_count INTEGER NOT NULL,
                     failed_count INTEGER NOT NULL,
                     bytes_copied INTEGER NOT NULL
                 );
                 INSERT OR IGNORE INTO backup_stats(key, value_int)
                 SELECT 'last_backup_at', COALESCE(MAX(backed_up_at), 0) FROM backed_up_files;",
            )?;
        }

        if current_ver < 3 {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS media_locations (
                     blake3_hex TEXT PRIMARY KEY,
                     lat        REAL NOT NULL,
                     lon        REAL NOT NULL,
                     city       TEXT NOT NULL,
                     country    TEXT NOT NULL
                 );",
            )?;
        }

        if current_ver == 3 {
            // Re-index cached locations once using the 34k-city GeoNames gazetteer + video GPS.
            conn.execute_batch("DELETE FROM media_locations;")?;
        }

        if current_ver != CURRENT_SCHEMA_VERSION {
            conn.execute_batch(&format!("PRAGMA user_version = {CURRENT_SCHEMA_VERSION};"))?;
        }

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

    /// Updates `dest_name` paths after safe layout migration.
    pub fn update_dest_names(&mut self, updates: &[(String, String)]) -> Result<(), BackupError> {
        if updates.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt =
                tx.prepare("UPDATE backed_up_files SET dest_name = ?1 WHERE remote_path = ?2")?;
            for (remote_path, dest_name) in updates {
                stmt.execute(params![dest_name, remote_path])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn update_dest_names_and_mtimes(
        &mut self,
        updates: &[(String, String, i64)],
    ) -> Result<(), BackupError> {
        if updates.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "UPDATE backed_up_files SET dest_name = ?1, mtime_secs = ?2 WHERE remote_path = ?3",
            )?;
            for (remote_path, dest_name, mtime_secs) in updates {
                stmt.execute(params![dest_name, mtime_secs, remote_path])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Accumulates deduplicated file count and bytes saved.
    pub fn record_dedup_savings(&mut self, count: u64, bytes: u64) -> Result<(), BackupError> {
        if count == 0 && bytes == 0 {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO backup_stats(key, value_int) VALUES('dedup_saved_count', ?1)
             ON CONFLICT(key) DO UPDATE SET value_int = value_int + excluded.value_int",
            params![count as i64],
        )?;
        tx.execute(
            "INSERT INTO backup_stats(key, value_int) VALUES('dedup_saved_bytes', ?1)
             ON CONFLICT(key) DO UPDATE SET value_int = value_int + excluded.value_int",
            params![bytes as i64],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Records a finished backup run and updates `last_backup_at`.
    pub fn record_backup_run(
        &mut self,
        started_at: i64,
        finished_at: i64,
        copied: usize,
        skipped: usize,
        failed: usize,
        bytes_copied: u64,
    ) -> Result<(), BackupError> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO backup_runs(started_at, finished_at, copied_count, skipped_count, failed_count, bytes_copied)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                started_at,
                finished_at,
                copied as i64,
                skipped as i64,
                failed as i64,
                bytes_copied as i64,
            ],
        )?;
        tx.execute(
            "INSERT INTO backup_stats(key, value_int) VALUES('last_backup_at', ?1)
             ON CONFLICT(key) DO UPDATE SET value_int = MAX(value_int, excluded.value_int)",
            params![finished_at],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Reads persisted summary metrics (`dedup_saved_bytes`, `dedup_saved_count`, `last_backup_at`).
    pub fn load_summary_stats(&self) -> Result<BackupSummaryStats, BackupError> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value_int FROM backup_stats")?;
        let mut stats = BackupSummaryStats::default();
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
        for row in rows {
            let (key, val) = row?;
            match key.as_str() {
                "dedup_saved_bytes" => stats.dedup_saved_bytes = val.max(0) as u64,
                "dedup_saved_count" => stats.dedup_saved_count = val.max(0) as u64,
                "last_backup_at" if val > 0 => stats.last_backup_at = Some(val),
                _ => {}
            }
        }
        Ok(stats)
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

    pub fn scanned_location_hashes(&self) -> Result<std::collections::HashSet<String>, BackupError> {
        let mut stmt = self.conn.prepare("SELECT blake3_hex FROM media_locations")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = std::collections::HashSet::new();
        for row in rows {
            out.insert(row?);
        }
        Ok(out)
    }

    pub fn upsert_locations_batch(
        &mut self,
        items: &[(String, f64, f64, String, String)],
    ) -> Result<(), BackupError> {
        if items.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO media_locations (blake3_hex, lat, lon, city, country)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(blake3_hex) DO UPDATE SET
                    lat = excluded.lat,
                    lon = excluded.lon,
                    city = excluded.city,
                    country = excluded.country",
            )?;
            for (hash, lat, lon, city, country) in items {
                stmt.execute(params![hash, lat, lon, city, country])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Maps `blake3_hex -> "City, CC"` for all geotagged files.
    pub fn load_locations_by_hash(&self) -> Result<HashMap<String, String>, BackupError> {
        let mut stmt = self
            .conn
            .prepare("SELECT blake3_hex, city, country FROM media_locations WHERE city != ''")?;
        let rows = stmt.query_map([], |row| {
            let h: String = row.get(0)?;
            let c: String = row.get(1)?;
            let cc: String = row.get(2)?;
            Ok((h, format!("{c}, {cc}")))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (h, label) = row?;
            out.insert(h, label);
        }
        Ok(out)
    }

    /// Lists discovered cities `"City, CC"` with backed-up photo counts, sorted descending.
    pub fn list_places(&self) -> Result<Vec<(String, usize)>, BackupError> {
        let mut stmt = self.conn.prepare(
            "SELECT m.city || ', ' || m.country AS place, COUNT(*) AS cnt
             FROM backed_up_files b
             JOIN media_locations m ON m.blake3_hex = b.blake3_hex
             WHERE m.city != ''
             GROUP BY place
             ORDER BY cnt DESC, place ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?.max(0) as usize))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

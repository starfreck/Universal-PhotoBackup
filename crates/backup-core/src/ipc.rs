use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Commands sent from the GPUI supervisor to a per-device worker process over stdin.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkerCommand {
    /// Scan device media and compare against the backup folder's index.
    Scan {
        udid: String,
        backup_dir: PathBuf,
        include_videos: bool,
        include_aae: bool,
        /// Optional local directory source for testing without a physical iPhone.
        mock_source_dir: Option<PathBuf>,
    },
    /// Start or resume backing up all pending files (or an explicit `only_remote_paths` selection).
    StartBackup {
        udid: String,
        backup_dir: PathBuf,
        include_videos: bool,
        include_aae: bool,
        /// Optional local directory source for testing without a physical iPhone.
        mock_source_dir: Option<PathBuf>,
        /// Optional subset of remote paths to back up (selective backup).
        #[serde(default)]
        only_remote_paths: Option<Vec<String>>,
        /// Prepend `YYYY-MM-DD_` capture date prefix while keeping flat folder layout.
        #[serde(default)]
        date_prefix: bool,
    },
    /// Generate cached JPEG thumbnails for the requested remote paths.
    GenerateThumbnails {
        udid: String,
        backup_dir: Option<PathBuf>,
        /// `(remote_path, size, mtime_secs, dest_name)`
        items: Vec<(String, u64, i64, Option<String>)>,
        mock_source_dir: Option<PathBuf>,
    },
    /// Re-hash all indexed files on disk with BLAKE3 and unmark missing/corrupted ones.
    VerifyBackup {
        udid: String,
        backup_dir: PathBuf,
        prune_orphan_aae: bool,
    },
    /// Delete a backed-up file from disk (and optionally its matching .AAE sidecar).
    DeleteFromDisk {
        udid: String,
        backup_dir: PathBuf,
        remote_path: String,
        dest_name: String,
        remove_orphan_aae: bool,
    },
    /// Import manually backed-up photos from `source_dir` into `backup_dir` with BLAKE3 deduplication.
    ImportFolder {
        udid: String,
        backup_dir: PathBuf,
        source_dir: PathBuf,
        include_videos: bool,
        include_aae: bool,
        /// Prepend `YYYY-MM-DD_` capture date prefix while keeping flat folder layout.
        #[serde(default)]
        date_prefix: bool,
    },
    /// Cancel any in-flight scan or backup cleanly.
    Cancel,
    /// Terminate the worker process.
    Shutdown,
}

/// Backup status of an individual media item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Pending,
    BackedUp,
    Archived,
    Failed,
}

/// Metadata for a single media item reported to the UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaItemInfo {
    pub remote_path: String,
    pub file_name: String,
    pub size: u64,
    pub mtime_secs: i64,
    pub status: FileStatus,
    pub dest_name: Option<String>,
}

/// Events streamed from a per-device worker process to the GPUI supervisor over stdout.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WorkerEvent {
    Ready {
        udid: String,
    },
    ScanComplete {
        udid: String,
        total_files: usize,
        pending_files: usize,
        backed_up_files: usize,
        archived_files: usize,
        total_pending_bytes: u64,
        #[serde(default)]
        free_space_bytes: Option<u64>,
        items: Vec<MediaItemInfo>,
    },
    FileProgress {
        udid: String,
        remote_path: String,
        dest_name: String,
        bytes_written: u64,
        total_bytes: u64,
    },
    FileCompleted {
        udid: String,
        remote_path: String,
        dest_name: String,
        blake3_hex: String,
    },
    ThumbnailReady {
        udid: String,
        remote_path: String,
        thumb_path: PathBuf,
    },
    BackupComplete {
        udid: String,
        copied_count: usize,
        skipped_count: usize,
        failed_count: usize,
    },
    VerifyComplete {
        udid: String,
        verified_count: usize,
        missing_count: usize,
        corrupted_count: usize,
        orphan_aae_removed: usize,
    },
    ImportComplete {
        udid: String,
        imported_count: usize,
        deduped_count: usize,
        failed_count: usize,
    },
    DeletedFromDisk {
        udid: String,
        remote_path: String,
        removed_aae_count: usize,
    },
    Error {
        udid: String,
        message: String,
    },
}

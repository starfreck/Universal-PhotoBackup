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
        /// Prepend `YYYY-MM-DD_` capture date prefix while keeping folder layout.
        #[serde(default)]
        date_prefix: bool,
        /// Organize newly backed-up files into `YYYY/MM/` subfolders.
        #[serde(default)]
        organize_by_month: bool,
    },
    /// Generate cached JPEG thumbnails for the requested remote paths.
    GenerateThumbnails {
        udid: String,
        backup_dir: Option<PathBuf>,
        /// `(remote_path, size, mtime_secs, dest_name)`
        items: Vec<(String, u64, i64, Option<String>)>,
        mock_source_dir: Option<PathBuf>,
    },
    /// Re-hash indexed files on disk with BLAKE3 (optionally only the newest `sample_limit` files).
    VerifyBackup {
        udid: String,
        backup_dir: PathBuf,
        prune_orphan_aae: bool,
        #[serde(default)]
        sample_limit: Option<usize>,
    },
    /// Incrementally mirror backed-up files from `backup_dir` to a secondary `dest_dir` (3-2-1 backup).
    MirrorBackup {
        udid: String,
        backup_dir: PathBuf,
        dest_dir: PathBuf,
    },
    /// Copy selected backed-up files into a user-chosen export folder.
    ExportFiles {
        udid: String,
        backup_dir: PathBuf,
        dest_dir: PathBuf,
        remote_paths: Vec<String>,
    },
    /// Delete a backed-up file from disk (and optionally its matching .AAE sidecar).
    DeleteFromDisk {
        udid: String,
        backup_dir: PathBuf,
        remote_path: String,
        dest_name: String,
        remove_orphan_aae: bool,
    },
    /// Delete backed-up originals from the connected iPhone after verifying local BLAKE3 integrity.
    DeleteFromDevice {
        udid: String,
        backup_dir: PathBuf,
        remote_paths: Vec<String>,
        #[serde(default)]
        mock_source_dir: Option<PathBuf>,
    },
    /// Import manually backed-up photos from `source_dir` into `backup_dir` with BLAKE3 deduplication.
    ImportFolder {
        udid: String,
        backup_dir: PathBuf,
        source_dir: PathBuf,
        include_videos: bool,
        include_aae: bool,
        /// Prepend `YYYY-MM-DD_` capture date prefix.
        #[serde(default)]
        date_prefix: bool,
        /// Organize imported files into `YYYY/MM/` subfolders.
        #[serde(default)]
        organize_by_month: bool,
        /// Delete imported loose media files from `source_dir` only after BLAKE3 verification.
        #[serde(default)]
        delete_source: bool,
    },
    /// Safely migrate existing backed-up files on disk to `Flat` or `YYYY/MM/` layout.
    MigrateLayout {
        udid: String,
        backup_dir: PathBuf,
        organize_by_month: bool,
        #[serde(default)]
        date_prefix: bool,
    },
    /// Query downloaded AI models, runtime size, and per-folder embedding index counts.
    AiStatus {
        udid: String,
        #[serde(default)]
        backup_dir: Option<PathBuf>,
        #[serde(default)]
        pack_id: Option<String>,
    },
    /// Opt-In: download selected AI model pack ONNX models and shared ONNX Runtime on demand.
    AiDownloadModels {
        udid: String,
        #[serde(default)]
        backup_dir: Option<PathBuf>,
        #[serde(default)]
        pack_id: Option<String>,
    },
    /// Opt-Out: cancel indexing, unload ONNX sessions, and delete downloaded models (or only one pack).
    AiDeleteModels {
        udid: String,
        #[serde(default)]
        backup_dir: Option<PathBuf>,
        #[serde(default)]
        pack_id: Option<String>,
    },
    /// Incrementally index unindexed backed-up photos (and optional faces/videos) into `.uphotobackup/ai.db`.
    AiStartIndex {
        udid: String,
        backup_dir: PathBuf,
        #[serde(default)]
        index_faces: bool,
        #[serde(default)]
        index_videos: bool,
        #[serde(default)]
        pack_id: Option<String>,
    },
    /// Pause active AI indexing and unload ONNX sessions from RAM.
    AiPauseIndex {
        udid: String,
    },
    /// Per-folder Opt-Out: delete `.uphotobackup/ai.db` for `backup_dir`.
    AiClearIndex {
        udid: String,
        backup_dir: PathBuf,
    },
    /// Run semantic natural-language search against `.uphotobackup/ai.db`.
    AiSearch {
        udid: String,
        backup_dir: PathBuf,
        query: String,
        #[serde(default)]
        limit: Option<usize>,
        #[serde(default)]
        pack_id: Option<String>,
    },
    /// List detected person clusters in `.uphotobackup/ai.db`.
    AiListPeople {
        udid: String,
        backup_dir: PathBuf,
    },
    /// Rename a detected person cluster.
    AiRenamePerson {
        udid: String,
        backup_dir: PathBuf,
        cluster_id: i64,
        name: String,
    },
    /// Merge one person cluster into another.
    AiMergePeople {
        udid: String,
        backup_dir: PathBuf,
        source_cluster_id: i64,
        target_cluster_id: i64,
    },
    /// Hide or unhide a detected person cluster.
    AiHidePerson {
        udid: String,
        backup_dir: PathBuf,
        cluster_id: i64,
        hidden: bool,
    },
    /// Return remote_paths belonging to one person cluster for Grid/Table filtering.
    AiPersonPhotos {
        udid: String,
        backup_dir: PathBuf,
        cluster_id: i64,
    },
    /// Remove wrongly classified photo(s) from one person cluster ("Not This Person").
    AiUnassignFace {
        udid: String,
        backup_dir: PathBuf,
        cluster_id: i64,
        remote_paths: Vec<String>,
    },
    /// Move photo(s) from one person cluster to another ("Move to Person").
    AiReassignFace {
        udid: String,
        backup_dir: PathBuf,
        source_cluster_id: i64,
        target_cluster_id: i64,
        remote_paths: Vec<String>,
    },
    /// Generate cropped square face avatars for visible person clusters.
    AiGenerateFaceThumbs {
        udid: String,
        backup_dir: PathBuf,
        /// `(cluster_id, dest_name, cover_x, cover_y, cover_w, cover_h)`
        items: Vec<(i64, String, f32, f32, f32, f32)>,
    },
    /// List unreadable/corrupt files recorded in `ai_skipped`.
    AiListSkipped {
        udid: String,
        backup_dir: PathBuf,
    },
    /// Find near-duplicate or burst photo groups using existing CLIP embeddings.
    AiFindDuplicates {
        udid: String,
        backup_dir: PathBuf,
        #[serde(default)]
        min_similarity: Option<f32>,
        #[serde(default)]
        max_window_secs: Option<i64>,
    },
    /// Incrementally index EXIF GPS locations into `.uphotobackup/index.db` and emit `PlacesList`.
    IndexPlaces {
        udid: String,
        backup_dir: PathBuf,
    },
    /// Check GitHub Releases for a newer version matching this OS and package type.
    CheckUpdate {
        current_version: String,
        flavor: String,
        #[serde(default)]
        current_exe: Option<String>,
    },
    /// Download and install a matching release asset in-app.
    InstallUpdate {
        asset_url: String,
        asset_name: String,
        package_type: String,
        #[serde(default)]
        current_exe: Option<String>,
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
    #[serde(default)]
    pub is_live_photo: bool,
    #[serde(default)]
    pub live_video_path: Option<String>,
    #[serde(default)]
    pub is_screenshot: bool,
    #[serde(default)]
    pub year_month: Option<String>,
    #[serde(default)]
    pub location: Option<String>,
}

/// Discovered city/country summary from EXIF GPS metadata.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlaceSummaryDto {
    pub name: String,
    pub count: usize,
}

/// Unreadable/corrupt item skipped during AI indexing.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSkippedDto {
    pub blake3_hex: String,
    pub rel_path: String,
    pub reason: String,
}

/// One item inside a near-duplicate / burst group.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiDuplicateItemDto {
    pub remote_path: String,
    pub dest_name: String,
    pub file_size: u64,
    pub mtime_secs: i64,
    pub similarity: f32,
}

/// Group of visually near-identical photos detected from CLIP embeddings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiDuplicateGroupDto {
    pub items: Vec<AiDuplicateItemDto>,
}

/// Semantic match from local MobileCLIP2 search.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiSearchMatchDto {
    pub remote_path: String,
    pub dest_name: String,
    pub score: f32,
    #[serde(default)]
    pub timestamp_ms: Option<u64>,
}

/// Summary of one person cluster detected in `.uphotobackup/ai.db`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiPersonDto {
    pub cluster_id: i64,
    pub name: String,
    pub photo_count: usize,
    pub cover_dest_name: Option<String>,
    #[serde(default)]
    pub cover_x: f32,
    #[serde(default)]
    pub cover_y: f32,
    #[serde(default)]
    pub cover_w: f32,
    #[serde(default)]
    pub cover_h: f32,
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
        #[serde(default)]
        dedup_saved_bytes: u64,
        #[serde(default)]
        dedup_saved_count: u64,
        #[serde(default)]
        last_backup_at: Option<i64>,
        items: Vec<MediaItemInfo>,
    },
    FileProgress {
        udid: String,
        remote_path: String,
        dest_name: String,
        bytes_written: u64,
        total_bytes: u64,
    },
    StageProgress {
        udid: String,
        stage: String,
        detail: String,
        #[serde(default)]
        progress: Option<f64>,
    },
    FileCompleted {
        udid: String,
        remote_path: String,
        dest_name: String,
        blake3_hex: String,
    },
    FileFailed {
        udid: String,
        remote_path: String,
        file_name: String,
        size: u64,
        mtime_secs: i64,
        error: String,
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
        #[serde(default)]
        cancelled: bool,
    },
    VerifyComplete {
        udid: String,
        verified_count: usize,
        missing_count: usize,
        corrupted_count: usize,
        orphan_aae_removed: usize,
        #[serde(default)]
        cancelled: bool,
    },
    ImportComplete {
        udid: String,
        imported_count: usize,
        deduped_count: usize,
        failed_count: usize,
        #[serde(default)]
        deleted_source_count: usize,
        #[serde(default)]
        errors: Vec<String>,
        #[serde(default)]
        cancelled: bool,
    },
    DeletedFromDisk {
        udid: String,
        remote_path: String,
        removed_aae_count: usize,
    },
    DeletedFromDevice {
        udid: String,
        deleted_count: usize,
        failed_count: usize,
        freed_bytes: u64,
    },
    LayoutMigrated {
        udid: String,
        moved_count: usize,
    },
    DriveDisconnected {
        udid: String,
        backup_dir: PathBuf,
    },
    AiStatus {
        udid: String,
        ready: bool,
        models_bytes: u64,
        indexed_count: usize,
        total_count: usize,
        #[serde(default)]
        video_indexed_count: usize,
        #[serde(default)]
        video_total_count: usize,
        #[serde(default)]
        people_count: usize,
        ai_db_bytes: u64,
        indexing: bool,
        #[serde(default)]
        pack_id: String,
        #[serde(default)]
        db_pack_id: Option<String>,
        #[serde(default)]
        light_ready: bool,
        #[serde(default)]
        accurate_ready: bool,
        #[serde(default)]
        light_bytes: u64,
        #[serde(default)]
        accurate_bytes: u64,
        #[serde(default)]
        ultra_ready: bool,
        #[serde(default)]
        ultra_bytes: u64,
    },
    AiDownloadProgress {
        udid: String,
        downloaded_bytes: u64,
        total_bytes: u64,
        file: String,
    },
    AiDownloadComplete {
        udid: String,
        ready: bool,
        models_bytes: u64,
        #[serde(default)]
        pack_id: String,
        #[serde(default)]
        light_ready: bool,
        #[serde(default)]
        accurate_ready: bool,
        #[serde(default)]
        ultra_ready: bool,
    },
    AiIndexProgress {
        udid: String,
        indexed: usize,
        total: usize,
    },
    AiIndexComplete {
        udid: String,
        indexed: usize,
        total: usize,
        #[serde(default)]
        video_indexed: usize,
        #[serde(default)]
        video_total: usize,
        #[serde(default)]
        people_count: usize,
        failed: usize,
        #[serde(default)]
        failed_samples: Vec<String>,
        cancelled: bool,
        ai_db_bytes: u64,
        #[serde(default)]
        pack_id: String,
    },
    AiSearchResults {
        udid: String,
        query: String,
        matches: Vec<AiSearchMatchDto>,
    },
    AiPeopleList {
        udid: String,
        people: Vec<AiPersonDto>,
    },
    AiPersonPhotos {
        udid: String,
        cluster_id: i64,
        remote_paths: Vec<String>,
    },
    AiFaceAvatarReady {
        udid: String,
        cluster_id: i64,
        avatar_path: PathBuf,
    },
    AiSkippedList {
        udid: String,
        items: Vec<AiSkippedDto>,
    },
    AiDuplicatesList {
        udid: String,
        groups: Vec<AiDuplicateGroupDto>,
    },
    MirrorComplete {
        udid: String,
        copied_count: usize,
        skipped_count: usize,
        failed_count: usize,
        dest_dir: PathBuf,
    },
    ExportComplete {
        udid: String,
        exported_count: usize,
        failed_count: usize,
        dest_dir: PathBuf,
    },
    PlacesList {
        udid: String,
        places: Vec<PlaceSummaryDto>,
    },
    UpdateStatus {
        current_version: String,
        latest_version: String,
        update_available: bool,
        release_notes: String,
        asset_name: String,
        asset_url: String,
        asset_size: u64,
        package_type: String,
        package_label: String,
        html_url: String,
    },
    UpdateProgress {
        downloaded_bytes: u64,
        total_bytes: u64,
    },
    UpdateReadyToRelaunch {
        message: String,
        relaunch_path: Option<String>,
    },
    Error {
        udid: String,
        message: String,
    },
}

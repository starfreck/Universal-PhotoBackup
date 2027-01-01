use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use backup_core::device::ConnectedDevice;
use backup_core::ipc::{AiPersonDto, FileStatus, MediaItemInfo, WorkerCommand, WorkerEvent};
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use serde::{Deserialize, Serialize};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeviceConfig {
    backup_dir: PathBuf,
    #[serde(default)]
    auto_backup: bool,
    #[serde(default = "default_true")]
    include_videos: bool,
    #[serde(default)]
    include_aae: bool,
    #[serde(default = "default_true")]
    prune_orphan_aae: bool,
    #[serde(default)]
    date_prefix: bool,
    #[serde(default)]
    organize_by_month: bool,
    #[serde(default)]
    device_name: Option<String>,
    #[serde(default)]
    device_class: Option<String>,
    #[serde(default)]
    platform: Option<String>,
}

impl DeviceConfig {
    fn with_dir(backup_dir: PathBuf) -> Self {
        Self {
            backup_dir,
            auto_backup: false,
            include_videos: true,
            include_aae: false,
            prune_orphan_aae: true,
            date_prefix: false,
            organize_by_month: false,
            device_name: None,
            device_class: None,
            platform: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilterMode {
    All,
    Pending,
    BackedUp,
    Archived,
    Failed,
    Aae,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortMode {
    Newest,
    Oldest,
    Name,
    Largest,
}

fn unix_year(mtime_secs: i64) -> i32 {
    if mtime_secs <= 0 {
        return 0;
    }
    let z = mtime_secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (y + i64::from(m <= 2)) as i32
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ViewMode {
    Grid,
    Table,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LibrarySection {
    Photos,
    People,
}

struct WorkerHandle {
    stdin: ChildStdin,
    child: Child,
    events: Receiver<WorkerEvent>,
}

impl WorkerHandle {
    fn spawn() -> std::io::Result<Self> {
        let mut child = Command::new(worker_binary())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(ev) = serde_json::from_str::<WorkerEvent>(&line) {
                    if tx.send(ev).is_err() {
                        break;
                    }
                }
            }
        });
        Ok(Self {
            stdin,
            child,
            events: rx,
        })
    }

    fn send(&mut self, cmd: &WorkerCommand) {
        if let Ok(line) = serde_json::to_string(cmd) {
            let _ = writeln!(self.stdin, "{line}");
            let _ = self.stdin.flush();
        }
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.send(&WorkerCommand::Shutdown);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct DeviceSession {
    device: ConnectedDevice,
    worker: Option<WorkerHandle>,
    items: Vec<MediaItemInfo>,
    thumbnails: HashMap<String, PathBuf>,
    requested_thumbs: HashSet<String>,
    filter: FilterMode,
    sort_mode: SortMode,
    search_query: String,
    view_mode: ViewMode,
    active_section: LibrarySection,
    people_search: String,
    people_show_single: bool,
    is_running: bool,
    is_verifying: bool,
    is_importing: bool,
    is_cancelling: bool,
    is_paused: bool,
    is_drive_disconnected: bool,
    status_line: String,
    progress_fraction: f64,
    completed_bytes: u64,
    total_pending_bytes: u64,
    dedup_saved_bytes: u64,
    dedup_saved_count: u64,
    last_backup_at: Option<i64>,
    last_run_failed_paths: HashSet<String>,
    transfer_started_at: Option<std::time::Instant>,
    selected_item: Option<MediaItemInfo>,
    mock_source_dir: Option<PathBuf>,
    ai_indexed_count: usize,
    ai_total_count: usize,
    ai_video_indexed_count: usize,
    ai_video_total_count: usize,
    ai_people_count: usize,
    ai_index_done: usize,
    ai_index_total: usize,
    ai_db_bytes: u64,
    ai_indexing: bool,
    ai_unindexed_dismissed: bool,
    ai_notice_message: Option<String>,
    ai_people: Vec<AiPersonDto>,
    selected_person_cluster_id: Option<i64>,
    loading_person_cluster_id: Option<i64>,
    person_filter_paths: HashSet<String>,
    person_paths_cache: HashMap<i64, HashSet<String>>,
    face_avatars: HashMap<i64, PathBuf>,
    requested_avatars: HashSet<i64>,
    ai_search_query: String,
    ai_search_scores: HashMap<String, f32>,
    ai_search_timestamps: HashMap<String, u64>,
    ai_search_gen: u64,
    places: Vec<backup_core::ipc::PlaceSummaryDto>,
    selected_place: Option<String>,
    did_rescan_for_places: bool,
}

fn person_display_name(p: &AiPersonDto) -> String {
    let trimmed = p.name.trim();
    if trimmed.is_empty() {
        format!("Person #{}", p.cluster_id)
    } else {
        trimmed.to_string()
    }
}

fn item_matches_filter(
    item: &MediaItemInfo,
    filter: FilterMode,
    query: &str,
    ai_active: bool,
    ai_scores: &HashMap<String, f32>,
    person_paths: Option<&HashSet<String>>,
    selected_place: Option<&str>,
) -> bool {
    let in_person = person_paths.is_some();
    if let Some(paths) = person_paths
        && !paths.contains(&item.remote_path)
    {
        return false;
    }
    if !in_person
        && let Some(place) = selected_place
        && item.location.as_deref() != Some(place)
    {
        return false;
    }
    let is_aae = item
        .file_name
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("aae"));
    let status_ok = if in_person {
        !is_aae
    } else {
        match filter {
            FilterMode::All => !is_aae,
            FilterMode::Pending => !is_aae && item.status == FileStatus::Pending,
            FilterMode::BackedUp => !is_aae && item.status == FileStatus::BackedUp,
            FilterMode::Archived => !is_aae && item.status == FileStatus::Archived,
            FilterMode::Failed => item.status == FileStatus::Failed,
            FilterMode::Aae => is_aae,
        }
    };
    if !status_ok {
        return false;
    }
    let q = query.trim();
    if q.is_empty() {
        return true;
    }
    if item
        .file_name
        .to_ascii_lowercase()
        .contains(&q.to_ascii_lowercase())
        || item
            .location
            .as_deref()
            .is_some_and(|l| l.to_ascii_lowercase().contains(&q.to_ascii_lowercase()))
    {
        return true;
    }
    ai_active && ai_scores.contains_key(&item.remote_path)
}

fn filtered_people(sess: &DeviceSession) -> Vec<&AiPersonDto> {
    let q = sess.people_search.trim().to_ascii_lowercase();
    sess.ai_people
        .iter()
        .filter(|p| {
            if !sess.people_show_single && p.photo_count < 2 && p.name.trim().is_empty() {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            person_display_name(p).to_ascii_lowercase().contains(&q)
        })
        .collect()
}

fn filtered_items<'a>(sess: &'a DeviceSession, ai_enabled: bool) -> Vec<&'a MediaItemInfo> {
    let q = sess.search_query.trim();
    let ai_active = ai_enabled
        && q.len() >= 2
        && sess.ai_search_query == q
        && !sess.ai_search_scores.is_empty();
    let person_paths = if sess.active_section == LibrarySection::People {
        sess.selected_person_cluster_id.map(|_| &sess.person_filter_paths)
    } else {
        None
    };
    let mut list: Vec<&MediaItemInfo> = sess
        .items
        .iter()
        .filter(|item| {
            item_matches_filter(
                item,
                sess.filter,
                q,
                ai_active,
                &sess.ai_search_scores,
                person_paths,
                sess.selected_place.as_deref(),
            )
        })
        .collect();
    if ai_active {
        let q_lower = q.to_ascii_lowercase();
        list.sort_by(|a, b| {
            let a_name = if a.file_name.to_ascii_lowercase().contains(&q_lower) {
                10.0f32
            } else {
                0.0f32
            };
            let b_name = if b.file_name.to_ascii_lowercase().contains(&q_lower) {
                10.0f32
            } else {
                0.0f32
            };
            let a_score = a_name + sess.ai_search_scores.get(&a.remote_path).copied().unwrap_or(0.0);
            let b_score = b_name + sess.ai_search_scores.get(&b.remote_path).copied().unwrap_or(0.0);
            b_score
                .partial_cmp(&a_score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.mtime_secs.cmp(&a.mtime_secs))
        });
    } else {
        list.sort_by(|a, b| match sess.sort_mode {
            SortMode::Newest => b
                .mtime_secs
                .cmp(&a.mtime_secs)
                .then_with(|| a.file_name.to_ascii_lowercase().cmp(&b.file_name.to_ascii_lowercase())),
            SortMode::Oldest => a
                .mtime_secs
                .cmp(&b.mtime_secs)
                .then_with(|| a.file_name.to_ascii_lowercase().cmp(&b.file_name.to_ascii_lowercase())),
            SortMode::Name => a
                .file_name
                .to_ascii_lowercase()
                .cmp(&b.file_name.to_ascii_lowercase()),
            SortMode::Largest => b
                .size
                .cmp(&a.size)
                .then_with(|| b.mtime_secs.cmp(&a.mtime_secs)),
        });
    }
    list
}

impl DeviceSession {
    fn new(device: ConnectedDevice, mock_source_dir: Option<PathBuf>) -> Self {
        Self {
            device,
            worker: WorkerHandle::spawn().ok(),
            items: Vec::new(),
            thumbnails: HashMap::new(),
            requested_thumbs: HashSet::new(),
            filter: FilterMode::All,
            sort_mode: SortMode::Newest,
            search_query: String::new(),
            view_mode: ViewMode::Grid,
            active_section: LibrarySection::Photos,
            people_search: String::new(),
            people_show_single: false,
            is_running: false,
            is_verifying: false,
            is_importing: false,
            is_cancelling: false,
            is_paused: false,
            is_drive_disconnected: false,
            status_line: "Ready. Click Scan to load photos".into(),
            progress_fraction: 0.0,
            completed_bytes: 0,
            total_pending_bytes: 0,
            dedup_saved_bytes: 0,
            dedup_saved_count: 0,
            last_backup_at: None,
            last_run_failed_paths: HashSet::new(),
            transfer_started_at: None,
            selected_item: None,
            mock_source_dir,
            ai_indexed_count: 0,
            ai_total_count: 0,
            ai_video_indexed_count: 0,
            ai_video_total_count: 0,
            ai_people_count: 0,
            ai_index_done: 0,
            ai_index_total: 0,
            ai_db_bytes: 0,
            ai_indexing: false,
            ai_unindexed_dismissed: false,
            ai_notice_message: None,
            ai_people: Vec::new(),
            selected_person_cluster_id: None,
            loading_person_cluster_id: None,
            person_filter_paths: HashSet::new(),
            person_paths_cache: HashMap::new(),
            face_avatars: HashMap::new(),
            requested_avatars: HashSet::new(),
            ai_search_query: String::new(),
            ai_search_scores: HashMap::new(),
            ai_search_timestamps: HashMap::new(),
            ai_search_gen: 0,
            places: Vec::new(),
            selected_place: None,
            did_rescan_for_places: false,
        }
    }

    fn scan(&mut self, cfg: &DeviceConfig) {
        self.is_drive_disconnected = false;
        self.status_line = "Scanning iPhone DCIM...".into();
        let udid = self.device.udid.clone();
        let bdir = cfg.backup_dir.clone();
        if let Some(w) = &mut self.worker {
            w.send(&WorkerCommand::Scan {
                udid: udid.clone(),
                backup_dir: bdir.clone(),
                include_videos: cfg.include_videos,
                include_aae: cfg.include_aae,
                mock_source_dir: self.mock_source_dir.clone(),
            });
            w.send(&WorkerCommand::AiStatus {
                udid: udid.clone(),
                backup_dir: Some(bdir.clone()),
                pack_id: Some(load_ai_pack_id()),
            });
            w.send(&WorkerCommand::AiListPeople {
                udid: udid.clone(),
                backup_dir: bdir.clone(),
            });
            w.send(&WorkerCommand::IndexPlaces {
                udid,
                backup_dir: bdir,
            });
        }
    }

    fn start_backup(&mut self, cfg: &DeviceConfig, only_remote_paths: Option<Vec<String>>) {
        self.last_run_failed_paths.clear();
        self.is_running = true;
        self.is_verifying = false;
        self.is_importing = false;
        self.is_cancelling = false;
        self.is_paused = false;
        self.completed_bytes = 0;
        self.progress_fraction = 0.0;
        self.transfer_started_at = Some(std::time::Instant::now());
        self.status_line = match &only_remote_paths {
            Some(list) => format!("Backing up {} selected item(s)...", list.len()),
            None => "Backing up pending raw photos...".into(),
        };
        if let Some(w) = &mut self.worker {
            w.send(&WorkerCommand::StartBackup {
                udid: self.device.udid.clone(),
                backup_dir: cfg.backup_dir.clone(),
                include_videos: cfg.include_videos,
                include_aae: cfg.include_aae,
                mock_source_dir: self.mock_source_dir.clone(),
                only_remote_paths,
                date_prefix: cfg.date_prefix,
                organize_by_month: cfg.organize_by_month,
            });
        }
    }

    fn free_phone_space(&mut self, cfg: &DeviceConfig, remote_paths: Vec<String>) {
        if remote_paths.is_empty() {
            return;
        }
        self.is_running = true;
        self.is_verifying = false;
        self.progress_fraction = 0.0;
        self.status_line = format!("Verifying backups and freeing space on {}...", self.device.name);
        if let Some(w) = &mut self.worker {
            w.send(&WorkerCommand::DeleteFromDevice {
                udid: self.device.udid.clone(),
                backup_dir: cfg.backup_dir.clone(),
                remote_paths,
                mock_source_dir: self.mock_source_dir.clone(),
            });
        }
    }

    fn migrate_layout(&mut self, cfg: &DeviceConfig) {
        self.is_running = true;
        self.status_line = if cfg.organize_by_month {
            "Organizing existing files into YYYY/MM/...".into()
        } else {
            "Migrating files to Flat layout...".into()
        };
        if let Some(w) = &mut self.worker {
            w.send(&WorkerCommand::MigrateLayout {
                udid: self.device.udid.clone(),
                backup_dir: cfg.backup_dir.clone(),
                organize_by_month: cfg.organize_by_month,
                date_prefix: cfg.date_prefix,
            });
        }
    }

    fn cancel(&mut self) {
        if !self.is_running || self.is_cancelling {
            return;
        }
        self.is_cancelling = true;
        self.status_line = "Pausing...".into();
        if let Some(w) = &mut self.worker {
            w.send(&WorkerCommand::Cancel);
        }
    }

    fn verify(&mut self, cfg: &DeviceConfig) {
        self.is_running = true;
        self.is_verifying = true;
        self.is_importing = false;
        self.is_cancelling = false;
        self.is_paused = false;
        self.progress_fraction = 0.0;
        self.transfer_started_at = Some(std::time::Instant::now());
        self.status_line = "Verifying BLAKE3 hashes...".into();
        if let Some(w) = &mut self.worker {
            w.send(&WorkerCommand::VerifyBackup {
                udid: self.device.udid.clone(),
                backup_dir: cfg.backup_dir.clone(),
                prune_orphan_aae: cfg.prune_orphan_aae,
                sample_limit: None,
            });
        }
    }

    fn import_folder(&mut self, source_dir: PathBuf, cfg: &DeviceConfig, delete_source: bool) {
        self.is_running = true;
        self.is_verifying = false;
        self.is_importing = true;
        self.is_cancelling = false;
        self.is_paused = false;
        self.progress_fraction = 0.01;
        self.transfer_started_at = Some(std::time::Instant::now());
        let label = source_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("source");
        self.status_line = format!("Scanning {label}...");
        if let Some(w) = &mut self.worker {
            w.send(&WorkerCommand::ImportFolder {
                udid: self.device.udid.clone(),
                backup_dir: cfg.backup_dir.clone(),
                source_dir,
                include_videos: cfg.include_videos,
                include_aae: cfg.include_aae,
                date_prefix: cfg.date_prefix,
                organize_by_month: cfg.organize_by_month,
                delete_source,
            });
        }
    }

    fn delete_from_disk(&mut self, item: &MediaItemInfo, cfg: &DeviceConfig) {
        if let Some(dest) = &item.dest_name
            && let Some(w) = &mut self.worker
        {
            w.send(&WorkerCommand::DeleteFromDisk {
                udid: self.device.udid.clone(),
                backup_dir: cfg.backup_dir.clone(),
                remote_path: item.remote_path.clone(),
                dest_name: dest.clone(),
                remove_orphan_aae: cfg.prune_orphan_aae,
            });
        }
    }
}

struct AppState {
    devices: Vec<ConnectedDevice>,
    configs: HashMap<String, DeviceConfig>,
    sessions: HashMap<String, DeviceSession>,
    selected_udid: Option<String>,
    allow_wifi: bool,
    demo_mode: bool,
    ai_enabled: bool,
    ai_faces_enabled: bool,
    ai_videos_enabled: bool,
    ai_pack_id: String,
    ai_db_pack_id: Option<String>,
    ai_light_ready: bool,
    ai_accurate_ready: bool,
    ai_light_bytes: u64,
    ai_accurate_bytes: u64,
    ai_prompt_dismissed: bool,
    ai_ready: bool,
    ai_models_bytes: u64,
    ai_downloading: bool,
    ai_download_fraction: f64,
    ai_download_detail: String,
    ai_control_worker: Option<WorkerHandle>,
    update_checking: bool,
    update_available: bool,
    update_latest_version: String,
    update_release_notes: String,
    update_asset_name: String,
    update_asset_url: String,
    update_package_type: String,
    update_package_label: String,
    update_downloading: bool,
    update_progress: f64,
    update_status_text: String,
}

impl AppState {
    fn send_ai_cmd(&mut self, make_cmd: impl FnOnce(String, Option<PathBuf>) -> WorkerCommand) {
        let active_u = self.selected_udid.clone();
        let bdir = active_u
            .as_ref()
            .and_then(|u| self.configs.get(u))
            .map(|c| c.backup_dir.clone());
        if let Some(u) = active_u
            && let Some(sess) = self.sessions.get_mut(&u)
            && let Some(w) = &mut sess.worker
        {
            w.send(&make_cmd(u, bdir));
            return;
        }
        if self.ai_control_worker.is_none() {
            self.ai_control_worker = WorkerHandle::spawn().ok();
        }
        if let Some(w) = &mut self.ai_control_worker {
            w.send(&make_cmd("global".into(), None));
        }
    }
}

fn pref_path(name: &str) -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("iphone-backup")
        .join(name)
}

fn load_bool_pref(name: &str, default: bool) -> bool {
    fs::read_to_string(pref_path(name))
        .map(|s| s.trim() == "1")
        .unwrap_or(default)
}

fn save_bool_pref(name: &str, val: bool) {
    let p = pref_path(name);
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(p, if val { "1" } else { "0" });
}

fn load_ai_enabled() -> bool {
    load_bool_pref("ai_enabled", false)
}

fn save_ai_enabled(val: bool) {
    save_bool_pref("ai_enabled", val);
}

fn load_ai_dismissed() -> bool {
    load_bool_pref("ai_prompt_dismissed", false)
}

fn save_ai_dismissed(val: bool) {
    save_bool_pref("ai_prompt_dismissed", val);
}

fn load_ai_pack_id() -> String {
    let p = dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("uphotobackup")
        .join("ai_pack_id");
    match fs::read_to_string(p) {
        Ok(s) if s.trim() == "ultra" => "ultra".to_string(),
        Ok(s) if s.trim() == "accurate" => "accurate".to_string(),
        _ => "light".to_string(),
    }
}

fn save_ai_pack_id(val: &str) {
    let p = dirs::config_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("uphotobackup")
        .join("ai_pack_id");
    if let Some(parent) = p.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let norm = match val {
        "ultra" => "ultra",
        "accurate" => "accurate",
        _ => "light",
    };
    let _ = fs::write(p, norm);
}

fn worker_binary() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("backup-worker")))
        .filter(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("backup-worker"))
}

fn config_path() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("iphone-backup")
        .join("devices.json")
}

fn load_configs() -> HashMap<String, DeviceConfig> {
    fs::read_to_string(config_path())
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_configs(map: &HashMap<String, DeviceConfig>) {
    let path = config_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(map) {
        let _ = fs::write(path, json);
    }
}

fn lock_folder(dir: &Path, udid: &str) -> bool {
    Command::new(worker_binary())
        .args(["--lock-folder", &dir.to_string_lossy(), udid])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn list_usb_devices(allow_wifi: bool) -> Vec<ConnectedDevice> {
    let mut cmd = Command::new(worker_binary());
    cmd.arg("--list-devices");
    if allow_wifi {
        cmd.arg("--allow-wifi");
    }
    cmd.output()
        .ok()
        .and_then(|o| serde_json::from_slice(&o.stdout).ok())
        .unwrap_or_default()
}

fn main() {
    let demo_mode = std::env::args().any(|a| a == "--demo");
    let app = adw::Application::builder()
        .application_id("dev.universalphotobackup.Linux")
        .build();

    app.connect_activate(move |app| build_ui(app, demo_mode));
    app.run();
}

fn build_ui(app: &adw::Application, demo_mode: bool) {
    let mut configs = load_configs();
    let mut devices = Vec::new();
    let mut sessions = HashMap::new();
    let mut selected_udid = None;

    if demo_mode {
        let base = std::env::temp_dir().join("iphone-backup-linux-demo");
        let dcim = base.join("iphone_dcim/DCIM/100APPLE");
        let dst = base.join("backups/Vasu_iPhone_16_Pro");
        let _ = fs::create_dir_all(&dcim);
        let _ = fs::create_dir_all(&dst);
        let _ = fs::write(dcim.join("IMG_0001.JPG"), b"demo-jpg");
        let _ = fs::write(dcim.join("IMG_0002.HEIC"), b"demo-heic");
        let _ = fs::write(dcim.join("IMG_0003.MOV"), b"demo-mov");

        let d1 = ConnectedDevice {
            udid: "00008140-001A2B3C4D5E0001".into(),
            device_id: 1,
            name: "Vasu's iPhone 16 Pro".into(),
            device_class: "iPhone".into(),
            connection: "usb".into(),
            platform: "ios".into(),
        };
        let d2 = ConnectedDevice {
            udid: "00008130-009F8E7D6C5B0002".into(),
            device_id: 2,
            name: "Vasu's iPad 8".into(),
            device_class: "iPad".into(),
            connection: "usb".into(),
            platform: "ios".into(),
        };
        let cfg = DeviceConfig::with_dir(dst);
        let mut s1 = DeviceSession::new(d1.clone(), Some(base.join("iphone_dcim")));
        s1.scan(&cfg);
        configs.insert(d1.udid.clone(), cfg);
        sessions.insert(d1.udid.clone(), s1);
        devices = vec![d1.clone(), d2];
        selected_udid = Some(d1.udid);
    } else {
        // Seed offline configured backup folders so users can browse & import folders/.zips unplugged.
        for (udid, cfg) in &configs {
            if cfg.backup_dir.as_os_str().is_empty() {
                continue;
            }
            let fallback_name = cfg
                .backup_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Saved Backup")
                .to_string();
            let is_android = cfg.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("android"))
                || udid.starts_with("android:");
            let dev = ConnectedDevice {
                udid: udid.clone(),
                device_id: 0,
                name: cfg.device_name.clone().unwrap_or(fallback_name),
                device_class: cfg
                    .device_class
                    .clone()
                    .unwrap_or_else(|| if is_android { "Android" } else { "iPhone" }.into()),
                connection: "offline".into(),
                platform: cfg
                    .platform
                    .clone()
                    .unwrap_or_else(|| if is_android { "android" } else { "ios" }.into()),
            };
            let mut s = DeviceSession::new(dev.clone(), None);
            s.scan(cfg);
            if selected_udid.is_none() {
                selected_udid = Some(udid.clone());
            }
            devices.push(dev);
            sessions.insert(udid.clone(), s);
        }
    }

    let state = Rc::new(RefCell::new(AppState {
        devices,
        configs,
        sessions,
        selected_udid,
        allow_wifi: false,
        demo_mode,
        ai_enabled: load_ai_enabled(),
        ai_faces_enabled: load_bool_pref("ai_faces_enabled", true),
        ai_videos_enabled: load_bool_pref("ai_videos_enabled", true),
        ai_pack_id: load_ai_pack_id(),
        ai_db_pack_id: None,
        ai_light_ready: false,
        ai_accurate_ready: false,
        ai_light_bytes: 0,
        ai_accurate_bytes: 0,
        ai_prompt_dismissed: load_ai_dismissed(),
        ai_ready: false,
        ai_models_bytes: 0,
        ai_downloading: false,
        ai_download_fraction: 0.0,
        ai_download_detail: String::new(),
        ai_control_worker: None,
        update_checking: false,
        update_available: false,
        update_latest_version: String::new(),
        update_release_notes: String::new(),
        update_asset_name: String::new(),
        update_asset_url: String::new(),
        update_package_type: String::new(),
        update_package_label: String::new(),
        update_downloading: false,
        update_progress: 0.0,
        update_status_text: String::new(),
    }));

    // Sidebar widgets
    let sidebar_list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::Single)
        .css_classes(["navigation-sidebar"])
        .build();
    let add_folder_btn = gtk4::Button::builder()
        .icon_name("folder-new-symbolic")
        .label("Add Backup Folder...")
        .css_classes(["flat"])
        .build();
    let settings_btn = gtk4::Button::builder()
        .icon_name("emblem-system-symbolic")
        .label("Settings")
        .css_classes(["flat"])
        .build();

    let sidebar_box = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    sidebar_box.set_width_request(240);
    let sidebar_scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .child(&sidebar_list)
        .build();
    sidebar_box.append(&sidebar_scroll);
    sidebar_box.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    sidebar_box.append(&add_folder_btn);
    sidebar_box.append(&settings_btn);

    let sidebar_page = adw::NavigationPage::builder()
        .title("Devices")
        .child(&adw::ToolbarView::builder().content(&sidebar_box).build())
        .build();

    // HeaderBar actions (matching macOS toolbar)
    let import_pop_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(4)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    let import_folder_item = gtk4::Button::builder()
        .label("Import Folder (includes nested .zip)...")
        .css_classes(["flat"])
        .build();
    let import_zip_item = gtk4::Button::builder()
        .label("Import .zip Archive...")
        .css_classes(["flat"])
        .build();
    import_pop_box.append(&import_folder_item);
    import_pop_box.append(&import_zip_item);
    let import_popover = gtk4::Popover::builder().child(&import_pop_box).build();
    let import_btn = gtk4::MenuButton::builder()
        .icon_name("folder-new-symbolic")
        .tooltip_text("Import Folder or .zip Archive")
        .popover(&import_popover)
        .build();
    let verify_btn = gtk4::Button::builder()
        .icon_name("security-high-symbolic")
        .tooltip_text("Verify BLAKE3")
        .build();
    let scan_btn = gtk4::Button::builder()
        .icon_name("view-refresh-symbolic")
        .tooltip_text("Scan")
        .build();
    let backup_sel_btn = gtk4::Button::builder()
        .label("Back Up Selected")
        .visible(false)
        .build();
    let retry_failed_btn = gtk4::Button::builder()
        .label("Retry Failed")
        .visible(false)
        .build();
    let free_phone_btn = gtk4::Button::builder()
        .icon_name("user-trash-symbolic")
        .tooltip_text("Free Up Verified Originals from Phone")
        .build();
    let backup_btn = gtk4::Button::builder()
        .label("Start Backup")
        .css_classes(["suggested-action"])
        .build();

    let tools_pop_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(4)
        .margin_top(6)
        .margin_bottom(6)
        .margin_start(6)
        .margin_end(6)
        .build();
    let quick_verify_item = gtk4::Button::builder().label("Quick Verify (Newest 200)").css_classes(["flat"]).build();
    let dups_item = gtk4::Button::builder().label("Find Near-Duplicates...").css_classes(["flat"]).build();
    let unreadable_item = gtk4::Button::builder().label("Unreadable Files...").css_classes(["flat"]).build();
    tools_pop_box.append(&quick_verify_item);
    tools_pop_box.append(&dups_item);
    tools_pop_box.append(&unreadable_item);
    let tools_popover = gtk4::Popover::builder().child(&tools_pop_box).build();
    let tools_btn = gtk4::MenuButton::builder()
        .icon_name("view-more-symbolic")
        .tooltip_text("Library Tools")
        .popover(&tools_popover)
        .build();

    let title_widget = adw::WindowTitle::new("Universal PhotoBackup", "");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title_widget));
    header.pack_end(&backup_btn);
    header.pack_end(&tools_btn);
    header.pack_end(&backup_sel_btn);
    header.pack_end(&retry_failed_btn);
    header.pack_end(&scan_btn);
    header.pack_end(&verify_btn);
    header.pack_end(&import_btn);
    header.pack_end(&free_phone_btn);

    // Filter + Layout bar
    let status_label = gtk4::Label::builder()
        .label("Ready")
        .halign(gtk4::Align::Start)
        .hexpand(true)
        .selectable(true)
        .css_classes(["caption", "dim-label"])
        .build();
    let status_copy_btn = gtk4::Button::builder()
        .label("Copy Error")
        .visible(false)
        .build();
    let filter_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .css_classes(["linked"])
        .build();
    let f_all = gtk4::ToggleButton::with_label("All");
    f_all.set_active(true);
    let f_pend = gtk4::ToggleButton::with_label("Pending");
    f_pend.set_group(Some(&f_all));
    let f_done = gtk4::ToggleButton::with_label("Backed Up");
    f_done.set_group(Some(&f_all));
    let f_arch = gtk4::ToggleButton::with_label("On Disk Only");
    f_arch.set_group(Some(&f_all));
    let f_fail = gtk4::ToggleButton::with_label("Failed");
    f_fail.set_group(Some(&f_all));
    let f_aae = gtk4::ToggleButton::with_label(".AAE");
    f_aae.set_group(Some(&f_all));
    filter_box.append(&f_all);
    filter_box.append(&f_pend);
    filter_box.append(&f_done);
    filter_box.append(&f_arch);
    filter_box.append(&f_fail);
    filter_box.append(&f_aae);

    let layout_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .css_classes(["linked"])
        .build();
    let v_grid = gtk4::ToggleButton::builder()
        .icon_name("view-grid-symbolic")
        .active(true)
        .build();
    let v_table = gtk4::ToggleButton::builder()
        .icon_name("view-list-symbolic")
        .group(&v_grid)
        .build();
    layout_box.append(&v_grid);
    layout_box.append(&v_table);

    let section_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .css_classes(["linked"])
        .visible(false)
        .build();
    let sec_photos = gtk4::ToggleButton::with_label("Photos");
    sec_photos.set_active(true);
    let sec_people = gtk4::ToggleButton::with_label("People");
    sec_people.set_group(Some(&sec_photos));
    section_box.append(&sec_photos);
    section_box.append(&sec_people);
    header.pack_start(&section_box);

    let places_dd = gtk4::DropDown::from_strings(&["All Places"]);
    places_dd.set_tooltip_text(Some("Filter by city / place"));
    places_dd.set_visible(false);
    let places_syncing = Rc::new(std::cell::Cell::new(false));
    let places_rendered: Rc<RefCell<Vec<(String, usize)>>> = Rc::new(RefCell::new(Vec::new()));

    let sort_dd = gtk4::DropDown::from_strings(&[
        "Newest First",
        "Oldest First",
        "Name (A–Z)",
        "Largest First",
    ]);
    sort_dd.set_tooltip_text(Some("Sort order"));
    let sort_syncing = Rc::new(std::cell::Cell::new(false));

    let year_dd = gtk4::DropDown::from_strings(&["Jump to Year"]);
    year_dd.set_tooltip_text(Some("Scroll to year"));
    year_dd.set_visible(false);
    let years_syncing = Rc::new(std::cell::Cell::new(false));
    let years_rendered: Rc<RefCell<Vec<i32>>> = Rc::new(RefCell::new(Vec::new()));

    let search_entry = gtk4::SearchEntry::builder()
        .placeholder_text("Search photos...")
        .width_request(180)
        .build();
    let subbar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_top(8)
        .margin_bottom(8)
        .build();
    subbar.append(&status_label);
    subbar.append(&status_copy_btn);
    subbar.append(&search_entry);
    subbar.append(&filter_box);
    subbar.append(&places_dd);
    subbar.append(&sort_dd);
    subbar.append(&year_dd);
    subbar.append(&layout_box);

    let progress_bar = gtk4::ProgressBar::builder()
        .margin_start(12)
        .margin_end(12)
        .show_text(true)
        .visible(false)
        .build();

    // Content stack: empty vs grid vs table
    let flow_grid = gtk4::FlowBox::builder()
        .valign(gtk4::Align::Start)
        .max_children_per_line(8)
        .min_children_per_line(2)
        .selection_mode(gtk4::SelectionMode::Multiple)
        .row_spacing(4)
        .column_spacing(4)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(12)
        .build();
    let grid_scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .child(&flow_grid)
        .build();

    let table_list = gtk4::ListBox::builder()
        .selection_mode(gtk4::SelectionMode::Single)
        .css_classes(["boxed-list"])
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(12)
        .build();
    let table_scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .child(&table_list)
        .build();

    let empty_add_folder_btn = gtk4::Button::builder()
        .label("Add Backup Folder...")
        .halign(gtk4::Align::Center)
        .css_classes(["suggested-action", "pill"])
        .build();
    let empty_page = adw::StatusPage::builder()
        .icon_name("phone-symbolic")
        .title("No Device or Backup Selected")
        .description("Select a saved backup folder from the sidebar to browse or import folders/.zip files offline, or plug in an iPhone, iPad, or Android phone via USB.")
        .child(&empty_add_folder_btn)
        .build();

    let no_folder_choose_btn = gtk4::Button::builder()
        .label("Choose Folder...")
        .halign(gtk4::Align::Center)
        .css_classes(["suggested-action", "pill"])
        .build();
    let no_folder_page = adw::StatusPage::builder()
        .icon_name("folder-symbolic")
        .title("Choose Backup Folder")
        .description("Each device is locked to its own folder with a portable SQLite index and BLAKE3 deduplication.")
        .child(&no_folder_choose_btn)
        .build();

    let search_empty_index_btn = gtk4::Button::builder()
        .label("Index Photos Now")
        .halign(gtk4::Align::Center)
        .css_classes(["suggested-action", "pill"])
        .visible(false)
        .build();
    let search_empty_page = adw::StatusPage::builder()
        .icon_name("system-search-symbolic")
        .title("No Matches")
        .description("Try different keywords or clear filters. AI search applies to backed-up files only.")
        .child(&search_empty_index_btn)
        .build();

    let people_search_entry = gtk4::SearchEntry::builder()
        .placeholder_text("Search people by name or #...")
        .width_request(220)
        .build();
    let people_single_chk = gtk4::CheckButton::with_label("Show 1-Photo Faces");
    let people_count_label = gtk4::Label::builder()
        .css_classes(["caption", "dim-label"])
        .hexpand(true)
        .halign(gtk4::Align::End)
        .build();
    let people_toolbar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(10)
        .margin_start(12)
        .margin_end(12)
        .margin_top(8)
        .build();
    people_toolbar.append(&people_search_entry);
    people_toolbar.append(&people_single_chk);
    people_toolbar.append(&people_count_label);

    let people_flow = gtk4::FlowBox::builder()
        .valign(gtk4::Align::Start)
        .max_children_per_line(8)
        .min_children_per_line(2)
        .selection_mode(gtk4::SelectionMode::None)
        .row_spacing(8)
        .column_spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(12)
        .build();
    let people_scroll = gtk4::ScrolledWindow::builder()
        .vexpand(true)
        .child(&people_flow)
        .build();
    let people_page = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    people_page.append(&people_toolbar);
    people_page.append(&people_scroll);

    let stack = gtk4::Stack::builder().vexpand(true).build();
    stack.add_named(&empty_page, Some("empty"));
    stack.add_named(&no_folder_page, Some("no_folder"));
    stack.add_named(&search_empty_page, Some("search_empty"));
    stack.add_named(&people_page, Some("people"));
    stack.add_named(&grid_scroll, Some("grid"));
    stack.add_named(&table_scroll, Some("table"));

    // Right Inspector pane
    let inspector_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(0)
        .visible(false)
        .build();
    let insp_inner = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(10)
        .width_request(268)
        .margin_start(12)
        .margin_end(12)
        .margin_top(12)
        .margin_bottom(12)
        .build();
    let insp_image = gtk4::Picture::builder()
        .content_fit(gtk4::ContentFit::Contain)
        .can_shrink(true)
        .hexpand(true)
        .height_request(220)
        .visible(false)
        .build();
    let insp_name = gtk4::Label::builder()
        .halign(gtk4::Align::Start)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .css_classes(["heading"])
        .build();
    let insp_meta = gtk4::Label::builder()
        .halign(gtk4::Align::Start)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .css_classes(["caption", "dim-label"])
        .build();
    let insp_actions_row = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .homogeneous(true)
        .build();
    let insp_preview = gtk4::Button::builder()
        .label("Preview")
        .tooltip_text("Open with default viewer")
        .build();
    let insp_reveal = gtk4::Button::builder()
        .label("Reveal")
        .tooltip_text("Reveal in Files")
        .build();
    insp_actions_row.append(&insp_preview);
    insp_actions_row.append(&insp_reveal);
    let insp_move_person = gtk4::Button::builder()
        .label("Move to Person...")
        .visible(false)
        .build();
    let insp_not_person = gtk4::Button::builder()
        .label("Not This Person")
        .css_classes(["destructive-action"])
        .visible(false)
        .build();
    let insp_sep = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    let insp_delete = gtk4::Button::builder()
        .label("Delete from Disk")
        .css_classes(["destructive-action"])
        .build();
    let insp_header = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let insp_title = gtk4::Label::builder()
        .label("Details")
        .halign(gtk4::Align::Start)
        .hexpand(true)
        .css_classes(["heading"])
        .build();
    let insp_close = gtk4::Button::builder()
        .icon_name("window-close-symbolic")
        .tooltip_text("Close Details (Esc)")
        .css_classes(["flat", "circular"])
        .build();
    insp_header.append(&insp_title);
    insp_header.append(&insp_close);
    insp_inner.append(&insp_header);
    insp_inner.append(&insp_image);
    insp_inner.append(&insp_name);
    insp_inner.append(&insp_meta);
    insp_inner.append(&insp_actions_row);
    insp_inner.append(&insp_move_person);
    insp_inner.append(&insp_not_person);
    insp_inner.append(&insp_sep);
    let insp_meta_sep = gtk4::Separator::new(gtk4::Orientation::Horizontal);
    let insp_meta_title = gtk4::Label::builder()
        .label("Metadata")
        .halign(gtk4::Align::Start)
        .css_classes(["caption", "heading", "dim-label"])
        .build();
    let insp_meta_detail = gtk4::Label::builder()
        .halign(gtk4::Align::Start)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .selectable(true)
        .css_classes(["caption"])
        .build();
    insp_inner.append(&insp_delete);
    insp_inner.append(&insp_meta_sep);
    insp_inner.append(&insp_meta_title);
    insp_inner.append(&insp_meta_detail);
    let insp_scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .child(&insp_inner)
        .build();
    inspector_box.append(&gtk4::Separator::new(gtk4::Orientation::Vertical));
    inspector_box.append(&insp_scroll);

    let main_split = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    main_split.append(&stack);
    main_split.append(&inspector_box);

    let ai_prompt_bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(8)
        .visible(false)
        .build();
    let ai_prompt_label = gtk4::Label::builder()
        .label("This folder has an AI search index. Download ~150 MB models to enable AI Search?")
        .halign(gtk4::Align::Start)
        .hexpand(true)
        .wrap(true)
        .css_classes(["caption"])
        .build();
    let ai_prompt_dismiss_btn = gtk4::Button::with_label("No Thanks");
    let ai_prompt_accept_btn = gtk4::Button::builder()
        .label("Enable & Download")
        .css_classes(["suggested-action"])
        .build();
    ai_prompt_bar.append(&gtk4::Image::from_icon_name("system-search-symbolic"));
    ai_prompt_bar.append(&ai_prompt_label);
    ai_prompt_bar.append(&ai_prompt_dismiss_btn);
    ai_prompt_bar.append(&ai_prompt_accept_btn);

    let ai_work_bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(8)
        .visible(false)
        .build();
    let ai_work_label = gtk4::Label::builder()
        .label("")
        .halign(gtk4::Align::Start)
        .selectable(true)
        .css_classes(["caption"])
        .build();
    let ai_work_progress = gtk4::ProgressBar::builder()
        .hexpand(true)
        .valign(gtk4::Align::Center)
        .visible(false)
        .build();
    let ai_work_pause_btn = gtk4::Button::builder()
        .label("Pause")
        .visible(false)
        .build();
    let ai_work_start_btn = gtk4::Button::builder()
        .label("Index Now")
        .css_classes(["suggested-action"])
        .visible(false)
        .build();
    let ai_work_copy_btn = gtk4::Button::builder()
        .label("Copy Error")
        .visible(false)
        .build();
    let ai_work_dismiss_btn = gtk4::Button::builder()
        .label("Dismiss")
        .visible(false)
        .build();
    ai_work_bar.append(&gtk4::Image::from_icon_name("system-search-symbolic"));
    ai_work_bar.append(&ai_work_label);
    ai_work_bar.append(&ai_work_progress);
    ai_work_bar.append(&ai_work_pause_btn);
    ai_work_bar.append(&ai_work_start_btn);
    ai_work_bar.append(&ai_work_copy_btn);
    ai_work_bar.append(&ai_work_dismiss_btn);

    let people_bar = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(8)
        .visible(false)
        .build();
    let people_back_btn = gtk4::Button::builder()
        .label("All People")
        .icon_name("go-previous-symbolic")
        .build();
    let people_detail_avatar = gtk4::Picture::builder()
        .content_fit(gtk4::ContentFit::Cover)
        .can_shrink(true)
        .width_request(32)
        .height_request(32)
        .visible(false)
        .build();
    let people_detail_title = gtk4::Label::builder()
        .label("")
        .css_classes(["heading"])
        .hexpand(true)
        .halign(gtk4::Align::Start)
        .build();
    let people_rename_btn = gtk4::Button::with_label("Rename");
    let people_merge_btn = gtk4::Button::with_label("Merge Into...");
    let people_hide_btn = gtk4::Button::builder()
        .label("Hide")
        .css_classes(["destructive-action"])
        .build();
    let people_move_sel_btn = gtk4::Button::builder()
        .label("Move Selected...")
        .visible(false)
        .build();
    let people_not_sel_btn = gtk4::Button::builder()
        .label("Not This Person")
        .css_classes(["destructive-action"])
        .visible(false)
        .build();
    people_bar.append(&people_back_btn);
    people_bar.append(&people_detail_avatar);
    people_bar.append(&people_detail_title);
    people_bar.append(&people_rename_btn);
    people_bar.append(&people_merge_btn);
    people_bar.append(&people_hide_btn);
    people_bar.append(&people_move_sel_btn);
    people_bar.append(&people_not_sel_btn);
    let people_syncing = Rc::new(std::cell::Cell::new(false));

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    body.append(&subbar);
    body.append(&progress_bar);
    body.append(&ai_prompt_bar);
    body.append(&ai_work_bar);
    body.append(&people_bar);
    body.append(&gtk4::Separator::new(gtk4::Orientation::Horizontal));
    body.append(&main_split);

    let content_view = adw::ToolbarView::builder().content(&body).build();
    content_view.add_top_bar(&header);
    let content_page = adw::NavigationPage::builder()
        .title("Universal PhotoBackup")
        .child(&content_view)
        .build();

    let split = adw::NavigationSplitView::builder()
        .sidebar(&sidebar_page)
        .content(&content_page)
        .build();

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Universal PhotoBackup")
        .icon_name("universal-photobackup-gnome")
        .default_width(1100)
        .default_height(740)
        .content(&split)
        .build();

    // Wire Choose Folder button on the no-folder gate page
    {
        let st = Rc::clone(&state);
        let win = window.clone();
        no_folder_choose_btn.connect_clicked(move |_| {
            let udid_opt = st.borrow().selected_udid.clone();
            let Some(udid) = udid_opt else {
                return;
            };
            let file_dialog = gtk4::FileDialog::builder()
                .title("Select Dedicated Backup Folder")
                .build();
            let st_cb = Rc::clone(&st);
            file_dialog.select_folder(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(dir) = file.path()
                    && lock_folder(&dir, &udid)
                {
                    let mut st = st_cb.borrow_mut();
                    let mut c = st
                        .configs
                        .get(&udid)
                        .cloned()
                        .unwrap_or_else(|| DeviceConfig::with_dir(dir.clone()));
                    c.backup_dir = dir;
                    st.configs.insert(udid.clone(), c.clone());
                    save_configs(&st.configs);
                    if let Some(s) = st.sessions.get_mut(&udid) {
                        s.scan(&c);
                    }
                }
            });
        });
    }

    // Refresh UI helper
    let refresh_ui: Rc<dyn Fn()> = {
        let state = Rc::clone(&state);
        let sidebar_list = sidebar_list.clone();
        let title_widget = title_widget.clone();
        let status_label = status_label.clone();
        let status_copy_btn = status_copy_btn.clone();
        let progress_bar = progress_bar.clone();
        let import_btn = import_btn.clone();
        let verify_btn = verify_btn.clone();
        let scan_btn = scan_btn.clone();
        let free_phone_btn = free_phone_btn.clone();
        let retry_failed_btn = retry_failed_btn.clone();
        let backup_btn = backup_btn.clone();
        let f_aae = f_aae.clone();
        let f_all = f_all.clone();
        let no_folder_page = no_folder_page.clone();
        let stack = stack.clone();
        let flow_grid = flow_grid.clone();
        let table_list = table_list.clone();
        let inspector_box = inspector_box.clone();
        let insp_image = insp_image.clone();
        let insp_name = insp_name.clone();
        let insp_meta = insp_meta.clone();
        let insp_meta_detail = insp_meta_detail.clone();
        let ai_prompt_bar = ai_prompt_bar.clone();
        let ai_prompt_label = ai_prompt_label.clone();
        let ai_prompt_accept_btn = ai_prompt_accept_btn.clone();
        let ai_work_bar = ai_work_bar.clone();
        let ai_work_label = ai_work_label.clone();
        let ai_work_progress = ai_work_progress.clone();
        let ai_work_pause_btn = ai_work_pause_btn.clone();
        let ai_work_start_btn = ai_work_start_btn.clone();
        let ai_work_copy_btn = ai_work_copy_btn.clone();
        let ai_work_dismiss_btn = ai_work_dismiss_btn.clone();
        let insp_move_person = insp_move_person.clone();
        let insp_not_person = insp_not_person.clone();
        let section_box = section_box.clone();
        let sec_photos = sec_photos.clone();
        let sec_people = sec_people.clone();
        let filter_box = filter_box.clone();
        let places_dd = places_dd.clone();
        let places_syncing = Rc::clone(&places_syncing);
        let places_rendered = Rc::clone(&places_rendered);
        let sort_dd = sort_dd.clone();
        let sort_syncing = Rc::clone(&sort_syncing);
        let year_dd = year_dd.clone();
        let years_syncing = Rc::clone(&years_syncing);
        let years_rendered = Rc::clone(&years_rendered);
        let layout_box = layout_box.clone();
        let people_count_label = people_count_label.clone();
        let people_flow = people_flow.clone();
        let people_bar = people_bar.clone();
        let people_detail_avatar = people_detail_avatar.clone();
        let people_detail_title = people_detail_title.clone();
        let people_rename_btn = people_rename_btn.clone();
        let people_merge_btn = people_merge_btn.clone();
        let people_hide_btn = people_hide_btn.clone();
        let people_move_sel_btn = people_move_sel_btn.clone();
        let people_not_sel_btn = people_not_sel_btn.clone();
        let people_syncing = Rc::clone(&people_syncing);
        let search_empty_page = search_empty_page.clone();
        let search_empty_index_btn = search_empty_index_btn.clone();

        Rc::new(move || {
            let st = state.borrow();
            while let Some(child) = sidebar_list.first_child() {
                sidebar_list.remove(&child);
            }
            for dev in &st.devices {
                let icon_name = if dev.device_class.eq_ignore_ascii_case("iPad") {
                    "tablet-symbolic"
                } else {
                    "phone-symbolic"
                };
                let mut subtitle = match dev.connection.as_str() {
                    "wifi" => "Wi-Fi".to_string(),
                    "offline" => "Offline".to_string(),
                    _ => "USB".to_string(),
                };
                if let Some(folder_name) = st
                    .configs
                    .get(&dev.udid)
                    .and_then(|c| c.backup_dir.file_name())
                    .and_then(|n| n.to_str())
                {
                    subtitle.push_str(&format!(" • {folder_name}"));
                }
                let row = adw::ActionRow::builder()
                    .title(&dev.name)
                    .subtitle(&subtitle)
                    .title_lines(2)
                    .build();
                row.add_prefix(&gtk4::Image::from_icon_name(icon_name));
                sidebar_list.append(&row);
            }

            let Some(udid) = &st.selected_udid else {
                import_btn.set_sensitive(false);
                verify_btn.set_sensitive(false);
                scan_btn.set_sensitive(false);
                free_phone_btn.set_sensitive(false);
                retry_failed_btn.set_visible(false);
                backup_btn.set_sensitive(false);
                ai_prompt_bar.set_visible(false);
                ai_work_bar.set_visible(false);
                people_bar.set_visible(false);
                section_box.set_visible(false);
                stack.set_visible_child_name("empty");
                return;
            };
            let Some(sess) = st.sessions.get(udid) else {
                import_btn.set_sensitive(false);
                verify_btn.set_sensitive(false);
                scan_btn.set_sensitive(false);
                free_phone_btn.set_sensitive(false);
                retry_failed_btn.set_visible(false);
                backup_btn.set_sensitive(false);
                ai_prompt_bar.set_visible(false);
                ai_work_bar.set_visible(false);
                people_bar.set_visible(false);
                section_box.set_visible(false);
                stack.set_visible_child_name("empty");
                return;
            };

            let has_folder = st.configs.contains_key(udid);
            let is_offline = sess.device.connection.eq_ignore_ascii_case("offline");
            let is_android = sess.device.platform.eq_ignore_ascii_case("android")
                || sess.device.device_class.eq_ignore_ascii_case("android")
                || sess.device.udid.starts_with("android:");
            f_aae.set_visible(!is_android);
            if is_android && f_aae.is_active() {
                f_all.set_active(true);
            }
            import_btn.set_sensitive(has_folder && !sess.is_drive_disconnected);
            verify_btn.set_sensitive(has_folder && !sess.is_drive_disconnected);
            scan_btn.set_sensitive(has_folder);
            free_phone_btn.set_sensitive(has_folder && !is_offline && !sess.is_running && !sess.is_drive_disconnected);
            let failed_cnt = sess.items.iter().filter(|i| i.status == FileStatus::Failed).count();
            retry_failed_btn.set_visible(has_folder && !is_offline && !sess.is_drive_disconnected && failed_cnt > 0 && !sess.is_running);
            if failed_cnt > 0 {
                retry_failed_btn.set_label(&format!("Retry Failed ({failed_cnt})"));
            }
            backup_btn.set_sensitive(has_folder && !is_offline && !sess.is_cancelling && !sess.is_drive_disconnected);

            if !has_folder {
                ai_prompt_bar.set_visible(false);
                ai_work_bar.set_visible(false);
                people_bar.set_visible(false);
                section_box.set_visible(false);
                title_widget.set_title(&sess.device.name);
                title_widget.set_subtitle("No folder locked");
                no_folder_page.set_title(&format!("Choose Backup Folder for {}", sess.device.name));
                stack.set_visible_child_name("no_folder");
                return;
            }

            let show_ai_prompt = !st.ai_enabled
                && !st.ai_prompt_dismissed
                && !st.ai_downloading
                && (sess.ai_indexed_count > 0 || sess.ai_db_bytes > 0);
            ai_prompt_bar.set_visible(show_ai_prompt);
            if show_ai_prompt {
                if st.ai_ready {
                    ai_prompt_label.set_text(&format!(
                        "This folder has an AI search index ({} photos). Enable AI Search here?",
                        sess.ai_indexed_count
                    ));
                    ai_prompt_accept_btn.set_label("Enable AI Search");
                } else {
                    ai_prompt_label.set_text(&format!(
                        "This folder has an AI search index ({} photos). Download ~165 MB models to enable AI Search?",
                        sess.ai_indexed_count
                    ));
                    ai_prompt_accept_btn.set_label("Enable & Download");
                }
            }

            let unindexed_photos = sess.ai_total_count.saturating_sub(sess.ai_indexed_count);
            let unindexed_videos = if st.ai_videos_enabled {
                sess.ai_video_total_count.saturating_sub(sess.ai_video_indexed_count)
            } else {
                0
            };
            let unindexed_total = unindexed_photos + unindexed_videos;
            if st.ai_downloading {
                ai_work_bar.set_visible(true);
                let msg = if st.ai_download_detail.is_empty() {
                    "Downloading AI models...".to_string()
                } else {
                    st.ai_download_detail.clone()
                };
                ai_work_label.set_text(&msg);
                ai_work_progress.set_visible(true);
                ai_work_progress.set_fraction(st.ai_download_fraction.clamp(0.0, 1.0));
                ai_work_pause_btn.set_visible(false);
                ai_work_start_btn.set_visible(false);
                ai_work_copy_btn.set_visible(false);
                ai_work_dismiss_btn.set_visible(false);
            } else if sess.ai_indexing {
                ai_work_bar.set_visible(true);
                let tot = sess.ai_index_total.max(1);
                ai_work_label.set_text(&format!("AI Indexing {} / {} items...", sess.ai_index_done, sess.ai_index_total));
                ai_work_progress.set_visible(true);
                ai_work_progress.set_fraction((sess.ai_index_done as f64 / tot as f64).clamp(0.0, 1.0));
                ai_work_pause_btn.set_visible(true);
                ai_work_start_btn.set_visible(false);
                ai_work_copy_btn.set_visible(false);
                ai_work_dismiss_btn.set_visible(false);
            } else if let Some(notice) = &sess.ai_notice_message {
                ai_work_bar.set_visible(true);
                ai_work_label.set_text(notice);
                ai_work_progress.set_visible(false);
                ai_work_pause_btn.set_visible(false);
                ai_work_start_btn.set_visible(false);
                ai_work_copy_btn.set_visible(true);
                ai_work_dismiss_btn.set_visible(true);
            } else if st.ai_enabled && st.ai_ready && !sess.ai_unindexed_dismissed && unindexed_total > 0 {
                ai_work_bar.set_visible(true);
                ai_work_label.set_text(&format!(
                    "{unindexed_total} backed-up item(s) ready for AI indexing"
                ));
                ai_work_progress.set_visible(false);
                ai_work_pause_btn.set_visible(false);
                ai_work_start_btn.set_visible(true);
                ai_work_copy_btn.set_visible(false);
                ai_work_dismiss_btn.set_visible(true);
            } else {
                ai_work_bar.set_visible(false);
            }

            let show_people = st.ai_enabled && st.ai_faces_enabled && !sess.ai_people.is_empty();
            section_box.set_visible(show_people);
            sec_people.set_label(&format!("People ({})", sess.ai_people.len()));
            let eff_section = if show_people {
                sess.active_section
            } else {
                LibrarySection::Photos
            };
            people_syncing.set(true);
            sec_photos.set_active(eff_section == LibrarySection::Photos);
            sec_people.set_active(eff_section == LibrarySection::People);
            people_syncing.set(false);
            let in_people_grid = eff_section == LibrarySection::People && sess.selected_person_cluster_id.is_none();
            let in_person_detail = eff_section == LibrarySection::People && sess.selected_person_cluster_id.is_some();
            filter_box.set_visible(eff_section == LibrarySection::Photos);
            layout_box.set_visible(!in_people_grid);

            people_bar.set_visible(in_person_detail);
            if in_person_detail
                && let Some(cid) = sess.selected_person_cluster_id
                && let Some(person) = sess.ai_people.iter().find(|p| p.cluster_id == cid)
            {
                people_detail_title.set_text(&format!("{} ({} photos)", person_display_name(person), person.photo_count));
                if let Some(av) = sess.face_avatars.get(&cid) {
                    people_detail_avatar.set_file(Some(&gtk4::gio::File::for_path(av)));
                    people_detail_avatar.set_visible(true);
                } else {
                    people_detail_avatar.set_visible(false);
                }
                people_rename_btn.set_visible(true);
                people_merge_btn.set_visible(sess.ai_people.len() > 1);
                people_hide_btn.set_visible(true);
                let sel_cnt = flow_grid.selected_children().len();
                people_move_sel_btn.set_visible(sel_cnt > 0 && sess.ai_people.len() > 1);
                people_not_sel_btn.set_visible(sel_cnt > 0);
            }

            let folder_name = st
                .configs
                .get(udid)
                .and_then(|c| c.backup_dir.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("No folder locked");
            title_widget.set_title(&sess.device.name);
            title_widget.set_subtitle(folder_name);
            status_label.set_text(&sess.status_line);
            let show_status_copy = sess.status_line.starts_with("Error:")
                || sess.status_line.starts_with("AI error:")
                || sess.status_line.starts_with("AI indexing skipped")
                || sess.status_line.starts_with("Warning:")
                || sess.status_line.contains("failed");
            status_copy_btn.set_visible(show_status_copy);
            progress_bar.set_visible(sess.is_running);
            progress_bar.set_fraction(sess.progress_fraction);
            let pct_num = (sess.progress_fraction * 100.0).round() as i32;
            progress_bar.set_text(Some(&if sess.is_importing || sess.is_verifying {
                format!("{} ({pct_num}%)", sess.status_line)
            } else {
                format!("{pct_num}%")
            }));
            backup_btn.set_label(if sess.is_cancelling {
                "Pausing..."
            } else if sess.is_running {
                "Pause"
            } else if sess.is_paused {
                "Resume"
            } else {
                "Start Backup"
            });

            let ai_enabled_now = st.ai_enabled;
            let filtered_for_thumbs = filtered_items(sess, ai_enabled_now);
            let mut thumbs_to_fetch = Vec::new();
            for item in &filtered_for_thumbs {
                if !sess.thumbnails.contains_key(&item.remote_path)
                    && !sess.requested_thumbs.contains(&item.remote_path)
                    && (!sess.is_running || item.dest_name.is_some())
                {
                    thumbs_to_fetch.push((
                        item.remote_path.clone(),
                        item.size,
                        item.mtime_secs,
                        item.dest_name.clone(),
                    ));
                }
            }
            let thumb_cfg = st.configs.get(udid).cloned();
            let thumb_udid = udid.clone();
            drop(st);
            if !thumbs_to_fetch.is_empty() {
                let mut st = state.borrow_mut();
                if let Some(sess) = st.sessions.get_mut(&thumb_udid) {
                    for (rp, _, _, _) in &thumbs_to_fetch {
                        sess.requested_thumbs.insert(rp.clone());
                    }
                    if let Some(w) = &mut sess.worker {
                        w.send(&WorkerCommand::GenerateThumbnails {
                            udid: thumb_udid.clone(),
                            backup_dir: thumb_cfg.map(|c| c.backup_dir),
                            items: thumbs_to_fetch,
                            mock_source_dir: sess.mock_source_dir.clone(),
                        });
                    }
                }
            }
            let st = state.borrow();
            let Some(sess) = st.sessions.get(&thumb_udid) else {
                return;
            };
            let filtered_owned: Vec<MediaItemInfo> = filtered_items(sess, st.ai_enabled)
                .into_iter()
                .cloned()
                .collect();
            let filtered: Vec<&MediaItemInfo> = filtered_owned.iter().collect();

            while let Some(c) = flow_grid.first_child() {
                flow_grid.remove(&c);
            }
            while let Some(c) = table_list.first_child() {
                table_list.remove(&c);
            }

            while let Some(c) = people_flow.first_child() {
                people_flow.remove(&c);
            }
            if in_people_grid {
                let shown_people = filtered_people(sess);
                people_count_label.set_text(&format!("{} of {} shown", shown_people.len(), sess.ai_people.len()));
                let mut avatar_reqs: Vec<(i64, String, f32, f32, f32, f32)> = Vec::new();
                for p in &shown_people {
                    let card = gtk4::Box::builder()
                        .orientation(gtk4::Orientation::Vertical)
                        .width_request(140)
                        .height_request(164)
                        .spacing(4)
                        .css_classes(["card"])
                        .overflow(gtk4::Overflow::Hidden)
                        .build();
                    let av_widget: gtk4::Widget = if let Some(av) = sess.face_avatars.get(&p.cluster_id) {
                        let pic = gtk4::Picture::for_file(&gtk4::gio::File::for_path(av));
                        pic.set_size_request(140, 120);
                        pic.set_content_fit(gtk4::ContentFit::Cover);
                        pic.set_can_shrink(true);
                        pic.upcast()
                    } else {
                        if let Some(dn) = &p.cover_dest_name
                            && !sess.requested_avatars.contains(&p.cluster_id)
                            && avatar_reqs.len() < 120
                        {
                            avatar_reqs.push((p.cluster_id, dn.clone(), p.cover_x, p.cover_y, p.cover_w, p.cover_h));
                        }
                        gtk4::Image::builder()
                            .icon_name("avatar-default-symbolic")
                            .pixel_size(48)
                            .height_request(120)
                            .build()
                            .upcast()
                    };
                    card.append(&av_widget);
                    card.append(
                        &gtk4::Label::builder()
                            .label(person_display_name(p))
                            .ellipsize(gtk4::pango::EllipsizeMode::End)
                            .css_classes(["caption"])
                            .build(),
                    );
                    card.append(
                        &gtk4::Label::builder()
                            .label(format!("{} photos", p.photo_count))
                            .css_classes(["caption", "dim-label"])
                            .build(),
                    );
                    people_flow.insert(&card, -1);
                }
                stack.set_visible_child_name("people");
                inspector_box.set_visible(false);
                if !avatar_reqs.is_empty() {
                    let bdir_av = st.configs.get(&thumb_udid).map(|c| c.backup_dir.clone());
                    let u_av = thumb_udid.clone();
                    drop(st);
                    if let Some(bdir) = bdir_av {
                        let mut st = state.borrow_mut();
                        if let Some(s) = st.sessions.get_mut(&u_av) {
                            for (cid, _, _, _, _, _) in &avatar_reqs {
                                s.requested_avatars.insert(*cid);
                            }
                            if let Some(w) = &mut s.worker {
                                w.send(&WorkerCommand::AiGenerateFaceThumbs {
                                    udid: u_av,
                                    backup_dir: bdir,
                                    items: avatar_reqs,
                                });
                            }
                        }
                    }
                    return;
                }
                return;
            }

            let has_search_or_person = !sess.search_query.trim().is_empty()
                || (eff_section == LibrarySection::People && sess.selected_person_cluster_id.is_some());
            if filtered.is_empty() && has_search_or_person {
                if !st.ai_enabled {
                    search_empty_page.set_title("No Filename Matches");
                    search_empty_page.set_description(Some(
                        "AI Search is Off. Turn on On-Device AI Search in Settings to search photos and videos by scene or object.",
                    ));
                    search_empty_index_btn.set_visible(false);
                } else if !st.ai_ready {
                    search_empty_page.set_title("Downloading AI Models...");
                    search_empty_page.set_description(Some(
                        "On-Device AI models are still downloading. Filename search remains active.",
                    ));
                    search_empty_index_btn.set_visible(false);
                } else if sess.ai_indexed_count == 0 && sess.ai_video_indexed_count == 0 {
                    search_empty_page.set_title("No AI Index Yet");
                    search_empty_page.set_description(Some(
                        "Photos and videos in this folder have not been indexed yet. Backed-up items only.",
                    ));
                    search_empty_index_btn.set_visible(true);
                } else {
                    search_empty_page.set_title("No Matches");
                    search_empty_page.set_description(Some(
                        "Try different keywords or clear filters. AI search applies to backed-up files only.",
                    ));
                    search_empty_index_btn.set_visible(false);
                }
                stack.set_visible_child_name("search_empty");
            } else {
                match sess.view_mode {
                    ViewMode::Grid => {
                        stack.set_visible_child_name("grid");
                        for item in &filtered {
                            let tile = gtk4::Box::builder()
                                .orientation(gtk4::Orientation::Vertical)
                                .width_request(148)
                                .height_request(148)
                                .spacing(4)
                                .css_classes(["card"])
                                .overflow(gtk4::Overflow::Hidden)
                                .build();
                            let thumb_widget: gtk4::Widget =
                                if let Some(tp) = sess.thumbnails.get(&item.remote_path) {
                                    let pic = gtk4::Picture::for_file(&gtk4::gio::File::for_path(tp));
                                    pic.set_size_request(148, 118);
                                    pic.set_content_fit(gtk4::ContentFit::Cover);
                                    pic.set_can_shrink(true);
                                    pic.upcast()
                                } else {
                                    gtk4::Image::builder()
                                        .icon_name("image-x-generic-symbolic")
                                        .pixel_size(48)
                                        .height_request(118)
                                        .build()
                                        .upcast()
                                };
                            let badge_icon = match item.status {
                                FileStatus::BackedUp => "emblem-ok-symbolic",
                                FileStatus::Pending => "emblem-synchronizing-symbolic",
                                FileStatus::Archived => "drive-harddisk-symbolic",
                                FileStatus::Failed => "dialog-error-symbolic",
                            };
                            let badge = gtk4::Image::builder()
                                .icon_name(badge_icon)
                                .pixel_size(16)
                                .halign(gtk4::Align::End)
                                .valign(gtk4::Align::End)
                                .margin_end(6)
                                .margin_bottom(6)
                                .build();
                            let overlay = gtk4::Overlay::new();
                            overlay.set_child(Some(&thumb_widget));
                            overlay.add_overlay(&badge);
                            tile.append(&overlay);
                            tile.append(
                                &gtk4::Label::builder()
                                    .label(&item.file_name)
                                    .ellipsize(gtk4::pango::EllipsizeMode::Middle)
                                    .css_classes(["caption"])
                                    .build(),
                            );
                            flow_grid.insert(&tile, -1);
                        }
                    }
                    ViewMode::Table => {
                        stack.set_visible_child_name("table");
                        for item in &filtered {
                            let (status_str, badge_icon) = match item.status {
                                FileStatus::BackedUp => ("Backed Up", "emblem-ok-symbolic"),
                                FileStatus::Pending => ("Pending", "emblem-synchronizing-symbolic"),
                                FileStatus::Archived => ("On Disk Only", "drive-harddisk-symbolic"),
                                FileStatus::Failed => ("Failed", "dialog-error-symbolic"),
                            };
                            let row = adw::ActionRow::builder()
                                .title(&item.file_name)
                                .subtitle(format!("{} bytes • {status_str}", item.size))
                                .build();
                            if let Some(tp) = sess.thumbnails.get(&item.remote_path) {
                                let pic = gtk4::Picture::for_file(&gtk4::gio::File::for_path(tp));
                                pic.set_size_request(36, 36);
                                row.add_prefix(&pic);
                            } else {
                                row.add_prefix(&gtk4::Image::from_icon_name("image-x-generic-symbolic"));
                            }
                            row.add_suffix(&gtk4::Image::from_icon_name(badge_icon));
                            table_list.append(&row);
                        }
                    }
                }
            }

            if let Some(sel) = &sess.selected_item {
                inspector_box.set_visible(true);
                insp_name.set_text(&sel.file_name);
                let loc_note = sel
                    .location
                    .as_deref()
                    .map(|l| format!(" • {l}"))
                    .unwrap_or_default();
                let ts_note = sess
                    .ai_search_timestamps
                    .get(&sel.remote_path)
                    .map(|ms| {
                        let secs = ms / 1000;
                        format!(" • match @ {:02}:{:02}", secs / 60, secs % 60)
                    })
                    .unwrap_or_default();
                insp_meta.set_text(&format!("{} bytes{loc_note}{ts_note}", sel.size));
                let ext = Path::new(&sel.file_name)
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_uppercase())
                    .unwrap_or_default();
                let mut mlines = Vec::new();
                if sel.mtime_secs > 0 {
                    let y = unix_year(sel.mtime_secs);
                    let dt = format!("Year {y} (unix {})", sel.mtime_secs);
                    mlines.push(format!("Date: {dt}"));
                }
                if !ext.is_empty() {
                    mlines.push(format!("Type: {ext}"));
                }
                mlines.push(format!("Size: {} bytes", sel.size));
                if let Some(loc) = sel.location.as_deref().filter(|l| !l.is_empty()) {
                    mlines.push(format!("Location: {loc}"));
                }
                if let Some(p) = st
                    .configs
                    .get(&thumb_udid)
                    .zip(sel.dest_name.as_ref())
                    .map(|(c, dn)| c.backup_dir.join(dn))
                    .filter(|p| p.exists())
                {
                    if let Some(meta_ts) = backup_core::sync::read_media_capture_unix_secs_from_path(&p) {
                        mlines.push(format!("EXIF Date: Year {} (unix {})", unix_year(meta_ts), meta_ts));
                    } else {
                        mlines.push("EXIF Date: None".to_string());
                    }
                    if let Some((lat, lon)) = backup_core::geo::parse_exif_gps_from_path(&p) {
                        mlines.push(format!("GPS: {lat:.4}, {lon:.4}"));
                    }
                }
                if let Some(dn) = sel.dest_name.as_deref().filter(|d| !d.is_empty()) {
                    mlines.push(format!("Path: {dn}"));
                }
                insp_meta_detail.set_text(&mlines.join("\n"));
                insp_move_person.set_visible(in_person_detail && sess.ai_people.len() > 1);
                insp_not_person.set_visible(in_person_detail);
                let full_path = st
                    .configs
                    .get(&thumb_udid)
                    .zip(sel.dest_name.as_ref())
                    .map(|(c, dn)| c.backup_dir.join(dn))
                    .filter(|p| p.exists());
                if let Some(p) = full_path.as_ref().or_else(|| sess.thumbnails.get(&sel.remote_path)) {
                    insp_image.set_file(Some(&gtk4::gio::File::for_path(p)));
                    insp_image.set_visible(true);
                } else {
                    insp_image.set_visible(false);
                }
            } else {
                inspector_box.set_visible(false);
                insp_image.set_visible(false);
            }

            let show_places = !sess.places.is_empty() && sess.active_section == LibrarySection::Photos;
            places_dd.set_visible(show_places);
            if show_places {
                let current_vec: Vec<(String, usize)> = sess
                    .places
                    .iter()
                    .map(|p| (p.name.clone(), p.count))
                    .collect();
                if *places_rendered.borrow() != current_vec {
                    places_syncing.set(true);
                    let mut labels = Vec::with_capacity(current_vec.len() + 1);
                    labels.push("All Places".to_string());
                    let mut sel_idx: u32 = 0;
                    for (idx, (name, count)) in current_vec.iter().enumerate() {
                        labels.push(format!("{name} ({count})"));
                        if sess.selected_place.as_deref() == Some(name.as_str()) {
                            sel_idx = (idx + 1) as u32;
                        }
                    }
                    let str_refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                    places_dd.set_model(Some(&gtk4::StringList::new(&str_refs)));
                    places_dd.set_selected(sel_idx);
                    *places_rendered.borrow_mut() = current_vec;
                    places_syncing.set(false);
                }
            }

            let show_photos_controls = sess.active_section == LibrarySection::Photos;
            sort_dd.set_visible(show_photos_controls);
            if show_photos_controls {
                let want_sort = match sess.sort_mode {
                    SortMode::Newest => 0,
                    SortMode::Oldest => 1,
                    SortMode::Name => 2,
                    SortMode::Largest => 3,
                };
                if sort_dd.selected() != want_sort {
                    sort_syncing.set(true);
                    sort_dd.set_selected(want_sort);
                    sort_syncing.set(false);
                }
            }

            let mut years: Vec<i32> = Vec::new();
            if show_photos_controls {
                let ai_on = st.ai_enabled;
                let mut seen_y = HashSet::new();
                for it in filtered_items(sess, ai_on) {
                    let y = unix_year(it.mtime_secs);
                    if y >= 1970 && y <= 2100 && seen_y.insert(y) {
                        years.push(y);
                    }
                }
                years.sort_by(|a, b| b.cmp(a));
            }
            year_dd.set_visible(show_photos_controls && !years.is_empty());
            if !years.is_empty() && *years_rendered.borrow() != years {
                years_syncing.set(true);
                let mut labels = Vec::with_capacity(years.len() + 1);
                labels.push("Jump to Year".to_string());
                for y in &years {
                    labels.push(y.to_string());
                }
                let str_refs: Vec<&str> = labels.iter().map(|s| s.as_str()).collect();
                year_dd.set_model(Some(&gtk4::StringList::new(&str_refs)));
                year_dd.set_selected(0);
                *years_rendered.borrow_mut() = years;
                years_syncing.set(false);
            }
        })
    };

    {
        let state = Rc::clone(&state);
        let refresh_ui = Rc::clone(&refresh_ui);
        let sort_syncing = Rc::clone(&sort_syncing);
        sort_dd.connect_selected_notify(move |dd| {
            if sort_syncing.get() {
                return;
            }
            let mode = match dd.selected() {
                1 => SortMode::Oldest,
                2 => SortMode::Name,
                3 => SortMode::Largest,
                _ => SortMode::Newest,
            };
            {
                let mut st = state.borrow_mut();
                if let Some(sess) = st.selected_udid.clone().and_then(|u| st.sessions.get_mut(&u)) {
                    sess.sort_mode = mode;
                }
            }
            refresh_ui();
        });
    }

    {
        let state = Rc::clone(&state);
        let years_syncing = Rc::clone(&years_syncing);
        let years_rendered = Rc::clone(&years_rendered);
        let flow_grid = flow_grid.clone();
        let grid_scroll = grid_scroll.clone();
        let table_list = table_list.clone();
        let table_scroll = table_scroll.clone();
        year_dd.connect_selected_notify(move |dd| {
            if years_syncing.get() {
                return;
            }
            let sel = dd.selected();
            if sel == 0 {
                return;
            }
            let target_year = years_rendered.borrow().get((sel - 1) as usize).copied();
            if let Some(yr) = target_year {
                let st = state.borrow();
                let ai_on = st.ai_enabled;
                if let Some(sess) = st.selected_udid.as_ref().and_then(|u| st.sessions.get(u)) {
                    let list = filtered_items(sess, ai_on);
                    if let Some(idx) = list.iter().position(|it| unix_year(it.mtime_secs) == yr) {
                        if sess.view_mode == ViewMode::Table {
                            if let Some(row) = table_list.row_at_index(idx as i32)
                                && let Some(rect) = row.compute_bounds(&table_list)
                            {
                                table_scroll.vadjustment().set_value(rect.y() as f64);
                            }
                        } else if let Some(child) = flow_grid.child_at_index(idx as i32)
                            && let Some(rect) = child.compute_bounds(&flow_grid)
                        {
                            grid_scroll.vadjustment().set_value(rect.y() as f64);
                        }
                    }
                }
            }
            years_syncing.set(true);
            dd.set_selected(0);
            years_syncing.set(false);
        });
    }

    {
        let state = Rc::clone(&state);
        let refresh_ui = Rc::clone(&refresh_ui);
        let places_syncing = Rc::clone(&places_syncing);
        places_dd.connect_selected_notify(move |dd| {
            if places_syncing.get() {
                return;
            }
            let sel = dd.selected();
            {
                let mut st = state.borrow_mut();
                if let Some(sess) = st.selected_udid.clone().and_then(|u| st.sessions.get_mut(&u)) {
                    sess.selected_place = if sel == 0 {
                        None
                    } else {
                        sess.places.get((sel - 1) as usize).map(|p| p.name.clone())
                    };
                }
            }
            refresh_ui();
        });
    }

    // Wire toolbar buttons
    {
        let st = Rc::clone(&state);
        scan_btn.connect_clicked(move |_| {
            let mut st = st.borrow_mut();
            let udid = st.selected_udid.clone();
            if let Some(udid) = udid
                && let Some(cfg) = st.configs.get(&udid).cloned()
                && let Some(sess) = st.sessions.get_mut(&udid)
            {
                sess.scan(&cfg);
            }
        });
    }
    {
        let st = Rc::clone(&state);
        backup_btn.connect_clicked(move |_| {
            let mut st = st.borrow_mut();
            let udid = st.selected_udid.clone();
            if let Some(udid) = udid
                && let Some(cfg) = st.configs.get(&udid).cloned()
                && let Some(sess) = st.sessions.get_mut(&udid)
            {
                if sess.is_running {
                    sess.cancel();
                } else {
                    sess.start_backup(&cfg, None);
                }
            }
        });
    }
    {
        let st = Rc::clone(&state);
        let fg = flow_grid.clone();
        let bsb = backup_sel_btn.clone();
        flow_grid.connect_selected_children_changed(move |_| {
            let count = fg.selected_children().len();
            bsb.set_visible(count > 0);
            if count > 0 {
                bsb.set_label(&format!("Back Up Selected ({count})"));
            }
        });
        let st_bs = st;
        let fg_bs = flow_grid.clone();
        backup_sel_btn.connect_clicked(move |_| {
            let selected_idxs: HashSet<usize> = fg_bs
                .selected_children()
                .into_iter()
                .filter_map(|c| usize::try_from(c.index()).ok())
                .collect();
            let mut st = st_bs.borrow_mut();
            let ai_on = st.ai_enabled;
            let udid = st.selected_udid.clone();
            if let Some(udid) = udid
                && let Some(cfg) = st.configs.get(&udid).cloned()
                && let Some(sess) = st.sessions.get_mut(&udid)
            {
                let paths: Vec<String> = filtered_items(sess, ai_on)
                    .into_iter()
                    .enumerate()
                    .filter(|(idx, _)| selected_idxs.contains(idx))
                    .map(|(_, it)| it.remote_path.clone())
                    .collect();
                if !paths.is_empty() {
                    sess.start_backup(&cfg, Some(paths));
                }
            }
        });
    }
    {
        let st = Rc::clone(&state);
        verify_btn.connect_clicked(move |_| {
            let mut st = st.borrow_mut();
            let udid = st.selected_udid.clone();
            if let Some(udid) = udid
                && let Some(cfg) = st.configs.get(&udid).cloned()
                && let Some(sess) = st.sessions.get_mut(&udid)
            {
                sess.verify(&cfg);
            }
        });
    }
    fn confirm_import_source(
        win: &adw::ApplicationWindow,
        state: Rc<RefCell<AppState>>,
        src: PathBuf,
    ) {
        let alert = adw::AlertDialog::builder()
            .heading("Keep or delete imported source after verification?")
            .body("If you choose Delete Verified Originals, loose media files are deleted after BLAKE3 verification, and each .zip archive is deleted only if 100% of its media passes with 0 failures and no non-media files inside.")
            .default_response("keep")
            .close_response("cancel")
            .build();
        alert.add_response("cancel", "Cancel");
        alert.add_response("keep", "Keep Source Files");
        alert.add_response("delete", "Delete Verified Originals");
        alert.set_response_appearance("keep", adw::ResponseAppearance::Suggested);
        alert.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        alert.connect_response(None, move |_, resp| {
            let delete_source = match resp {
                "keep" => false,
                "delete" => true,
                _ => return,
            };
            let mut st = state.borrow_mut();
            let udid = st.selected_udid.clone();
            if let Some(udid) = udid
                && let Some(cfg) = st.configs.get(&udid).cloned()
                && let Some(sess) = st.sessions.get_mut(&udid)
            {
                sess.import_folder(src.clone(), &cfg, delete_source);
            }
        });
        alert.present(Some(win));
    }

    {
        let st_q = Rc::clone(&state);
        let pop_q = tools_popover.clone();
        quick_verify_item.connect_clicked(move |_| {
            pop_q.popdown();
            let mut st = st_q.borrow_mut();
            if let Some(u) = st.selected_udid.clone()
                && let Some(cfg) = st.configs.get(&u).cloned()
                && !cfg.backup_dir.as_os_str().is_empty()
                && let Some(s) = st.sessions.get_mut(&u)
                && let Some(w) = &mut s.worker
            {
                w.send(&WorkerCommand::VerifyBackup {
                    udid: u,
                    backup_dir: cfg.backup_dir,
                    prune_orphan_aae: cfg.prune_orphan_aae,
                    sample_limit: Some(200),
                });
            }
        });
    }
    {
        let st_d = Rc::clone(&state);
        let pop_d = tools_popover.clone();
        dups_item.connect_clicked(move |_| {
            pop_d.popdown();
            let mut st = st_d.borrow_mut();
            if let Some(u) = st.selected_udid.clone()
                && let Some(cfg) = st.configs.get(&u).cloned()
                && !cfg.backup_dir.as_os_str().is_empty()
                && let Some(s) = st.sessions.get_mut(&u)
                && let Some(w) = &mut s.worker
            {
                w.send(&WorkerCommand::AiFindDuplicates {
                    udid: u,
                    backup_dir: cfg.backup_dir,
                    min_similarity: Some(0.96),
                    max_window_secs: Some(86_400),
                });
            }
        });
    }
    {
        let st_u = Rc::clone(&state);
        let pop_u = tools_popover.clone();
        unreadable_item.connect_clicked(move |_| {
            pop_u.popdown();
            let mut st = st_u.borrow_mut();
            if let Some(u) = st.selected_udid.clone()
                && let Some(cfg) = st.configs.get(&u).cloned()
                && !cfg.backup_dir.as_os_str().is_empty()
                && let Some(s) = st.sessions.get_mut(&u)
                && let Some(w) = &mut s.worker
            {
                w.send(&WorkerCommand::AiListSkipped {
                    udid: u,
                    backup_dir: cfg.backup_dir,
                });
            }
        });
    }

    {
        let st = Rc::clone(&state);
        let win = window.clone();
        let pop = import_popover.clone();
        import_folder_item.connect_clicked(move |_| {
            pop.popdown();
            let dialog = gtk4::FileDialog::builder()
                .title("Import Existing Manual Backup Folder")
                .build();
            let st_cb = Rc::clone(&st);
            let win_dlg = win.clone();
            dialog.select_folder(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(src) = file.path()
                {
                    confirm_import_source(&win_dlg, Rc::clone(&st_cb), src);
                }
            });
        });
    }
    {
        let st = Rc::clone(&state);
        let win = window.clone();
        let pop = import_popover.clone();
        import_zip_item.connect_clicked(move |_| {
            pop.popdown();
            let filter = gtk4::FileFilter::new();
            filter.set_name(Some("Zip archives (*.zip)"));
            filter.add_pattern("*.zip");
            let filters = gtk4::gio::ListStore::new::<gtk4::FileFilter>();
            filters.append(&filter);
            let dialog = gtk4::FileDialog::builder()
                .title("Import .zip Backup Archive")
                .filters(&filters)
                .build();
            let st_cb = Rc::clone(&st);
            let win_dlg = win.clone();
            dialog.open(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(src) = file.path()
                {
                    confirm_import_source(&win_dlg, Rc::clone(&st_cb), src);
                }
            });
        });
    }

    // Wire filter & layout toggles
    for (btn, mode) in [
        (&f_all, FilterMode::All),
        (&f_pend, FilterMode::Pending),
        (&f_done, FilterMode::BackedUp),
        (&f_arch, FilterMode::Archived),
        (&f_fail, FilterMode::Failed),
        (&f_aae, FilterMode::Aae),
    ] {
        let st = Rc::clone(&state);
        let ref_ui = Rc::clone(&refresh_ui);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                {
                    let mut st = st.borrow_mut();
                    if let Some(udid) = st.selected_udid.clone()
                        && let Some(s) = st.sessions.get_mut(&udid)
                    {
                        s.filter = mode;
                    }
                }
                ref_ui();
            }
        });
    }
    {
        let st = Rc::clone(&state);
        let ref_ui = Rc::clone(&refresh_ui);
        search_entry.connect_search_changed(move |entry| {
            let text = entry.text().to_string();
            let mut schedule_args: Option<(String, u64)> = None;
            {
                let mut st = st.borrow_mut();
                let ai_on = st.ai_enabled && st.ai_ready;
                if let Some(udid) = st.selected_udid.clone()
                    && let Some(s) = st.sessions.get_mut(&udid)
                {
                    s.search_query = text.clone();
                    s.ai_search_gen = s.ai_search_gen.wrapping_add(1);
                    let trimmed = text.trim();
                    if !ai_on || trimmed.len() < 2 || (s.ai_indexed_count == 0 && s.ai_video_indexed_count == 0) {
                        s.ai_search_query.clear();
                        s.ai_search_scores.clear();
                        s.ai_search_timestamps.clear();
                    } else {
                        schedule_args = Some((udid, s.ai_search_gen));
                    }
                }
            }
            ref_ui();
            if let Some((udid, search_gen)) = schedule_args {
                let st_deb = Rc::clone(&st);
                glib::timeout_add_local_once(Duration::from_millis(220), move || {
                    let mut st = st_deb.borrow_mut();
                    if !st.ai_enabled || !st.ai_ready {
                        return;
                    }
                    let Some(cfg) = st.configs.get(&udid).cloned() else {
                        return;
                    };
                    let pid = st.ai_pack_id.clone();
                    if let Some(s) = st.sessions.get_mut(&udid)
                        && s.ai_search_gen == search_gen
                    {
                        let q = s.search_query.trim().to_string();
                        if q.len() >= 2 && (s.ai_indexed_count > 0 || s.ai_video_indexed_count > 0) {
                            if let Some(w) = &mut s.worker {
                                w.send(&WorkerCommand::AiSearch {
                                    udid: udid.clone(),
                                    backup_dir: cfg.backup_dir,
                                    query: q,
                                    limit: Some(200),
                                    pack_id: Some(pid),
                                });
                            }
                        }
                    }
                });
            }
        });
    }
    for (btn, mode) in [(&v_grid, ViewMode::Grid), (&v_table, ViewMode::Table)] {
        let st = Rc::clone(&state);
        let ref_ui = Rc::clone(&refresh_ui);
        btn.connect_toggled(move |b| {
            if b.is_active() {
                {
                    let mut st = st.borrow_mut();
                    if let Some(udid) = st.selected_udid.clone()
                        && let Some(s) = st.sessions.get_mut(&udid)
                    {
                        s.view_mode = mode;
                    }
                }
                ref_ui();
            }
        });
    }

    {
        let st_ap = Rc::clone(&state);
        let ref_ap = Rc::clone(&refresh_ui);
        ai_prompt_accept_btn.connect_clicked(move |_| {
            {
                let mut st = st_ap.borrow_mut();
                st.ai_enabled = true;
                st.ai_prompt_dismissed = false;
                save_ai_enabled(true);
                save_ai_dismissed(false);
                if !st.ai_ready {
                    st.ai_downloading = true;
                    st.ai_download_detail = "Starting download...".into();
                    let pid = st.ai_pack_id.clone();
                    st.send_ai_cmd(move |udid, backup_dir| WorkerCommand::AiDownloadModels {
                        udid,
                        backup_dir,
                        pack_id: Some(pid),
                    });
                }
            }
            ref_ap();
        });
    }
    {
        let st_dp = Rc::clone(&state);
        let ref_dp = Rc::clone(&refresh_ui);
        ai_prompt_dismiss_btn.connect_clicked(move |_| {
            {
                let mut st = st_dp.borrow_mut();
                st.ai_prompt_dismissed = true;
                save_ai_dismissed(true);
            }
            ref_dp();
        });
    }

    // Wire device selection & photo selection for right Inspector
    {
        let st = Rc::clone(&state);
        let ref_ui = Rc::clone(&refresh_ui);
        sidebar_list.connect_row_activated(move |_, row| {
            let idx = row.index() as usize;
            let mut changed = false;
            {
                let mut st = st.borrow_mut();
                if let Some(udid) = st.devices.get(idx).map(|d| d.udid.clone()) {
                    st.selected_udid = Some(udid);
                    changed = true;
                }
            }
            if changed {
                ref_ui();
            }
        });
    }
    {
        let st = Rc::clone(&state);
        let ref_ui = Rc::clone(&refresh_ui);
        flow_grid.connect_child_activated(move |_, child| {
            let idx = child.index() as usize;
            {
                let mut st = st.borrow_mut();
                let ai_on = st.ai_enabled;
                if let Some(udid) = st.selected_udid.clone()
                    && let Some(sess) = st.sessions.get_mut(&udid)
                {
                    sess.selected_item = filtered_items(sess, ai_on).get(idx).copied().cloned();
                }
            }
            ref_ui();
        });
    }

    {
        let st = Rc::clone(&state);
        let ref_ui = Rc::clone(&refresh_ui);
        table_list.connect_row_activated(move |_, row| {
            let idx = row.index() as usize;
            {
                let mut st = st.borrow_mut();
                let ai_on = st.ai_enabled;
                if let Some(udid) = st.selected_udid.clone()
                    && let Some(sess) = st.sessions.get_mut(&udid)
                {
                    sess.selected_item = filtered_items(sess, ai_on).get(idx).copied().cloned();
                }
            }
            ref_ui();
        });
    }


    // Wire Inspector Close + Reveal + Delete confirmation
    {
        let st = Rc::clone(&state);
        let fg = flow_grid.clone();
        let tl = table_list.clone();
        let ref_ui = Rc::clone(&refresh_ui);
        insp_close.connect_clicked(move |_| {
            fg.unselect_all();
            tl.unselect_all();
            {
                let mut st = st.borrow_mut();
                if let Some(udid) = st.selected_udid.clone()
                    && let Some(sess) = st.sessions.get_mut(&udid)
                {
                    sess.selected_item = None;
                }
            }
            ref_ui();
        });
    }

    {
        let st = Rc::clone(&state);
        insp_preview.connect_clicked(move |_| {
            let st = st.borrow();
            if let Some(udid) = &st.selected_udid
                && let Some(cfg) = st.configs.get(udid)
                && let Some(sess) = st.sessions.get(udid)
                && let Some(item) = &sess.selected_item
                && let Some(dest) = &item.dest_name
            {
                let path = cfg.backup_dir.join(dest);
                if path.exists() {
                    let _ = Command::new("xdg-open").arg(&path).spawn();
                }
            }
        });
    }
    {
        let st = Rc::clone(&state);
        insp_reveal.connect_clicked(move |_| {
            let st = st.borrow();
            if let Some(udid) = &st.selected_udid
                && let Some(cfg) = st.configs.get(udid)
            {
                let target = st
                    .sessions
                    .get(udid)
                    .and_then(|s| s.selected_item.as_ref())
                    .and_then(|it| it.dest_name.as_ref())
                    .and_then(|dn| cfg.backup_dir.join(dn).parent().map(|p| p.to_path_buf()))
                    .unwrap_or_else(|| cfg.backup_dir.clone());
                let _ = Command::new("xdg-open").arg(&target).spawn();
            }
        });
    }
    {
        let st = Rc::clone(&state);
        let win = window.clone();
        insp_delete.connect_clicked(move |_| {
            let dialog = adw::AlertDialog::builder()
                .heading("Delete from Backup Disk?")
                .body("This removes the backed-up file from disk (and any orphan .AAE if enabled).")
                .build();
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("delete", "Delete");
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            let st_cb = Rc::clone(&st);
            dialog.connect_response(None, move |_, resp| {
                if resp == "delete" {
                    let mut st = st_cb.borrow_mut();
                    if let Some(udid) = st.selected_udid.clone()
                        && let Some(cfg) = st.configs.get(&udid).cloned()
                        && let Some(sess) = st.sessions.get_mut(&udid)
                        && let Some(item) = sess.selected_item.clone()
                    {
                        sess.delete_from_disk(&item, &cfg);
                    }
                }
            });
            dialog.present(Some(&win));
        });
    }

    // Wire AI Work Bar + Search Empty CTA + People Bar
    {
        let start_ai_index = {
            let st = Rc::clone(&state);
            let ref_ui = Rc::clone(&refresh_ui);
            move || {
                {
                    let mut st = st.borrow_mut();
                    let faces = st.ai_faces_enabled;
                    let videos = st.ai_videos_enabled;
                    let pid = st.ai_pack_id.clone();
                    if let Some(u) = st.selected_udid.clone()
                        && let Some(cfg) = st.configs.get(&u).cloned()
                        && !cfg.backup_dir.as_os_str().is_empty()
                        && let Some(s) = st.sessions.get_mut(&u)
                    {
                        s.ai_unindexed_dismissed = false;
                        s.ai_notice_message = None;
                        s.ai_indexing = true;
                        if let Some(w) = &mut s.worker {
                            w.send(&WorkerCommand::AiStartIndex {
                                udid: u,
                                backup_dir: cfg.backup_dir,
                                index_faces: faces,
                                index_videos: videos,
                                pack_id: Some(pid),
                            });
                        }
                    }
                }
                ref_ui();
            }
        };
        let s1 = start_ai_index.clone();
        ai_work_start_btn.connect_clicked(move |_| s1());
        search_empty_index_btn.connect_clicked(move |_| start_ai_index());
    }
    {
        let st = Rc::clone(&state);
        let ref_ui = Rc::clone(&refresh_ui);
        ai_work_pause_btn.connect_clicked(move |_| {
            {
                let mut st = st.borrow_mut();
                if let Some(u) = st.selected_udid.clone()
                    && let Some(s) = st.sessions.get_mut(&u)
                {
                    s.ai_indexing = false;
                    if let Some(w) = &mut s.worker {
                        w.send(&WorkerCommand::AiPauseIndex { udid: u });
                    }
                }
            }
            ref_ui();
        });
    }

    {
        let st = Rc::clone(&state);
        ai_work_copy_btn.connect_clicked(move |btn| {
            let st = st.borrow();
            if let Some(u) = &st.selected_udid
                && let Some(s) = st.sessions.get(u)
                && let Some(msg) = &s.ai_notice_message
            {
                btn.clipboard().set_text(msg);
            }
        });
    }

    {
        let st = Rc::clone(&state);
        status_copy_btn.connect_clicked(move |btn| {
            let st = st.borrow();
            if let Some(u) = &st.selected_udid
                && let Some(s) = st.sessions.get(u)
            {
                btn.clipboard().set_text(&s.status_line);
            }
        });
    }

    {
        let st = Rc::clone(&state);
        let ref_ui = Rc::clone(&refresh_ui);
        ai_work_dismiss_btn.connect_clicked(move |_| {
            {
                let mut st = st.borrow_mut();
                if let Some(u) = st.selected_udid.clone()
                    && let Some(s) = st.sessions.get_mut(&u)
                {
                    if s.ai_notice_message.is_some() {
                        s.ai_notice_message = None;
                    } else {
                        s.ai_unindexed_dismissed = true;
                    }
                }
            }
            ref_ui();
        });
    }

    {
        let st = Rc::clone(&state);
        let syncing = Rc::clone(&people_syncing);
        let ref_ui = Rc::clone(&refresh_ui);
        for (btn, sec) in [(&sec_photos, LibrarySection::Photos), (&sec_people, LibrarySection::People)] {
            let st_s = Rc::clone(&st);
            let sync_s = Rc::clone(&syncing);
            let ref_s = Rc::clone(&ref_ui);
            btn.connect_toggled(move |b| {
                if sync_s.get() || !b.is_active() {
                    return;
                }
                {
                    let mut st = st_s.borrow_mut();
                    if let Some(u) = st.selected_udid.clone()
                        && let Some(s) = st.sessions.get_mut(&u)
                    {
                        s.active_section = sec;
                    }
                }
                ref_s();
            });
        }
        let st_ps = Rc::clone(&st);
        let ref_ps = Rc::clone(&ref_ui);
        people_search_entry.connect_search_changed(move |entry| {
            let text = entry.text().to_string();
            {
                let mut st = st_ps.borrow_mut();
                if let Some(u) = st.selected_udid.clone()
                    && let Some(s) = st.sessions.get_mut(&u)
                {
                    s.people_search = text;
                }
            }
            ref_ps();
        });
        let st_sc = Rc::clone(&st);
        let ref_sc = Rc::clone(&ref_ui);
        people_single_chk.connect_toggled(move |chk| {
            let val = chk.is_active();
            {
                let mut st = st_sc.borrow_mut();
                if let Some(u) = st.selected_udid.clone()
                    && let Some(s) = st.sessions.get_mut(&u)
                {
                    s.people_show_single = val;
                }
            }
            ref_sc();
        });
        let st_bk = Rc::clone(&st);
        let ref_bk = Rc::clone(&ref_ui);
        people_back_btn.connect_clicked(move |_| {
            {
                let mut st = st_bk.borrow_mut();
                if let Some(u) = st.selected_udid.clone()
                    && let Some(s) = st.sessions.get_mut(&u)
                {
                    s.loading_person_cluster_id = None;
                    s.selected_person_cluster_id = None;
                    s.person_filter_paths.clear();
                }
            }
            ref_bk();
        });
        people_flow.connect_child_activated(move |_, child| {
            let idx = child.index() as usize;
            let mut need_refresh = false;
            {
                let mut st = st.borrow_mut();
                if let Some(u) = st.selected_udid.clone()
                    && let Some(cfg) = st.configs.get(&u).cloned()
                    && let Some(s) = st.sessions.get_mut(&u)
                    && let Some(person) = filtered_people(s).get(idx).copied().cloned()
                {
                    s.active_section = LibrarySection::People;
                    if let Some(cached) = s.person_paths_cache.get(&person.cluster_id).cloned() {
                        s.loading_person_cluster_id = None;
                        s.selected_person_cluster_id = Some(person.cluster_id);
                        s.person_filter_paths = cached;
                        need_refresh = true;
                    } else {
                        s.loading_person_cluster_id = Some(person.cluster_id);
                        if let Some(w) = &mut s.worker {
                            w.send(&WorkerCommand::AiPersonPhotos {
                                udid: u,
                                backup_dir: cfg.backup_dir,
                                cluster_id: person.cluster_id,
                            });
                        }
                    }
                }
            }
            if need_refresh {
                ref_ui();
            }
        });
    }
    {
        let st = Rc::clone(&state);
        let win = window.clone();
        people_rename_btn.connect_clicked(move |_| {
            let (udid, bdir, cid, cur_name) = {
                let st = st.borrow();
                let Some(u) = st.selected_udid.clone() else { return; };
                let Some(cfg) = st.configs.get(&u) else { return; };
                let Some(s) = st.sessions.get(&u) else { return; };
                let Some(cid) = s.selected_person_cluster_id else { return; };
                let cur = s.ai_people.iter().find(|p| p.cluster_id == cid).map(|p| p.name.clone()).unwrap_or_default();
                (u, cfg.backup_dir.clone(), cid, cur)
            };
            let entry = gtk4::Entry::builder().text(&cur_name).placeholder_text("Person name").build();
            let dialog = adw::AlertDialog::builder()
                .heading("Rename Person")
                .body("Enter a name for this person:")
                .extra_child(&entry)
                .default_response("save")
                .close_response("cancel")
                .build();
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("save", "Save");
            dialog.set_response_appearance("save", adw::ResponseAppearance::Suggested);
            let st_cb = Rc::clone(&st);
            dialog.connect_response(None, move |_, resp| {
                let name = entry.text().trim().to_string();
                if resp == "save" && !name.is_empty() {
                    let mut st = st_cb.borrow_mut();
                    if let Some(s) = st.sessions.get_mut(&udid)
                        && let Some(w) = &mut s.worker
                    {
                        w.send(&WorkerCommand::AiRenamePerson {
                            udid: udid.clone(),
                            backup_dir: bdir.clone(),
                            cluster_id: cid,
                            name,
                        });
                    }
                }
            });
            dialog.present(Some(&win));
        });
    }
    {
        let st = Rc::clone(&state);
        let win = window.clone();
        people_merge_btn.connect_clicked(move |_| {
            let (udid, bdir, cid, cur_name, targets) = {
                let st = st.borrow();
                let Some(u) = st.selected_udid.clone() else { return; };
                let Some(cfg) = st.configs.get(&u) else { return; };
                let Some(s) = st.sessions.get(&u) else { return; };
                let Some(cid) = s.selected_person_cluster_id else { return; };
                let cur = s.ai_people.iter().find(|p| p.cluster_id == cid).map(person_display_name).unwrap_or_default();
                let targets: Vec<(i64, String)> = s
                    .ai_people
                    .iter()
                    .filter(|p| p.cluster_id != cid)
                    .take(200)
                    .map(|p| (p.cluster_id, format!("{} ({})", person_display_name(p), p.photo_count)))
                    .collect();
                (u, cfg.backup_dir.clone(), cid, cur, targets)
            };
            if targets.is_empty() {
                return;
            }
            let labels: Vec<&str> = targets.iter().map(|(_, s)| s.as_str()).collect();
            let list = gtk4::StringList::new(&labels);
            let dd = gtk4::DropDown::new(Some(list), gtk4::Expression::NONE);
            let dialog = adw::AlertDialog::builder()
                .heading(&format!("Merge {cur_name} Into"))
                .body("Combine all face detections from this person into the selected person:")
                .extra_child(&dd)
                .default_response("merge")
                .close_response("cancel")
                .build();
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("merge", "Merge");
            dialog.set_response_appearance("merge", adw::ResponseAppearance::Suggested);
            let st_cb = Rc::clone(&st);
            dialog.connect_response(None, move |_, resp| {
                if resp == "merge" {
                    let idx = dd.selected() as usize;
                    if let Some(&(target_id, _)) = targets.get(idx) {
                        let mut st = st_cb.borrow_mut();
                        if let Some(s) = st.sessions.get_mut(&udid) {
                            s.person_paths_cache.remove(&cid);
                            s.person_paths_cache.remove(&target_id);
                            s.loading_person_cluster_id = Some(target_id);
                            if let Some(w) = &mut s.worker {
                                w.send(&WorkerCommand::AiMergePeople {
                                    udid: udid.clone(),
                                    backup_dir: bdir.clone(),
                                    source_cluster_id: cid,
                                    target_cluster_id: target_id,
                                });
                                w.send(&WorkerCommand::AiPersonPhotos {
                                    udid: udid.clone(),
                                    backup_dir: bdir.clone(),
                                    cluster_id: target_id,
                                });
                            }
                        }
                    }
                }
            });
            dialog.present(Some(&win));
        });
    }
    {
        let st = Rc::clone(&state);
        let ref_ui = Rc::clone(&refresh_ui);
        people_hide_btn.connect_clicked(move |_| {
            {
                let mut st = st.borrow_mut();
                if let Some(u) = st.selected_udid.clone()
                    && let Some(cfg) = st.configs.get(&u).cloned()
                    && let Some(s) = st.sessions.get_mut(&u)
                    && let Some(cid) = s.selected_person_cluster_id.take()
                {
                    s.person_filter_paths.clear();
                    if let Some(w) = &mut s.worker {
                        w.send(&WorkerCommand::AiHidePerson {
                            udid: u,
                            backup_dir: cfg.backup_dir,
                            cluster_id: cid,
                            hidden: true,
                        });
                    }
                }
            }
            ref_ui();
        });
    }
    {
        let collect_selected_paths = |st: &AppState, fg: &gtk4::FlowBox| -> Vec<String> {
            let Some(u) = st.selected_udid.as_ref() else { return Vec::new(); };
            let Some(s) = st.sessions.get(u) else { return Vec::new(); };
            let ai_on = st.ai_enabled;
            let items = filtered_items(s, ai_on);
            let mut out: Vec<String> = fg
                .selected_children()
                .into_iter()
                .filter_map(|c| usize::try_from(c.index()).ok())
                .filter_map(|idx| items.get(idx).map(|it| it.remote_path.clone()))
                .collect();
            if out.is_empty()
                && let Some(sel) = &s.selected_item
            {
                out.push(sel.remote_path.clone());
            }
            out
        };

        let st_un = Rc::clone(&state);
        let fg_un = flow_grid.clone();
        let ref_un = Rc::clone(&refresh_ui);
        let unassign_fn = move |single_only: bool| {
            {
                let mut st = st_un.borrow_mut();
                let paths = if single_only {
                    st.selected_udid
                        .as_ref()
                        .and_then(|u| st.sessions.get(u))
                        .and_then(|s| s.selected_item.as_ref())
                        .map(|it| vec![it.remote_path.clone()])
                        .unwrap_or_default()
                } else {
                    collect_selected_paths(&st, &fg_un)
                };
                if !paths.is_empty()
                    && let Some(u) = st.selected_udid.clone()
                    && let Some(cfg) = st.configs.get(&u).cloned()
                    && let Some(s) = st.sessions.get_mut(&u)
                    && let Some(cid) = s.selected_person_cluster_id
                {
                    s.person_paths_cache.remove(&cid);
                    s.face_avatars.remove(&cid);
                    s.requested_avatars.remove(&cid);
                    for p in &paths {
                        s.person_filter_paths.remove(p);
                    }
                    if let Some(w) = &mut s.worker {
                        w.send(&WorkerCommand::AiUnassignFace {
                            udid: u,
                            backup_dir: cfg.backup_dir,
                            cluster_id: cid,
                            remote_paths: paths,
                        });
                    }
                }
            }
            ref_un();
        };
        let u1 = unassign_fn.clone();
        people_not_sel_btn.connect_clicked(move |_| u1(false));
        insp_not_person.connect_clicked(move |_| unassign_fn(true));

        let st_mv = Rc::clone(&state);
        let fg_mv = flow_grid.clone();
        let win_mv = window.clone();
        let ref_mv = Rc::clone(&refresh_ui);
        let move_fn = move |single_only: bool| {
            let (udid, bdir, cid, paths, targets) = {
                let st = st_mv.borrow();
                let paths = if single_only {
                    st.selected_udid
                        .as_ref()
                        .and_then(|u| st.sessions.get(u))
                        .and_then(|s| s.selected_item.as_ref())
                        .map(|it| vec![it.remote_path.clone()])
                        .unwrap_or_default()
                } else {
                    collect_selected_paths(&st, &fg_mv)
                };
                let Some(u) = st.selected_udid.clone() else { return; };
                let Some(cfg) = st.configs.get(&u) else { return; };
                let Some(s) = st.sessions.get(&u) else { return; };
                let Some(cid) = s.selected_person_cluster_id else { return; };
                let targets: Vec<(i64, String)> = s
                    .ai_people
                    .iter()
                    .filter(|p| p.cluster_id != cid)
                    .take(200)
                    .map(|p| (p.cluster_id, format!("{} ({})", person_display_name(p), p.photo_count)))
                    .collect();
                (u, cfg.backup_dir.clone(), cid, paths, targets)
            };
            if paths.is_empty() || targets.is_empty() {
                return;
            }
            let labels: Vec<&str> = targets.iter().map(|(_, l)| l.as_str()).collect();
            let list = gtk4::StringList::new(&labels);
            let dd = gtk4::DropDown::new(Some(list), gtk4::Expression::NONE);
            let dialog = adw::AlertDialog::builder()
                .heading(&format!("Move {} Photo(s) To", paths.len()))
                .extra_child(&dd)
                .default_response("move")
                .close_response("cancel")
                .build();
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("move", "Move");
            dialog.set_response_appearance("move", adw::ResponseAppearance::Suggested);
            let st_cb = Rc::clone(&st_mv);
            let ref_cb = Rc::clone(&ref_mv);
            dialog.connect_response(None, move |_, resp| {
                if resp == "move"
                    && let Some(&(target_id, _)) = targets.get(dd.selected() as usize)
                {
                    {
                        let mut st = st_cb.borrow_mut();
                        if let Some(s) = st.sessions.get_mut(&udid) {
                            s.person_paths_cache.remove(&cid);
                            s.person_paths_cache.remove(&target_id);
                            s.face_avatars.remove(&cid);
                            s.requested_avatars.remove(&cid);
                            for p in &paths {
                                s.person_filter_paths.remove(p);
                            }
                            if let Some(w) = &mut s.worker {
                                w.send(&WorkerCommand::AiReassignFace {
                                    udid: udid.clone(),
                                    backup_dir: bdir.clone(),
                                    source_cluster_id: cid,
                                    target_cluster_id: target_id,
                                    remote_paths: paths.clone(),
                                });
                            }
                        }
                    }
                    ref_cb();
                }
            });
            dialog.present(Some(&win_mv));
        };
        let m1 = move_fn.clone();
        people_move_sel_btn.connect_clicked(move |_| m1(false));
        insp_move_person.connect_clicked(move |_| move_fn(true));
    }

    // Wire Retry Failed + Free Up Phone Space
    {
        let st = Rc::clone(&state);
        retry_failed_btn.connect_clicked(move |_| {
            let mut st = st.borrow_mut();
            let udid = st.selected_udid.clone();
            if let Some(udid) = udid
                && let Some(cfg) = st.configs.get(&udid).cloned()
                && let Some(sess) = st.sessions.get_mut(&udid)
            {
                let failed: Vec<String> = sess
                    .items
                    .iter()
                    .filter(|i| i.status == FileStatus::Failed)
                    .map(|i| i.remote_path.clone())
                    .collect();
                if !failed.is_empty() {
                    sess.start_backup(&cfg, Some(failed));
                }
            }
        });
    }
    {
        let st = Rc::clone(&state);
        let win = window.clone();
        free_phone_btn.connect_clicked(move |_| {
            let st_r = st.borrow();
            let Some(udid) = st_r.selected_udid.clone() else {
                return;
            };
            let Some(sess) = st_r.sessions.get(&udid) else {
                return;
            };
            let targets: Vec<String> = sess
                .items
                .iter()
                .filter(|i| i.status == FileStatus::BackedUp && !i.file_name.to_ascii_lowercase().ends_with(".aae"))
                .map(|i| i.remote_path.clone())
                .collect();
            let total_bytes: u64 = sess
                .items
                .iter()
                .filter(|i| i.status == FileStatus::BackedUp && !i.file_name.to_ascii_lowercase().ends_with(".aae"))
                .map(|i| i.size)
                .sum();
            let dev_name = sess.device.name.clone();
            drop(st_r);
            if targets.is_empty() {
                return;
            }
            let dialog = adw::AlertDialog::builder()
                .heading(format!("Free space on {dev_name}?"))
                .body(format!(
                    "Verify local BLAKE3 hashes for {} backed-up items ({:.1} MB), then delete originals from your device? Local backups stay untouched.",
                    targets.len(),
                    total_bytes as f64 / (1024.0 * 1024.0)
                ))
                .build();
            dialog.add_response("cancel", "Cancel");
            dialog.add_response("free", "Free Space");
            dialog.set_response_appearance("free", adw::ResponseAppearance::Destructive);
            let st_cb = Rc::clone(&st);
            dialog.connect_response(None, move |_, resp| {
                if resp == "free" {
                    let mut st = st_cb.borrow_mut();
                    if let Some(cfg) = st.configs.get(&udid).cloned()
                        && let Some(sess) = st.sessions.get_mut(&udid)
                    {
                        sess.free_phone_space(&cfg, targets.clone());
                    }
                }
            });
            dialog.present(Some(&win));
        });
    }

    // Wire Settings dialog (all options matching macOS) + Add Backup Folder
    {
        let st = Rc::clone(&state);
        let win = window.clone();
        let refresh = Rc::clone(&refresh_ui);
        add_folder_btn.connect_clicked(move |_| {
            prompt_add_existing_backup_folder(&win, Rc::clone(&st), Rc::clone(&refresh));
        });
    }
    {
        let st = Rc::clone(&state);
        let win = window.clone();
        let refresh = Rc::clone(&refresh_ui);
        empty_add_folder_btn.connect_clicked(move |_| {
            prompt_add_existing_backup_folder(&win, Rc::clone(&st), Rc::clone(&refresh));
        });
    }
    {
        let st = Rc::clone(&state);
        let win = window.clone();
        let refresh = Rc::clone(&refresh_ui);
        settings_btn.connect_clicked(move |_| {
            open_settings_dialog(&win, Rc::clone(&st), Rc::clone(&refresh));
        });
    }

    // Periodic worker event drain + non-blocking background USB/Wi-Fi polling (every 2.5s)
    let (usb_tx, usb_rx) = mpsc::channel::<Vec<ConnectedDevice>>();
    let allow_wifi_flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(state.borrow().allow_wifi));
    let allow_wifi_thread = std::sync::Arc::clone(&allow_wifi_flag);
    if !state.borrow().demo_mode {
        std::thread::spawn(move || {
            loop {
                let wifi = allow_wifi_thread.load(std::sync::atomic::Ordering::Relaxed);
                let devs = list_usb_devices(wifi);
                if usb_tx.send(devs).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(2500));
            }
        });
    }

    let ref_tick = Rc::clone(&refresh_ui);
    let win_tick = window.clone();
    glib::timeout_add_local(Duration::from_millis(120), move || {
        let mut changed = false;
        let mut pending_import_alert: Option<(String, String)> = None;
        {
            let mut st = state.borrow_mut();
            allow_wifi_flag.store(st.allow_wifi, std::sync::atomic::Ordering::Relaxed);
            while let Ok(live_devs) = usb_rx.try_recv() {
                if !st.demo_mode {
                    let mut cfg_dirty = false;
                    for d in &live_devs {
                        if let Some(c) = st.configs.get_mut(&d.udid)
                            && (c.device_name.as_deref() != Some(d.name.as_str())
                                || c.device_class.as_deref() != Some(d.device_class.as_str())
                                || c.platform.as_deref() != Some(d.platform.as_str()))
                        {
                            c.device_name = Some(d.name.clone());
                            c.device_class = Some(d.device_class.clone());
                            c.platform = Some(d.platform.clone());
                            cfg_dirty = true;
                        }
                    }
                    if cfg_dirty {
                        save_configs(&st.configs);
                    }

                    let live_ids: HashSet<String> = live_devs.iter().map(|d| d.udid.clone()).collect();
                    let mut merged = live_devs;
                    for (udid, cfg) in &st.configs {
                        if !cfg.backup_dir.as_os_str().is_empty() && !live_ids.contains(udid) {
                            let fallback_name = cfg
                                .backup_dir
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("Saved Backup")
                                .to_string();
                            let is_android = cfg.platform.as_deref().is_some_and(|p| p.eq_ignore_ascii_case("android"))
                                || udid.starts_with("android:");
                            merged.push(ConnectedDevice {
                                udid: udid.clone(),
                                device_id: 0,
                                name: cfg.device_name.clone().unwrap_or(fallback_name),
                                device_class: cfg
                                    .device_class
                                    .clone()
                                    .unwrap_or_else(|| if is_android { "Android" } else { "iPhone" }.into()),
                                connection: "offline".into(),
                                platform: cfg
                                    .platform
                                    .clone()
                                    .unwrap_or_else(|| if is_android { "android" } else { "ios" }.into()),
                            });
                        }
                    }

                    if merged != st.devices {
                        st.devices = merged.clone();
                        if st.selected_udid.is_none() {
                            st.selected_udid = merged.first().map(|d| d.udid.clone());
                        }
                        for d in merged {
                            let needs_replace = st
                                .sessions
                                .get(&d.udid)
                                .is_some_and(|s| s.device.connection != d.connection && !s.is_running);
                            if !st.sessions.contains_key(&d.udid) || needs_replace {
                                let mut s = DeviceSession::new(d.clone(), None);
                                if let Some(cfg) = st.configs.get(&d.udid) {
                                    s.scan(cfg);
                                    if d.connection != "offline" && cfg.auto_backup {
                                        s.start_backup(cfg, None);
                                    }
                                }
                                st.sessions.insert(d.udid, s);
                            }
                        }
                        changed = true;
                    }
                }
            }

            let udids: Vec<String> = st.sessions.keys().cloned().collect();
            for udid in udids {
                let cfg_opt = st.configs.get(&udid).cloned();
                if let Some(cfg) = &cfg_opt
                    && let Some(s) = st.sessions.get_mut(&udid)
                    && s.is_drive_disconnected
                    && cfg.backup_dir.exists()
                {
                    s.scan(cfg);
                    changed = true;
                }
                let mut drained = Vec::new();
                if let Some(sess) = st.sessions.get(&udid)
                    && let Some(w) = &sess.worker
                {
                    while let Ok(ev) = w.events.try_recv() {
                        drained.push(ev);
                    }
                }
                if !drained.is_empty() {
                    changed = true;
                }
                for ev in drained {
                    match &ev {
                        WorkerEvent::AiStatus {
                            ready,
                            models_bytes,
                            indexed_count,
                            total_count,
                            video_indexed_count,
                            video_total_count,
                            people_count,
                            ai_db_bytes,
                            indexing,
                            db_pack_id,
                            light_ready,
                            accurate_ready,
                            light_bytes,
                            accurate_bytes,
                            ..
                        } => {
                            st.ai_ready = *ready;
                            st.ai_models_bytes = *models_bytes;
                            st.ai_db_pack_id = db_pack_id.clone();
                            st.ai_light_ready = *light_ready;
                            st.ai_accurate_ready = *accurate_ready;
                            st.ai_light_bytes = *light_bytes;
                            st.ai_accurate_bytes = *accurate_bytes;
                            st.ai_downloading = false;
                            st.ai_download_fraction = 0.0;
                            if let Some(s) = st.sessions.get_mut(&udid) {
                                s.ai_indexed_count = *indexed_count;
                                s.ai_total_count = *total_count;
                                s.ai_video_indexed_count = *video_indexed_count;
                                s.ai_video_total_count = *video_total_count;
                                s.ai_people_count = *people_count;
                                s.ai_db_bytes = *ai_db_bytes;
                                s.person_paths_cache.clear();
                                s.ai_indexing = *indexing;
                            }
                            continue;
                        }
                        WorkerEvent::AiDownloadProgress {
                            downloaded_bytes,
                            total_bytes,
                            file,
                            ..
                        } => {
                            st.ai_downloading = true;
                            let dl_mb = *downloaded_bytes as f64 / (1024.0 * 1024.0);
                            let tot_mb = *total_bytes as f64 / (1024.0 * 1024.0);
                            st.ai_download_fraction = if *total_bytes > 0 {
                                (*downloaded_bytes as f64 / *total_bytes as f64).clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            st.ai_download_detail = format!("Downloading {file}: {dl_mb:.1} / {tot_mb:.1} MB");
                            continue;
                        }
                        WorkerEvent::AiDownloadComplete {
                            ready,
                            models_bytes,
                            light_ready,
                            accurate_ready,
                            ..
                        } => {
                            st.ai_downloading = false;
                            st.ai_download_fraction = 0.0;
                            st.ai_download_detail.clear();
                            st.ai_ready = *ready;
                            st.ai_models_bytes = *models_bytes;
                            st.ai_light_ready = *light_ready;
                            st.ai_accurate_ready = *accurate_ready;
                            let pid = st.ai_pack_id.clone();
                            let bdir = st.configs.get(&udid).map(|c| c.backup_dir.clone());
                            if let Some(s) = st.sessions.get_mut(&udid)
                                && let Some(w) = &mut s.worker
                            {
                                w.send(&WorkerCommand::AiStatus {
                                    udid: udid.clone(),
                                    backup_dir: bdir.clone(),
                                    pack_id: Some(pid),
                                });
                                if let Some(dir) = bdir {
                                    w.send(&WorkerCommand::AiListPeople {
                                        udid: udid.clone(),
                                        backup_dir: dir,
                                    });
                                }
                            }
                            continue;
                        }
                        WorkerEvent::AiIndexProgress { indexed, total, .. } => {
                            if let Some(s) = st.sessions.get_mut(&udid) {
                                s.ai_indexing = true;
                                s.ai_index_done = *indexed;
                                s.ai_index_total = *total;
                            }
                            continue;
                        }
                        WorkerEvent::AiIndexComplete {
                            indexed,
                            total,
                            video_indexed,
                            video_total,
                            people_count,
                            failed,
                            failed_samples,
                            cancelled,
                            ai_db_bytes,
                            ..
                        } => {
                            let bdir = st.configs.get(&udid).map(|c| c.backup_dir.clone());
                            if let Some(s) = st.sessions.get_mut(&udid) {
                                s.ai_indexing = false;
                                s.ai_indexed_count = *indexed;
                                s.ai_total_count = *total;
                                s.ai_video_indexed_count = *video_indexed;
                                s.ai_video_total_count = *video_total;
                                s.ai_people_count = *people_count;
                                s.ai_index_done = *indexed + *video_indexed;
                                s.ai_index_total = *total + *video_total;
                                s.ai_db_bytes = *ai_db_bytes;
                                s.person_paths_cache.clear();
                                if !*cancelled && *failed > 0 {
                                    s.ai_unindexed_dismissed = true;
                                    let detail = if failed_samples.is_empty() {
                                        String::new()
                                    } else {
                                        format!(" ({})", failed_samples.join(", "))
                                    };
                                    let msg = format!("AI indexing skipped {failed} unreadable file(s){detail}");
                                    s.ai_notice_message = Some(msg.clone());
                                    s.status_line = msg;
                                } else if !*cancelled && (*indexed < *total || *video_indexed < *video_total) {
                                    s.ai_unindexed_dismissed = true;
                                    let msg = "Some backed-up items could not be AI indexed.".to_string();
                                    s.ai_notice_message = Some(msg.clone());
                                    s.status_line = msg;
                                }
                                if let Some(dir) = bdir
                                    && let Some(w) = &mut s.worker
                                {
                                    w.send(&WorkerCommand::AiListPeople {
                                        udid: udid.clone(),
                                        backup_dir: dir,
                                    });
                                }
                            }
                            continue;
                        }
                        WorkerEvent::AiPeopleList { people, .. } => {
                            let bdir = st.configs.get(&udid).map(|c| c.backup_dir.clone());
                            if let Some(s) = st.sessions.get_mut(&udid) {
                                s.ai_people_count = people.len();
                                if let Some(cid) = s.selected_person_cluster_id
                                    && !people.iter().any(|p| p.cluster_id == cid)
                                {
                                    s.selected_person_cluster_id = None;
                                    s.person_filter_paths.clear();
                                } else if let Some(cid) = s.selected_person_cluster_id
                                    && let Some(dir) = bdir
                                    && let Some(w) = &mut s.worker
                                {
                                    w.send(&WorkerCommand::AiPersonPhotos {
                                        udid: udid.clone(),
                                        backup_dir: dir,
                                        cluster_id: cid,
                                    });
                                }
                                s.ai_people = people.clone();
                            }
                            continue;
                        }
                        WorkerEvent::AiPersonPhotos {
                            cluster_id,
                            remote_paths,
                            ..
                        } => {
                            if let Some(s) = st.sessions.get_mut(&udid) {
                                let set: HashSet<String> = remote_paths.iter().cloned().collect();
                                s.person_paths_cache.insert(*cluster_id, set.clone());
                                if s.loading_person_cluster_id == Some(*cluster_id)
                                    || s.selected_person_cluster_id == Some(*cluster_id)
                                {
                                    s.loading_person_cluster_id = None;
                                    s.selected_person_cluster_id = Some(*cluster_id);
                                    s.person_filter_paths = set;
                                }
                            }
                            continue;
                        }
                        WorkerEvent::AiFaceAvatarReady {
                            cluster_id,
                            avatar_path,
                            ..
                        } => {
                            if let Some(s) = st.sessions.get_mut(&udid) {
                                s.requested_avatars.remove(cluster_id);
                                s.face_avatars.insert(*cluster_id, avatar_path.clone());
                            }
                            continue;
                        }
                        WorkerEvent::AiSearchResults { query, matches, .. } => {
                            if let Some(s) = st.sessions.get_mut(&udid) {
                                s.ai_search_query = query.clone();
                                s.ai_search_scores = matches
                                    .iter()
                                    .map(|m| (m.remote_path.clone(), m.score))
                                    .collect();
                                s.ai_search_timestamps = matches
                                    .iter()
                                    .filter_map(|m| m.timestamp_ms.map(|ts| (m.remote_path.clone(), ts)))
                                    .collect();
                            }
                            continue;
                        }
                        WorkerEvent::Error { .. } => {
                            st.ai_downloading = false;
                            st.ai_download_fraction = 0.0;
                        }
                        _ => {}
                    }
                    let cfg_for_places = st.configs.get(&udid).cloned();
                    let Some(sess) = st.sessions.get_mut(&udid) else {
                        continue;
                    };
                    match ev {
                        WorkerEvent::ScanComplete {
                            total_files,
                            pending_files,
                            backed_up_files,
                            archived_files,
                            total_pending_bytes,
                            free_space_bytes,
                            dedup_saved_bytes,
                            dedup_saved_count,
                            last_backup_at,
                            mut items,
                            ..
                        } => {
                            sess.is_drive_disconnected = false;
                            for it in &mut items {
                                if it.status == FileStatus::Pending
                                    && sess.last_run_failed_paths.contains(&it.remote_path)
                                {
                                    it.status = FileStatus::Failed;
                                }
                            }
                            sess.items = items;
                            sess.total_pending_bytes = total_pending_bytes;
                            sess.dedup_saved_bytes = dedup_saved_bytes;
                            sess.dedup_saved_count = dedup_saved_count;
                            sess.last_backup_at = last_backup_at;
                            let free_str = free_space_bytes
                                .map(|b| format!(" • {:.1} GB free", b as f64 / (1024.0 * 1024.0 * 1024.0)))
                                .unwrap_or_default();
                            sess.status_line = format!(
                                "{total_files} items • {backed_up_files} on phone • {archived_files} on disk only • {pending_files} pending{free_str}"
                            );
                        }
                        WorkerEvent::StageProgress {
                            detail, progress, ..
                        } => {
                            if sess.is_cancelling {
                                continue;
                            }
                            if let Some(p) = progress {
                                sess.progress_fraction = sess.progress_fraction.max(p.min(1.0));
                            }
                            if !detail.is_empty() {
                                sess.status_line = detail;
                            }
                        }
                        WorkerEvent::FileProgress {
                            remote_path,
                            dest_name,
                            bytes_written,
                            total_bytes,
                            ..
                        } => {
                            if sess.is_cancelling {
                                continue;
                            }
                            if sess.is_verifying && total_bytes > 0 {
                                sess.progress_fraction = (bytes_written as f64 / total_bytes as f64).min(1.0);
                                sess.status_line = format!("Verifying {dest_name} ({bytes_written}/{total_bytes})...");
                            } else if sess.is_importing && total_bytes > 0 {
                                sess.progress_fraction = sess
                                    .progress_fraction
                                    .max((bytes_written as f64 / total_bytes as f64).min(1.0));
                                let verb = if remote_path.starts_with("imported-zip://") {
                                    "Unzipping"
                                } else {
                                    "Importing"
                                };
                                sess.status_line = format!("{verb} {dest_name}...");
                            } else {
                                let done = sess.completed_bytes + bytes_written;
                                if sess.total_pending_bytes > 0 {
                                    sess.progress_fraction = (done as f64 / sess.total_pending_bytes as f64).min(1.0);
                                }
                                let speed = sess
                                    .transfer_started_at
                                    .and_then(|t| {
                                        let sec = t.elapsed().as_secs_f64();
                                        (sec > 0.25 && done > 0).then(|| {
                                            let bps = done as f64 / sec;
                                            let mbps = bps / (1024.0 * 1024.0);
                                            if sess.total_pending_bytes > done && bps > 0.0 {
                                                let rem = ((sess.total_pending_bytes - done) as f64 / bps) as u64;
                                                format!(" • {mbps:.1} MB/s • ~{rem}s left")
                                            } else {
                                                format!(" • {mbps:.1} MB/s")
                                            }
                                        })
                                    })
                                    .unwrap_or_default();
                                sess.status_line = format!("Backing up {dest_name}{speed}");
                            }
                        }
                        WorkerEvent::FileCompleted {
                            remote_path,
                            dest_name,
                            ..
                        } => {
                            sess.last_run_failed_paths.remove(&remote_path);
                            if let Some(it) = sess.items.iter_mut().find(|i| i.remote_path == remote_path) {
                                sess.completed_bytes += it.size;
                                it.status = FileStatus::BackedUp;
                                it.dest_name = Some(dest_name);
                            }
                        }
                        WorkerEvent::FileFailed { remote_path, .. } => {
                            sess.last_run_failed_paths.insert(remote_path.clone());
                            if let Some(it) = sess.items.iter_mut().find(|i| i.remote_path == remote_path) {
                                it.status = FileStatus::Failed;
                            }
                        }
                        WorkerEvent::ThumbnailReady {
                            remote_path,
                            thumb_path,
                            ..
                        } => {
                            sess.thumbnails.insert(remote_path, thumb_path);
                        }
                        WorkerEvent::BackupComplete {
                            copied_count,
                            skipped_count,
                            failed_count,
                            cancelled,
                            ..
                        } => {
                            sess.is_running = false;
                            sess.is_verifying = false;
                            sess.is_importing = false;
                            sess.is_cancelling = false;
                            sess.is_paused = cancelled;
                            sess.transfer_started_at = None;
                            if cancelled {
                                sess.status_line = format!("Paused ({copied_count} copied)");
                            } else {
                                sess.progress_fraction = 1.0;
                                sess.status_line = format!(
                                    "Done: {copied_count} copied, {skipped_count} skipped, {failed_count} failed"
                                );
                            }
                            if let Some(cfg) = &cfg_opt {
                                sess.scan(cfg);
                            }
                        }
                        WorkerEvent::VerifyComplete {
                            verified_count,
                            missing_count,
                            corrupted_count,
                            orphan_aae_removed,
                            cancelled,
                            ..
                        } => {
                            sess.is_running = false;
                            sess.is_verifying = false;
                            sess.is_importing = false;
                            sess.is_cancelling = false;
                            sess.is_paused = false;
                            sess.transfer_started_at = None;
                            if cancelled {
                                sess.status_line = "Verify paused".into();
                            } else {
                                sess.progress_fraction = 1.0;
                                sess.status_line = format!(
                                    "Verified: {verified_count} OK, {missing_count} missing, {corrupted_count} corrupted, {orphan_aae_removed} orphan .AAE removed"
                                );
                            }
                            if let Some(cfg) = &cfg_opt {
                                sess.scan(cfg);
                            }
                        }
                        WorkerEvent::DeletedFromDisk { .. } => {
                            sess.selected_item = None;
                            if let Some(cfg) = &cfg_opt {
                                sess.scan(cfg);
                            }
                        }
                        WorkerEvent::DeletedFromDevice {
                            deleted_count,
                            failed_count,
                            freed_bytes,
                            ..
                        } => {
                            sess.is_running = false;
                            sess.status_line = format!(
                                "Freed {:.1} MB on phone ({deleted_count} removed, {failed_count} skipped)",
                                freed_bytes as f64 / (1024.0 * 1024.0)
                            );
                            if let Some(cfg) = &cfg_opt {
                                sess.scan(cfg);
                            }
                        }
                        WorkerEvent::LayoutMigrated { moved_count, .. } => {
                            sess.is_running = false;
                            sess.status_line = format!("Migrated {moved_count} files safely");
                            if let Some(cfg) = &cfg_opt {
                                sess.scan(cfg);
                            }
                        }
                        WorkerEvent::DriveDisconnected { backup_dir, .. } => {
                            sess.is_running = false;
                            sess.is_verifying = false;
                            sess.is_importing = false;
                            sess.is_cancelling = false;
                            sess.ai_indexing = false;
                            sess.is_drive_disconnected = true;
                            let name = backup_dir
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or("drive");
                            sess.status_line = format!("External drive disconnected ({name})");
                        }
                        WorkerEvent::ImportComplete {
                            imported_count,
                            deduped_count,
                            failed_count,
                            deleted_source_count,
                            errors,
                            cancelled,
                            ..
                        } => {
                            sess.is_running = false;
                            sess.is_verifying = false;
                            sess.is_importing = false;
                            sess.is_cancelling = false;
                            sess.is_paused = false;
                            if cancelled {
                                sess.status_line = if deleted_source_count > 0 {
                                    format!(
                                        "Import paused ({imported_count} imported, {deleted_source_count} deleted from source)"
                                    )
                                } else {
                                    format!("Import paused ({imported_count} imported)")
                                };
                            } else {
                                sess.progress_fraction = 1.0;
                                sess.status_line = format!(
                                    "Imported {imported_count} files ({deduped_count} duplicates skipped, {failed_count} failed, {deleted_source_count} deleted from source)"
                                );
                            }
                            if failed_count > 0 || !errors.is_empty() {
                                let title = if failed_count > 0 {
                                    format!("Import Completed with {failed_count} Failure(s)")
                                } else {
                                    "Import Notice".to_string()
                                };
                                let body = if errors.is_empty() {
                                    format!("{failed_count} file(s) failed during import. Source files for failed items were kept.")
                                } else {
                                    let shown: Vec<_> = errors.iter().take(8).cloned().collect();
                                    let extra = if errors.len() > 8 {
                                        format!("\n...and {} more.", errors.len() - 8)
                                    } else {
                                        String::new()
                                    };
                                    format!("{}{extra}", shown.join("\n"))
                                };
                                pending_import_alert = Some((title, body));
                            }
                            if let Some(cfg) = &cfg_opt {
                                sess.scan(cfg);
                            }
                        }
                        WorkerEvent::MirrorComplete {
                            copied_count,
                            skipped_count,
                            failed_count,
                            ..
                        } => {
                            sess.status_line = format!(
                                "Mirror done: {copied_count} copied, {skipped_count} already present, {failed_count} failed"
                            );
                        }
                        WorkerEvent::ExportComplete {
                            exported_count,
                            failed_count,
                            ..
                        } => {
                            sess.status_line = format!(
                                "Exported {exported_count} file(s){}",
                                if failed_count > 0 { format!(" ({failed_count} failed)") } else { String::new() }
                            );
                        }
                        WorkerEvent::AiSkippedList { items, .. } => {
                            let body = if items.is_empty() {
                                "No unreadable files recorded.".to_string()
                            } else {
                                items
                                    .iter()
                                    .map(|i| format!("{} ({})", i.rel_path, i.reason))
                                    .collect::<Vec<_>>()
                                    .join("\n")
                            };
                            pending_import_alert = Some((format!("Unreadable Files ({})", items.len()), body));
                        }
                        WorkerEvent::AiDuplicatesList { groups, .. } => {
                            let body = if groups.is_empty() {
                                "No near-duplicates found (similarity >= 0.96 within 24h).".to_string()
                            } else {
                                groups
                                    .iter()
                                    .take(25)
                                    .map(|g| {
                                        g.items
                                            .iter()
                                            .map(|i| i.dest_name.as_str())
                                            .collect::<Vec<_>>()
                                            .join("  ≈  ")
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n\n")
                            };
                            pending_import_alert = Some((format!("Near-Duplicate Groups ({})", groups.len()), body));
                        }
                        WorkerEvent::PlacesList { places, .. } => {
                            sess.places = places.clone();
                            if let Some(sel) = &sess.selected_place
                                && !sess.places.iter().any(|p| &p.name == sel)
                            {
                                sess.selected_place = None;
                            }
                            if !sess.places.is_empty()
                                && !sess.items.is_empty()
                                && !sess.items.iter().any(|i| i.location.is_some())
                                && !sess.did_rescan_for_places
                                && let Some(cfg) = cfg_for_places
                            {
                                sess.did_rescan_for_places = true;
                                sess.scan(&cfg);
                            }
                        }
                        WorkerEvent::Error { message, .. } => {
                            let was_ai = sess.ai_indexing;
                            sess.ai_indexing = false;
                            if was_ai {
                                sess.ai_notice_message = Some(format!("AI error: {message}"));
                            }
                            if sess.is_importing {
                                sess.status_line = format!("Warning: {message}");
                            } else {
                                sess.is_running = false;
                                sess.is_cancelling = false;
                                sess.is_importing = false;
                                sess.status_line = format!("Error: {message}");
                            }
                        }
                        _ => {}
                    }
                }
            }

            let mut ctrl_events = Vec::new();
            if let Some(w) = &st.ai_control_worker {
                while let Ok(ev) = w.events.try_recv() {
                    ctrl_events.push(ev);
                }
            }
            for ev in ctrl_events {
                changed = true;
                match ev {
                    WorkerEvent::AiStatus { ready, models_bytes, .. } => {
                        st.ai_ready = ready;
                        st.ai_models_bytes = models_bytes;
                        st.ai_downloading = false;
                        st.ai_download_fraction = 0.0;
                    }
                    WorkerEvent::AiDownloadProgress { downloaded_bytes, total_bytes, file, .. } => {
                        st.ai_downloading = true;
                        let dl_mb = downloaded_bytes as f64 / (1024.0 * 1024.0);
                        let tot_mb = total_bytes as f64 / (1024.0 * 1024.0);
                        st.ai_download_fraction = if total_bytes > 0 {
                            (downloaded_bytes as f64 / total_bytes as f64).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        st.ai_download_detail = format!("Downloading {file}: {dl_mb:.1} / {tot_mb:.1} MB");
                    }
                    WorkerEvent::AiDownloadComplete { ready, models_bytes, .. } => {
                        st.ai_downloading = false;
                        st.ai_download_fraction = 0.0;
                        st.ai_download_detail.clear();
                        st.ai_ready = ready;
                        st.ai_models_bytes = models_bytes;
                    }
                    WorkerEvent::UpdateStatus {
                        latest_version,
                        update_available,
                        release_notes,
                        asset_name,
                        asset_url,
                        package_type,
                        package_label,
                        ..
                    } => {
                        st.update_checking = false;
                        st.update_available = update_available;
                        st.update_latest_version = latest_version.clone();
                        st.update_release_notes = release_notes;
                        st.update_asset_name = asset_name;
                        st.update_asset_url = asset_url;
                        st.update_package_type = package_type;
                        st.update_package_label = package_label.clone();
                        st.update_status_text = if update_available {
                            format!("Update available: v{latest_version} ({package_label})")
                        } else if !latest_version.is_empty() {
                            format!("Up to date (v{latest_version})")
                        } else {
                            String::new()
                        };
                    }
                    WorkerEvent::UpdateProgress {
                        downloaded_bytes,
                        total_bytes,
                    } => {
                        st.update_downloading = true;
                        st.update_progress = if total_bytes > 0 {
                            (downloaded_bytes as f64 / total_bytes as f64).clamp(0.0, 1.0)
                        } else {
                            0.0
                        };
                        let dl_mb = downloaded_bytes as f64 / (1024.0 * 1024.0);
                        let tot_mb = total_bytes as f64 / (1024.0 * 1024.0);
                        st.update_status_text = if total_bytes > 0 {
                            format!("Downloading update: {dl_mb:.1} / {tot_mb:.1} MB")
                        } else {
                            "Downloading update...".to_string()
                        };
                    }
                    WorkerEvent::UpdateReadyToRelaunch {
                        message,
                        relaunch_path,
                    } => {
                        st.update_downloading = false;
                        st.update_progress = 1.0;
                        st.update_status_text = message;
                        if let Some(rp) = relaunch_path {
                            let _ = Command::new(&rp).spawn();
                            std::process::exit(0);
                        }
                    }
                    WorkerEvent::Error { message, .. } => {
                        st.update_checking = false;
                        st.update_downloading = false;
                        st.ai_downloading = false;
                        st.update_status_text = message;
                    }
                    _ => {}
                }
            }
        }
        if let Some((title, body)) = pending_import_alert {
            let alert = adw::AlertDialog::builder()
                .heading(&title)
                .body(&body)
                .default_response("ok")
                .close_response("ok")
                .build();
            alert.add_response("copy", "Copy Error");
            alert.add_response("ok", "OK");
            let win_copy = win_tick.clone();
            let body_copy = body.clone();
            alert.connect_response(Some("copy"), move |_, _| {
                win_copy.clipboard().set_text(&body_copy);
            });
            alert.present(Some(&win_tick));
        }
        if changed {
            ref_tick();
        }
        glib::ControlFlow::Continue
    });

    // Keyboard shortcuts: Ctrl+F search, Ctrl+, settings, F5 scan, Esc close inspector
    let key_ctrl = gtk4::EventControllerKey::new();
    let search_ref = search_entry.clone();
    let settings_ref = settings_btn.clone();
    let scan_ref = scan_btn.clone();
    let insp_box_ref = inspector_box.clone();
    let insp_close_ref = insp_close.clone();
    key_ctrl.connect_key_pressed(move |_, key, _, mods| {
        if mods.contains(gtk4::gdk::ModifierType::CONTROL_MASK) {
            if key == gtk4::gdk::Key::f || key == gtk4::gdk::Key::F {
                search_ref.grab_focus();
                return glib::Propagation::Stop;
            }
            if key == gtk4::gdk::Key::comma {
                settings_ref.emit_clicked();
                return glib::Propagation::Stop;
            }
        }
        if key == gtk4::gdk::Key::F5 {
            scan_ref.emit_clicked();
            return glib::Propagation::Stop;
        }
        if key == gtk4::gdk::Key::Escape && insp_box_ref.is_visible() {
            insp_close_ref.emit_clicked();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    window.add_controller(key_ctrl);

    refresh_ui();
    window.present();
}

fn prompt_add_existing_backup_folder(
    win: &adw::ApplicationWindow,
    state: Rc<RefCell<AppState>>,
    refresh_ui: Rc<dyn Fn()>,
) {
    let dialog = gtk4::FileDialog::builder()
        .title("Add Existing Backup Folder")
        .build();
    let win_cb = win.clone();
    dialog.select_folder(Some(win), gtk4::gio::Cancellable::NONE, move |res| {
        let Ok(file) = res else { return };
        let Some(dir) = file.path() else { return };
        let new_udid_file = dir.join(".uphotobackup/udid");
        let legacy_udid_file = dir.join(".iphone-backup/udid");
        let udid_file = if new_udid_file.exists() {
            new_udid_file
        } else {
            legacy_udid_file
        };
        let raw_udid = match fs::read_to_string(&udid_file) {
            Ok(s) => s,
            Err(_) => {
                let alert = adw::AlertDialog::builder()
                    .heading("Not an Existing Backup Folder")
                    .body("Selected folder does not contain .uphotobackup/udid. Plug in a device and click Choose Backup Folder instead.")
                    .default_response("ok")
                    .close_response("ok")
                    .build();
                alert.add_response("ok", "OK");
                alert.present(Some(&win_cb));
                return;
            }
        };
        let udid = raw_udid.trim().to_string();
        if udid.is_empty() || udid.contains('/') || udid.contains('\\') {
            let alert = adw::AlertDialog::builder()
                .heading("Invalid Backup Index")
                .body("Invalid UDID inside .uphotobackup/udid.")
                .default_response("ok")
                .close_response("ok")
                .build();
            alert.add_response("ok", "OK");
            alert.present(Some(&win_cb));
            return;
        }
        {
            let mut st = state.borrow_mut();
            let is_android = udid.starts_with("android:");
            let live_dev = st.devices.iter().find(|d| d.udid == udid).cloned();
            let folder_name = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("Saved Backup")
                .to_string();
            let mut cfg = st
                .configs
                .get(&udid)
                .cloned()
                .unwrap_or_else(|| DeviceConfig::with_dir(dir.clone()));
            cfg.backup_dir = dir.clone();
            if cfg.device_name.is_none() {
                cfg.device_name = Some(live_dev.as_ref().map(|d| d.name.clone()).unwrap_or(folder_name));
            }
            if cfg.device_class.is_none() {
                cfg.device_class = Some(
                    live_dev
                        .as_ref()
                        .map(|d| d.device_class.clone())
                        .unwrap_or_else(|| if is_android { "Android" } else { "iPhone" }.into()),
                );
            }
            if cfg.platform.is_none() {
                cfg.platform = Some(
                    live_dev
                        .as_ref()
                        .map(|d| d.platform.clone())
                        .unwrap_or_else(|| if is_android { "android" } else { "ios" }.into()),
                );
            }
            st.configs.insert(udid.clone(), cfg.clone());
            save_configs(&st.configs);
            if live_dev.is_none() {
                let offline_dev = ConnectedDevice {
                    udid: udid.clone(),
                    device_id: 0,
                    name: cfg.device_name.clone().unwrap_or_else(|| "Saved Backup".into()),
                    device_class: cfg
                        .device_class
                        .clone()
                        .unwrap_or_else(|| if is_android { "Android" } else { "iPhone" }.into()),
                    connection: "offline".into(),
                    platform: cfg
                        .platform
                        .clone()
                        .unwrap_or_else(|| if is_android { "android" } else { "ios" }.into()),
                };
                st.devices.push(offline_dev.clone());
                let mut s = DeviceSession::new(offline_dev, None);
                s.scan(&cfg);
                st.sessions.insert(udid.clone(), s);
            } else if let Some(s) = st.sessions.get_mut(&udid) {
                s.scan(&cfg);
            }
            st.selected_udid = Some(udid);
        }
        refresh_ui();
    });
}

fn confirm_remove_backup_folder(
    win: &adw::ApplicationWindow,
    state: Rc<RefCell<AppState>>,
    udid: String,
    refresh_ui: Rc<dyn Fn()>,
) {
    let alert = adw::AlertDialog::builder()
        .heading("Remove Backup Folder from List?")
        .body("Removes this folder from the list only. Your files stay on disk and you can add it back anytime.")
        .default_response("cancel")
        .close_response("cancel")
        .build();
    alert.add_response("cancel", "Cancel");
    alert.add_response("remove", "Remove from List");
    alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
    alert.connect_response(None, move |_, resp| {
        if resp != "remove" {
            return;
        }
        {
            let mut st = state.borrow_mut();
            st.configs.remove(&udid);
            save_configs(&st.configs);
            let is_offline = st
                .devices
                .iter()
                .find(|d| d.udid == udid)
                .is_some_and(|d| d.connection.eq_ignore_ascii_case("offline"));
            if is_offline {
                st.devices.retain(|d| d.udid != udid);
                st.sessions.remove(&udid);
                if st.selected_udid.as_deref() == Some(udid.as_str()) {
                    st.selected_udid = st.devices.first().map(|d| d.udid.clone());
                }
            } else if let Some(dev) = st.devices.iter().find(|d| d.udid == udid).cloned() {
                st.sessions.insert(udid.clone(), DeviceSession::new(dev, None));
            }
        }
        refresh_ui();
    });
    alert.present(Some(win));
}

fn open_settings_dialog(
    parent: &adw::ApplicationWindow,
    state: Rc<RefCell<AppState>>,
    refresh_ui: Rc<dyn Fn()>,
) {
    let dialog = adw::PreferencesDialog::builder()
        .title("Settings")
        .build();

    let devices_page = adw::PreferencesPage::builder()
        .title("Devices")
        .icon_name("phone-symbolic")
        .build();

    let st_ref = state.borrow();
    let udid_opt = st_ref
        .selected_udid
        .clone()
        .or_else(|| st_ref.devices.first().map(|d| d.udid.clone()));

    if let Some(udid) = udid_opt {
        let is_android = st_ref
            .sessions
            .get(&udid)
            .is_some_and(|s| {
                s.device.platform.eq_ignore_ascii_case("android")
                    || s.device.device_class.eq_ignore_ascii_case("android")
            })
            || udid.starts_with("android:");
        let cfg = st_ref
            .configs
            .get(&udid)
            .cloned()
            .unwrap_or_else(|| DeviceConfig::with_dir(PathBuf::new()));
        drop(st_ref);

        let dest_group = adw::PreferencesGroup::builder()
            .title("Backup Destination")
            .build();
        let choose_btn = gtk4::Button::with_label("Choose...");
        let remove_btn = gtk4::Button::builder()
            .label("Remove...")
            .css_classes(["destructive-action"])
            .visible(!cfg.backup_dir.as_os_str().is_empty())
            .build();
        let folder_row = adw::ActionRow::builder()
            .title("Locked Folder")
            .subtitle(cfg.backup_dir.to_string_lossy().as_ref())
            .build();
        folder_row.add_suffix(&remove_btn);
        folder_row.add_suffix(&choose_btn);
        dest_group.add(&folder_row);

        {
            let st_rm = Rc::clone(&state);
            let u_rm = udid.clone();
            let parent_rm = parent.clone();
            let ref_rm = Rc::clone(&refresh_ui);
            let dlg_rm = dialog.clone();
            remove_btn.connect_clicked(move |_| {
                dlg_rm.close();
                confirm_remove_backup_folder(
                    &parent_rm,
                    Rc::clone(&st_rm),
                    u_rm.clone(),
                    Rc::clone(&ref_rm),
                );
            });
        }

        let st_pick = Rc::clone(&state);
        let u_pick = udid.clone();
        let parent_clone = parent.clone();
        let row_clone = folder_row.clone();
        choose_btn.connect_clicked(move |_| {
            let file_dialog = gtk4::FileDialog::builder()
                .title("Select Dedicated Backup Folder")
                .build();
            let st_cb = Rc::clone(&st_pick);
            let u_cb = u_pick.clone();
            let row_cb = row_clone.clone();
            file_dialog.select_folder(Some(&parent_clone), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res
                    && let Some(dir) = file.path()
                    && lock_folder(&dir, &u_cb)
                {
                    let mut st = st_cb.borrow_mut();
                    let mut c = st
                        .configs
                        .get(&u_cb)
                        .cloned()
                        .unwrap_or_else(|| DeviceConfig::with_dir(dir.clone()));
                    c.backup_dir = dir.clone();
                    st.configs.insert(u_cb.clone(), c.clone());
                    save_configs(&st.configs);
                    if let Some(s) = st.sessions.get_mut(&u_cb) {
                        s.scan(&c);
                    }
                    row_cb.set_subtitle(&dir.to_string_lossy());
                }
            });
        });

        let rules_group = adw::PreferencesGroup::builder()
            .title("Sync & Media Rules")
            .build();
        let sw_auto = adw::SwitchRow::builder()
            .title("Auto-Backup on USB Connect")
            .active(cfg.auto_backup)
            .build();
        let sw_vid = adw::SwitchRow::builder()
            .title("Include Videos (.MOV / .MP4)")
            .active(cfg.include_videos)
            .build();
        let sw_aae = adw::SwitchRow::builder()
            .title("Include .AAE Edit Sidecars")
            .active(cfg.include_aae)
            .build();
        let sw_prune = adw::SwitchRow::builder()
            .title("Auto-Prune Orphan .AAE Files")
            .active(cfg.prune_orphan_aae)
            .build();
        let sw_date = adw::SwitchRow::builder()
            .title("Prefix Filenames with Date (YYYY-MM-DD_)")
            .active(cfg.date_prefix)
            .build();
        let sw_month = adw::SwitchRow::builder()
            .title("Organize New Backups by Month (YYYY/MM/)")
            .active(cfg.organize_by_month)
            .build();

        for (sw, field) in [
            (&sw_auto, "auto"),
            (&sw_vid, "vid"),
            (&sw_aae, "aae"),
            (&sw_prune, "prune"),
            (&sw_date, "date"),
            (&sw_month, "month"),
        ] {
            let st_sw = Rc::clone(&state);
            let u_sw = udid.clone();
            let field = field.to_string();
            sw.connect_active_notify(move |row| {
                let val = row.is_active();
                let mut st = st_sw.borrow_mut();
                if let Some(c) = st.configs.get_mut(&u_sw) {
                    match field.as_str() {
                        "auto" => c.auto_backup = val,
                        "vid" => c.include_videos = val,
                        "aae" => c.include_aae = val,
                        "prune" => c.prune_orphan_aae = val,
                        "date" => c.date_prefix = val,
                        "month" => c.organize_by_month = val,
                        _ => {}
                    }
                    let snap = c.clone();
                    save_configs(&st.configs);
                    if (field == "vid" || field == "aae")
                        && let Some(s) = st.sessions.get_mut(&u_sw)
                    {
                        s.scan(&snap);
                    }
                }
            });
        }

        let migrate_btn = gtk4::Button::with_label("Reorganize");
        {
            let st_m = Rc::clone(&state);
            let u_m = udid.clone();
            migrate_btn.connect_clicked(move |_| {
                let mut st = st_m.borrow_mut();
                if let Some(cfg) = st.configs.get(&u_m).cloned()
                    && let Some(s) = st.sessions.get_mut(&u_m)
                {
                    s.migrate_layout(&cfg);
                }
            });
        }
        let migrate_row = adw::ActionRow::builder()
            .title("Reorganize Existing Files")
            .subtitle("Safely move existing backups on disk to match layout setting")
            .build();
        migrate_row.add_suffix(&migrate_btn);

        rules_group.add(&sw_auto);
        rules_group.add(&sw_vid);
        if !is_android {
            rules_group.add(&sw_aae);
            rules_group.add(&sw_prune);
        }
        rules_group.add(&sw_date);
        rules_group.add(&sw_month);
        rules_group.add(&migrate_row);

        devices_page.add(&dest_group);
        devices_page.add(&rules_group);
    }

    let general_page = adw::PreferencesPage::builder()
        .title("General")
        .icon_name("emblem-system-symbolic")
        .build();
    let conn_group = adw::PreferencesGroup::builder()
        .title("Connectivity")
        .build();
    let sw_wifi = adw::SwitchRow::builder()
        .title("Allow Wi-Fi Sync (Experimental)")
        .subtitle("Discovers paired iOS devices on your local Wi-Fi network")
        .active(state.borrow().allow_wifi)
        .build();
    {
        let st_w = Rc::clone(&state);
        sw_wifi.connect_active_notify(move |row| {
            st_w.borrow_mut().allow_wifi = row.is_active();
        });
    }
    conn_group.add(&sw_wifi);
    general_page.add(&conn_group);

    let ai_page = adw::PreferencesPage::builder()
        .title("AI")
        .icon_name("system-search-symbolic")
        .build();
    let ai_group = adw::PreferencesGroup::builder()
        .title("On-Device AI Search (Opt-In)")
        .description("100% offline semantic search, face clustering, and video keyframe indexing (~165 MB download). Disable or remove models anytime to reclaim space.")
        .build();
    let sw_ai = adw::SwitchRow::builder()
        .title("Enable On-Device AI Search")
        .active(state.borrow().ai_enabled)
        .build();
    let sw_ai_faces = adw::SwitchRow::builder()
        .title("Detect Faces & People")
        .active(state.borrow().ai_faces_enabled)
        .build();
    let sw_ai_videos = adw::SwitchRow::builder()
        .title("Index Video Keyframes")
        .active(state.borrow().ai_videos_enabled)
        .build();
    let ai_models_row = adw::ActionRow::builder()
        .title("Models & Runtime")
        .subtitle("Checking status...")
        .build();
    let ai_dl_progress = gtk4::ProgressBar::builder()
        .show_text(false)
        .margin_start(12)
        .margin_end(12)
        .margin_top(4)
        .margin_bottom(4)
        .visible(false)
        .build();
    let ai_delete_models_btn = gtk4::Button::builder()
        .label("Delete Models")
        .css_classes(["destructive-action"])
        .valign(gtk4::Align::Center)
        .build();
    let ai_pack_list = gtk4::StringList::new(&["Light / Fast (~128 MB)", "Accurate (~432 MB)", "Ultra (~823 MB)"]);
    let ai_pack_row = adw::ComboRow::builder()
        .title("AI Model Pack")
        .model(&ai_pack_list)
        .selected(match state.borrow().ai_pack_id.as_str() { "ultra" => 2, "accurate" => 1, _ => 0 })
        .build();
    let ai_unused_pack_btn = gtk4::Button::builder()
        .label("Remove Unused Pack")
        .valign(gtk4::Align::Center)
        .visible(false)
        .build();
    ai_models_row.add_suffix(&ai_unused_pack_btn);
    ai_models_row.add_suffix(&ai_delete_models_btn);

    let ai_folder_row = adw::ActionRow::builder()
        .title("Folder AI Index")
        .subtitle("No folder selected")
        .build();
    let ai_index_btn = gtk4::Button::builder()
        .label("Index Photos Now")
        .css_classes(["suggested-action"])
        .valign(gtk4::Align::Center)
        .build();
    let ai_clear_btn = gtk4::Button::builder()
        .label("Remove Index")
        .css_classes(["destructive-action"])
        .valign(gtk4::Align::Center)
        .build();
    ai_folder_row.add_suffix(&ai_index_btn);
    ai_folder_row.add_suffix(&ai_clear_btn);

    let init_pack = state.borrow().ai_pack_id.clone();
    state.borrow_mut().send_ai_cmd(move |udid, backup_dir| WorkerCommand::AiStatus {
        udid,
        backup_dir,
        pack_id: Some(init_pack),
    });

    {
        let st_pk = Rc::clone(&state);
        let ref_pk = Rc::clone(&refresh_ui);
        let dlg_ref = dialog.clone();
        let pack_guard = Rc::new(std::cell::Cell::new(false));
        ai_pack_row.connect_selected_notify(move |row| {
            if pack_guard.get() {
                return;
            }
            let target = match row.selected() { 2 => "ultra", 1 => "accurate", _ => "light" };
            let (curr, need_confirm) = {
                let st = st_pk.borrow();
                let need = st.selected_udid.as_ref().and_then(|u| st.sessions.get(u)).is_some_and(|s| {
                    (s.ai_indexed_count > 0 || s.ai_db_bytes > 0)
                        && st.ai_db_pack_id.as_deref().is_some_and(|p| p != target)
                });
                (st.ai_pack_id.clone(), need)
            };
            if target == curr {
                return;
            }
            if need_confirm {
                let alert = adw::AlertDialog::builder()
                    .heading("Switch AI Model Pack?")
                    .body("Switching AI model pack will clear this folder's existing AI index and face clusters so vectors never mix. You can re-index right after.")
                    .default_response("cancel")
                    .close_response("cancel")
                    .build();
                alert.add_response("cancel", "Cancel");
                alert.add_response("switch", "Clear & Switch");
                alert.set_response_appearance("switch", adw::ResponseAppearance::Destructive);
                let st_c = Rc::clone(&st_pk);
                let ref_c = Rc::clone(&ref_pk);
                let row_c = row.clone();
                let guard_c = Rc::clone(&pack_guard);
                let curr_c = curr.clone();
                let target_s = target.to_string();
                alert.connect_response(None, move |_, resp| {
                    if resp == "switch" {
                        let mut st = st_c.borrow_mut();
                        st.ai_pack_id = target_s.clone();
                        save_ai_pack_id(&target_s);
                        if let Some(u) = st.selected_udid.clone()
                            && let Some(cfg) = st.configs.get(&u).cloned()
                            && !cfg.backup_dir.as_os_str().is_empty()
                            && let Some(s) = st.sessions.get_mut(&u)
                            && let Some(w) = &mut s.worker
                        {
                            w.send(&WorkerCommand::AiClearIndex {
                                udid: u,
                                backup_dir: cfg.backup_dir,
                            });
                        }
                        let ready = if target_s == "accurate" { st.ai_accurate_ready } else { st.ai_light_ready };
                        st.ai_ready = ready;
                        let pid = target_s.clone();
                        if st.ai_enabled && !ready {
                            st.ai_downloading = true;
                            st.ai_download_detail = "Starting download...".into();
                            st.send_ai_cmd(move |udid, backup_dir| WorkerCommand::AiDownloadModels {
                                udid,
                                backup_dir,
                                pack_id: Some(pid),
                            });
                        } else {
                            st.send_ai_cmd(move |udid, backup_dir| WorkerCommand::AiStatus {
                                udid,
                                backup_dir,
                                pack_id: Some(pid),
                            });
                        }
                        drop(st);
                        ref_c();
                    } else {
                        guard_c.set(true);
                        row_c.set_selected(if curr_c == "accurate" { 1 } else { 0 });
                        guard_c.set(false);
                    }
                });
                alert.present(Some(&dlg_ref));
                return;
            }
            {
                let mut st = st_pk.borrow_mut();
                st.ai_pack_id = target.to_string();
                save_ai_pack_id(target);
                let ready = if target == "accurate" { st.ai_accurate_ready } else { st.ai_light_ready };
                st.ai_ready = ready;
                let pid = target.to_string();
                if st.ai_enabled && !ready {
                    st.ai_downloading = true;
                    st.ai_download_detail = "Starting download...".into();
                    st.send_ai_cmd(move |udid, backup_dir| WorkerCommand::AiDownloadModels {
                        udid,
                        backup_dir,
                        pack_id: Some(pid),
                    });
                } else {
                    st.send_ai_cmd(move |udid, backup_dir| WorkerCommand::AiStatus {
                        udid,
                        backup_dir,
                        pack_id: Some(pid),
                    });
                }
            }
            ref_pk();
        });
    }
    {
        let st_un = Rc::clone(&state);
        ai_unused_pack_btn.connect_clicked(move |_| {
            let mut st = st_un.borrow_mut();
            let other = if st.ai_pack_id == "accurate" { "light" } else { "accurate" }.to_string();
            st.send_ai_cmd(move |udid, backup_dir| WorkerCommand::AiDeleteModels {
                udid,
                backup_dir,
                pack_id: Some(other),
            });
        });
    }

    {
        let st_ai = Rc::clone(&state);
        let ref_ai = Rc::clone(&refresh_ui);
        sw_ai.connect_active_notify(move |row| {
            let val = row.is_active();
            {
                let mut st = st_ai.borrow_mut();
                st.ai_enabled = val;
                save_ai_enabled(val);
                if val {
                    st.ai_prompt_dismissed = false;
                    save_ai_dismissed(false);
                    if !st.ai_ready {
                        st.ai_downloading = true;
                        st.ai_download_detail = "Starting download...".into();
                        let pid = st.ai_pack_id.clone();
                        st.send_ai_cmd(move |udid, backup_dir| WorkerCommand::AiDownloadModels {
                            udid,
                            backup_dir,
                            pack_id: Some(pid),
                        });
                    }
                } else {
                    for (u, s) in st.sessions.iter_mut() {
                        s.ai_indexing = false;
                        s.ai_search_query.clear();
                        s.ai_search_scores.clear();
                        s.ai_search_timestamps.clear();
                        if let Some(w) = &mut s.worker {
                            w.send(&WorkerCommand::AiPauseIndex { udid: u.clone() });
                        }
                    }
                }
            }
            ref_ai();
        });
    }
    {
        let st_f = Rc::clone(&state);
        let ref_f = Rc::clone(&refresh_ui);
        sw_ai_faces.connect_active_notify(move |row| {
            let val = row.is_active();
            {
                let mut st = st_f.borrow_mut();
                st.ai_faces_enabled = val;
                save_bool_pref("ai_faces_enabled", val);
            }
            ref_f();
        });
    }
    {
        let st_v = Rc::clone(&state);
        let ref_v = Rc::clone(&refresh_ui);
        sw_ai_videos.connect_active_notify(move |row| {
            let val = row.is_active();
            {
                let mut st = st_v.borrow_mut();
                st.ai_videos_enabled = val;
                save_bool_pref("ai_videos_enabled", val);
            }
            ref_v();
        });
    }
    {
        let st_del = Rc::clone(&state);
        let sw_ref = sw_ai.clone();
        let ref_del = Rc::clone(&refresh_ui);
        ai_delete_models_btn.connect_clicked(move |_| {
            {
                let mut st = st_del.borrow_mut();
                st.ai_enabled = false;
                st.ai_prompt_dismissed = true;
                save_ai_enabled(false);
                save_ai_dismissed(true);
                st.ai_ready = false;
                st.ai_models_bytes = 0;
                st.ai_downloading = false;
                st.ai_download_fraction = 0.0;
                st.ai_download_detail.clear();
                for s in st.sessions.values_mut() {
                    s.ai_indexing = false;
                    s.ai_search_query.clear();
                    s.ai_search_scores.clear();
                    s.ai_search_timestamps.clear();
                    s.selected_person_cluster_id = None;
                    s.person_filter_paths.clear();
                }
                st.send_ai_cmd(|udid, backup_dir| WorkerCommand::AiDeleteModels {
                    udid,
                    backup_dir,
                    pack_id: None,
                });
            }
            sw_ref.set_active(false);
            ref_del();
        });
    }
    {
        let st_idx = Rc::clone(&state);
        ai_index_btn.connect_clicked(move |_| {
            let mut st = st_idx.borrow_mut();
            let faces = st.ai_faces_enabled;
            let videos = st.ai_videos_enabled;
            let Some(u) = st.selected_udid.clone() else { return; };
            let Some(cfg) = st.configs.get(&u).cloned() else { return; };
            if cfg.backup_dir.as_os_str().is_empty() {
                return;
            }
            let pid = st.ai_pack_id.clone();
            if let Some(s) = st.sessions.get_mut(&u) {
                if s.ai_indexing {
                    s.ai_indexing = false;
                    if let Some(w) = &mut s.worker {
                        w.send(&WorkerCommand::AiPauseIndex { udid: u });
                    }
                } else {
                    s.ai_indexing = true;
                    if let Some(w) = &mut s.worker {
                        w.send(&WorkerCommand::AiStartIndex {
                            udid: u,
                            backup_dir: cfg.backup_dir,
                            index_faces: faces,
                            index_videos: videos,
                            pack_id: Some(pid),
                        });
                    }
                }
            }
        });
    }
    {
        let st_cl = Rc::clone(&state);
        let ref_cl = Rc::clone(&refresh_ui);
        ai_clear_btn.connect_clicked(move |_| {
            {
                let mut st = st_cl.borrow_mut();
                if let Some(u) = st.selected_udid.clone()
                    && let Some(cfg) = st.configs.get(&u).cloned()
                    && !cfg.backup_dir.as_os_str().is_empty()
                    && let Some(s) = st.sessions.get_mut(&u)
                {
                    s.ai_indexed_count = 0;
                    s.ai_video_indexed_count = 0;
                    s.ai_people_count = 0;
                    s.ai_people.clear();
                    s.selected_person_cluster_id = None;
                    s.person_filter_paths.clear();
                    s.ai_db_bytes = 0;
                    s.ai_search_query.clear();
                    s.ai_search_scores.clear();
                    s.ai_search_timestamps.clear();
                    if let Some(w) = &mut s.worker {
                        w.send(&WorkerCommand::AiClearIndex {
                            udid: u,
                            backup_dir: cfg.backup_dir,
                        });
                    }
                }
            }
            ref_cl();
        });
    }

    ai_group.add(&sw_ai);
    ai_group.add(&ai_pack_row);
    ai_group.add(&sw_ai_faces);
    ai_group.add(&sw_ai_videos);
    ai_group.add(&ai_models_row);
    ai_group.add(&ai_dl_progress);
    ai_group.add(&ai_folder_row);
    ai_page.add(&ai_group);

    let dialog_alive = Rc::new(std::cell::Cell::new(true));
    {
        let alive_c = Rc::clone(&dialog_alive);
        dialog.connect_closed(move |_| alive_c.set(false));
    }
    {
        let st_poll = Rc::clone(&state);
        let m_row = ai_models_row.clone();
        let dl_prog = ai_dl_progress.clone();
        let f_row = ai_folder_row.clone();
        let unused_btn = ai_unused_pack_btn.clone();
        let del_btn = ai_delete_models_btn.clone();
        let idx_btn = ai_index_btn.clone();
        let clr_btn = ai_clear_btn.clone();
        let alive_p = Rc::clone(&dialog_alive);
        glib::timeout_add_local(Duration::from_millis(250), move || {
            if !alive_p.get() {
                return glib::ControlFlow::Break;
            }
            let st = st_poll.borrow();
            let mb = st.ai_models_bytes as f64 / (1024.0 * 1024.0);
            if st.ai_downloading {
                m_row.set_subtitle(&st.ai_download_detail);
                dl_prog.set_visible(true);
                dl_prog.set_fraction(st.ai_download_fraction.clamp(0.0, 1.0));
            } else {
                dl_prog.set_visible(false);
                if st.ai_ready {
                    let label = if st.ai_pack_id == "accurate" { "Accurate" } else { "Light / Fast" };
                    m_row.set_subtitle(&format!("{label} ready ({mb:.1} MB total)"));
                } else {
                    m_row.set_subtitle("Not downloaded");
                }
            }
            let unused_is_acc = st.ai_pack_id != "accurate";
            let unused_bytes = if unused_is_acc { st.ai_accurate_bytes } else { st.ai_light_bytes };
            if unused_bytes > 0 {
                let u_mb = unused_bytes as f64 / (1024.0 * 1024.0);
                let u_name = if unused_is_acc { "Accurate" } else { "Light / Fast" };
                unused_btn.set_label(&format!("Remove {u_name} ({u_mb:.0} MB)"));
                unused_btn.set_visible(true);
            } else {
                unused_btn.set_visible(false);
            }
            del_btn.set_sensitive(st.ai_ready || st.ai_models_bytes > 0);

            if let Some(u) = st.selected_udid.as_ref()
                && let Some(cfg) = st.configs.get(u)
                && !cfg.backup_dir.as_os_str().is_empty()
                && let Some(s) = st.sessions.get(u)
            {
                let db_mb = s.ai_db_bytes as f64 / (1024.0 * 1024.0);
                let db_info = if s.ai_db_bytes > 0 {
                    format!(" ({db_mb:.1} MB index)")
                } else {
                    String::new()
                };
                f_row.set_subtitle(&format!(
                    "{} / {} photos • {} / {} videos • {} people{}",
                    s.ai_indexed_count,
                    s.ai_total_count,
                    s.ai_video_indexed_count,
                    s.ai_video_total_count,
                    s.ai_people_count,
                    db_info
                ));
                idx_btn.set_sensitive(st.ai_enabled && st.ai_ready);
                idx_btn.set_label(if s.ai_indexing { "Pause Indexing" } else { "Index Photos Now" });
                clr_btn.set_sensitive(
                    s.ai_db_bytes > 0 || s.ai_indexed_count > 0 || s.ai_video_indexed_count > 0,
                );
            } else {
                f_row.set_subtitle("Select or add a locked backup folder first");
                idx_btn.set_sensitive(false);
                clr_btn.set_sensitive(false);
            }
            glib::ControlFlow::Continue
        });
    }
    let safety_group = adw::PreferencesGroup::builder()
        .title("Safety & Deduplication")
        .build();
    safety_group.add(
        &adw::ActionRow::builder()
            .title("iPhone: Keep Originals")
            .subtitle("On iPhone: Settings → Photos → Transfer to Mac or PC → Keep Originals (disables conversion)")
            .build(),
    );
    safety_group.add(
        &adw::ActionRow::builder()
            .title("Android: File Transfer / MTP")
            .subtitle("Plug in via USB and choose File Transfer / MTP. Scans DCIM, Pictures, Movies, and Download without USB Debugging.")
            .build(),
    );
    safety_group.add(
        &adw::ActionRow::builder()
            .title("Folder Lock")
            .subtitle("1 Device = 1 Folder (.uphotobackup/udid)")
            .build(),
    );
    safety_group.add(
        &adw::ActionRow::builder()
            .title("Duplicate Handling")
            .subtitle("Automatic (BLAKE3)")
            .build(),
    );
    let clear_btn = gtk4::Button::with_label("Clear Cache");
    clear_btn.connect_clicked(|_| {
        if let Some(cache) = dirs::cache_dir() {
            let _ = fs::remove_dir_all(cache.join("iphone-backup/thumbs"));
        }
    });
    let cache_row = adw::ActionRow::builder()
        .title("Thumbnail Cache")
        .subtitle("512 MB (LRU)")
        .build();
    cache_row.add_suffix(&clear_btn);
    safety_group.add(&cache_row);
    general_page.add(&safety_group);

    let about_page = adw::PreferencesPage::builder()
        .title("About")
        .icon_name("help-about-symbolic")
        .build();
    let about_group = adw::PreferencesGroup::new();
    let about_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Vertical)
        .spacing(10)
        .halign(gtk4::Align::Center)
        .margin_top(16)
        .margin_bottom(16)
        .build();
    let app_icon = if let Ok(tex) = gtk4::gdk::Texture::from_bytes(&glib::Bytes::from_static(include_bytes!(
        "../../../assets/icon.svg"
    ))) {
        gtk4::Image::builder()
            .paintable(&tex)
            .pixel_size(84)
            .build()
    } else {
        gtk4::Image::builder()
            .icon_name("universal-photobackup-gnome")
            .pixel_size(84)
            .build()
    };
    about_box.append(&app_icon);
    about_box.append(
        &gtk4::Label::builder()
            .label("Universal PhotoBackup")
            .css_classes(["title-2"])
            .build(),
    );
    about_box.append(
        &gtk4::Label::builder()
            .label(format!("Version {}", backup_core::APP_VERSION))
            .css_classes(["caption", "dim-label"])
            .build(),
    );
    about_box.append(
        &gtk4::Label::builder()
            .label("Fast, memory-safe incremental raw photo & video backup powered by Rust, idevice AFC, and BLAKE3.")
            .wrap(true)
            .justify(gtk4::Justification::Center)
            .max_width_chars(44)
            .css_classes(["dim-label"])
            .build(),
    );

    let upd_btn_box = gtk4::Box::builder()
        .orientation(gtk4::Orientation::Horizontal)
        .spacing(8)
        .halign(gtk4::Align::Center)
        .build();
    let upd_check_btn = gtk4::Button::builder().label("Check for Updates").build();
    let upd_install_btn = gtk4::Button::builder()
        .label("Update & Relaunch")
        .css_classes(["suggested-action"])
        .visible(false)
        .build();
    upd_btn_box.append(&upd_check_btn);
    upd_btn_box.append(&upd_install_btn);
    let upd_progress = gtk4::ProgressBar::builder()
        .width_request(280)
        .visible(false)
        .build();
    let upd_status_lbl = gtk4::Label::builder()
        .wrap(true)
        .justify(gtk4::Justification::Center)
        .max_width_chars(48)
        .css_classes(["caption", "dim-label"])
        .build();
    let upd_notes_lbl = gtk4::Label::builder()
        .wrap(true)
        .halign(gtk4::Align::Start)
        .max_width_chars(52)
        .css_classes(["caption", "dim-label"])
        .visible(false)
        .build();
    about_box.append(&upd_btn_box);
    about_box.append(&upd_progress);
    about_box.append(&upd_status_lbl);
    about_box.append(&upd_notes_lbl);

    {
        let st_u = Rc::clone(&state);
        upd_check_btn.connect_clicked(move |_| {
            let mut st = st_u.borrow_mut();
            st.update_checking = true;
            st.update_status_text = "Checking GitHub Releases...".to_string();
            let exe = std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().into_owned());
            if st.ai_control_worker.is_none() {
                st.ai_control_worker = WorkerHandle::spawn().ok();
            }
            if let Some(w) = &mut st.ai_control_worker {
                w.send(&WorkerCommand::CheckUpdate {
                    current_version: backup_core::APP_VERSION.to_string(),
                    flavor: "gnome".to_string(),
                    current_exe: exe,
                });
            }
        });
    }
    {
        let st_u = Rc::clone(&state);
        upd_install_btn.connect_clicked(move |_| {
            let mut st = st_u.borrow_mut();
            if st.update_asset_url.is_empty() || st.update_asset_name.is_empty() {
                return;
            }
            st.update_downloading = true;
            st.update_progress = 0.0;
            st.update_status_text = "Starting update download...".to_string();
            let url = st.update_asset_url.clone();
            let name = st.update_asset_name.clone();
            let pkg = st.update_package_type.clone();
            let exe = std::env::current_exe()
                .ok()
                .map(|p| p.to_string_lossy().into_owned());
            if st.ai_control_worker.is_none() {
                st.ai_control_worker = WorkerHandle::spawn().ok();
            }
            if let Some(w) = &mut st.ai_control_worker {
                w.send(&WorkerCommand::InstallUpdate {
                    asset_url: url,
                    asset_name: name,
                    package_type: pkg,
                    current_exe: exe,
                });
            }
        });
    }
    {
        let st_u = Rc::clone(&state);
        let alive = Rc::clone(&dialog_alive);
        let upd_check_btn = upd_check_btn.clone();
        let upd_install_btn = upd_install_btn.clone();
        let upd_progress = upd_progress.clone();
        let upd_status_lbl = upd_status_lbl.clone();
        let upd_notes_lbl = upd_notes_lbl.clone();
        glib::timeout_add_local(Duration::from_millis(180), move || {
            if !alive.get() {
                return glib::ControlFlow::Break;
            }
            let st = st_u.borrow();
            upd_check_btn.set_sensitive(!st.update_checking && !st.update_downloading);
            upd_check_btn.set_label(if st.update_checking { "Checking..." } else { "Check for Updates" });
            let can_install = st.update_available && !st.update_asset_url.is_empty() && !st.update_downloading;
            upd_install_btn.set_visible(can_install);
            if can_install {
                upd_install_btn.set_label(&format!("Update to v{}", st.update_latest_version));
            }
            upd_progress.set_visible(st.update_downloading);
            upd_progress.set_fraction(st.update_progress);
            upd_status_lbl.set_text(&st.update_status_text);
            let show_notes = st.update_available && !st.update_release_notes.is_empty();
            upd_notes_lbl.set_visible(show_notes);
            if show_notes {
                upd_notes_lbl.set_text(&st.update_release_notes);
            }
            glib::ControlFlow::Continue
        });
    }
    about_group.add(&about_box);
    about_page.add(&about_group);

    dialog.add(&devices_page);
    dialog.add(&general_page);
    dialog.add(&ai_page);
    dialog.add(&about_page);
    dialog.present(Some(parent));
}

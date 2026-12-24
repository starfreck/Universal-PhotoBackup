use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use backup_core::ipc::{WorkerCommand, WorkerEvent};
use serde::{Deserialize, Serialize};

use crate::theme::ThemeOverride;

/// Global UI preferences persisted in OS app-data (`prefs.json`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AppPrefs {
    #[serde(default)]
    pub theme_override: ThemeOverride,
    #[serde(default)]
    pub compact_density: bool,
    #[serde(default)]
    pub hide_window_controls: bool,
}

pub fn load_app_prefs() -> AppPrefs {
    let path = app_data_dir().join("prefs.json");
    let Ok(text) = fs::read_to_string(path) else {
        return AppPrefs::default();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn save_app_prefs(prefs: &AppPrefs) {
    let dir = app_data_dir();
    let _ = fs::create_dir_all(&dir);
    if let Ok(json) = serde_json::to_string_pretty(prefs) {
        let _ = fs::write(dir.join("prefs.json"), json);
    }
}

fn app_data_dir() -> PathBuf {
    let base = dirs::data_local_dir().unwrap_or_else(std::env::temp_dir);
    base.join("iphone-backup")
}

fn default_true() -> bool {
    true
}

/// Per-iPhone persisted settings in OS app-data (`devices.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceConfig {
    pub backup_dir: PathBuf,
    #[serde(default)]
    pub auto_backup: bool,
    #[serde(default = "default_true")]
    pub include_videos: bool,
    #[serde(default)]
    pub include_aae: bool,
    #[serde(default = "default_true")]
    pub prune_orphan_aae: bool,
}

impl DeviceConfig {
    pub fn with_dir(backup_dir: PathBuf) -> Self {
        Self {
            backup_dir,
            auto_backup: false,
            include_videos: true,
            include_aae: false,
            prune_orphan_aae: true,
        }
    }
}

/// Persisted mapping from iPhone UDID to its locked folder & settings.
pub fn load_device_configs() -> HashMap<String, DeviceConfig> {
    let path = registry_path();
    let Ok(text) = fs::read_to_string(path) else {
        return HashMap::new();
    };
    if let Ok(configs) = serde_json::from_str::<HashMap<String, DeviceConfig>>(&text) {
        return configs;
    }
    // Backward-compatible migration from older `udid -> PathBuf` format.
    if let Ok(legacy) = serde_json::from_str::<HashMap<String, PathBuf>>(&text) {
        return legacy
            .into_iter()
            .map(|(k, backup_dir)| (k, DeviceConfig::with_dir(backup_dir)))
            .collect();
    }
    HashMap::new()
}

pub fn save_device_configs(map: &HashMap<String, DeviceConfig>) {
    let path = registry_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    if let Ok(json) = serde_json::to_string_pretty(map) {
        let _ = fs::write(path, json);
    }
}

fn registry_path() -> PathBuf {
    app_data_dir().join("devices.json")
}

/// Opens the OS file manager highlighting `file_path` (or its parent folder on Linux).
pub fn reveal_in_file_manager(file_path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("-R").arg(file_path).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let arg = format!("/select,{}", file_path.display());
        let _ = Command::new("explorer").arg(arg).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = file_path.parent().unwrap_or(file_path);
        let _ = Command::new("xdg-open").arg(target).spawn();
    }
}

/// Handle to an isolated `backup-worker` child process for one iPhone.
pub struct WorkerHandle {
    stdin: ChildStdin,
    child: Child,
    pub events: Receiver<WorkerEvent>,
}

impl WorkerHandle {
    /// Spawns `backup-worker` alongside the current executable (or in PATH).
    pub fn spawn(_udid: impl Into<String>) -> std::io::Result<Self> {
        let worker_bin = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(|d| d.join(worker_binary_name())))
            .filter(|p| p.exists())
            .unwrap_or_else(|| PathBuf::from(worker_binary_name()));

        let mut child = Command::new(worker_bin)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;

        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");

        let (tx, rx): (Sender<WorkerEvent>, Receiver<WorkerEvent>) = mpsc::channel();
        thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines().map_while(Result::ok) {
                if let Ok(event) = serde_json::from_str::<WorkerEvent>(&line) {
                    if tx.send(event).is_err() {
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

    /// Sends a command to the worker process over stdin.
    pub fn send(&mut self, cmd: &WorkerCommand) -> std::io::Result<()> {
        let line = serde_json::to_string(cmd)?;
        writeln!(self.stdin, "{line}")?;
        self.stdin.flush()
    }

    /// Returns true if the child worker process is still running.
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        let _ = self.send(&WorkerCommand::Shutdown);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn worker_binary_name() -> &'static str {
    if cfg!(windows) {
        "backup-worker.exe"
    } else {
        "backup-worker"
    }
}

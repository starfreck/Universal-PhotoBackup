use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use backup_core::device::{ConnectedDevice, check_usbmuxd_health, list_connected_devices};
use backup_core::ipc::{FileStatus, MediaItemInfo, WorkerCommand, WorkerEvent};
use backup_core::lock::ensure_folder_lock;
use gpui_kit::component::button::{Button, ButtonGroup, ButtonVariants as _};
use gpui_kit::component::progress::Progress;
use gpui_kit::component::{ActiveTheme as _, Icon, IconName, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    App, Context, InteractiveElement as _, KeyBinding, MouseButton, ParentElement as _, Render,
    Styled as _, Window, actions, div, img, prelude::*, px, uniform_list,
};

use crate::settings::{SettingsCallbacks, SettingsCategory, render_settings_page, shortcut_label};
use crate::supervisor::{
    AppPrefs, DeviceConfig, WorkerHandle, load_app_prefs, load_device_configs,
    reveal_in_file_manager, save_app_prefs, save_device_configs,
};
use crate::theme::apply_override;
use crate::titlebar::render_titlebar;

actions!(iphone_backup, [OpenSettings, CloseOverlay]);

pub fn register_keybindings(cx: &mut App) {
    let settings_key = if cfg!(target_os = "macos") {
        "cmd-,"
    } else {
        "ctrl-,"
    };
    cx.bind_keys([
        KeyBinding::new(settings_key, OpenSettings, None),
        KeyBinding::new("escape", CloseOverlay, None),
    ]);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilterMode {
    All,
    Pending,
    BackedUp,
    Archived,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum WorkspaceView {
    Overview,
    Device(String),
    Settings,
}

struct DeviceSession {
    device: ConnectedDevice,
    worker: Option<WorkerHandle>,
    items: Vec<MediaItemInfo>,
    thumbnails: HashMap<String, PathBuf>,
    requested_thumbs: HashSet<String>,
    filter: FilterMode,
    is_running: bool,
    is_paused: bool,
    selected_index: Option<usize>,
    confirm_delete: bool,
    backup_started_at: Option<Instant>,
    total_pending_bytes: u64,
    completed_bytes: u64,
    current_file_bytes: u64,
    status_line: String,
    progress_line: Option<String>,
    mock_source_dir: Option<PathBuf>,
}

impl DeviceSession {
    fn new(device: ConnectedDevice, mock_source_dir: Option<PathBuf>) -> Self {
        let worker = WorkerHandle::spawn(&device.udid).ok();
        let status_line = if worker.is_some() {
            "Ready — click Scan to load photos".to_string()
        } else {
            "Failed to spawn backup-worker binary".to_string()
        };
        Self {
            device,
            worker,
            items: Vec::new(),
            thumbnails: HashMap::new(),
            requested_thumbs: HashSet::new(),
            filter: FilterMode::All,
            is_running: false,
            is_paused: false,
            selected_index: None,
            confirm_delete: false,
            backup_started_at: None,
            total_pending_bytes: 0,
            completed_bytes: 0,
            current_file_bytes: 0,
            status_line,
            progress_line: None,
            mock_source_dir,
        }
    }
}

/// Main 2-pane desktop shell (Titlebar + collapsible Sidebar + Main Workspace + Inspector).
pub struct AppShell {
    prefs: AppPrefs,
    devices: Arc<Mutex<Vec<ConnectedDevice>>>,
    usbmuxd_error: Arc<Mutex<Option<String>>>,
    configs: HashMap<String, DeviceConfig>,
    sessions: HashMap<String, DeviceSession>,
    active_view: WorkspaceView,
    previous_view: WorkspaceView,
    settings_category: SettingsCategory,
    sidebar_open: bool,
    demo_mode: bool,
    status_banner: Option<String>,
}

impl AppShell {
    pub fn new(demo_mode: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let prefs = load_app_prefs();
        let mut configs = load_device_configs();
        let devices = Arc::new(Mutex::new(Vec::new()));
        let usbmuxd_error = Arc::new(Mutex::new(None));
        let mut sessions = HashMap::new();
        let mut initial_view = WorkspaceView::Overview;

        // Observe live OS Light/Dark changes when ThemeOverride::System is active.
        cx.observe_window_appearance(window, |this, window, cx| {
            apply_override(this.prefs.theme_override, Some(window.appearance()), cx);
            cx.notify();
        })
        .detach();

        if demo_mode {
            let (demo_devs, demo_configs, demo_src) = setup_demo_data();
            if let Ok(mut guard) = devices.lock() {
                *guard = demo_devs.clone();
            }
            configs.extend(demo_configs);
            if let Some(first) = demo_devs.first() {
                let mut sess = DeviceSession::new(first.clone(), Some(demo_src));
                if let Some(cfg) = configs.get(&first.udid) {
                    send_scan(&mut sess, cfg);
                }
                initial_view = WorkspaceView::Device(first.udid.clone());
                sessions.insert(first.udid.clone(), sess);
            }
        } else {
            let devices_bg = Arc::clone(&devices);
            let mux_err_bg = Arc::clone(&usbmuxd_error);
            std::thread::spawn(move || {
                let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
                loop {
                    let health = rt.block_on(check_usbmuxd_health()).err();
                    if let Ok(mut err_guard) = mux_err_bg.lock() {
                        *err_guard = health.clone();
                    }
                    if health.is_none() {
                        if let Ok(list) = rt.block_on(list_connected_devices()) {
                            if let Ok(mut guard) = devices_bg.lock() {
                                *guard = list;
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
        }

        // Poll worker IPC events and USB device list smoothly without blocking UI.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                if this
                    .update(cx, |shell, cx| {
                        shell.tick(cx);
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();

        Self {
            prefs,
            devices,
            usbmuxd_error,
            configs,
            sessions,
            active_view: initial_view,
            previous_view: WorkspaceView::Overview,
            settings_category: SettingsCategory::General,
            sidebar_open: true,
            demo_mode,
            status_banner: None,
        }
    }

    fn tick(&mut self, cx: &mut Context<Self>) {
        let mut changed = false;

        // Ensure sessions exist for newly attached devices and trigger auto-backup if enabled.
        let connected = self.devices.lock().map(|g| g.clone()).unwrap_or_default();
        for dev in connected {
            if !self.sessions.contains_key(&dev.udid) {
                let mut sess = DeviceSession::new(dev.clone(), None);
                if let Some(cfg) = self.configs.get(&dev.udid) {
                    send_scan(&mut sess, cfg);
                    if cfg.auto_backup && !self.demo_mode {
                        send_backup(&mut sess, cfg);
                    }
                }
                self.sessions.insert(dev.udid, sess);
                changed = true;
            }
        }

        // Drain worker IPC events and auto-respawn crashed workers.
        let udids: Vec<String> = self.sessions.keys().cloned().collect();
        for udid in udids {
            let cfg_opt = self.configs.get(&udid).cloned();
            let Some(sess) = self.sessions.get_mut(&udid) else {
                continue;
            };

            let needs_respawn = sess.worker.as_mut().map(|w| !w.is_alive()).unwrap_or(true);
            if needs_respawn {
                if let Ok(new_worker) = WorkerHandle::spawn(&udid) {
                    sess.worker = Some(new_worker);
                    if let Some(cfg) = &cfg_opt {
                        if sess.is_running && !sess.is_paused {
                            send_backup(sess, cfg);
                        } else {
                            send_scan(sess, cfg);
                        }
                    }
                    changed = true;
                    continue;
                }
            }

            let mut drained = Vec::new();
            if let Some(worker) = &sess.worker {
                while let Ok(ev) = worker.events.try_recv() {
                    drained.push(ev);
                }
            }
            if drained.is_empty() {
                continue;
            }

            changed = true;
            for ev in drained {
                match ev {
                    WorkerEvent::Ready { .. } => {}
                    WorkerEvent::ScanComplete {
                        total_files,
                        pending_files,
                        backed_up_files,
                        archived_files,
                        total_pending_bytes,
                        items,
                        ..
                    } => {
                        sess.total_pending_bytes = total_pending_bytes;
                        sess.items = items;
                        sess.requested_thumbs.clear();
                        sess.selected_index = None;
                        sess.status_line = format!(
                            "{total_files} items • {backed_up_files} on phone • {archived_files} on disk only • {pending_files} pending"
                        );
                    }
                    WorkerEvent::FileProgress {
                        dest_name,
                        bytes_written,
                        total_bytes,
                        ..
                    } => {
                        sess.current_file_bytes = bytes_written;
                        let done = sess.completed_bytes + bytes_written;
                        let speed_eta = format_speed_eta(sess, done);
                        sess.progress_line = Some(format!(
                            "Backing up {dest_name} ({:.1} / {:.1} MB){speed_eta}",
                            bytes_written as f64 / 1_048_576.0,
                            total_bytes as f64 / 1_048_576.0,
                        ));
                    }
                    WorkerEvent::FileCompleted {
                        remote_path,
                        dest_name,
                        ..
                    } => {
                        if let Some(item) =
                            sess.items.iter_mut().find(|i| i.remote_path == remote_path)
                        {
                            sess.completed_bytes += item.size;
                            sess.current_file_bytes = 0;
                            item.status = FileStatus::BackedUp;
                            item.dest_name = Some(dest_name);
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
                        ..
                    } => {
                        sess.is_running = false;
                        sess.progress_line = None;
                        sess.status_line = if sess.is_paused {
                            format!("Paused ({copied_count} copied) — click Resume to continue")
                        } else {
                            format!(
                                "Done: {copied_count} copied, {skipped_count} skipped, {failed_count} failed"
                            )
                        };
                    }
                    WorkerEvent::VerifyComplete {
                        verified_count,
                        missing_count,
                        corrupted_count,
                        orphan_aae_removed,
                        ..
                    } => {
                        sess.is_running = false;
                        sess.status_line = format!(
                            "Verified: {verified_count} OK, {missing_count} missing, {corrupted_count} corrupted, {orphan_aae_removed} orphan .AAE removed"
                        );
                        if (missing_count > 0 || corrupted_count > 0 || orphan_aae_removed > 0)
                            && let Some(cfg) = &cfg_opt
                        {
                            send_scan(sess, cfg);
                        }
                    }
                    WorkerEvent::DeletedFromDisk {
                        removed_aae_count, ..
                    } => {
                        sess.selected_index = None;
                        sess.status_line = format!(
                            "Deleted from disk ({removed_aae_count} orphan .AAE removed)"
                        );
                        if let Some(cfg) = &cfg_opt {
                            send_scan(sess, cfg);
                        }
                    }
                    WorkerEvent::ImportComplete {
                        imported_count,
                        deduped_count,
                        failed_count,
                        ..
                    } => {
                        sess.is_running = false;
                        sess.progress_line = None;
                        sess.status_line = format!(
                            "Imported {imported_count} files ({deduped_count} duplicates skipped, {failed_count} failed)"
                        );
                        if let Some(cfg) = &cfg_opt {
                            send_scan(sess, cfg);
                        }
                    }
                    WorkerEvent::Error { message, .. } => {
                        sess.is_running = false;
                        sess.status_line = format!("Error: {message}");
                    }
                }
            }
        }

        if changed {
            cx.notify();
        }
    }

    fn toggle_settings(&mut self, cx: &mut Context<Self>) {
        if self.active_view == WorkspaceView::Settings {
            self.active_view = self.previous_view.clone();
        } else {
            self.previous_view = self.active_view.clone();
            self.active_view = WorkspaceView::Settings;
        }
        cx.notify();
    }

    fn handle_escape(&mut self, cx: &mut Context<Self>) {
        if self.active_view == WorkspaceView::Settings {
            self.active_view = self.previous_view.clone();
            cx.notify();
            return;
        }
        if let WorkspaceView::Device(udid) = &self.active_view
            && let Some(sess) = self.sessions.get_mut(udid)
            && sess.selected_index.is_some()
        {
            sess.selected_index = None;
            cx.notify();
        }
    }

    fn pick_folder_for(&mut self, udid: &str, cx: &mut Context<Self>) {
        let Some(folder) = rfd::FileDialog::new()
            .set_title("Select Dedicated Backup Folder for iPhone")
            .pick_folder()
        else {
            return;
        };

        if let Some((other_udid, _)) = self
            .configs
            .iter()
            .find(|(u, c)| *u != udid && c.backup_dir == folder)
        {
            self.status_banner = Some(format!(
                "Folder already locked to another iPhone ({other_udid})."
            ));
            cx.notify();
            return;
        }

        if let Err(err) = ensure_folder_lock(&folder, udid) {
            self.status_banner = Some(err.to_string());
            cx.notify();
            return;
        }

        let mut cfg = self
            .configs
            .get(udid)
            .cloned()
            .unwrap_or_else(|| DeviceConfig::with_dir(folder.clone()));
        cfg.backup_dir = folder;
        self.configs.insert(udid.to_string(), cfg.clone());
        save_device_configs(&self.configs);
        self.status_banner = None;

        if let Some(sess) = self.sessions.get_mut(udid) {
            send_scan(sess, &cfg);
        }
        cx.notify();
    }

    fn update_device_cfg(
        &mut self,
        udid: &str,
        rescan: bool,
        mutate: impl FnOnce(&mut DeviceConfig),
        cx: &mut Context<Self>,
    ) {
        if let Some(cfg) = self.configs.get_mut(udid) {
            mutate(cfg);
            let snapshot = cfg.clone();
            save_device_configs(&self.configs);
            if rescan && let Some(sess) = self.sessions.get_mut(udid) {
                send_scan(sess, &snapshot);
            }
            cx.notify();
        } else {
            self.status_banner = Some("Choose a backup folder first.".into());
            cx.notify();
        }
    }

    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let connected = self.devices.lock().map(|g| g.clone()).unwrap_or_default();

        let mut nav = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(16.0))
            .p(px(12.0));

        // LIBRARY section
        let overview_active = self.active_view == WorkspaceView::Overview;
        let overview_btn = Button::new("nav-overview")
            .compact()
            .icon(IconName::Folder)
            .label("Overview")
            .on_click(cx.listener(|this, _, _, cx| {
                this.active_view = WorkspaceView::Overview;
                cx.notify();
            }));
        let overview_btn = if overview_active {
            overview_btn.secondary()
        } else {
            overview_btn.ghost()
        };

        nav = nav.child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .px(px(8.0))
                        .text_xs()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .text_color(theme.muted_foreground)
                        .child("LIBRARY"),
                )
                .child(overview_btn),
        );

        // DEVICES section (max 5-7 items)
        let mut dev_section = div().flex().flex_col().gap(px(4.0)).child(
            div()
                .px(px(8.0))
                .text_xs()
                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                .text_color(theme.muted_foreground)
                .child("DEVICES"),
        );

        if connected.is_empty() {
            dev_section = dev_section.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child("No iPhones connected"),
            );
        } else {
            for dev in connected.into_iter().take(6) {
                let udid = dev.udid.clone();
                let is_active = self.active_view == WorkspaceView::Device(udid.clone());
                let btn = Button::new(("nav-dev", dev.device_id))
                    .compact()
                    .icon(IconName::HardDrive)
                    .label(dev.name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_view = WorkspaceView::Device(udid.clone());
                        cx.notify();
                    }));
                let btn = if is_active {
                    btn.secondary()
                } else {
                    btn.ghost()
                };
                dev_section = dev_section.child(btn);
            }
        }
        nav = nav.child(dev_section);

        // Pinned Footer: Settings + shortcut hint
        let settings_active = self.active_view == WorkspaceView::Settings;
        let settings_btn = Button::new("nav-settings")
            .compact()
            .icon(IconName::Settings)
            .label(format!("Settings  {}", shortcut_label("⌘,", "Ctrl+,")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.toggle_settings(cx);
            }));
        let settings_btn = if settings_active {
            settings_btn.secondary()
        } else {
            settings_btn.ghost()
        };

        div()
            .flex()
            .flex_col()
            .w(px(224.0))
            .flex_shrink_0()
            .h_full()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .child(nav)
            .child(
                div()
                    .p(px(12.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .child(settings_btn),
            )
    }

    fn render_overview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let connected = self.devices.lock().map(|g| g.clone()).unwrap_or_default();
        let mux_err = self.usbmuxd_error.lock().ok().and_then(|g| g.clone());

        let mut body = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .p(px(24.0))
            .gap(px(16.0));

        if let Some(err) = mux_err {
            body = body.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(theme.warning)
                    .text_xs()
                    .text_color(theme.foreground)
                    .child(format!(
                        "USB daemon unavailable ({err}). On Windows install Apple Devices/iTunes; on Linux start `usbmuxd`."
                    )),
            );
        }

        if connected.is_empty() {
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .items_center()
                    .justify_center()
                    .gap(px(12.0))
                    .child(Icon::new(IconName::HardDrive).size(px(32.0)))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("No iPhones Detected"),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("Plug in one or more iPhones via USB and tap Trust on each device."),
                    )
                    .child(
                        Button::new("empty-settings")
                            .primary()
                            .small()
                            .icon(IconName::Settings)
                            .label("Open Settings")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_settings(cx))),
                    ),
            );
        } else {
            let mut list = div()
                .flex()
                .flex_col()
                .max_w(px(720.0))
                .rounded(px(6.0))
                .border_1()
                .border_color(theme.border)
                .bg(theme.secondary);

            let count = connected.len();
            for (idx, dev) in connected.into_iter().enumerate() {
                let udid = dev.udid.clone();
                let folder_label = self
                    .configs
                    .get(&udid)
                    .map(|c| c.backup_dir.display().to_string())
                    .unwrap_or_else(|| "No folder locked — configure in Settings".to_string());
                let sess_summary = self
                    .sessions
                    .get(&udid)
                    .filter(|s| !s.items.is_empty())
                    .map(|s| s.status_line.clone());

                let u_open = udid.clone();
                list = list.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(16.0))
                        .px(px(16.0))
                        .py(px(12.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .text_sm()
                                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                                        .truncate()
                                        .child(dev.name),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme.muted_foreground)
                                        .truncate()
                                        .child(sess_summary.unwrap_or(folder_label)),
                                ),
                        )
                        .child(
                            Button::new(("open-dev", dev.device_id))
                                .compact()
                                .small()
                                .secondary()
                                .label("Open")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.active_view = WorkspaceView::Device(u_open.clone());
                                    cx.notify();
                                })),
                        ),
                );
                if idx + 1 < count {
                    list = list.child(div().h(px(1.0)).w_full().bg(theme.border));
                }
            }
            body = body.child(list);
        }

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .h(px(46.0))
                    .px(px(16.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child("Connected Devices"),
                    )
                    .child(
                        Button::new("overview-settings-btn")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .label("Settings")
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_settings(cx))),
                    ),
            )
            .child(body)
    }

    fn render_device(&mut self, udid: &str, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let cfg_opt = self.configs.get(udid).cloned();

        let Some(cfg) = cfg_opt else {
            let dev_name = self
                .sessions
                .get(udid)
                .map(|s| s.device.name.clone())
                .unwrap_or_else(|| udid.to_string());
            let udid_owned = udid.to_string();
            return div()
                .flex()
                .flex_col()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .child(Icon::new(IconName::Folder).size(px(32.0)))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                        .child(format!("No Backup Folder Locked for {dev_name}")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("Each iPhone requires one dedicated folder locked by its hardware UDID."),
                )
                .child(
                    Button::new("choose-folder-empty")
                        .primary()
                        .small()
                        .icon(IconName::Folder)
                        .label("Choose Backup Folder")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.pick_folder_for(&udid_owned, cx);
                        })),
                )
                .into_any_element();
        };

        let Some(sess) = self.sessions.get(udid) else {
            return div().size_full().into_any_element();
        };

        let dev_name = sess.device.name.clone();
        let status_line = sess.status_line.clone();
        let progress_line = sess.progress_line.clone();
        let is_running = sess.is_running;
        let is_paused = sess.is_paused;
        let current_filter = sess.filter;
        let selected_idx = sess.selected_index;
        let confirm_delete = sess.confirm_delete;
        let progress_pct = if sess.total_pending_bytes > 0 {
            (((sess.completed_bytes + sess.current_file_bytes) as f64
                / sess.total_pending_bytes as f64)
                * 100.0)
                .clamp(0.0, 100.0) as f32
        } else {
            0.0
        };
        let thumbs_snapshot = sess.thumbnails.clone();
        let thumbs_for_insp = thumbs_snapshot.clone();

        let total_count = sess.items.len();
        let pending_count = sess
            .items
            .iter()
            .filter(|i| i.status == FileStatus::Pending)
            .count();
        let backed_up_count = sess
            .items
            .iter()
            .filter(|i| i.status == FileStatus::BackedUp)
            .count();
        let archived_count = sess
            .items
            .iter()
            .filter(|i| i.status == FileStatus::Archived)
            .count();

        let filtered: Vec<MediaItemInfo> = sess
            .items
            .iter()
            .filter(|item| match current_filter {
                FilterMode::All => true,
                FilterMode::Pending => item.status == FileStatus::Pending,
                FilterMode::BackedUp => item.status == FileStatus::BackedUp,
                FilterMode::Archived => item.status == FileStatus::Archived,
            })
            .cloned()
            .collect();

        let viewport_w = f32::from(window.viewport_size().width);
        let sidebar_w = if self.sidebar_open { 224.0 } else { 0.0 };
        let inspector_w = if selected_idx.is_some() { 280.0 } else { 0.0 };
        let avail_w = (viewport_w - sidebar_w - inspector_w - 40.0).max(320.0);
        let gap = if self.prefs.compact_density { 8.0 } else { 12.0 };
        let tile_w = 160.0;
        let cols = ((avail_w) / (tile_w + gap)).floor().max(2.0) as usize;
        let row_count = filtered.len().div_ceil(cols);

        let udid_grid = udid.to_string();
        let backup_dir_grid = cfg.backup_dir.clone();
        let filtered_for_grid = filtered.clone();

        let grid = uniform_list(
            "photo-grid",
            row_count,
            cx.processor(move |this, range: std::ops::Range<usize>, _, cx| {
                let start_idx = range.start * cols;
                let end_idx = (range.end * cols).min(filtered_for_grid.len());
                if start_idx < end_idx
                    && let Some(sess) = this.sessions.get_mut(&udid_grid)
                {
                    let batch: Vec<(String, u64, i64, Option<String>)> =
                        filtered_for_grid[start_idx..end_idx]
                            .iter()
                            .filter(|i| {
                                !sess.thumbnails.contains_key(&i.remote_path)
                                    && sess.requested_thumbs.insert(i.remote_path.clone())
                            })
                            .map(|i| {
                                (
                                    i.remote_path.clone(),
                                    i.size,
                                    i.mtime_secs,
                                    i.dest_name.clone(),
                                )
                            })
                            .collect();
                    if !batch.is_empty()
                        && let Some(worker) = &mut sess.worker
                    {
                        let _ = worker.send(&WorkerCommand::GenerateThumbnails {
                            udid: udid_grid.clone(),
                            backup_dir: Some(backup_dir_grid.clone()),
                            items: batch,
                            mock_source_dir: sess.mock_source_dir.clone(),
                        });
                    }
                }

                let t = cx.theme().clone();
                range
                    .map(|row_idx| {
                        let row_start = row_idx * cols;
                        let row_end = (row_start + cols).min(filtered_for_grid.len());
                        let mut row_el = div().flex().flex_row().gap(px(gap)).pb(px(gap));

                        for (offset, item) in
                            filtered_for_grid[row_start..row_end].iter().enumerate()
                        {
                            let item_idx = row_start + offset;
                            let is_selected = selected_idx == Some(item_idx);
                            let (badge_color, badge_label) = match item.status {
                                FileStatus::BackedUp => (t.success, "Backed Up"),
                                FileStatus::Pending => (t.warning, "Pending"),
                                FileStatus::Archived => (t.muted_foreground, "On Disk Only"),
                                FileStatus::Failed => (t.danger, "Failed"),
                            };

                            let preview = if let Some(thumb) = thumbs_snapshot.get(&item.remote_path)
                            {
                                div()
                                    .w(px(144.0))
                                    .h(px(108.0))
                                    .rounded(px(4.0))
                                    .overflow_hidden()
                                    .child(img(thumb.clone()).w(px(144.0)).h(px(108.0)))
                            } else {
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .w(px(144.0))
                                    .h(px(108.0))
                                    .rounded(px(4.0))
                                    .bg(t.background)
                                    .text_xs()
                                    .text_color(t.muted_foreground)
                                    .child(
                                        item.file_name
                                            .rsplit('.')
                                            .next()
                                            .unwrap_or("RAW")
                                            .to_uppercase(),
                                    )
                            };

                            let udid_click = udid_grid.clone();
                            row_el = row_el.child(
                                div()
                                    .id(("tile", item_idx))
                                    .flex()
                                    .flex_col()
                                    .w(px(tile_w))
                                    .p(px(8.0))
                                    .gap(px(6.0))
                                    .rounded(px(6.0))
                                    .border_1()
                                    .border_color(if is_selected {
                                        t.primary
                                    } else {
                                        t.border
                                    })
                                    .bg(t.secondary)
                                    .cursor_pointer()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = this.sessions.get_mut(&udid_click) {
                                                s.selected_index = Some(item_idx);
                                                s.confirm_delete = false;
                                                cx.notify();
                                            }
                                        }),
                                    )
                                    .child(preview)
                                    .child(div().text_xs().truncate().child(item.file_name.clone()))
                                    .child(
                                        div()
                                            .text_xs()
                                            .font_weight(gpui_kit::FontWeight::MEDIUM)
                                            .text_color(badge_color)
                                            .child(badge_label),
                                    ),
                            );
                        }
                        row_el
                    })
                    .collect()
            }),
        )
        .flex_1();

        let u_import = udid.to_string();
        let u_verify = udid.to_string();
        let u_scan = udid.to_string();
        let u_run = udid.to_string();
        let cfg_import = cfg.clone();
        let cfg_verify = cfg.clone();
        let cfg_scan = cfg.clone();
        let cfg_run = cfg.clone();

        let folder_short = cfg
            .backup_dir
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.to_string())
            .unwrap_or_else(|| cfg.backup_dir.display().to_string());

        // Header: View title + locked folder subtitle on left, max 1 primary accent button on right
        let header = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .h(px(48.0))
            .px(px(16.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                            .child(dev_name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!("Locked folder: {folder_short}")),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        Button::new("btn-import")
                            .ghost()
                            .small()
                            .icon(IconName::FolderOpen)
                            .label("Import")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(src) = rfd::FileDialog::new()
                                    .set_title("Import Existing Manual Backup Folder")
                                    .pick_folder()
                                    && let Some(s) = this.sessions.get_mut(&u_import)
                                {
                                    s.is_running = true;
                                    s.status_line = format!("Importing {}...", src.display());
                                    if let Some(w) = &mut s.worker {
                                        let _ = w.send(&WorkerCommand::ImportFolder {
                                            udid: u_import.clone(),
                                            backup_dir: cfg_import.backup_dir.clone(),
                                            source_dir: src,
                                            include_videos: cfg_import.include_videos,
                                            include_aae: cfg_import.include_aae,
                                        });
                                    }
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("btn-verify")
                            .ghost()
                            .small()
                            .icon(IconName::CircleCheck)
                            .label("Verify")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.sessions.get_mut(&u_verify) {
                                    s.is_running = true;
                                    s.status_line = "Verifying BLAKE3 hashes...".to_string();
                                    if let Some(w) = &mut s.worker {
                                        let _ = w.send(&WorkerCommand::VerifyBackup {
                                            udid: u_verify.clone(),
                                            backup_dir: cfg_verify.backup_dir.clone(),
                                            prune_orphan_aae: cfg_verify.prune_orphan_aae,
                                        });
                                    }
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        Button::new("btn-scan")
                            .ghost()
                            .small()
                            .icon(IconName::RefreshCw)
                            .label("Scan")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.sessions.get_mut(&u_scan) {
                                    send_scan(s, &cfg_scan);
                                    cx.notify();
                                }
                            })),
                    )
                    .child(if is_running {
                        Button::new("btn-pause")
                            .secondary()
                            .small()
                            .icon(IconName::Pause)
                            .label("Pause")
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.sessions.get_mut(&u_run) {
                                    s.is_paused = true;
                                    if let Some(w) = &mut s.worker {
                                        let _ = w.send(&WorkerCommand::Cancel);
                                    }
                                    s.status_line = "Pausing...".to_string();
                                    cx.notify();
                                }
                            }))
                    } else {
                        Button::new("btn-backup")
                            .primary()
                            .small()
                            .icon(IconName::Play)
                            .label(if is_paused { "Resume" } else { "Start Backup" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.sessions.get_mut(&u_run) {
                                    send_backup(s, &cfg_run);
                                    cx.notify();
                                }
                            }))
                    }),
            );

        // Compact 34px filter & status toolbar
        let u_f1 = udid.to_string();
        let u_f2 = udid.to_string();
        let u_f3 = udid.to_string();
        let u_f4 = udid.to_string();

        let toolbar = div()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .h(px(36.0))
            .px(px(16.0))
            .border_b_1()
            .border_color(theme.border)
            .child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .truncate()
                    .child(progress_line.unwrap_or(status_line)),
            )
            .child(
                ButtonGroup::new("filter-group")
                    .compact()
                    .child(filter_btn(
                        "f-all",
                        format!("All ({total_count})"),
                        current_filter == FilterMode::All,
                        cx.listener(move |this, _, _, cx| {
                            set_filter(this, &u_f1, FilterMode::All, cx);
                        }),
                    ))
                    .child(filter_btn(
                        "f-pend",
                        format!("Pending ({pending_count})"),
                        current_filter == FilterMode::Pending,
                        cx.listener(move |this, _, _, cx| {
                            set_filter(this, &u_f2, FilterMode::Pending, cx);
                        }),
                    ))
                    .child(filter_btn(
                        "f-done",
                        format!("Backed Up ({backed_up_count})"),
                        current_filter == FilterMode::BackedUp,
                        cx.listener(move |this, _, _, cx| {
                            set_filter(this, &u_f3, FilterMode::BackedUp, cx);
                        }),
                    ))
                    .child(filter_btn(
                        "f-arch",
                        format!("On Disk Only ({archived_count})"),
                        current_filter == FilterMode::Archived,
                        cx.listener(move |this, _, _, cx| {
                            set_filter(this, &u_f4, FilterMode::Archived, cx);
                        }),
                    )),
            );

        // Right Inspector pane (shown ONLY when a photo is selected)
        let inspector = selected_idx.and_then(|idx| filtered.get(idx)).map(|item| {
            let preview_src = item
                .dest_name
                .as_ref()
                .map(|d| cfg.backup_dir.join(d))
                .filter(|p| p.exists())
                .or_else(|| thumbs_for_insp.get(&item.remote_path).cloned());

            let dest_for_reveal = item
                .dest_name
                .as_ref()
                .map(|d| cfg.backup_dir.join(d))
                .filter(|p| p.exists());

            let delete_target = item
                .dest_name
                .as_ref()
                .filter(|d| cfg.backup_dir.join(d).exists())
                .map(|d| (item.remote_path.clone(), d.clone()));

            let u_close = udid.to_string();
            let u_prev = udid.to_string();
            let u_next = udid.to_string();
            let u_del = udid.to_string();
            let cfg_del = cfg.clone();
            let total = filtered.len();
            let cur_idx = selected_idx.unwrap_or(0);

            div()
                .flex()
                .flex_col()
                .w(px(280.0))
                .flex_shrink_0()
                .h_full()
                .p(px(16.0))
                .gap(px(12.0))
                .bg(theme.sidebar)
                .border_l_1()
                .border_color(theme.border)
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_xs()
                                .font_weight(gpui_kit::FontWeight::SEMIBOLD)
                                .child("Inspector"),
                        )
                        .child(
                            Button::new("insp-close")
                                .ghost()
                                .xsmall()
                                .icon(IconName::Close)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.sessions.get_mut(&u_close) {
                                        s.selected_index = None;
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .child(if let Some(src) = preview_src {
                    div()
                        .w_full()
                        .h(px(180.0))
                        .rounded(px(6.0))
                        .overflow_hidden()
                        .bg(theme.background)
                        .child(img(src).w_full().h(px(180.0)))
                } else {
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w_full()
                        .h(px(180.0))
                        .rounded(px(6.0))
                        .bg(theme.background)
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("No preview available")
                })
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(gpui_kit::FontWeight::MEDIUM)
                                .truncate()
                                .child(item.file_name.clone()),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(format!("{:.2} MB", item.size as f64 / 1_048_576.0)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .gap(px(6.0))
                        .child(
                            Button::new("insp-prev")
                                .secondary()
                                .xsmall()
                                .icon(IconName::ChevronLeft)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if cur_idx > 0
                                        && let Some(s) = this.sessions.get_mut(&u_prev)
                                    {
                                        s.selected_index = Some(cur_idx - 1);
                                        cx.notify();
                                    }
                                })),
                        )
                        .child(
                            Button::new("insp-next")
                                .secondary()
                                .xsmall()
                                .icon(IconName::ChevronRight)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if cur_idx + 1 < total
                                        && let Some(s) = this.sessions.get_mut(&u_next)
                                    {
                                        s.selected_index = Some(cur_idx + 1);
                                        cx.notify();
                                    }
                                })),
                        ),
                )
                .when_some(dest_for_reveal, |el, path| {
                    el.child(
                        Button::new("insp-reveal")
                            .secondary()
                            .small()
                            .icon(IconName::Folder)
                            .label("Reveal in Folder")
                            .on_click(move |_, _, _| reveal_in_file_manager(&path)),
                    )
                })
                .when_some(delete_target, |el, (rp, dn)| {
                    if confirm_delete {
                        let u_cancel = u_del.clone();
                        el.child(
                            div()
                                .flex()
                                .flex_row()
                                .gap(px(6.0))
                                .child(
                                    Button::new("insp-confirm-del")
                                        .danger()
                                        .small()
                                        .label("Confirm Delete")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = this.sessions.get_mut(&u_del) {
                                                s.confirm_delete = false;
                                                if let Some(w) = &mut s.worker {
                                                    let _ = w.send(&WorkerCommand::DeleteFromDisk {
                                                        udid: u_del.clone(),
                                                        backup_dir: cfg_del.backup_dir.clone(),
                                                        remote_path: rp.clone(),
                                                        dest_name: dn.clone(),
                                                        remove_orphan_aae: cfg_del.prune_orphan_aae,
                                                    });
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    Button::new("insp-cancel-del")
                                        .ghost()
                                        .small()
                                        .label("Cancel")
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if let Some(s) = this.sessions.get_mut(&u_cancel) {
                                                s.confirm_delete = false;
                                                cx.notify();
                                            }
                                        })),
                                ),
                        )
                    } else {
                        el.child(
                            Button::new("insp-delete")
                                .ghost()
                                .small()
                                .icon(IconName::Delete)
                                .label("Delete from Disk")
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.sessions.get_mut(&u_del) {
                                        s.confirm_delete = true;
                                        cx.notify();
                                    }
                                })),
                        )
                    }
                })
        });

        let grid_area = if filtered.is_empty() {
            let empty_msg = match current_filter {
                FilterMode::Pending => "All caught up! Everything on this iPhone is backed up.",
                FilterMode::BackedUp => "No backed-up photos from this iPhone yet.",
                FilterMode::Archived => "No photos deleted from iPhone yet.",
                FilterMode::All => "No photos or videos found on this iPhone.",
            };
            div()
                .flex()
                .flex_col()
                .flex_1()
                .items_center()
                .justify_center()
                .gap(px(8.0))
                .child(Icon::new(IconName::CircleCheck).size(px(28.0)))
                .child(
                    div()
                        .text_sm()
                        .font_weight(gpui_kit::FontWeight::MEDIUM)
                        .child(empty_msg),
                )
                .into_any_element()
        } else {
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .h_full()
                .p(px(16.0))
                .child(grid)
                .into_any_element()
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(toolbar)
            .when(is_running, |el| {
                el.child(div().px(px(16.0)).pt(px(6.0)).child(Progress::new("backup-progress").value(progress_pct)))
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .child(grid_area)
                    .when_some(inspector, |el, insp| el.child(insp)),
            )
            .into_any_element()
    }
}

impl Render for AppShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let connected = self.devices.lock().map(|g| g.clone()).unwrap_or_default();

        let title = match &self.active_view {
            WorkspaceView::Overview => "iPhone Raw Backup".to_string(),
            WorkspaceView::Settings => "iPhone Raw Backup — Settings".to_string(),
            WorkspaceView::Device(udid) => self
                .sessions
                .get(udid)
                .map(|s| format!("iPhone Raw Backup — {}", s.device.name))
                .unwrap_or_else(|| "iPhone Raw Backup".to_string()),
        };

        let main_content = match &self.active_view {
            WorkspaceView::Overview => self.render_overview(cx).into_any_element(),
            WorkspaceView::Device(udid) => {
                let udid = udid.clone();
                self.render_device(&udid, _window, cx).into_any_element()
            }
            WorkspaceView::Settings => {
                let s1 = cx.entity().downgrade();
                let s2 = cx.entity().downgrade();
                let s3 = cx.entity().downgrade();
                let s4 = cx.entity().downgrade();
                let s5 = cx.entity().downgrade();
                let s6 = cx.entity().downgrade();
                let s7 = cx.entity().downgrade();
                let s8 = cx.entity().downgrade();
                let s9 = cx.entity().downgrade();
                let s10 = cx.entity().downgrade();

                let cb = SettingsCallbacks {
                    on_back: Box::new(move |_, _, cx| {
                        let _ = s1.update(cx, |this, cx| {
                            this.active_view = this.previous_view.clone();
                            cx.notify();
                        });
                    }),
                    on_select_category: Box::new(move |cat, _, cx| {
                        let _ = s2.update(cx, |this, cx| {
                            this.settings_category = cat;
                            cx.notify();
                        });
                    }),
                    on_theme_change: Box::new(move |mode, w, cx| {
                        let _ = s3.update(cx, |this, cx| {
                            this.prefs.theme_override = mode;
                            save_app_prefs(&this.prefs);
                            apply_override(mode, Some(w.appearance()), cx);
                            cx.notify();
                        });
                    }),
                    on_toggle_compact: Box::new(move |val, _, cx| {
                        let _ = s4.update(cx, |this, cx| {
                            this.prefs.compact_density = val;
                            save_app_prefs(&this.prefs);
                            cx.notify();
                        });
                    }),
                    on_toggle_hide_controls: Box::new(move |val, _, cx| {
                        let _ = s5.update(cx, |this, cx| {
                            this.prefs.hide_window_controls = val;
                            save_app_prefs(&this.prefs);
                            cx.notify();
                        });
                    }),
                    on_pick_folder: Box::new(move |udid, _, cx| {
                        let _ = s6.update(cx, |this, cx| {
                            this.pick_folder_for(&udid, cx);
                        });
                    }),
                    on_toggle_auto_backup: Box::new(move |udid, val, _, cx| {
                        let _ = s7.update(cx, |this, cx| {
                            this.update_device_cfg(&udid, false, |c| c.auto_backup = val, cx);
                        });
                    }),
                    on_toggle_videos: Box::new(move |udid, val, _, cx| {
                        let _ = s8.update(cx, |this, cx| {
                            this.update_device_cfg(&udid, true, |c| c.include_videos = val, cx);
                        });
                    }),
                    on_toggle_aae: Box::new(move |udid, val, _, cx| {
                        let _ = s9.update(cx, |this, cx| {
                            this.update_device_cfg(&udid, true, |c| c.include_aae = val, cx);
                        });
                    }),
                    on_toggle_prune_aae: Box::new(move |udid, val, _, cx| {
                        let _ = s10.update(cx, |this, cx| {
                            this.update_device_cfg(&udid, false, |c| c.prune_orphan_aae = val, cx);
                        });
                    }),
                };

                render_settings_page(
                    self.settings_category,
                    &self.prefs,
                    &connected,
                    &self.configs,
                    cb,
                    cx,
                )
                .into_any_element()
            }
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.toggle_settings(cx);
            }))
            .on_action(cx.listener(|this, _: &CloseOverlay, _, cx| {
                this.handle_escape(cx);
            }))
            .child(render_titlebar(
                title,
                self.prefs.hide_window_controls,
                cx.listener(|this, _, _, cx| {
                    this.sidebar_open = !this.sidebar_open;
                    cx.notify();
                }),
                cx,
            ))
            .when_some(self.status_banner.clone(), |el, msg| {
                el.child(
                    div()
                        .px(px(16.0))
                        .py(px(6.0))
                        .border_b_1()
                        .border_color(theme.danger)
                        .text_xs()
                        .text_color(theme.danger)
                        .child(msg),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .when(self.sidebar_open, |el| el.child(self.render_sidebar(cx)))
                    .child(div().flex_1().min_w_0().h_full().child(main_content)),
            )
    }
}

fn filter_btn(
    id: &'static str,
    label: impl Into<gpui_kit::SharedString>,
    active: bool,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
) -> Button {
    let btn = Button::new(id).xsmall().label(label).on_click(on_click);
    if active { btn.primary() } else { btn.ghost() }
}

fn set_filter(shell: &mut AppShell, udid: &str, mode: FilterMode, cx: &mut Context<AppShell>) {
    if let Some(s) = shell.sessions.get_mut(udid) {
        s.filter = mode;
        s.selected_index = None;
        s.confirm_delete = false;
        cx.notify();
    }
}

fn send_scan(sess: &mut DeviceSession, cfg: &DeviceConfig) {
    if let Some(w) = &mut sess.worker {
        sess.status_line = "Scanning iPhone DCIM...".to_string();
        let _ = w.send(&WorkerCommand::Scan {
            udid: sess.device.udid.clone(),
            backup_dir: cfg.backup_dir.clone(),
            include_videos: cfg.include_videos,
            include_aae: cfg.include_aae,
            mock_source_dir: sess.mock_source_dir.clone(),
        });
    }
}

fn send_backup(sess: &mut DeviceSession, cfg: &DeviceConfig) {
    if let Some(w) = &mut sess.worker {
        sess.is_running = true;
        sess.is_paused = false;
        sess.backup_started_at = Some(Instant::now());
        sess.completed_bytes = 0;
        sess.current_file_bytes = 0;
        sess.status_line = "Backing up pending raw photos...".to_string();
        let _ = w.send(&WorkerCommand::StartBackup {
            udid: sess.device.udid.clone(),
            backup_dir: cfg.backup_dir.clone(),
            include_videos: cfg.include_videos,
            include_aae: cfg.include_aae,
            mock_source_dir: sess.mock_source_dir.clone(),
        });
    }
}

fn format_speed_eta(sess: &DeviceSession, total_done_bytes: u64) -> String {
    let Some(started) = sess.backup_started_at else {
        return String::new();
    };
    let elapsed = started.elapsed().as_secs_f64();
    if elapsed < 0.5 || total_done_bytes == 0 {
        return String::new();
    }
    let bytes_per_sec = total_done_bytes as f64 / elapsed;
    let mb_per_sec = bytes_per_sec / 1_048_576.0;
    let remaining = sess.total_pending_bytes.saturating_sub(total_done_bytes);
    let eta_secs = (remaining as f64 / bytes_per_sec).round() as u64;
    format!(" • {mb_per_sec:.1} MB/s • ETA {eta_secs}s")
}

fn setup_demo_data() -> (Vec<ConnectedDevice>, HashMap<String, DeviceConfig>, PathBuf) {
    let base = std::env::temp_dir().join("iphone-backup-demo");
    let src_dcim = base.join("iphone_dcim/DCIM/100APPLE");
    let dst_1 = base.join("backups/Vasu_iPhone_16_Pro");
    let dst_2 = base.join("backups/Work_iPhone_15");
    let _ = std::fs::remove_dir_all(&base);
    let _ = std::fs::create_dir_all(&src_dcim);
    let _ = std::fs::create_dir_all(&dst_1);
    let _ = std::fs::create_dir_all(&dst_2);

    let udid_1 = "00008140-001A2B3C4D5E0001".to_string();
    let udid_2 = "00008130-009F8E7D6C5B0002".to_string();
    let meta_1 = ensure_folder_lock(&dst_1, &udid_1).expect("lock demo 1");
    let _ = ensure_folder_lock(&dst_2, &udid_2);

    let palettes: [(u8, u8, u8); 8] = [
        (59, 130, 246),
        (16, 185, 129),
        (245, 158, 11),
        (239, 68, 68),
        (168, 85, 247),
        (236, 72, 153),
        (20, 184, 166),
        (99, 102, 241),
    ];
    let mut index = backup_core::index::BackupIndex::open(&meta_1).expect("demo index");
    let mut pre_indexed = Vec::new();

    for (idx, (r, g, b)) in palettes.iter().enumerate() {
        let i = idx + 1;
        let name = format!("IMG_{i:04}.PNG");
        let img = image::RgbImage::from_fn(200, 150, |x, y| {
            let dr = ((*r as u16) + (x as u16 / 3)).min(255) as u8;
            let dg = ((*g as u16) + (y as u16 / 3)).min(255) as u8;
            image::Rgb([dr, dg, *b])
        });
        let src_path = src_dcim.join(&name);
        let _ = img.save(&src_path);

        if i <= 4 || i == 8 {
            let dest_path = dst_1.join(&name);
            let _ = std::fs::copy(&src_path, &dest_path);
            let bytes = std::fs::read(&dest_path).unwrap_or_default();
            let mtime = std::fs::metadata(&src_path)
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            pre_indexed.push(backup_core::index::BackedUpEntry {
                remote_path: format!("/DCIM/100APPLE/{name}"),
                file_size: bytes.len() as u64,
                mtime_secs: mtime,
                blake3_hex: format!("{i:064x}"),
                dest_name: name.clone(),
                backed_up_at: mtime,
            });
            if i == 8 {
                let _ = std::fs::remove_file(&src_path);
            }
        }
    }
    let _ = index.insert_batch(&pre_indexed);
    let _ = std::fs::write(src_dcim.join("IMG_0009.HEIC"), b"demo-heic-payload");
    let _ = std::fs::write(src_dcim.join("IMG_0010.MOV"), b"demo-mov-payload");

    let devices = vec![
        ConnectedDevice {
            udid: udid_1.clone(),
            device_id: 1,
            name: "Vasu's iPhone 16 Pro".into(),
        },
        ConnectedDevice {
            udid: udid_2.clone(),
            device_id: 2,
            name: "Work iPhone 15".into(),
        },
    ];

    let mut configs = HashMap::new();
    configs.insert(
        udid_1,
        DeviceConfig {
            backup_dir: dst_1,
            auto_backup: true,
            include_videos: true,
            include_aae: false,
            prune_orphan_aae: true,
        },
    );
    configs.insert(
        udid_2,
        DeviceConfig {
            backup_dir: dst_2,
            auto_backup: false,
            include_videos: true,
            include_aae: false,
            prune_orphan_aae: true,
        },
    );

    (devices, configs, base.join("iphone_dcim"))
}

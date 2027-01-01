use std::collections::{HashSet, VecDeque};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, Ordering};

use backup_core::ai::{
    AI_DB_NAME, AiDatabase, DEFAULT_SEARCH_MIN_SCORE, FaceEngine, MobileClipEngine, ModelPack,
    ai_cache_dir, ai_db_size_bytes, ai_disk_usage_bytes, cleanup_pending_deletes,
    delete_ai_assets, delete_ai_db, delete_pack_assets, ensure_pack_assets_downloaded,
    folder_ai_counts_for_pack, index_backup_folder, is_pack_face_ready, is_pack_ready,
    migrate_legacy_light_assets, pack_disk_usage_bytes,
};
use backup_core::android::{AndroidMediaSource, is_android_udid, list_android_devices};
use backup_core::device::{
    AfcMediaSource, LocalMockSource, MediaSource, list_connected_devices_with_options,
};
use backup_core::index::BackupIndex;
use backup_core::ipc::{
    AiPersonDto, AiSearchMatchDto, AiSkippedDto, FileStatus, PlaceSummaryDto, WorkerCommand,
    WorkerEvent,
};
use backup_core::lock::ensure_folder_lock;
use backup_core::power::SleepGuard;
use backup_core::sync::{
    MediaFilter, available_disk_bytes, delete_from_device_verified, delete_photo_from_disk,
    export_backed_up_files, import_existing_backup_with_report, index_backup_places,
    migrate_backup_layout, mirror_backup_folder, run_backup_with_layout, scan_device,
    scan_offline_folder, verify_backup_sampled_with_progress,
};
use backup_core::thumbnails::{
    DEFAULT_THUMB_CACHE_MAX_BYTES, device_thumb_cache_dir, generate_face_avatars_streaming,
    generate_local_thumbnails_streaming, generate_thumbnails_streaming, prune_thumb_cache,
    thumb_cache_path,
};

fn emit_event(event: &WorkerEvent) {
    if let Ok(line) = serde_json::to_string(event) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

fn emit_ai_status(
    udid: &str,
    backup_dir: Option<&std::path::Path>,
    indexing: bool,
    pack: ModelPack,
) {
    let counts = backup_dir
        .and_then(|d| folder_ai_counts_for_pack(d, pack).ok())
        .unwrap_or_default();
    let ai_db_bytes = backup_dir.map(ai_db_size_bytes).unwrap_or(0);
    emit_event(&WorkerEvent::AiStatus {
        udid: udid.to_string(),
        ready: is_pack_ready(pack),
        models_bytes: ai_disk_usage_bytes(),
        indexed_count: counts.indexed_photos,
        total_count: counts.total_photos,
        video_indexed_count: counts.indexed_videos,
        video_total_count: counts.total_videos,
        people_count: counts.people_count,
        ai_db_bytes,
        indexing,
        pack_id: pack.id().to_string(),
        db_pack_id: counts.db_pack_id,
        light_ready: is_pack_ready(ModelPack::Light),
        accurate_ready: is_pack_ready(ModelPack::Accurate),
        light_bytes: pack_disk_usage_bytes(ModelPack::Light),
        accurate_bytes: pack_disk_usage_bytes(ModelPack::Accurate),
        ultra_ready: is_pack_ready(ModelPack::Ultra),
        ultra_bytes: pack_disk_usage_bytes(ModelPack::Ultra),
    });
}

fn emit_people_list(udid: &str, backup_dir: &std::path::Path) {
    let db_path = backup_dir
        .join(backup_core::lock::META_DIR_NAME)
        .join(AI_DB_NAME);
    let people = if db_path.exists() {
        AiDatabase::open_path(&db_path)
            .and_then(|db| db.list_people(backup_dir))
            .unwrap_or_default()
            .into_iter()
            .map(|p| AiPersonDto {
                cluster_id: p.cluster_id,
                name: p.name,
                photo_count: p.photo_count,
                cover_dest_name: p.cover_dest_name,
                cover_x: p.cover_x,
                cover_y: p.cover_y,
                cover_w: p.cover_w,
                cover_h: p.cover_h,
            })
            .collect()
    } else {
        Vec::new()
    };
    emit_event(&WorkerEvent::AiPeopleList {
        udid: udid.to_string(),
        people,
    });
}

struct ThumbBatch {
    udid: String,
    cache_dir: PathBuf,
    backup_dir: Option<PathBuf>,
    items: Vec<(String, u64, i64, Option<String>)>,
    source: Option<Arc<dyn MediaSource>>,
}

struct ThumbQueue {
    pending: Arc<Mutex<VecDeque<ThumbBatch>>>,
    notify: Arc<tokio::sync::Notify>,
    handle: tokio::task::JoinHandle<()>,
}

impl ThumbQueue {
    fn spawn() -> Self {
        let pending = Arc::new(Mutex::new(VecDeque::<ThumbBatch>::new()));
        let notify = Arc::new(tokio::sync::Notify::new());
        let q_ref = Arc::clone(&pending);
        let n_ref = Arc::clone(&notify);
        let handle = tokio::spawn(async move {
            let mut pruned_udids = HashSet::<String>::new();
            loop {
                let next = {
                    let mut guard = q_ref.lock().unwrap_or_else(|e| e.into_inner());
                    guard.pop_front()
                };
                let Some(batch) = next else {
                    n_ref.notified().await;
                    continue;
                };
                if pruned_udids.insert(batch.udid.clone()) {
                    let dir = batch.cache_dir.clone();
                    tokio::task::spawn_blocking(move || {
                        let _ = prune_thumb_cache(&dir, DEFAULT_THUMB_CACHE_MAX_BYTES);
                    });
                }
                let udid_ev = batch.udid.clone();
                if let Some(src) = batch.source {
                    let _ = generate_thumbnails_streaming(
                        src.as_ref(),
                        &batch.cache_dir,
                        batch.backup_dir.as_deref(),
                        &batch.items,
                        move |remote_path, thumb_path| {
                            emit_event(&WorkerEvent::ThumbnailReady {
                                udid: udid_ev.clone(),
                                remote_path,
                                thumb_path,
                            });
                        },
                    )
                    .await;
                } else if let Some(bdir) = batch.backup_dir {
                    let _ = generate_local_thumbnails_streaming(
                        &batch.cache_dir,
                        &bdir,
                        &batch.items,
                        move |remote_path, thumb_path| {
                            emit_event(&WorkerEvent::ThumbnailReady {
                                udid: udid_ev.clone(),
                                remote_path,
                                thumb_path,
                            });
                        },
                    )
                    .await;
                }
            }
        });
        Self {
            pending,
            notify,
            handle,
        }
    }

    fn push_front(&self, batch: ThumbBatch) {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        guard.push_front(batch);
        // Keep newest viewport batches bounded so rapid scrolling never builds unbounded backlog.
        while guard.len() > 24 {
            guard.pop_back();
        }
        drop(guard);
        self.notify.notify_one();
    }

    fn clear(&self) {
        let mut guard = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        guard.clear();
    }

    fn shutdown(&self) {
        self.clear();
        self.handle.abort();
    }
}

async fn stop_ai_task(
    active: &mut Option<(tokio::sync::watch::Sender<bool>, tokio::task::JoinHandle<()>)>,
) {
    if let Some((tx, handle)) = active.take() {
        let _ = tx.send(true);
        let _ = handle.await;
    }
}

fn check_drive_mounted(udid: &str, backup_dir: &std::path::Path) -> bool {
    if backup_dir.exists() {
        return true;
    }
    emit_event(&WorkerEvent::DriveDisconnected {
        udid: udid.to_string(),
        backup_dir: backup_dir.to_path_buf(),
    });
    false
}

async fn connect_live_source(udid: &str) -> Result<Arc<dyn MediaSource>, String> {
    if is_android_udid(udid) {
        let android = AndroidMediaSource::connect_by_udid(udid)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(android))
    } else {
        let afc = AfcMediaSource::connect_by_udid(udid)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(afc))
    }
}

async fn get_or_connect_source(
    cache: &mut std::collections::HashMap<String, Arc<dyn MediaSource>>,
    udid: &str,
    mock_source_dir: Option<PathBuf>,
) -> Result<Arc<dyn MediaSource>, String> {
    if let Some(dir) = mock_source_dir {
        return Ok(Arc::new(LocalMockSource::new(dir)));
    }
    if let Some(existing) = cache.get(udid) {
        return Ok(Arc::clone(existing));
    }
    let src = connect_live_source(udid).await?;
    cache.insert(udid.to_string(), Arc::clone(&src));
    Ok(src)
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("--list-devices") {
        let allow_wifi = args.iter().any(|a| a == "--allow-wifi");
        let ios_res = list_connected_devices_with_options(allow_wifi).await;
        let android_devices = tokio::task::spawn_blocking(list_android_devices)
            .await
            .unwrap_or_default();
        match (ios_res, android_devices.is_empty()) {
            (Ok(mut devices), _) => {
                devices.extend(android_devices);
                if let Ok(json) = serde_json::to_string(&devices) {
                    println!("{json}");
                }
            }
            (Err(_), false) => {
                if let Ok(json) = serde_json::to_string(&android_devices) {
                    println!("{json}");
                }
            }
            (Err(err), true) => {
                eprintln!("{err}");
                std::process::exit(1);
            }
        }
        return;
    }

    if args.get(1).map(|s| s.as_str()) == Some("--lock-folder")
        && let (Some(dir), Some(udid)) = (args.get(2), args.get(3))
    {
        if let Err(err) = ensure_folder_lock(std::path::Path::new(dir), udid) {
            eprintln!("{err}");
            std::process::exit(1);
        }
        println!("ok");
        return;
    }

    let cancel = Arc::new(AtomicBool::new(false));
    let (cmd_tx, mut cmd_rx) = tokio::sync::mpsc::unbounded_channel::<WorkerCommand>();
    let cancel_reader = Arc::clone(&cancel);

    // Read stdin on a dedicated blocking thread so Cancel flips immediately mid-transfer.
    std::thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            let Ok(line) = line else {
                break;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            match serde_json::from_str::<WorkerCommand>(trimmed) {
                Ok(WorkerCommand::Cancel) => {
                    cancel_reader.store(true, Ordering::Relaxed);
                }
                Ok(WorkerCommand::Shutdown) => {
                    cancel_reader.store(true, Ordering::Relaxed);
                    let _ = cmd_tx.send(WorkerCommand::Shutdown);
                    break;
                }
                Ok(cmd) => {
                    if cmd_tx.send(cmd).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    emit_event(&WorkerEvent::Error {
                        udid: String::new(),
                        message: format!("invalid command JSON: {err}"),
                    });
                }
            }
        }
    });

    let mut source_cache: std::collections::HashMap<String, Arc<dyn MediaSource>> =
        std::collections::HashMap::new();
    let thumb_queue = ThumbQueue::spawn();
    let mut active_ai_task: Option<(tokio::sync::watch::Sender<bool>, tokio::task::JoinHandle<()>)> = None;
    let mut ai_engine: Option<Arc<MobileClipEngine>> = None;
    let mut face_engine: Option<Arc<FaceEngine>> = None;

    cleanup_pending_deletes();
    migrate_legacy_light_assets();

    while let Some(cmd) = cmd_rx.recv().await {
        match cmd {
            WorkerCommand::Shutdown => {
                thumb_queue.shutdown();
                stop_ai_task(&mut active_ai_task).await;
                drop(face_engine);
                drop(ai_engine);
                break;
            }
            WorkerCommand::Cancel => {
                thumb_queue.clear();
                stop_ai_task(&mut active_ai_task).await;
                cancel.store(true, Ordering::Relaxed);
            }
            WorkerCommand::Scan {
                udid,
                backup_dir,
                include_videos,
                include_aae,
                mock_source_dir,
            } => {
                thumb_queue.clear();
                stop_ai_task(&mut active_ai_task).await;
                cancel.store(false, Ordering::Relaxed);
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                let filter = MediaFilter {
                    include_videos,
                    include_aae,
                };
                let res = if let Some(dir) = mock_source_dir {
                    let src = LocalMockSource::new(dir);
                    scan_device(&src, &udid, &backup_dir, filter).await
                } else {
                    if !source_cache.contains_key(&udid)
                        && let Ok(src) = connect_live_source(&udid).await
                    {
                        source_cache.insert(udid.clone(), src);
                    }
                    if let Some(src) = source_cache.get(&udid).cloned() {
                        let mut first = scan_device(src.as_ref(), &udid, &backup_dir, filter).await;
                        if first.is_err() {
                            source_cache.remove(&udid);
                            if let Ok(fresh) = connect_live_source(&udid).await {
                                source_cache.insert(udid.clone(), fresh);
                                first = scan_device(source_cache[&udid].as_ref(), &udid, &backup_dir, filter).await;
                            } else if backup_dir.exists() {
                                first = scan_offline_folder(&udid, &backup_dir, filter);
                            }
                        }
                        first
                    } else if backup_dir.exists() {
                        // Offline fallback: browse & manage locked backup folder even when device is unplugged.
                        scan_offline_folder(&udid, &backup_dir, filter)
                    } else {
                        Err(backup_core::BackupError::Device(format!(
                            "device {udid} not connected"
                        )))
                    }
                };

                match res {
                    Ok((meta_dir, items)) => {
                        let total_files = items.len();
                        let pending_files = items
                            .iter()
                            .filter(|i| i.status == FileStatus::Pending)
                            .count();
                        let backed_up_files = items
                            .iter()
                            .filter(|i| i.status == FileStatus::BackedUp)
                            .count();
                        let archived_files = items
                            .iter()
                            .filter(|i| i.status == FileStatus::Archived)
                            .count();
                        let total_pending_bytes = items
                            .iter()
                            .filter(|i| i.status == FileStatus::Pending)
                            .map(|i| i.size)
                            .sum();

                        let free_space_bytes = available_disk_bytes(&backup_dir);
                        let stats = BackupIndex::open(&meta_dir)
                            .and_then(|idx| idx.load_summary_stats())
                            .unwrap_or_default();
                        emit_event(&WorkerEvent::ScanComplete {
                            udid,
                            total_files,
                            pending_files,
                            backed_up_files,
                            archived_files,
                            total_pending_bytes,
                            free_space_bytes,
                            dedup_saved_bytes: stats.dedup_saved_bytes,
                            dedup_saved_count: stats.dedup_saved_count,
                            last_backup_at: stats.last_backup_at,
                            items,
                        });
                    }
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid,
                        message: err.to_string(),
                    }),
                }
            }
            WorkerCommand::StartBackup {
                udid,
                backup_dir,
                include_videos,
                include_aae,
                mock_source_dir,
                only_remote_paths,
                date_prefix,
                organize_by_month,
            } => {
                let _sleep_guard = SleepGuard::acquire("backup");
                thumb_queue.clear();
                stop_ai_task(&mut active_ai_task).await;
                cancel.store(false, Ordering::Relaxed);
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                let source = match get_or_connect_source(&mut source_cache, &udid, mock_source_dir).await {
                    Ok(s) => s,
                    Err(message) => {
                        emit_event(&WorkerEvent::Error { udid, message });
                        continue;
                    }
                };

                let udid_clone = udid.clone();
                let filter = MediaFilter {
                    include_videos,
                    include_aae,
                };
                let only_set: Option<std::collections::HashSet<String>> =
                    only_remote_paths.map(|v| v.into_iter().collect());
                match run_backup_with_layout(
                    source.as_ref(),
                    &udid,
                    &backup_dir,
                    filter,
                    only_set.as_ref(),
                    date_prefix,
                    organize_by_month,
                    Arc::clone(&cancel),
                    |ev| emit_event(&ev),
                )
                .await
                {
                    Ok((copied_count, skipped_count, failed_count)) => {
                        emit_event(&WorkerEvent::BackupComplete {
                            udid: udid_clone,
                            copied_count,
                            skipped_count,
                            failed_count,
                            cancelled: cancel.load(Ordering::Relaxed),
                        });
                    }
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid: udid_clone,
                        message: err.to_string(),
                    }),
                }
            }
            WorkerCommand::GenerateThumbnails {
                udid,
                backup_dir,
                items,
                mock_source_dir,
            } => {
                let cache_dir = device_thumb_cache_dir(&udid);
                // Fast local hit / check: avoid connecting USB/Wi-Fi/MTP when all requested items
                // are already cached or backed up locally.
                let mut need_remote = Vec::new();
                let mut local_or_cached = Vec::new();
                for item in items {
                    let out_path = thumb_cache_path(&cache_dir, &item.0, item.1, item.2);
                    if out_path.exists() {
                        emit_event(&WorkerEvent::ThumbnailReady {
                            udid: udid.clone(),
                            remote_path: item.0,
                            thumb_path: out_path,
                        });
                        continue;
                    }
                    let has_local = backup_dir
                        .as_ref()
                        .zip(item.3.as_ref())
                        .is_some_and(|(d, dn)| d.join(dn).exists());
                    if has_local {
                        local_or_cached.push(item);
                    } else {
                        need_remote.push(item);
                    }
                }
                if !local_or_cached.is_empty() {
                    thumb_queue.push_front(ThumbBatch {
                        udid: udid.clone(),
                        cache_dir: cache_dir.clone(),
                        backup_dir: backup_dir.clone(),
                        items: local_or_cached,
                        source: None,
                    });
                }
                if !need_remote.is_empty() {
                    let src_opt: Option<Arc<dyn MediaSource>> = if let Some(dir) = mock_source_dir {
                        Some(Arc::new(LocalMockSource::new(dir)))
                    } else {
                        if !source_cache.contains_key(&udid)
                            && let Ok(src) = connect_live_source(&udid).await
                        {
                            source_cache.insert(udid.clone(), src);
                        }
                        source_cache.get(&udid).cloned()
                    };
                    if let Some(src) = src_opt {
                        thumb_queue.push_front(ThumbBatch {
                            udid,
                            cache_dir,
                            backup_dir,
                            items: need_remote,
                            source: Some(src),
                        });
                    }
                }
            }
            WorkerCommand::VerifyBackup {
                udid,
                backup_dir,
                prune_orphan_aae,
                sample_limit,
            } => {
                let _sleep_guard = SleepGuard::acquire("verify_backup");
                thumb_queue.clear();
                stop_ai_task(&mut active_ai_task).await;
                cancel.store(false, Ordering::Relaxed);
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                match verify_backup_sampled_with_progress(
                    &udid,
                    &backup_dir,
                    prune_orphan_aae,
                    sample_limit,
                    Arc::clone(&cancel),
                    |ev| emit_event(&ev),
                )
                .await
                {
                    Ok((
                        verified_count,
                        missing_count,
                        corrupted_count,
                        orphan_aae_removed,
                    )) => {
                        emit_event(&WorkerEvent::VerifyComplete {
                            udid,
                            verified_count,
                            missing_count,
                            corrupted_count,
                            orphan_aae_removed,
                            cancelled: cancel.load(Ordering::Relaxed),
                        });
                    }
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid,
                        message: err.to_string(),
                    }),
                }
            }
            WorkerCommand::MirrorBackup {
                udid,
                backup_dir,
                dest_dir,
            } => {
                let _sleep_guard = SleepGuard::acquire("mirror_backup");
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                let udid_ev = udid.clone();
                let dst_ev = dest_dir.clone();
                match tokio::task::spawn_blocking(move || {
                    mirror_backup_folder(&udid, &backup_dir, &dest_dir)
                })
                .await
                {
                    Ok(Ok((copied_count, skipped_count, failed_count))) => {
                        emit_event(&WorkerEvent::MirrorComplete {
                            udid: udid_ev,
                            copied_count,
                            skipped_count,
                            failed_count,
                            dest_dir: dst_ev,
                        });
                    }
                    Ok(Err(err)) => emit_event(&WorkerEvent::Error {
                        udid: udid_ev,
                        message: err.to_string(),
                    }),
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid: udid_ev,
                        message: format!("Mirror task panicked: {err}"),
                    }),
                }
            }
            WorkerCommand::ExportFiles {
                udid,
                backup_dir,
                dest_dir,
                remote_paths,
            } => {
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                let udid_ev = udid.clone();
                let dst_ev = dest_dir.clone();
                match tokio::task::spawn_blocking(move || {
                    export_backed_up_files(&udid, &backup_dir, &dest_dir, &remote_paths)
                })
                .await
                {
                    Ok(Ok((exported_count, failed_count))) => {
                        emit_event(&WorkerEvent::ExportComplete {
                            udid: udid_ev,
                            exported_count,
                            failed_count,
                            dest_dir: dst_ev,
                        });
                    }
                    Ok(Err(err)) => emit_event(&WorkerEvent::Error {
                        udid: udid_ev,
                        message: err.to_string(),
                    }),
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid: udid_ev,
                        message: format!("Export task panicked: {err}"),
                    }),
                }
            }
            WorkerCommand::DeleteFromDisk {
                udid,
                backup_dir,
                remote_path,
                dest_name,
                remove_orphan_aae,
            } => {
                match delete_photo_from_disk(
                    &udid,
                    &backup_dir,
                    &remote_path,
                    &dest_name,
                    remove_orphan_aae,
                ) {
                    Ok(removed_aae_count) => {
                        emit_event(&WorkerEvent::DeletedFromDisk {
                            udid,
                            remote_path,
                            removed_aae_count,
                        });
                    }
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid,
                        message: err.to_string(),
                    }),
                }
            }
            WorkerCommand::DeleteFromDevice {
                udid,
                backup_dir,
                remote_paths,
                mock_source_dir,
            } => {
                thumb_queue.clear();
                stop_ai_task(&mut active_ai_task).await;
                cancel.store(false, Ordering::Relaxed);
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                let source = match get_or_connect_source(&mut source_cache, &udid, mock_source_dir).await {
                    Ok(s) => s,
                    Err(message) => {
                        emit_event(&WorkerEvent::Error { udid, message });
                        continue;
                    }
                };
                let udid_clone = udid.clone();
                match delete_from_device_verified(
                    source.as_ref(),
                    &udid,
                    &backup_dir,
                    &remote_paths,
                    Arc::clone(&cancel),
                    |ev| emit_event(&ev),
                )
                .await
                {
                    Ok((deleted_count, failed_count, freed_bytes)) => {
                        emit_event(&WorkerEvent::DeletedFromDevice {
                            udid: udid_clone,
                            deleted_count,
                            failed_count,
                            freed_bytes,
                        });
                    }
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid: udid_clone,
                        message: err.to_string(),
                    }),
                }
            }
            WorkerCommand::ImportFolder {
                udid,
                backup_dir,
                source_dir,
                include_videos,
                include_aae,
                date_prefix,
                organize_by_month,
                delete_source,
            } => {
                thumb_queue.clear();
                stop_ai_task(&mut active_ai_task).await;
                cancel.store(false, Ordering::Relaxed);
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                let filter = MediaFilter {
                    include_videos,
                    include_aae,
                };
                let udid_clone = udid.clone();
                match import_existing_backup_with_report(
                    &udid,
                    &backup_dir,
                    &source_dir,
                    filter,
                    date_prefix,
                    organize_by_month,
                    delete_source,
                    Arc::clone(&cancel),
                    |ev| emit_event(&ev),
                )
                .await
                {
                    Ok(report) => {
                        emit_event(&WorkerEvent::ImportComplete {
                            udid: udid_clone,
                            imported_count: report.imported_count,
                            deduped_count: report.deduped_count,
                            failed_count: report.failed_count,
                            deleted_source_count: report.deleted_source_count,
                            errors: report.errors,
                            cancelled: cancel.load(Ordering::Relaxed),
                        });
                    }
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid: udid_clone,
                        message: err.to_string(),
                    }),
                }
            }
            WorkerCommand::MigrateLayout {
                udid,
                backup_dir,
                organize_by_month,
                date_prefix,
            } => {
                thumb_queue.clear();
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                let udid_clone = udid.clone();
                let res = tokio::task::spawn_blocking(move || {
                    migrate_backup_layout(&udid, &backup_dir, organize_by_month, date_prefix)
                })
                .await
                .map_err(|e| backup_core::BackupError::Device(e.to_string()))
                .and_then(|r| r);
                match res {
                    Ok(moved_count) => emit_event(&WorkerEvent::LayoutMigrated {
                        udid: udid_clone,
                        moved_count,
                    }),
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid: udid_clone,
                        message: err.to_string(),
                    }),
                }
            }
            WorkerCommand::AiStatus {
                udid,
                backup_dir,
                pack_id,
            } => {
                let pack = pack_id
                    .as_deref()
                    .map(ModelPack::from_id)
                    .unwrap_or(ModelPack::Light);
                let indexing = active_ai_task
                    .as_ref()
                    .map(|(_, h)| !h.is_finished())
                    .unwrap_or(false);
                emit_ai_status(&udid, backup_dir.as_deref(), indexing, pack);
            }
            WorkerCommand::AiDownloadModels {
                udid,
                backup_dir,
                pack_id,
            } => {
                stop_ai_task(&mut active_ai_task).await;
                let pack = pack_id
                    .as_deref()
                    .map(ModelPack::from_id)
                    .unwrap_or(ModelPack::Light);
                let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);
                let udid_ev = udid.clone();
                let handle = tokio::spawn(async move {
                    let udid_prog = udid_ev.clone();
                    match ensure_pack_assets_downloaded(
                        pack,
                        move |downloaded_bytes, total_bytes, file| {
                            emit_event(&WorkerEvent::AiDownloadProgress {
                                udid: udid_prog.clone(),
                                downloaded_bytes,
                                total_bytes,
                                file,
                            });
                        },
                        &cancel_rx,
                    )
                    .await
                    {
                        Ok(_) => {
                            emit_event(&WorkerEvent::AiDownloadComplete {
                                udid: udid_ev.clone(),
                                ready: is_pack_ready(pack),
                                models_bytes: ai_disk_usage_bytes(),
                                pack_id: pack.id().to_string(),
                                light_ready: is_pack_ready(ModelPack::Light),
                                accurate_ready: is_pack_ready(ModelPack::Accurate),
                                ultra_ready: is_pack_ready(ModelPack::Ultra),
                            });
                            emit_ai_status(&udid_ev, backup_dir.as_deref(), false, pack);
                        }
                        Err(err) => emit_event(&WorkerEvent::Error {
                            udid: udid_ev,
                            message: err.to_string(),
                        }),
                    }
                });
                active_ai_task = Some((cancel_tx, handle));
            }
            WorkerCommand::AiDeleteModels {
                udid,
                backup_dir,
                pack_id,
            } => {
                stop_ai_task(&mut active_ai_task).await;
                let res = if let Some(pid) = pack_id.as_deref() {
                    let target = ModelPack::from_id(pid);
                    if face_engine.as_ref().is_some_and(|e| e.pack() == target) {
                        face_engine = None;
                    }
                    if ai_engine.as_ref().is_some_and(|e| e.pack() == target) {
                        ai_engine = None;
                    }
                    delete_pack_assets(target).map(|_| target)
                } else {
                    face_engine = None;
                    ai_engine = None;
                    delete_ai_assets().map(|_| ModelPack::Light)
                };
                match res {
                    Ok(pack) => emit_ai_status(&udid, backup_dir.as_deref(), false, pack),
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid,
                        message: err.to_string(),
                    }),
                }
            }
            WorkerCommand::AiStartIndex {
                udid,
                backup_dir,
                index_faces,
                index_videos,
                pack_id,
            } => {
                stop_ai_task(&mut active_ai_task).await;
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                let pack = pack_id
                    .as_deref()
                    .map(ModelPack::from_id)
                    .unwrap_or(ModelPack::Light);
                if !is_pack_ready(pack) {
                    emit_event(&WorkerEvent::Error {
                        udid,
                        message: format!(
                            "AI model pack '{}' is not downloaded yet. Download it in Settings first.",
                            pack.display_name()
                        ),
                    });
                    continue;
                }
                let need_face_download = index_faces && !is_pack_face_ready(pack);
                let (cancel_tx, cancel_rx) = tokio::sync::watch::channel(false);

                if need_face_download {
                    let udid_prog = udid.clone();
                    let dl_res = ensure_pack_assets_downloaded(
                        pack,
                        move |downloaded_bytes, total_bytes, file| {
                            emit_event(&WorkerEvent::AiDownloadProgress {
                                udid: udid_prog.clone(),
                                downloaded_bytes,
                                total_bytes,
                                file,
                            });
                        },
                        &cancel_rx,
                    )
                    .await;
                    if let Err(err) = dl_res {
                        emit_event(&WorkerEvent::Error {
                            udid,
                            message: err.to_string(),
                        });
                        continue;
                    }
                    emit_event(&WorkerEvent::AiDownloadComplete {
                        udid: udid.clone(),
                        ready: is_pack_ready(pack),
                        models_bytes: ai_disk_usage_bytes(),
                        pack_id: pack.id().to_string(),
                        light_ready: is_pack_ready(ModelPack::Light),
                        accurate_ready: is_pack_ready(ModelPack::Accurate),
                        ultra_ready: is_pack_ready(ModelPack::Ultra),
                    });
                }

                if ai_engine.as_ref().is_none_or(|e| e.pack() != pack) {
                    ai_engine = None;
                    let cache_dir = ai_cache_dir();
                    match tokio::task::spawn_blocking(move || MobileClipEngine::load_pack(&cache_dir, pack)).await {
                        Ok(Ok(engine)) => ai_engine = Some(Arc::new(engine)),
                        Ok(Err(err)) => {
                            emit_event(&WorkerEvent::Error { udid, message: err.to_string() });
                            continue;
                        }
                        Err(err) => {
                            emit_event(&WorkerEvent::Error { udid, message: err.to_string() });
                            continue;
                        }
                    }
                }
                if index_faces && face_engine.as_ref().is_none_or(|e| e.pack() != pack) && is_pack_face_ready(pack) {
                    face_engine = None;
                    let cache_dir = ai_cache_dir();
                    match tokio::task::spawn_blocking(move || FaceEngine::load_pack(&cache_dir, pack)).await {
                        Ok(Ok(fe)) => face_engine = Some(Arc::new(fe)),
                        Ok(Err(err)) => {
                            emit_event(&WorkerEvent::Error { udid, message: err.to_string() });
                            continue;
                        }
                        Err(err) => {
                            emit_event(&WorkerEvent::Error { udid, message: err.to_string() });
                            continue;
                        }
                    }
                }

                let Some(engine) = ai_engine.as_ref().map(Arc::clone) else {
                    emit_event(&WorkerEvent::Error {
                        udid,
                        message: "AI CLIP model could not be initialized.".into(),
                    });
                    continue;
                };
                let fe_opt = if index_faces {
                    face_engine.as_ref().map(Arc::clone)
                } else {
                    None
                };
                let _sleep_guard = SleepGuard::acquire("ai_index");
                let udid_ev = udid.clone();
                let bdir = backup_dir.clone();
                let handle = tokio::spawn(async move {
                    let _task_sleep_guard = _sleep_guard;
                    let udid_prog = udid_ev.clone();
                    let res = tokio::task::spawn_blocking(move || {
                        index_backup_folder(
                            &bdir,
                            &engine,
                            fe_opt.as_deref(),
                            index_videos,
                            &cancel_rx,
                            |indexed, total| {
                                emit_event(&WorkerEvent::AiIndexProgress {
                                    udid: udid_prog.clone(),
                                    indexed,
                                    total,
                                });
                            },
                        )
                    })
                    .await;
                    match res {
                        Ok(Ok(summary)) => {
                            emit_event(&WorkerEvent::AiIndexComplete {
                                udid: udid_ev.clone(),
                                indexed: summary.indexed,
                                total: summary.total,
                                video_indexed: summary.video_indexed,
                                video_total: summary.video_total,
                                people_count: summary.people_count,
                                failed: summary.failed,
                                failed_samples: summary.failed_samples,
                                cancelled: summary.cancelled,
                                ai_db_bytes: ai_db_size_bytes(&backup_dir),
                                pack_id: pack.id().to_string(),
                            });
                            emit_ai_status(&udid_ev, Some(&backup_dir), false, pack);
                            emit_people_list(&udid_ev, &backup_dir);
                        }
                        Ok(Err(err)) => emit_event(&WorkerEvent::Error {
                            udid: udid_ev,
                            message: err.to_string(),
                        }),
                        Err(err) => emit_event(&WorkerEvent::Error {
                            udid: udid_ev,
                            message: format!("AI indexing panicked: {err}"),
                        }),
                    }
                });
                active_ai_task = Some((cancel_tx, handle));
            }
            WorkerCommand::AiPauseIndex { udid } => {
                stop_ai_task(&mut active_ai_task).await;
                let pack = ai_engine
                    .as_ref()
                    .map(|e| e.pack())
                    .unwrap_or(ModelPack::Light);
                face_engine = None;
                ai_engine = None;
                emit_ai_status(&udid, None, false, pack);
            }
            WorkerCommand::AiClearIndex { udid, backup_dir } => {
                stop_ai_task(&mut active_ai_task).await;
                let pack = ai_engine
                    .as_ref()
                    .map(|e| e.pack())
                    .unwrap_or(ModelPack::Light);
                match delete_ai_db(&backup_dir) {
                    Ok(_) => {
                        emit_ai_status(&udid, Some(&backup_dir), false, pack);
                        emit_people_list(&udid, &backup_dir);
                    }
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid,
                        message: err.to_string(),
                    }),
                }
            }
            WorkerCommand::AiSearch {
                udid,
                backup_dir,
                query,
                limit,
                pack_id,
            } => {
                let pack = pack_id
                    .as_deref()
                    .map(ModelPack::from_id)
                    .unwrap_or(ModelPack::Light);
                let trimmed = query.trim().to_string();
                if trimmed.is_empty() || !is_pack_ready(pack) {
                    emit_event(&WorkerEvent::AiSearchResults {
                        udid,
                        query,
                        matches: Vec::new(),
                    });
                    continue;
                }
                if ai_engine.as_ref().is_none_or(|e| e.pack() != pack) {
                    ai_engine = None;
                    let cache_dir = ai_cache_dir();
                    match tokio::task::spawn_blocking(move || MobileClipEngine::load_pack(&cache_dir, pack)).await {
                        Ok(Ok(engine)) => ai_engine = Some(Arc::new(engine)),
                        Ok(Err(err)) => {
                            emit_event(&WorkerEvent::Error { udid, message: err.to_string() });
                            continue;
                        }
                        Err(err) => {
                            emit_event(&WorkerEvent::Error { udid, message: err.to_string() });
                            continue;
                        }
                    }
                }
                let Some(engine) = ai_engine.as_ref().map(Arc::clone) else {
                    emit_event(&WorkerEvent::Error {
                        udid,
                        message: "AI CLIP model could not be initialized.".into(),
                    });
                    continue;
                };
                let max_hits = limit.unwrap_or(200).clamp(1, 1000);
                let q_clone = trimmed.clone();
                let bdir = backup_dir.clone();
                let res = tokio::task::spawn_blocking(move || {
                    let db_path = bdir.join(backup_core::lock::META_DIR_NAME).join(AI_DB_NAME);
                    if !db_path.exists() {
                        return Ok::<_, backup_core::BackupError>(Vec::new());
                    }
                    let q_vec = engine.embed_text(&q_clone)?;
                    let db = AiDatabase::open_path(&db_path)?;
                    let search_model = db
                        .active_pack_id()?
                        .as_deref()
                        .map(ModelPack::from_id)
                        .unwrap_or(pack)
                        .model_id();
                    let mut combined = db.search_ocr_text(&bdir, &q_clone, max_hits).unwrap_or_default();
                    let mut seen: HashSet<String> =
                        combined.iter().map(|m| m.remote_path.clone()).collect();
                    let clip_hits = db.search_similar(&bdir, &q_vec, search_model, max_hits, DEFAULT_SEARCH_MIN_SCORE)?;
                    for h in clip_hits {
                        if seen.insert(h.remote_path.clone()) {
                            combined.push(h);
                        }
                    }
                    combined.truncate(max_hits);
                    Ok(combined)
                })
                .await;
                match res {
                    Ok(Ok(hits)) => {
                        let dtos = hits
                            .into_iter()
                            .map(|h| AiSearchMatchDto {
                                remote_path: h.remote_path,
                                dest_name: h.dest_name,
                                score: h.score,
                                timestamp_ms: h.timestamp_ms,
                            })
                            .collect();
                        emit_event(&WorkerEvent::AiSearchResults {
                            udid,
                            query: trimmed,
                            matches: dtos,
                        });
                    }
                    Ok(Err(err)) => emit_event(&WorkerEvent::Error {
                        udid,
                        message: err.to_string(),
                    }),
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid,
                        message: format!("AI search panicked: {err}"),
                    }),
                }
            }
            WorkerCommand::AiListPeople { udid, backup_dir } => {
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                tokio::task::spawn_blocking(move || emit_people_list(&udid, &backup_dir));
            }
            WorkerCommand::AiRenamePerson {
                udid,
                backup_dir,
                cluster_id,
                name,
            } => {
                tokio::task::spawn_blocking(move || {
                    let db_path = backup_dir.join(backup_core::lock::META_DIR_NAME).join(AI_DB_NAME);
                    if db_path.exists()
                        && let Ok(mut db) = AiDatabase::open_path(&db_path)
                    {
                        let _ = db.rename_person(cluster_id, &name);
                    }
                    emit_people_list(&udid, &backup_dir);
                });
            }
            WorkerCommand::AiMergePeople {
                udid,
                backup_dir,
                source_cluster_id,
                target_cluster_id,
            } => {
                let pack = ai_engine.as_ref().map(|e| e.pack()).unwrap_or(ModelPack::Light);
                tokio::task::spawn_blocking(move || {
                    let db_path = backup_dir.join(backup_core::lock::META_DIR_NAME).join(AI_DB_NAME);
                    if db_path.exists()
                        && let Ok(mut db) = AiDatabase::open_path(&db_path)
                    {
                        let _ = db.merge_people(source_cluster_id, target_cluster_id);
                    }
                    emit_ai_status(&udid, Some(&backup_dir), false, pack);
                    emit_people_list(&udid, &backup_dir);
                });
            }
            WorkerCommand::AiHidePerson {
                udid,
                backup_dir,
                cluster_id,
                hidden,
            } => {
                let pack = ai_engine.as_ref().map(|e| e.pack()).unwrap_or(ModelPack::Light);
                tokio::task::spawn_blocking(move || {
                    let db_path = backup_dir.join(backup_core::lock::META_DIR_NAME).join(AI_DB_NAME);
                    if db_path.exists()
                        && let Ok(mut db) = AiDatabase::open_path(&db_path)
                    {
                        let _ = db.hide_person(cluster_id, hidden);
                    }
                    emit_ai_status(&udid, Some(&backup_dir), false, pack);
                    emit_people_list(&udid, &backup_dir);
                });
            }
            WorkerCommand::AiPersonPhotos {
                udid,
                backup_dir,
                cluster_id,
            } => {
                tokio::task::spawn_blocking(move || {
                    let db_path = backup_dir.join(backup_core::lock::META_DIR_NAME).join(AI_DB_NAME);
                    let remote_paths = if db_path.exists() {
                        AiDatabase::open_path(&db_path)
                            .and_then(|db| db.remote_paths_for_person(&backup_dir, cluster_id))
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    emit_event(&WorkerEvent::AiPersonPhotos {
                        udid,
                        cluster_id,
                        remote_paths,
                    });
                });
            }
            WorkerCommand::AiUnassignFace {
                udid,
                backup_dir,
                cluster_id,
                remote_paths,
            } => {
                let pack = ai_engine.as_ref().map(|e| e.pack()).unwrap_or(ModelPack::Light);
                tokio::task::spawn_blocking(move || {
                    let db_path = backup_dir.join(backup_core::lock::META_DIR_NAME).join(AI_DB_NAME);
                    if db_path.exists()
                        && let Ok(mut db) = AiDatabase::open_path(&db_path)
                    {
                        let _ = db.unassign_photos_from_person(&backup_dir, cluster_id, &remote_paths);
                        let updated_paths = db
                            .remote_paths_for_person(&backup_dir, cluster_id)
                            .unwrap_or_default();
                        emit_event(&WorkerEvent::AiPersonPhotos {
                            udid: udid.clone(),
                            cluster_id,
                            remote_paths: updated_paths,
                        });
                    }
                    emit_ai_status(&udid, Some(&backup_dir), false, pack);
                    emit_people_list(&udid, &backup_dir);
                });
            }
            WorkerCommand::AiReassignFace {
                udid,
                backup_dir,
                source_cluster_id,
                target_cluster_id,
                remote_paths,
            } => {
                let pack = ai_engine.as_ref().map(|e| e.pack()).unwrap_or(ModelPack::Light);
                tokio::task::spawn_blocking(move || {
                    let db_path = backup_dir.join(backup_core::lock::META_DIR_NAME).join(AI_DB_NAME);
                    if db_path.exists()
                        && let Ok(mut db) = AiDatabase::open_path(&db_path)
                    {
                        let _ = db.reassign_photos_person(
                            &backup_dir,
                            source_cluster_id,
                            target_cluster_id,
                            &remote_paths,
                        );
                        let src_paths = db
                            .remote_paths_for_person(&backup_dir, source_cluster_id)
                            .unwrap_or_default();
                        let dst_paths = db
                            .remote_paths_for_person(&backup_dir, target_cluster_id)
                            .unwrap_or_default();
                        emit_event(&WorkerEvent::AiPersonPhotos {
                            udid: udid.clone(),
                            cluster_id: source_cluster_id,
                            remote_paths: src_paths,
                        });
                        emit_event(&WorkerEvent::AiPersonPhotos {
                            udid: udid.clone(),
                            cluster_id: target_cluster_id,
                            remote_paths: dst_paths,
                        });
                    }
                    emit_ai_status(&udid, Some(&backup_dir), false, pack);
                    emit_people_list(&udid, &backup_dir);
                });
            }
            WorkerCommand::AiGenerateFaceThumbs {
                udid,
                backup_dir,
                items,
            } => {
                let cache_dir = device_thumb_cache_dir(&udid);
                tokio::task::spawn_blocking(move || {
                    generate_face_avatars_streaming(&backup_dir, &cache_dir, items, |cid, avatar_path| {
                        emit_event(&WorkerEvent::AiFaceAvatarReady {
                            udid: udid.clone(),
                            cluster_id: cid,
                            avatar_path,
                        });
                    });
                });
            }
            WorkerCommand::IndexPlaces { udid, backup_dir } => {
                if !check_drive_mounted(&udid, &backup_dir) {
                    continue;
                }
                tokio::task::spawn_blocking(move || {
                    if let Ok(places) = index_backup_places(&udid, &backup_dir) {
                        let dtos = places
                            .into_iter()
                            .map(|(name, count)| PlaceSummaryDto { name, count })
                            .collect();
                        emit_event(&WorkerEvent::PlacesList { udid, places: dtos });
                    }
                });
            }
            WorkerCommand::CheckUpdate {
                current_version,
                flavor,
                current_exe,
            } => {
                tokio::spawn(async move {
                    match backup_core::updater::check_for_updates(
                        &current_version,
                        &flavor,
                        current_exe.as_deref(),
                    )
                    .await
                    {
                        Ok(res) => emit_event(&WorkerEvent::UpdateStatus {
                            current_version: res.current_version,
                            latest_version: res.latest_version,
                            update_available: res.update_available,
                            release_notes: res.release_notes,
                            asset_name: res.asset_name,
                            asset_url: res.asset_url,
                            asset_size: res.asset_size,
                            package_type: res.package_type,
                            package_label: res.package_label,
                            html_url: res.html_url,
                        }),
                        Err(e) => emit_event(&WorkerEvent::Error {
                            udid: "global".to_string(),
                            message: e,
                        }),
                    }
                });
            }
            WorkerCommand::InstallUpdate {
                asset_url,
                asset_name,
                package_type,
                current_exe,
            } => {
                tokio::spawn(async move {
                    let mut last_emit = std::time::Instant::now()
                        .checked_sub(std::time::Duration::from_secs(1))
                        .unwrap_or_else(std::time::Instant::now);
                    match backup_core::updater::download_and_install_update(
                        &asset_url,
                        &asset_name,
                        &package_type,
                        current_exe.as_deref(),
                        |dl, tot| {
                            if last_emit.elapsed().as_millis() >= 150 || (tot > 0 && dl >= tot) {
                                last_emit = std::time::Instant::now();
                                emit_event(&WorkerEvent::UpdateProgress {
                                    downloaded_bytes: dl,
                                    total_bytes: tot,
                                });
                            }
                        },
                    )
                    .await
                    {
                        Ok((message, relaunch_path)) => emit_event(&WorkerEvent::UpdateReadyToRelaunch {
                            message,
                            relaunch_path,
                        }),
                        Err(e) => emit_event(&WorkerEvent::Error {
                            udid: "global".to_string(),
                            message: e,
                        }),
                    }
                });
            }
            WorkerCommand::AiListSkipped { udid, backup_dir } => {
                tokio::task::spawn_blocking(move || {
                    let db_path = backup_dir.join(backup_core::lock::META_DIR_NAME).join(AI_DB_NAME);
                    let items = if db_path.exists() {
                        AiDatabase::open_path(&db_path)
                            .and_then(|db| db.list_skipped())
                            .unwrap_or_default()
                            .into_iter()
                            .map(|(blake3_hex, rel_path, reason)| AiSkippedDto {
                                blake3_hex,
                                rel_path,
                                reason,
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                    emit_event(&WorkerEvent::AiSkippedList { udid, items });
                });
            }
            WorkerCommand::AiFindDuplicates {
                udid,
                backup_dir,
                min_similarity,
                max_window_secs,
            } => {
                let pack = ai_engine.as_ref().map(|e| e.pack()).unwrap_or(ModelPack::Light);
                tokio::task::spawn_blocking(move || {
                    let db_path = backup_dir.join(backup_core::lock::META_DIR_NAME).join(AI_DB_NAME);
                    let groups = if db_path.exists() {
                        AiDatabase::open_path(&db_path)
                            .and_then(|db| {
                                let mid = db
                                    .active_pack_id()?
                                    .as_deref()
                                    .map(ModelPack::from_id)
                                    .unwrap_or(pack)
                                    .model_id();
                                db.find_near_duplicates(
                                    &backup_dir,
                                    mid,
                                    min_similarity.unwrap_or(0.96),
                                    max_window_secs.unwrap_or(86_400),
                                )
                            })
                            .unwrap_or_default()
                    } else {
                        Vec::new()
                    };
                    emit_event(&WorkerEvent::AiDuplicatesList { udid, groups });
                });
            }
        }
    }
}

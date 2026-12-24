use std::io::{self, BufRead, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use backup_core::device::{AfcMediaSource, LocalMockSource, MediaSource, list_connected_devices};
use backup_core::ipc::{FileStatus, WorkerCommand, WorkerEvent};
use backup_core::lock::ensure_folder_lock;
use backup_core::sync::{
    MediaFilter, delete_photo_from_disk, import_existing_backup, run_backup, scan_device,
    verify_backup,
};
use backup_core::thumbnails::{
    DEFAULT_THUMB_CACHE_MAX_BYTES, device_thumb_cache_dir, generate_thumbnails_batch,
    prune_thumb_cache,
};

fn emit_event(event: &WorkerEvent) {
    if let Ok(line) = serde_json::to_string(event) {
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

async fn connect_source(
    udid: &str,
    mock_source_dir: Option<PathBuf>,
) -> Result<Box<dyn MediaSource>, String> {
    match mock_source_dir {
        Some(dir) => Ok(Box::new(LocalMockSource::new(dir))),
        None => {
            let afc = AfcMediaSource::connect_by_udid(udid)
                .await
                .map_err(|e| e.to_string())?;
            Ok(Box::new(afc))
        }
    }
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(|s| s.as_str()) == Some("--list-devices") {
        match list_connected_devices().await {
            Ok(devices) => {
                if let Ok(json) = serde_json::to_string(&devices) {
                    println!("{json}");
                }
            }
            Err(err) => {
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

    let stdin = io::stdin();
    let cancel = Arc::new(AtomicBool::new(false));

    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }

        let cmd: WorkerCommand = match serde_json::from_str(trimmed) {
            Ok(c) => c,
            Err(err) => {
                emit_event(&WorkerEvent::Error {
                    udid: String::new(),
                    message: format!("invalid command JSON: {err}"),
                });
                continue;
            }
        };

        match cmd {
            WorkerCommand::Shutdown => break,
            WorkerCommand::Cancel => {
                cancel.store(true, Ordering::Relaxed);
            }
            WorkerCommand::Scan {
                udid,
                backup_dir,
                include_videos,
                include_aae,
                mock_source_dir,
            } => {
                cancel.store(false, Ordering::Relaxed);
                let source = match connect_source(&udid, mock_source_dir).await {
                    Ok(s) => s,
                    Err(message) => {
                        emit_event(&WorkerEvent::Error { udid, message });
                        continue;
                    }
                };

                let filter = MediaFilter {
                    include_videos,
                    include_aae,
                };
                match scan_device(source.as_ref(), &udid, &backup_dir, filter).await {
                    Ok((_, items)) => {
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

                        emit_event(&WorkerEvent::ScanComplete {
                            udid,
                            total_files,
                            pending_files,
                            backed_up_files,
                            archived_files,
                            total_pending_bytes,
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
            } => {
                cancel.store(false, Ordering::Relaxed);
                let source = match connect_source(&udid, mock_source_dir).await {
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
                match run_backup(
                    source.as_ref(),
                    &udid,
                    &backup_dir,
                    filter,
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
                let source = match connect_source(&udid, mock_source_dir).await {
                    Ok(s) => s,
                    Err(message) => {
                        emit_event(&WorkerEvent::Error { udid, message });
                        continue;
                    }
                };
                let cache_dir = device_thumb_cache_dir(&udid);
                let _ = prune_thumb_cache(&cache_dir, DEFAULT_THUMB_CACHE_MAX_BYTES);
                if let Ok(results) = generate_thumbnails_batch(
                    source.as_ref(),
                    &cache_dir,
                    backup_dir.as_deref(),
                    &items,
                )
                .await
                {
                    for (remote_path, thumb_path) in results {
                        emit_event(&WorkerEvent::ThumbnailReady {
                            udid: udid.clone(),
                            remote_path,
                            thumb_path,
                        });
                    }
                }
            }
            WorkerCommand::VerifyBackup {
                udid,
                backup_dir,
                prune_orphan_aae,
            } => {
                cancel.store(false, Ordering::Relaxed);
                match verify_backup(&udid, &backup_dir, prune_orphan_aae, Arc::clone(&cancel)).await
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
                        });
                    }
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid,
                        message: err.to_string(),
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
            WorkerCommand::ImportFolder {
                udid,
                backup_dir,
                source_dir,
                include_videos,
                include_aae,
            } => {
                cancel.store(false, Ordering::Relaxed);
                let filter = MediaFilter {
                    include_videos,
                    include_aae,
                };
                let udid_clone = udid.clone();
                match import_existing_backup(
                    &udid,
                    &backup_dir,
                    &source_dir,
                    filter,
                    Arc::clone(&cancel),
                    |ev| emit_event(&ev),
                )
                .await
                {
                    Ok((imported_count, deduped_count, failed_count)) => {
                        emit_event(&WorkerEvent::ImportComplete {
                            udid: udid_clone,
                            imported_count,
                            deduped_count,
                            failed_count,
                        });
                    }
                    Err(err) => emit_event(&WorkerEvent::Error {
                        udid: udid_clone,
                        message: err.to_string(),
                    }),
                }
            }
        }
    }
}

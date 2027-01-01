use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use backup_core::ipc::{WorkerCommand, WorkerEvent};
use tempfile::tempdir;

#[test]
fn worker_process_handles_scan_backup_verify_over_stdio_ipc() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E8888";

    fs::create_dir_all(src_dir.path().join("DCIM/100APPLE")).unwrap();
    fs::write(
        src_dir.path().join("DCIM/100APPLE/IMG_0001.JPG"),
        b"ipc-test-photo",
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_backup-worker");
    let mut child = Command::new(bin)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();

    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();

    let cmds = [
        WorkerCommand::Scan {
            udid: udid.into(),
            backup_dir: dst_dir.path().to_path_buf(),
            include_videos: true,
            include_aae: false,
            mock_source_dir: Some(src_dir.path().to_path_buf()),
        },
        WorkerCommand::StartBackup {
            udid: udid.into(),
            backup_dir: dst_dir.path().to_path_buf(),
            include_videos: true,
            include_aae: false,
            mock_source_dir: Some(src_dir.path().to_path_buf()),
            only_remote_paths: None,
            date_prefix: false,
            organize_by_month: false,
        },
        WorkerCommand::VerifyBackup {
            udid: udid.into(),
            backup_dir: dst_dir.path().to_path_buf(),
            prune_orphan_aae: true,
            sample_limit: None,
        },
        WorkerCommand::Shutdown,
    ];

    for cmd in &cmds {
        writeln!(stdin, "{}", serde_json::to_string(cmd).unwrap()).unwrap();
    }
    stdin.flush().unwrap();
    drop(stdin);

    let events: Vec<WorkerEvent> = BufReader::new(stdout)
        .lines()
        .map_while(Result::ok)
        .filter_map(|line| serde_json::from_str(&line).ok())
        .collect();

    let status = child.wait().unwrap();
    assert!(status.success());

    assert!(events.iter().any(|e| matches!(
        e,
        WorkerEvent::ScanComplete {
            pending_files: 1,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        WorkerEvent::BackupComplete {
            copied_count: 1,
            failed_count: 0,
            ..
        }
    )));
    assert!(events.iter().any(|e| matches!(
        e,
        WorkerEvent::VerifyComplete {
            verified_count: 1,
            missing_count: 0,
            corrupted_count: 0,
            orphan_aae_removed: 0,
            ..
        }
    )));
}

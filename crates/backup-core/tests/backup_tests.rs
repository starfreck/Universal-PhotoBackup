use std::collections::HashSet;
use std::fs;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, UNIX_EPOCH};

use backup_core::BackupError;
use backup_core::device::LocalMockSource;
use backup_core::ipc::FileStatus;
use backup_core::lock::{META_DIR_NAME, UDID_FILE_NAME, ensure_folder_lock};
use backup_core::sync::{
    MediaFilter, available_disk_bytes, delete_photo_from_disk, import_existing_backup, run_backup,
    run_backup_with_options, scan_device, verify_backup,
};
use backup_core::thumbnails::{ensure_thumbnail, generate_thumbnails_batch};
use tempfile::tempdir;

#[test]
fn folder_lock_rejects_different_udid() {
    let dir = tempdir().unwrap();
    let udid_a = "00008130-001A2B3C4D5E001A";
    let udid_b = "00008130-001A2B3C4D5E002B";

    let meta = ensure_folder_lock(dir.path(), udid_a).unwrap();
    assert_eq!(
        fs::read_to_string(meta.join(UDID_FILE_NAME)).unwrap(),
        udid_a
    );

    // Same UDID succeeds.
    ensure_folder_lock(dir.path(), udid_a).unwrap();

    // Different UDID is rejected.
    let err = ensure_folder_lock(dir.path(), udid_b).unwrap_err();
    assert!(matches!(err, BackupError::FolderOwnedByOtherDevice { .. }));
}

#[tokio::test]
async fn incremental_flat_backup_and_collision_handling() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E001A";

    // Create nested DCIM-like structure with raw media + an .AAE sidecar + non-media junk.
    let dcim_100 = src_dir.path().join("DCIM/100APPLE");
    let dcim_101 = src_dir.path().join("DCIM/101APPLE");
    fs::create_dir_all(&dcim_100).unwrap();
    fs::create_dir_all(&dcim_101).unwrap();

    fs::write(dcim_100.join("IMG_0001.HEIC"), b"heic-photo-one").unwrap();
    fs::write(dcim_100.join("IMG_0001.AAE"), b"<plist>edit</plist>").unwrap();
    fs::write(dcim_100.join("ignore.txt"), b"not-media").unwrap();
    // Same filename in a second subfolder (collision case).
    fs::write(dcim_101.join("IMG_0001.HEIC"), b"heic-photo-two-different").unwrap();

    let source = LocalMockSource::new(src_dir.path());
    let cancel = Arc::new(AtomicBool::new(false));

    // Initial scan: 2 pending HEICs (skipping .AAE and .txt).
    let filter = MediaFilter::default();
    let (_, items) = scan_device(&source, udid, dst_dir.path(), filter).await.unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i.status == FileStatus::Pending));

    // First backup: copies 2 files flat into dst_dir root, zero photo subfolders.
    let (copied, skipped, failed) = run_backup(&source, udid, dst_dir.path(), filter, Arc::clone(&cancel), |_| {})
        .await
        .unwrap();
    assert_eq!((copied, skipped, failed), (2, 0, 0));

    // Only .iphone-backup/ exists as hidden metadata dir; both photos are flat at root.
    let mut root_entries: Vec<String> = fs::read_dir(dst_dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    root_entries.sort();
    assert_eq!(root_entries.len(), 3);
    assert!(root_entries.contains(&META_DIR_NAME.to_string()));
    assert!(root_entries.contains(&"IMG_0001.HEIC".to_string()));
    assert!(root_entries.iter().any(|n| n.starts_with("IMG_0001_") && n.ends_with(".HEIC")));

    // Second scan: both show BackedUp.
    let (_, items_after) = scan_device(&source, udid, dst_dir.path(), filter).await.unwrap();
    assert_eq!(items_after.len(), 2);
    assert!(items_after.iter().all(|i| i.status == FileStatus::BackedUp));

    // Second backup: 0 copied, 2 skipped.
    let (copied2, skipped2, failed2) =
        run_backup(&source, udid, dst_dir.path(), filter, cancel, |_| {})
            .await
            .unwrap();
    assert_eq!((copied2, skipped2, failed2), (0, 2, 0));
}

#[tokio::test]
async fn thumbnail_pipeline_caches_jpeg() {
    let src_dir = tempdir().unwrap();
    let cache_dir = tempdir().unwrap();

    // Write a valid 400x400 PNG into mock source.
    let img = image::RgbImage::from_fn(400, 400, |x, y| {
        image::Rgb([(x % 255) as u8, (y % 255) as u8, 128])
    });
    let png_path = src_dir.path().join("IMG_0099.PNG");
    img.save(&png_path).unwrap();

    let source = LocalMockSource::new(src_dir.path());
    let thumb_path = ensure_thumbnail(&source, cache_dir.path(), "/IMG_0099.PNG", 1024, 100, None)
        .await
        .unwrap()
        .expect("PNG should generate a cached thumbnail");

    assert!(thumb_path.exists());
    let decoded = image::open(&thumb_path).unwrap();
    assert!(decoded.width() <= 256 && decoded.height() <= 256);
}

#[tokio::test]
async fn verify_backup_detects_corruption_and_missing() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E0099";

    fs::write(src_dir.path().join("A.JPG"), b"photo-a").unwrap();
    fs::write(src_dir.path().join("B.JPG"), b"photo-b").unwrap();

    let source = LocalMockSource::new(src_dir.path());
    let cancel = Arc::new(AtomicBool::new(false));
    let filter = MediaFilter::default();

    run_backup(&source, udid, dst_dir.path(), filter, Arc::clone(&cancel), |_| {})
        .await
        .unwrap();

    // Corrupt A.JPG and delete B.JPG on disk.
    fs::write(dst_dir.path().join("A.JPG"), b"corrupted").unwrap();
    fs::remove_file(dst_dir.path().join("B.JPG")).unwrap();

    let (verified, missing, corrupted, _) =
        verify_backup(udid, dst_dir.path(), false, Arc::clone(&cancel))
            .await
            .unwrap();
    assert_eq!((verified, missing, corrupted), (0, 1, 1));

    // Next scan should mark both back as Pending.
    let (_, items) = scan_device(&source, udid, dst_dir.path(), filter).await.unwrap();
    assert_eq!(items.len(), 2);
    assert!(items.iter().all(|i| i.status == FileStatus::Pending));
}

#[tokio::test]
async fn deduplicates_identical_content_across_dcim_paths() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E0077";

    let dir_a = src_dir.path().join("DCIM/100APPLE");
    let dir_b = src_dir.path().join("DCIM/102APPLE");
    fs::create_dir_all(&dir_a).unwrap();
    fs::create_dir_all(&dir_b).unwrap();

    // Identical bytes under two different remote paths.
    fs::write(dir_a.join("IMG_0010.JPG"), b"exact-same-photo-bytes").unwrap();
    fs::write(dir_b.join("IMG_0010.JPG"), b"exact-same-photo-bytes").unwrap();

    let source = LocalMockSource::new(src_dir.path());
    let cancel = Arc::new(AtomicBool::new(false));
    let filter = MediaFilter::default();

    run_backup(&source, udid, dst_dir.path(), filter, cancel, |_| {})
        .await
        .unwrap();

    // Only 1 photo file should exist in dst_dir (plus .iphone-backup/).
    let entries: Vec<String> = fs::read_dir(dst_dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(entries.len(), 2);
    assert!(entries.contains(&"IMG_0010.JPG".to_string()));
}

#[tokio::test]
async fn scan_marks_removed_iphone_photos_as_archived() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E0055";

    let photo_path = src_dir.path().join("IMG_0500.JPG");
    fs::write(&photo_path, b"keep-me-forever").unwrap();

    let source = LocalMockSource::new(src_dir.path());
    let cancel = Arc::new(AtomicBool::new(false));
    let filter = MediaFilter::default();

    run_backup(&source, udid, dst_dir.path(), filter, cancel, |_| {})
        .await
        .unwrap();

    // Remove photo from iPhone source.
    fs::remove_file(&photo_path).unwrap();

    let (_, items) = scan_device(&source, udid, dst_dir.path(), filter)
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].status, FileStatus::Archived);
    assert!(dst_dir.path().join("IMG_0500.JPG").exists());
}

#[tokio::test]
async fn delete_photo_and_verify_prune_orphan_aae() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E0066";

    fs::write(src_dir.path().join("IMG_0011.HEIC"), b"heic-data").unwrap();
    fs::write(src_dir.path().join("IMG_0011.AAE"), b"<plist>edit</plist>").unwrap();
    fs::write(src_dir.path().join("IMG_0012.HEIC"), b"heic-data-2").unwrap();
    fs::write(src_dir.path().join("IMG_0012.AAE"), b"<plist>edit2</plist>").unwrap();

    let source = LocalMockSource::new(src_dir.path());
    let cancel = Arc::new(AtomicBool::new(false));
    let filter = MediaFilter {
        include_videos: true,
        include_aae: true,
    };

    run_backup(&source, udid, dst_dir.path(), filter, Arc::clone(&cancel), |_| {})
        .await
        .unwrap();

    // Delete IMG_0011.HEIC with remove_orphan_aae = true -> IMG_0011.AAE is removed too.
    let removed = delete_photo_from_disk(
        udid,
        dst_dir.path(),
        "/IMG_0011.HEIC",
        "IMG_0011.HEIC",
        true,
    )
    .unwrap();
    assert_eq!(removed, 1);
    assert!(!dst_dir.path().join("IMG_0011.HEIC").exists());
    assert!(!dst_dir.path().join("IMG_0011.AAE").exists());

    // Manually delete IMG_0012.HEIC, then run verify_backup with prune_orphan_aae = true.
    fs::remove_file(dst_dir.path().join("IMG_0012.HEIC")).unwrap();
    let (_, missing, _, orphan_removed) =
        verify_backup(udid, dst_dir.path(), true, cancel).await.unwrap();
    assert_eq!(missing, 1);
    assert_eq!(orphan_removed, 1);
    assert!(!dst_dir.path().join("IMG_0012.AAE").exists());
}

#[tokio::test]
async fn prune_orphan_aae_respects_date_prefix_and_collision_suffixes() {
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E0077";
    let meta_dir = backup_core::lock::ensure_folder_lock(dst_dir.path(), udid).unwrap();
    let mut index = backup_core::index::BackupIndex::open(&meta_dir).unwrap();

    // Photo without date prefix, sidecar with date prefix.
    fs::write(dst_dir.path().join("IMG_0020.JPG"), b"jpg").unwrap();
    fs::write(dst_dir.path().join("2024-05-12_IMG_0020.AAE"), b"<plist/>").unwrap();
    // Photo with collision suffix, sidecar without.
    fs::write(dst_dir.path().join("IMG_0021_1798223692_3a05ef96.JPG"), b"jpg2").unwrap();
    fs::write(dst_dir.path().join("IMG_0021.AAE"), b"<plist/>").unwrap();
    // iOS IMG_E / IMG_O pairing.
    fs::write(dst_dir.path().join("IMG_E0022.JPG"), b"jpg3").unwrap();
    fs::write(dst_dir.path().join("IMG_O0022.AAE"), b"<plist/>").unwrap();
    // True orphan.
    fs::write(dst_dir.path().join("IMG_9999.AAE"), b"<plist/>").unwrap();

    let removed = backup_core::sync::prune_orphan_aae(dst_dir.path(), &mut index).unwrap();
    assert_eq!(removed, 1);
    assert!(dst_dir.path().join("2024-05-12_IMG_0020.AAE").exists());
    assert!(dst_dir.path().join("IMG_0021.AAE").exists());
    assert!(dst_dir.path().join("IMG_O0022.AAE").exists());
    assert!(!dst_dir.path().join("IMG_9999.AAE").exists());
}

#[tokio::test]
async fn import_zip_archive_direct_and_nested_deduplicates() {
    use std::io::Write;
    let src_dir = tempdir().unwrap();
    let backup_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E0088";
    let filter = MediaFilter {
        include_videos: true,
        include_aae: false,
    };
    let cancel = Arc::new(AtomicBool::new(false));

    // Seed an existing photo in backup_dir via nested folder import first.
    let existing_folder = src_dir.path().join("existing");
    fs::create_dir_all(&existing_folder).unwrap();
    fs::write(existing_folder.join("IMG_0001.JPG"), b"same-photo-bytes").unwrap();
    let (imp0, dup0, fail0) =
        import_existing_backup(udid, backup_dir.path(), &existing_folder, filter, Arc::clone(&cancel), |_| {})
            .await
            .unwrap();
    assert_eq!((imp0, dup0, fail0), (1, 0, 0));

    // Build a nested .zip containing:
    // - duplicate of IMG_0001.JPG (same bytes, different name)
    // - new unique photo in nested folder
    // - same-name collision with different bytes
    // - __MACOSX junk (must be skipped)
    // - .txt junk (must be skipped)
    let nested_dir = src_dir.path().join("old_archives/2023");
    fs::create_dir_all(&nested_dir).unwrap();
    let zip_path = nested_dir.join("vacation.zip");
    {
        let zf = fs::File::create(&zip_path).unwrap();
        let mut zw = zip::ZipWriter::new(zf);
        let opts = zip::write::SimpleFileOptions::default();

        zw.start_file("nested/COPY_OF_0001.JPG", opts).unwrap();
        zw.write_all(b"same-photo-bytes").unwrap();

        zw.start_file("nested/IMG_0002.HEIC", opts).unwrap();
        zw.write_all(b"unique-heic-bytes").unwrap();

        zw.start_file("IMG_0001.JPG", opts).unwrap();
        zw.write_all(b"different-photo-same-name").unwrap();

        zw.start_file("__MACOSX/._IMG_0002.HEIC", opts).unwrap();
        zw.write_all(b"junk").unwrap();

        zw.start_file("notes.txt", opts).unwrap();
        zw.write_all(b"ignore").unwrap();

        zw.finish().unwrap();
    }

    // 1. Import parent folder containing nested .zip -> imports 2, dedupes 1, fails 0.
    let (imp1, dup1, fail1) = import_existing_backup(
        udid,
        backup_dir.path(),
        &src_dir.path().join("old_archives"),
        filter,
        Arc::clone(&cancel),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!((imp1, dup1, fail1), (2, 1, 0));
    assert!(backup_dir.path().join("IMG_0001.JPG").exists());
    assert!(backup_dir.path().join("IMG_0002.HEIC").exists());

    // 2. Import the .zip file directly again -> all 3 media entries deduped (0 imported).
    let (imp2, dup2, fail2) =
        import_existing_backup(udid, backup_dir.path(), &zip_path, filter, cancel, |_| {})
            .await
            .unwrap();
    assert_eq!((imp2, dup2, fail2), (0, 3, 0));
}

#[tokio::test]
async fn import_skips_appledouble_and_recovers_exif_date_and_supports_clean_cancel() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E00BB";
    let filter = MediaFilter {
        include_videos: true,
        include_aae: false,
    };

    // AppleDouble resource fork outside __MACOSX must be skipped, and real JPG keeps content.
    fs::write(src_dir.path().join("._IMG_0001.JPG"), b"appledouble-junk").unwrap();
    fs::write(src_dir.path().join("IMG_REAL.JPG"), b"real-jpg-bytes").unwrap();

    // Minimal valid TIFF+EXIF inside JPEG APP1 marker with DateTimeOriginal = "2021:07:04 12:00:00".
    let mut exif_jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
    let dt = b"2021:07:04 12:00:00\0";
    // TIFF header (little-endian II*): 0th IFD at offset 8 -> 1 tag (ExifOffset 0x8769) -> Exif IFD at offset 26 -> 1 tag (DateTimeOriginal 0x9003) -> value at offset 44
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"Exif\0\0");
    tiff.extend_from_slice(b"II\x2A\x00\x08\x00\x00\x00"); // little-endian, IFD0 @ 8
    tiff.extend_from_slice(&1u16.to_le_bytes()); // IFD0 count = 1
    tiff.extend_from_slice(&0x8769u16.to_le_bytes()); // ExifIFDPointer
    tiff.extend_from_slice(&4u16.to_le_bytes()); // LONG
    tiff.extend_from_slice(&1u32.to_le_bytes()); // count
    tiff.extend_from_slice(&26u32.to_le_bytes()); // offset to Exif IFD
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
    // Offset 26: Exif IFD
    tiff.extend_from_slice(&1u16.to_le_bytes()); // Exif IFD count = 1
    tiff.extend_from_slice(&0x9003u16.to_le_bytes()); // DateTimeOriginal
    tiff.extend_from_slice(&2u16.to_le_bytes()); // ASCII
    tiff.extend_from_slice(&(dt.len() as u32).to_le_bytes());
    tiff.extend_from_slice(&44u32.to_le_bytes()); // offset to string
    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD
    tiff.extend_from_slice(dt);
    let seg_len = (tiff.len() + 2) as u16;
    exif_jpg.extend_from_slice(&seg_len.to_be_bytes());
    exif_jpg.extend_from_slice(&tiff);
    exif_jpg.extend_from_slice(&[0xFF, 0xD9]);
    fs::write(src_dir.path().join("IMG_EXIF.JPG"), &exif_jpg).unwrap();

    let cancel = Arc::new(AtomicBool::new(false));
    let (imp, dup, fail) = backup_core::sync::import_existing_backup_with_layout(
        udid,
        dst_dir.path(),
        src_dir.path(),
        filter,
        true,
        true,
        Arc::clone(&cancel),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!((imp, dup, fail), (2, 0, 0));
    assert!(!dst_dir.path().join("._IMG_0001.JPG").exists());
    assert!(dst_dir.path().join("2021/07/2021-07-04_IMG_EXIF.JPG").exists());

    // Pre-cancelled run leaves 0 temp files and copies 0 files.
    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
    let (c2, d2, f2) = backup_core::sync::import_existing_backup_with_layout(
        udid,
        dst_dir.path(),
        src_dir.path(),
        filter,
        false,
        false,
        cancel,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!((c2, d2, f2), (0, 0, 0));
    let meta_dir = dst_dir.path().join(META_DIR_NAME);
    let leftovers: Vec<_> = fs::read_dir(&meta_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("tmp_"))
        .collect();
    assert!(leftovers.is_empty());
}

#[tokio::test]
async fn offline_folder_scan_works_without_connected_device() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E00CC";
    fs::write(src_dir.path().join("IMG_OFFLINE.JPG"), b"offline-photo").unwrap();

    let source = LocalMockSource::new(src_dir.path());
    let cancel = Arc::new(AtomicBool::new(false));
    let filter = MediaFilter {
        include_videos: true,
        include_aae: false,
    };
    run_backup(&source, udid, dst_dir.path(), filter, cancel, |_| {})
        .await
        .unwrap();

    let (_, items) = backup_core::sync::scan_offline_folder(udid, dst_dir.path(), filter).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].file_name, "IMG_OFFLINE.JPG");
    assert_eq!(items[0].status, backup_core::ipc::FileStatus::Archived);
}

#[tokio::test]
async fn legacy_db_migrates_safely_and_coexists_with_year_month_layout() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E0099";

    // Simulate a legacy v0 backup folder + v0 SQLite database (no user_version, flat file).
    let meta_dir = backup_core::lock::ensure_folder_lock(dst_dir.path(), udid).unwrap();
    let legacy_bytes = b"legacy-flat-photo-bytes";
    let legacy_hash = blake3::hash(legacy_bytes).to_hex().to_string();
    fs::write(dst_dir.path().join("IMG_LEGACY.JPG"), legacy_bytes).unwrap();
    fs::write(src_dir.path().join("IMG_LEGACY.JPG"), legacy_bytes).unwrap();
    fs::write(src_dir.path().join("IMG_NEW.HEIC"), b"new-2025-heic-bytes").unwrap();

    // Ensure mtime matches DB exactly for IMG_LEGACY.JPG.
    let legacy_mtime = fs::metadata(src_dir.path().join("IMG_LEGACY.JPG"))
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;

    {
        let conn = rusqlite::Connection::open(meta_dir.join("index.db")).unwrap();
        conn.execute_batch(
            "CREATE TABLE backed_up_files (
                 remote_path  TEXT PRIMARY KEY,
                 file_size    INTEGER NOT NULL,
                 mtime_secs   INTEGER NOT NULL,
                 blake3_hex   TEXT NOT NULL,
                 dest_name    TEXT NOT NULL,
                 backed_up_at INTEGER NOT NULL
             );
             CREATE TABLE dcim_dir_cache (
                 dir_path    TEXT PRIMARY KEY,
                 mtime_secs  INTEGER NOT NULL,
                 entry_count INTEGER NOT NULL
             );
             PRAGMA user_version = 0;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO backed_up_files VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                "/IMG_LEGACY.JPG",
                legacy_bytes.len() as i64,
                legacy_mtime,
                legacy_hash,
                "IMG_LEGACY.JPG",
                1700000000i64,
            ],
        )
        .unwrap();
    }

    // Run incremental backup with organize_by_month = true:
    // 1. Pre-migration backup index.db.bak-v0 is created.
    // 2. Old flat IMG_LEGACY.JPG is skipped (not broken/re-copied).
    // 3. New IMG_NEW.HEIC goes cleanly into YYYY/MM/IMG_NEW.HEIC.
    let source = LocalMockSource::new(src_dir.path());
    let cancel = Arc::new(AtomicBool::new(false));
    let filter = MediaFilter {
        include_videos: true,
        include_aae: false,
    };
    let (copied, skipped, failed) = backup_core::sync::run_backup_with_layout(
        &source,
        udid,
        dst_dir.path(),
        filter,
        None,
        false,
        true,
        Arc::clone(&cancel),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!((copied, skipped, failed), (1, 1, 0));
    assert!(meta_dir.join("index.db.bak-v0").exists());
    assert!(dst_dir.path().join("IMG_LEGACY.JPG").exists());

    let (verified, missing, corrupted, _) =
        verify_backup(udid, dst_dir.path(), false, Arc::clone(&cancel))
            .await
            .unwrap();
    assert_eq!((verified, missing, corrupted), (2, 0, 0));

    // Safe explicit migration of all remaining flat files to YYYY/MM/, then verify again.
    let moved = backup_core::sync::migrate_backup_layout(udid, dst_dir.path(), true, false).unwrap();
    assert_eq!(moved, 1);
    assert!(!dst_dir.path().join("IMG_LEGACY.JPG").exists());
    let (verified2, missing2, corrupted2, _) =
        verify_backup(udid, dst_dir.path(), false, cancel)
            .await
            .unwrap();
    assert_eq!((verified2, missing2, corrupted2), (2, 0, 0));
}

#[tokio::test]
async fn free_up_device_space_verifies_local_blake3_before_deleting() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E00AA";

    fs::write(src_dir.path().join("IMG_SAFE.JPG"), b"verified-photo").unwrap();
    fs::write(src_dir.path().join("IMG_CORRUPT.JPG"), b"good-photo").unwrap();

    let source = LocalMockSource::new(src_dir.path());
    let cancel = Arc::new(AtomicBool::new(false));
    let filter = MediaFilter {
        include_videos: true,
        include_aae: false,
    };
    run_backup(&source, udid, dst_dir.path(), filter, Arc::clone(&cancel), |_| {})
        .await
        .unwrap();

    // Corrupt local copy of IMG_CORRUPT.JPG on disk so live BLAKE3 check refuses to delete from phone.
    fs::write(dst_dir.path().join("IMG_CORRUPT.JPG"), b"corrupted").unwrap();

    let (deleted, failed, freed) = backup_core::sync::delete_from_device_verified(
        &source,
        udid,
        dst_dir.path(),
        &["/IMG_SAFE.JPG".into(), "/IMG_CORRUPT.JPG".into()],
        Arc::clone(&cancel),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(failed, 1);
    assert_eq!(freed, b"verified-photo".len() as u64);
    assert!(!src_dir.path().join("IMG_SAFE.JPG").exists());
    assert!(src_dir.path().join("IMG_CORRUPT.JPG").exists());
    assert!(dst_dir.path().join("IMG_SAFE.JPG").exists());
}

#[tokio::test]
async fn import_existing_backup_deduplicates_with_current_and_future_iphone_sync() {
    let manual_old_dir = tempdir().unwrap();
    let iphone_dir = tempdir().unwrap();
    let backup_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E0044";

    // Old manual backup has 2 photos (nested in a subfolder) + 1 duplicate inside itself.
    fs::create_dir_all(manual_old_dir.path().join("2024_Trip")).unwrap();
    fs::write(
        manual_old_dir.path().join("2024_Trip/IMG_0001.JPG"),
        b"shared-photo-already-backed-up",
    )
    .unwrap();
    fs::write(
        manual_old_dir.path().join("2024_Trip/IMG_0002.JPG"),
        b"old-only-photo",
    )
    .unwrap();
    fs::write(
        manual_old_dir.path().join("IMG_0001_copy.JPG"),
        b"shared-photo-already-backed-up",
    )
    .unwrap();

    let cancel = Arc::new(AtomicBool::new(false));
    let filter = MediaFilter::default();

    let (imported, deduped, failed) = import_existing_backup(
        udid,
        backup_dir.path(),
        manual_old_dir.path(),
        filter,
        Arc::clone(&cancel),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!((imported, deduped, failed), (2, 1, 0));

    // Now iPhone still has IMG_0001.JPG (same bytes) + one brand-new IMG_0003.JPG.
    fs::write(
        iphone_dir.path().join("IMG_0001.JPG"),
        b"shared-photo-already-backed-up",
    )
    .unwrap();
    fs::write(iphone_dir.path().join("IMG_0003.JPG"), b"brand-new-photo").unwrap();

    let source = LocalMockSource::new(iphone_dir.path());
    run_backup(&source, udid, backup_dir.path(), filter, cancel, |_| {})
        .await
        .unwrap();

    // Only 3 unique photo files + .iphone-backup/ should exist in backup_dir (no duplicate IMG_0001).
    let mut entries: Vec<String> = fs::read_dir(backup_dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
        .collect();
    entries.sort();
    assert_eq!(entries.len(), 4);
    assert!(entries.contains(&"IMG_0001.JPG".to_string()));
    assert!(entries.contains(&"IMG_0002.JPG".to_string()));
    assert!(entries.contains(&"IMG_0003.JPG".to_string()));
}

#[tokio::test]
async fn preserves_mtime_supports_date_prefix_selective_backup_and_skips_remote_mov_thumbs() {
    let src_dir = tempdir().unwrap();
    let dst_dir = tempdir().unwrap();
    let cache_dir = tempdir().unwrap();
    let udid = "00008130-001A2B3C4D5E0033";

    let photo_a = src_dir.path().join("IMG_1001.JPG");
    let photo_b = src_dir.path().join("IMG_1002.JPG");
    let mov_c = src_dir.path().join("IMG_1003.MOV");
    fs::write(&photo_a, b"photo-alpha").unwrap();
    fs::write(&photo_b, b"photo-beta").unwrap();
    fs::write(&mov_c, vec![0u8; 256 * 1024]).unwrap();

    // Pin photo_a mtime to 2024-03-15 00:00:00 UTC (1710460800).
    let pinned = UNIX_EPOCH + Duration::from_secs(1_710_460_800);
    fs::File::options().write(true).open(&photo_a).unwrap().set_modified(pinned).unwrap();

    // Free space preflight check returns a sane positive number.
    assert!(available_disk_bytes(dst_dir.path()).unwrap() > 0);

    // Remote .MOV without local copy must return empty without crashing/OOM.
    let source = LocalMockSource::new(src_dir.path());
    let thumbs = generate_thumbnails_batch(
        &source,
        cache_dir.path(),
        None,
        &[("/IMG_1003.MOV".into(), 256 * 1024, 1_710_460_800, None)],
    )
    .await
    .unwrap();
    assert!(thumbs.is_empty());

    // Selective backup of only photo_a with date_prefix = true.
    let only = HashSet::from(["/IMG_1001.JPG".to_string()]);
    let cancel = Arc::new(AtomicBool::new(false));
    let (copied, _, _) = run_backup_with_options(
        &source,
        udid,
        dst_dir.path(),
        MediaFilter::default(),
        Some(&only),
        true,
        cancel,
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(copied, 1);

    let dated = dst_dir.path().join("2024-03-15_IMG_1001.JPG");
    assert!(dated.exists());
    assert!(!dst_dir.path().join("2024-03-15_IMG_1002.JPG").exists());
    let copied_mtime = fs::metadata(&dated)
        .unwrap()
        .modified()
        .unwrap()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    assert_eq!(copied_mtime, 1_710_460_800);
}

#[tokio::test]
async fn import_folder_delete_source_after_blake3_verification() {
    use backup_core::sync::import_existing_backup_with_delete;

    let backup = tempfile::tempdir().unwrap();
    let import_src = tempfile::tempdir().unwrap();
    let udid = "00008140-DELSRC0001";

    let keep_bytes = b"photo-already-in-backup";
    let new_bytes = b"new-photo-from-external-drive";

    // Seed an existing backup copy to test duplicate verified deletion.
    let seed_dir = tempfile::tempdir().unwrap();
    fs::write(seed_dir.path().join("EXISTING.JPG"), keep_bytes).unwrap();
    let seed_src = LocalMockSource::new(seed_dir.path());
    run_backup(
        &seed_src,
        udid,
        backup.path(),
        MediaFilter::default(),
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await
    .unwrap();

    // Put a duplicate, a new photo, an unsupported file, and a .zip archive in import_src.
    let dup_src = import_src.path().join("DUP_COPY.JPG");
    let new_src = import_src.path().join("NEW_PHOTO.JPG");
    let txt_src = import_src.path().join("notes.txt");
    let zip_src = import_src.path().join("archive.zip");
    fs::write(&dup_src, keep_bytes).unwrap();
    fs::write(&new_src, new_bytes).unwrap();
    fs::write(&txt_src, b"keep this non-media file").unwrap();
    {
        let file = fs::File::create(&zip_src).unwrap();
        let mut zw = zip::ZipWriter::new(file);
        zw.start_file("ZIP_IMG.JPG", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zw, b"inside-zip-bytes").unwrap();
        zw.finish().unwrap();
    }

    // With delete_source = false, nothing is removed from source.
    let (imp, dup, fail, del) = import_existing_backup_with_delete(
        udid,
        backup.path(),
        import_src.path(),
        MediaFilter::default(),
        false,
        false,
        false,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!((imp, dup, fail, del), (2, 1, 0, 0));
    assert!(dup_src.exists());
    assert!(new_src.exists());
    assert!(txt_src.exists());
    assert!(zip_src.exists());

    // Now with delete_source = true, verified loose media files and clean-only archive.zip are deleted,
    // while non-media notes.txt remains untouched.
    let (imp2, dup2, fail2, del2) = import_existing_backup_with_delete(
        udid,
        backup.path(),
        import_src.path(),
        MediaFilter::default(),
        false,
        false,
        true,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!((imp2, dup2, fail2, del2), (0, 3, 0, 3));
    assert!(!dup_src.exists());
    assert!(!new_src.exists());
    assert!(!zip_src.exists());
    assert!(txt_src.exists());
    assert!(backup.path().join("NEW_PHOTO.JPG").exists());
    assert!(backup.path().join("ZIP_IMG.JPG").exists());
}

#[tokio::test]
async fn import_zip_delete_only_when_100_percent_verified_and_keeps_on_failure() {
    use backup_core::sync::import_existing_backup_with_report;
    use std::io::Write;

    let backup = tempfile::tempdir().unwrap();
    let src_dir = tempfile::tempdir().unwrap();
    let udid = "00008140-ZIPDEL0001";

    // 1. Clean archive (only supported media) -> deleted after BLAKE3 verification.
    let clean_zip = src_dir.path().join("clean_only.zip");
    {
        let f = fs::File::create(&clean_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file("DCIM/CLEAN_1.JPG", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"clean-photo-1").unwrap();
        zw.finish().unwrap();
    }
    let clean_report = import_existing_backup_with_report(
        udid,
        backup.path(),
        &clean_zip,
        MediaFilter::default(),
        false,
        false,
        true,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(clean_report.imported_count, 1);
    assert_eq!(clean_report.failed_count, 0);
    assert_eq!(clean_report.deleted_source_count, 1);
    assert!(clean_report.errors.is_empty());
    assert!(!clean_zip.exists());
    assert!(backup.path().join("CLEAN_1.JPG").exists());

    // 2. Archive containing a non-media file -> imports photo, keeps .zip with clear reason.
    let mixed_zip = src_dir.path().join("mixed_notes.zip");
    {
        let f = fs::File::create(&mixed_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file("MIXED_1.JPG", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"mixed-photo-1").unwrap();
        zw.start_file("notes.txt", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"keep archive").unwrap();
        zw.finish().unwrap();
    }
    let mixed_report = import_existing_backup_with_report(
        udid,
        backup.path(),
        &mixed_zip,
        MediaFilter::default(),
        false,
        false,
        true,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(mixed_report.imported_count, 1);
    assert_eq!(mixed_report.failed_count, 0);
    assert_eq!(mixed_report.deleted_source_count, 0);
    assert!(mixed_zip.exists());
    assert!(
        mixed_report
            .errors
            .iter()
            .any(|e| e.contains("non-media") && e.contains("mixed_notes.zip"))
    );

    // 3. Archive with 1 valid photo and 1 corrupted entry -> imports good photo, keeps whole .zip with error.
    let bad_zip = src_dir.path().join("partial_corrupt.zip");
    {
        let f = fs::File::create(&bad_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        zw.start_file("GOOD_IN_BAD.JPG", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"good-bytes-payload").unwrap();
        zw.start_file("BROKEN_PAYLOAD.JPG", zip::write::SimpleFileOptions::default())
            .unwrap();
        zw.write_all(b"AAAA-WILL-CORRUPT-THIS-ENTRY-WITH-UNIQUE-MARKER-ZZZZ")
            .unwrap();
        zw.finish().unwrap();
    }
    // Corrupt stored/deflated bytes of the second file by overwriting near the marker or CRC/central dir?
    // Store uncompressed (`Stored`) so overwriting the exact bytes corrupts CRC32 cleanly!
    {
        let f = fs::File::create(&bad_zip).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zw.start_file("GOOD_IN_BAD.JPG", opts).unwrap();
        zw.write_all(b"good-bytes-payload").unwrap();
        zw.start_file("BROKEN_PAYLOAD.JPG", opts).unwrap();
        zw.write_all(b"CORRUPT_TARGET_UNIQUE_MARKER_12345").unwrap();
        zw.finish().unwrap();
    }
    let mut raw = fs::read(&bad_zip).unwrap();
    let needle = b"CORRUPT_TARGET_UNIQUE_MARKER_12345";
    let pos = raw
        .windows(needle.len())
        .position(|w| w == needle)
        .expect("marker present");
    raw[pos] ^= 0xFF;
    fs::write(&bad_zip, &raw).unwrap();

    let bad_report = import_existing_backup_with_report(
        udid,
        backup.path(),
        &bad_zip,
        MediaFilter::default(),
        false,
        false,
        true,
        Arc::new(AtomicBool::new(false)),
        |_| {},
    )
    .await
    .unwrap();
    assert_eq!(bad_report.imported_count, 1);
    assert_eq!(bad_report.failed_count, 1);
    assert_eq!(bad_report.deleted_source_count, 0);
    assert!(bad_zip.exists());
    assert!(backup.path().join("GOOD_IN_BAD.JPG").exists());
    assert!(
        bad_report
            .errors
            .iter()
            .any(|e| e.contains("failed to import") && e.contains("partial_corrupt.zip"))
    );
}

#[test]
fn migrates_legacy_iphone_backup_dir_to_uphotobackup() {
    let dir = tempdir().unwrap();
    let legacy = dir.path().join(".iphone-backup");
    let current = dir.path().join(".uphotobackup");
    let udid = "00008140-MIGRATE0001";

    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("udid"), udid).unwrap();
    fs::write(legacy.join("index.db"), b"dummy-db").unwrap();

    let resolved = ensure_folder_lock(dir.path(), udid).unwrap();
    assert_eq!(resolved, current);
    assert!(current.exists());
    assert!(!legacy.exists());
    assert_eq!(fs::read_to_string(current.join("udid")).unwrap(), udid);
    assert_eq!(fs::read(current.join("index.db")).unwrap(), b"dummy-db");

    // If both exist, keep both untouched and return .uphotobackup.
    fs::create_dir_all(&legacy).unwrap();
    fs::write(legacy.join("udid"), "legacy-marker").unwrap();
    let resolved2 = ensure_folder_lock(dir.path(), udid).unwrap();
    assert_eq!(resolved2, current);
    assert!(current.exists());
    assert!(legacy.exists());
}

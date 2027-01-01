use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, ReadBuf};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use tokio::sync::Mutex;

use crate::BackupError;
use crate::device::{BoxedAsyncRead, ConnectedDevice, MediaSource, RemoteMediaFile};
use crate::index::KnownFile;
use crate::sync::MediaFilter;

pub const ANDROID_UDID_PREFIX: &str = "android:";
const APPLE_USB_VID: u16 = 0x05AC;
const CURATED_ROOTS: &[&str] = &["dcim", "pictures", "movies", "download", "downloads"];

/// Returns true if `udid` identifies an Android device managed by this module.
pub fn is_android_udid(udid: &str) -> bool {
    udid.starts_with(ANDROID_UDID_PREFIX)
}

/// Returns true if `vid` belongs to Apple (`0x05AC`), which must stay on `usbmuxd`/AFC.
pub fn is_apple_usb_vendor(vid: u16) -> bool {
    vid == APPLE_USB_VID
}

/// Returns true if a Windows WPD PnP ID belongs to an external/internal storage drive or
/// volume (HDD, SSD, USB flash drive, SD card reader) rather than a real USB MTP phone.
pub fn is_non_phone_wpd_pnp(pnp_id: &str) -> bool {
    let lower = pnp_id.to_ascii_lowercase();
    lower.contains("wpdbusenum")
        || lower.contains("usbstor")
        || lower.contains("storage#volume")
        || lower.contains("scsi#disk")
        || lower.contains("disk&ven_")
        || !lower.contains("usb#vid_")
}

/// Builds a stable `android:` UDID from USB/WPD serial, or falls back to a deterministic VID/PID/model hash.
pub fn make_android_udid(
    serial: Option<&str>,
    manufacturer: Option<&str>,
    product: Option<&str>,
    vid: u16,
    pid: u16,
) -> String {
    if let Some(raw) = serial {
        let cleaned = sanitize_udid_part(raw);
        if !cleaned.is_empty() && !looks_like_placeholder_serial(&cleaned) {
            return format!("{ANDROID_UDID_PREFIX}{cleaned}");
        }
    }
    let mut hasher = blake3::Hasher::new();
    hasher.update(&vid.to_le_bytes());
    hasher.update(&pid.to_le_bytes());
    hasher.update(manufacturer.unwrap_or("").trim().as_bytes());
    hasher.update(b":");
    hasher.update(product.unwrap_or("").trim().as_bytes());
    let hex = hasher.finalize().to_hex();
    format!("{ANDROID_UDID_PREFIX}dev-{}", &hex[..16])
}

fn looks_like_placeholder_serial(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower == "0123456789abcdef" || lower == "unknown" || lower.chars().all(|c| c == '0')
}

fn sanitize_udid_part(raw: &str) -> String {
    raw.trim()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect()
}

fn format_android_display_name(
    manufacturer: Option<&str>,
    product: Option<&str>,
    fallback: &str,
) -> String {
    let mfg = manufacturer.map(str::trim).unwrap_or("");
    let prod = product.map(str::trim).unwrap_or("");
    match (mfg.is_empty(), prod.is_empty()) {
        (true, true) => {
            if fallback.trim().is_empty() {
                "Android Phone".to_string()
            } else {
                fallback.trim().to_string()
            }
        }
        (true, false) => prod.to_string(),
        (false, true) => format!("{mfg} Android"),
        (false, false) => {
            if prod
                .to_ascii_lowercase()
                .starts_with(&mfg.to_ascii_lowercase())
            {
                prod.to_string()
            } else {
                format!("{mfg} {prod}")
            }
        }
    }
}

/// Returns true if `name` is one of the curated user media roots at the top level of an Android storage.
pub fn is_curated_android_root(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    CURATED_ROOTS.contains(&lower.as_str())
}

/// Returns true for hidden folders/files, AppleDouble sidecars, `.nomedia`, thumbnails, and Android app caches.
pub fn should_skip_android_entry(name: &str, is_dir: bool) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return true;
    }
    if trimmed.starts_with('.') {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if is_dir && matches!(lower.as_str(), "android" | "lost.dir" | ".thumbnails") {
        return true;
    }
    false
}

/// Formats a normalized remote path `"/<storage>/<rel...>"` stored in the backup index.
pub fn format_android_remote_path(storage_label: &str, rel_segments: &[&str]) -> String {
    let clean_storage = sanitize_segment(storage_label);
    let storage_part = if clean_storage.is_empty() {
        "Internal"
    } else {
        clean_storage.as_str()
    };
    let mut out = format!("/{storage_part}");
    for seg in rel_segments {
        let s = seg.trim_matches('/');
        if !s.is_empty() {
            out.push('/');
            out.push_str(s);
        }
    }
    out
}

fn sanitize_segment(raw: &str) -> String {
    raw.trim()
        .replace(['/', '\\', '\0'], "_")
        .trim_matches('_')
        .to_string()
}

// ============================================================================
// Shared PTP / MTP binary codecs (used by USB MTP backend & unit tests)
// ============================================================================

#[allow(dead_code)]
const PTP_CONTAINER_COMMAND: u16 = 1;
#[allow(dead_code)]
const PTP_CONTAINER_DATA: u16 = 2;
#[allow(dead_code)]
const PTP_CONTAINER_RESPONSE: u16 = 3;
#[allow(dead_code)]
const PTP_CONTAINER_EVENT: u16 = 4;

#[allow(dead_code)]
const PTP_OP_GET_DEVICE_INFO: u16 = 0x1001;
#[allow(dead_code)]
const PTP_OP_OPEN_SESSION: u16 = 0x1002;
#[allow(dead_code)]
const PTP_OP_CLOSE_SESSION: u16 = 0x1003;
#[allow(dead_code)]
const PTP_OP_GET_STORAGE_IDS: u16 = 0x1004;
#[allow(dead_code)]
const PTP_OP_GET_STORAGE_INFO: u16 = 0x1005;
#[allow(dead_code)]
const PTP_OP_GET_OBJECT_HANDLES: u16 = 0x1007;
#[allow(dead_code)]
const PTP_OP_GET_OBJECT_INFO: u16 = 0x1008;
#[allow(dead_code)]
const PTP_OP_GET_OBJECT: u16 = 0x1009;
#[allow(dead_code)]
const PTP_OP_DELETE_OBJECT: u16 = 0x100B;
#[allow(dead_code)]
const PTP_OP_GET_PARTIAL_OBJECT: u16 = 0x101B;
#[allow(dead_code)]
const MTP_OP_GET_OBJECT_PROP_VALUE: u16 = 0x9803;
#[allow(dead_code)]
const MTP_PROP_OBJECT_SIZE: u16 = 0xDC04;

#[allow(dead_code)]
const PTP_RESP_OK: u16 = 0x2001;
#[allow(dead_code)]
const PTP_RESP_OPERATION_NOT_SUPPORTED: u16 = 0x2005;
#[allow(dead_code)]
const PTP_RESP_DEVICE_BUSY: u16 = 0x2019;
#[allow(dead_code)]
const PTP_RESP_SESSION_ALREADY_OPEN: u16 = 0x201E;

#[allow(dead_code)]
const PTP_FORMAT_ASSOCIATION: u16 = 0x3001;
#[allow(dead_code)]
const PTP_PARENT_ROOT: u32 = 0xFFFF_FFFF;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtpDeviceInfo {
    pub operations_supported: Vec<u16>,
    pub manufacturer: String,
    pub model: String,
    pub device_version: String,
    pub serial_number: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PtpObjectInfo {
    pub storage_id: u32,
    pub object_format: u16,
    pub compressed_size: u32,
    pub parent_object: u32,
    pub filename: String,
    pub capture_date_secs: i64,
    pub modification_date_secs: i64,
}

#[allow(dead_code)]
fn build_ptp_command(op: u16, tx_id: u32, params: &[u32]) -> Vec<u8> {
    let total_len = 12 + params.len() * 4;
    let mut buf = Vec::with_capacity(total_len);
    buf.extend_from_slice(&(total_len as u32).to_le_bytes());
    buf.extend_from_slice(&PTP_CONTAINER_COMMAND.to_le_bytes());
    buf.extend_from_slice(&op.to_le_bytes());
    buf.extend_from_slice(&tx_id.to_le_bytes());
    for &p in params {
        buf.extend_from_slice(&p.to_le_bytes());
    }
    buf
}

fn read_u16_le(data: &[u8], off: &mut usize) -> Option<u16> {
    let bytes: [u8; 2] = data.get(*off..*off + 2)?.try_into().ok()?;
    *off += 2;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_le(data: &[u8], off: &mut usize) -> Option<u32> {
    let bytes: [u8; 4] = data.get(*off..*off + 4)?.try_into().ok()?;
    *off += 4;
    Some(u32::from_le_bytes(bytes))
}

#[allow(dead_code)]
fn read_u64_le(data: &[u8], off: &mut usize) -> Option<u64> {
    let bytes: [u8; 8] = data.get(*off..*off + 8)?.try_into().ok()?;
    *off += 8;
    Some(u64::from_le_bytes(bytes))
}

pub fn parse_ptp_string(data: &[u8], off: &mut usize) -> Option<String> {
    let num_chars = *data.get(*off)? as usize;
    *off += 1;
    if num_chars == 0 {
        return Some(String::new());
    }
    let byte_len = num_chars * 2;
    let slice = data.get(*off..*off + byte_len)?;
    *off += byte_len;
    let mut u16s = Vec::with_capacity(num_chars);
    for chunk in slice.chunks_exact(2) {
        let code = u16::from_le_bytes([chunk[0], chunk[1]]);
        if code == 0 {
            break;
        }
        u16s.push(code);
    }
    Some(String::from_utf16_lossy(&u16s))
}

pub fn parse_ptp_u16_array(data: &[u8], off: &mut usize) -> Option<Vec<u16>> {
    let count = read_u32_le(data, off)? as usize;
    let byte_len = count.checked_mul(2)?;
    let slice = data.get(*off..*off + byte_len)?;
    *off += byte_len;
    Some(
        slice
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect(),
    )
}

pub fn parse_ptp_u32_array(data: &[u8]) -> Option<Vec<u32>> {
    let mut off = 0;
    let count = read_u32_le(data, &mut off)? as usize;
    let byte_len = count.checked_mul(4)?;
    let slice = data.get(off..off + byte_len)?;
    Some(
        slice
            .chunks_exact(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
    )
}

pub fn parse_ptp_device_info(data: &[u8]) -> Option<PtpDeviceInfo> {
    let mut off = 0;
    let _standard_version = read_u16_le(data, &mut off)?;
    let _vendor_ext_id = read_u32_le(data, &mut off)?;
    let _vendor_ext_version = read_u16_le(data, &mut off)?;
    let _vendor_ext_desc = parse_ptp_string(data, &mut off)?;
    let _functional_mode = read_u16_le(data, &mut off)?;
    let operations_supported = parse_ptp_u16_array(data, &mut off)?;
    let _events_supported = parse_ptp_u16_array(data, &mut off)?;
    let _device_props_supported = parse_ptp_u16_array(data, &mut off)?;
    let _capture_formats = parse_ptp_u16_array(data, &mut off)?;
    let _image_formats = parse_ptp_u16_array(data, &mut off)?;
    let manufacturer = parse_ptp_string(data, &mut off).unwrap_or_default();
    let model = parse_ptp_string(data, &mut off).unwrap_or_default();
    let device_version = parse_ptp_string(data, &mut off).unwrap_or_default();
    let serial_number = parse_ptp_string(data, &mut off).unwrap_or_default();
    Some(PtpDeviceInfo {
        operations_supported,
        manufacturer,
        model,
        device_version,
        serial_number,
    })
}

pub fn parse_ptp_storage_label(data: &[u8], storage_id: u32) -> String {
    if data.len() < 27 {
        return format!("Storage-{storage_id:08X}");
    }
    let mut off = 26;
    let desc = parse_ptp_string(data, &mut off).unwrap_or_default();
    let vol = parse_ptp_string(data, &mut off).unwrap_or_default();
    let chosen = if !desc.trim().is_empty() {
        desc.trim().to_string()
    } else if !vol.trim().is_empty() {
        vol.trim().to_string()
    } else {
        format!("Storage-{storage_id:08X}")
    };
    chosen
}

pub fn parse_ptp_object_info(data: &[u8]) -> Option<PtpObjectInfo> {
    if data.len() < 53 {
        return None;
    }
    let mut off = 0;
    let storage_id = read_u32_le(data, &mut off)?;
    let object_format = read_u16_le(data, &mut off)?;
    let _protection_status = read_u16_le(data, &mut off)?;
    let compressed_size = read_u32_le(data, &mut off)?;
    // Skip thumb format/size/w/h + image w/h/depth = 7 * 4 + 2? Wait: thumb_format is u16 (2), then 6 u32s (24) = 26 bytes -> offset 12 + 26 = 38.
    off = 38;
    let parent_object = read_u32_le(data, &mut off)?;
    off = 52;
    let filename = parse_ptp_string(data, &mut off)?;
    let capture_raw = parse_ptp_string(data, &mut off).unwrap_or_default();
    let mod_raw = parse_ptp_string(data, &mut off).unwrap_or_default();
    Some(PtpObjectInfo {
        storage_id,
        object_format,
        compressed_size,
        parent_object,
        filename,
        capture_date_secs: parse_ptp_datetime(&capture_raw),
        modification_date_secs: parse_ptp_datetime(&mod_raw),
    })
}

/// Parses PTP/MTP datetime (`"YYYYMMDDThhmmss(.s)(Z|+/-hhmm)"`) into Unix epoch seconds.
pub fn parse_ptp_datetime(raw: &str) -> i64 {
    let s = raw.trim();
    if s.len() < 15 || s.as_bytes().get(8) != Some(&b'T') {
        return 0;
    }
    let Ok(year) = s[0..4].parse::<i64>() else {
        return 0;
    };
    let Ok(month) = s[4..6].parse::<i64>() else {
        return 0;
    };
    let Ok(day) = s[6..8].parse::<i64>() else {
        return 0;
    };
    let Ok(hour) = s[9..11].parse::<i64>() else {
        return 0;
    };
    let Ok(min) = s[11..13].parse::<i64>() else {
        return 0;
    };
    let Ok(sec) = s[13..15].parse::<i64>() else {
        return 0;
    };
    if !(1970..=2100).contains(&year)
        || !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || min > 59
        || sec > 59
    {
        return 0;
    }
    let days = days_from_civil(year, month, day);
    days * 86_400 + hour * 3600 + min * 60 + sec
}

// Howard Hinnant algorithm: days since 1970-01-01.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(target_os = "windows")]
fn ole_date_to_unix_secs(ole_days: f64) -> i64 {
    if !ole_days.is_finite() || ole_days < 25_569.0 {
        return 0;
    }
    ((ole_days - 25_569.0) * 86_400.0).round() as i64
}

// ============================================================================
// Async channel reader for streaming MTP / WPD object bytes
// ============================================================================

#[allow(dead_code)]
struct ChannelAsyncRead {
    rx: tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>,
    current: Vec<u8>,
    pos: usize,
}

#[allow(dead_code)]
impl ChannelAsyncRead {
    fn new(rx: tokio::sync::mpsc::Receiver<std::io::Result<Vec<u8>>>) -> Self {
        Self {
            rx,
            current: Vec::new(),
            pos: 0,
        }
    }
}

impl AsyncRead for ChannelAsyncRead {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        loop {
            if self.pos < self.current.len() {
                let avail = &self.current[self.pos..];
                let to_copy = avail.len().min(buf.remaining());
                buf.put_slice(&avail[..to_copy]);
                self.pos += to_copy;
                if self.pos >= self.current.len() {
                    self.current.clear();
                    self.pos = 0;
                }
                return Poll::Ready(Ok(()));
            }
            match self.rx.poll_recv(cx) {
                Poll::Ready(Some(Ok(chunk))) => {
                    if chunk.is_empty() {
                        continue;
                    }
                    self.current = chunk;
                    self.pos = 0;
                }
                Poll::Ready(Some(Err(err))) => {
                    return Poll::Ready(Err(err));
                }
                Poll::Ready(None) => {
                    return Poll::Ready(Ok(()));
                }
                Poll::Pending => return Poll::Pending,
            }
        }
    }
}

// ============================================================================
// Linux GVfs / KIO mounted MTP helper (checked before raw nusb on Linux)
// ============================================================================

#[cfg(target_os = "linux")]
mod gvfs {
    use std::path::{Path, PathBuf};
    use std::time::UNIX_EPOCH;

    use crate::BackupError;
    use crate::device::{ConnectedDevice, RemoteMediaFile};
    use crate::sync::{MediaFilter, is_supported_media};

    use super::{
        ANDROID_UDID_PREFIX, format_android_remote_path, is_curated_android_root,
        sanitize_udid_part, should_skip_android_entry,
    };

    #[derive(Debug, Clone)]
    pub struct GvfsMount {
        pub dir_name: String,
        pub path: PathBuf,
        pub udid: String,
        pub display_name: String,
    }

    pub fn gvfs_base_dirs() -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Ok(runtime) = std::env::var("XDG_RUNTIME_DIR") {
            let p = PathBuf::from(runtime).join("gvfs");
            if p.is_dir() {
                out.push(p);
            }
        }
        let uid = unsafe { libc::geteuid() };
        let fallback = PathBuf::from(format!("/run/user/{uid}/gvfs"));
        if fallback.is_dir() && !out.contains(&fallback) {
            out.push(fallback);
        }
        out
    }

    pub fn list_mounts() -> Vec<GvfsMount> {
        let mut mounts = Vec::new();
        for base in gvfs_base_dirs() {
            let Ok(entries) = std::fs::read_dir(&base) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if !name.starts_with("mtp:") {
                    continue;
                }
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let clean = sanitize_udid_part(name.trim_start_matches("mtp:"));
                let display_raw = name
                    .trim_start_matches("mtp:host=")
                    .replace("%5B", "[")
                    .replace("%5D", "]")
                    .replace("%3A", ":")
                    .replace("%2C", ",")
                    .replace('_', " ");
                let display_name = if display_raw.starts_with('[') || display_raw.is_empty() {
                    "Android Phone".to_string()
                } else {
                    display_raw
                };
                let udid = if clean.is_empty() {
                    format!("{ANDROID_UDID_PREFIX}gvfs")
                } else {
                    format!("{ANDROID_UDID_PREFIX}gvfs-{clean}")
                };
                mounts.push(GvfsMount {
                    dir_name: name,
                    path,
                    udid,
                    display_name,
                });
            }
        }
        mounts
    }

    pub fn mount_matches_usb(
        mount: &GvfsMount,
        serial: Option<&str>,
        bus_id: &str,
        device_address: u8,
    ) -> bool {
        if let Some(ser) = serial {
            let cleaned = sanitize_udid_part(ser);
            if !cleaned.is_empty() && mount.dir_name.contains(&cleaned) {
                return true;
            }
        }
        if let Ok(bus_num) = bus_id.trim().parse::<u32>() {
            let encoded = format!("usb%3A{bus_num:03}%2C{device_address:03}");
            let plain = format!("usb:{bus_num:03},{device_address:03}");
            if mount.dir_name.contains(&encoded) || mount.dir_name.contains(&plain) {
                return true;
            }
        }
        false
    }

    pub fn find_mount_for_udid(
        udid: &str,
        usb_hint: Option<(&Option<String>, &str, u8)>,
    ) -> Option<GvfsMount> {
        let mounts = list_mounts();
        if let Some(m) = mounts.iter().find(|m| m.udid == udid) {
            return Some(m.clone());
        }
        if let Some((serial, bus_id, addr)) = usb_hint {
            if let Some(m) = mounts
                .iter()
                .find(|m| mount_matches_usb(m, serial.as_deref(), bus_id, addr))
            {
                return Some(m.clone());
            }
        }
        let target_serial = udid.trim_start_matches(ANDROID_UDID_PREFIX);
        if !target_serial.is_empty() {
            return mounts
                .into_iter()
                .find(|m| m.dir_name.contains(target_serial));
        }
        None
    }

    pub fn list_media_in_mount(
        mount_root: &Path,
        filter: MediaFilter,
    ) -> Result<(Vec<RemoteMediaFile>, Vec<(String, PathBuf)>), BackupError> {
        let mut results = Vec::new();
        let mut paths = Vec::new();
        let Ok(storages) = std::fs::read_dir(mount_root) else {
            return Err(BackupError::Device(format!(
                "cannot read GVfs MTP mount '{}'",
                mount_root.display()
            )));
        };
        for st in storages.flatten() {
            let st_path = st.path();
            if !st_path.is_dir() {
                continue;
            }
            let storage_name = st.file_name().to_string_lossy().to_string();
            let Ok(roots) = std::fs::read_dir(&st_path) else {
                continue;
            };
            for root in roots.flatten() {
                let root_path = root.path();
                if !root_path.is_dir() {
                    continue;
                }
                let root_name = root.file_name().to_string_lossy().to_string();
                if !is_curated_android_root(&root_name) {
                    continue;
                }
                walk_mount_dir(
                    &root_path,
                    &storage_name,
                    vec![root_name],
                    filter,
                    &mut results,
                    &mut paths,
                );
            }
        }
        results.sort_by(|a, b| a.remote_path.cmp(&b.remote_path));
        Ok((results, paths))
    }

    fn walk_mount_dir(
        dir: &Path,
        storage_name: &str,
        rel_segments: Vec<String>,
        filter: MediaFilter,
        results: &mut Vec<RemoteMediaFile>,
        paths: &mut Vec<(String, PathBuf)>,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let is_dir = meta.is_dir();
            if should_skip_android_entry(&name, is_dir) {
                continue;
            }
            let mut next_rel = rel_segments.clone();
            next_rel.push(name.clone());
            if is_dir {
                walk_mount_dir(&path, storage_name, next_rel, filter, results, paths);
            } else if meta.is_file() && is_supported_media(&name, filter) {
                let seg_refs: Vec<&str> = next_rel.iter().map(String::as_str).collect();
                let remote_path = format_android_remote_path(storage_name, &seg_refs);
                let mtime_secs = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                results.push(RemoteMediaFile {
                    remote_path: remote_path.clone(),
                    file_name: name,
                    size: meta.len(),
                    mtime_secs,
                });
                paths.push((remote_path, path));
            }
        }
    }

    pub fn mount_to_device(m: &GvfsMount, id: u32) -> ConnectedDevice {
        ConnectedDevice {
            udid: m.udid.clone(),
            device_id: id,
            name: m.display_name.clone(),
            device_class: "Android".to_string(),
            connection: "usb".to_string(),
            platform: "android".to_string(),
        }
    }
}

// ============================================================================
// Pure-Rust nusb USB MTP backend (macOS & Linux)
// ============================================================================

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod usb_mtp {
    use std::collections::{HashMap, HashSet};
    use std::time::Duration;

    use nusb::descriptors::TransferType;
    use nusb::transfer::{Buffer, Bulk, Direction, In, Out};
    use nusb::{DeviceInfo, Endpoint, Interface, MaybeFuture};

    use crate::BackupError;
    use crate::device::{ConnectedDevice, RemoteMediaFile};
    use crate::sync::{MediaFilter, is_supported_media};

    use super::{
        ChannelAsyncRead, MTP_OP_GET_OBJECT_PROP_VALUE, MTP_PROP_OBJECT_SIZE,
        PTP_CONTAINER_DATA, PTP_CONTAINER_RESPONSE, PTP_FORMAT_ASSOCIATION,
        PTP_OP_CLOSE_SESSION, PTP_OP_DELETE_OBJECT, PTP_OP_GET_DEVICE_INFO,
        PTP_OP_GET_OBJECT, PTP_OP_GET_OBJECT_HANDLES, PTP_OP_GET_OBJECT_INFO,
        PTP_OP_GET_PARTIAL_OBJECT, PTP_OP_GET_STORAGE_IDS, PTP_OP_GET_STORAGE_INFO,
        PTP_OP_OPEN_SESSION, PTP_PARENT_ROOT, PTP_RESP_DEVICE_BUSY,
        PTP_RESP_OPERATION_NOT_SUPPORTED, PTP_RESP_OK, PTP_RESP_SESSION_ALREADY_OPEN,
        PtpDeviceInfo, build_ptp_command, format_android_display_name,
        format_android_remote_path, is_apple_usb_vendor, is_curated_android_root,
        make_android_udid, parse_ptp_device_info, parse_ptp_object_info,
        parse_ptp_storage_label, parse_ptp_u32_array, read_u64_le,
        should_skip_android_entry,
    };

    const MTP_IO_TIMEOUT: Duration = Duration::from_secs(15);
    const MTP_STREAM_TIMEOUT: Duration = Duration::from_secs(30);
    const MTP_BULK_CHUNK: usize = 64 * 1024;

    #[derive(Debug, Clone)]
    pub struct UsbMtpDescriptor {
        pub udid: String,
        pub name: String,
        pub iface_num: u8,
        #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
        pub serial: Option<String>,
        #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
        pub bus_id: String,
        #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
        pub device_address: u8,
    }

    fn find_mtp_interface_num(dev: &DeviceInfo) -> Option<u8> {
        // First pass: standard Still Image / PTP / MTP class (0x06/0x01/0x01).
        for iface in dev.interfaces() {
            if iface.class() == 0x06 && iface.subclass() == 0x01 && iface.protocol() == 0x01 {
                return Some(iface.interface_number());
            }
        }
        // Second pass: vendor-specific interface explicitly labeled "MTP" (never ADB 0xFF/0x42/0x01).
        for iface in dev.interfaces() {
            if iface.class() == 0xFF && iface.subclass() == 0x42 && iface.protocol() == 0x01 {
                continue;
            }
            if let Some(s) = iface.interface_string() {
                if s.to_ascii_lowercase().contains("mtp") {
                    return Some(iface.interface_number());
                }
            }
        }
        None
    }

    pub fn discover_usb_mtp_descriptors() -> Vec<(DeviceInfo, UsbMtpDescriptor)> {
        let Ok(iter) = nusb::list_devices().wait() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for dev in iter {
            let vid = dev.vendor_id();
            if is_apple_usb_vendor(vid) {
                continue;
            }
            let Some(iface_num) = find_mtp_interface_num(&dev) else {
                continue;
            };
            let serial = dev.serial_number().map(str::to_string);
            let mfg = dev.manufacturer_string();
            let prod = dev.product_string();
            let udid = make_android_udid(
                serial.as_deref(),
                mfg,
                prod,
                vid,
                dev.product_id(),
            );
            let name = format_android_display_name(mfg, prod, "Android Phone");
            let desc = UsbMtpDescriptor {
                udid,
                name,
                iface_num,
                serial,
                bus_id: dev.bus_id().to_string(),
                device_address: dev.device_address(),
            };
            out.push((dev, desc));
        }
        out
    }

    pub fn list_usb_mtp_devices(next_id: &mut u32) -> Vec<(ConnectedDevice, UsbMtpDescriptor)> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for (_info, desc) in discover_usb_mtp_descriptors() {
            if !seen.insert(desc.udid.clone()) {
                continue;
            }
            let dev = ConnectedDevice {
                udid: desc.udid.clone(),
                device_id: *next_id,
                name: desc.name.clone(),
                device_class: "Android".to_string(),
                connection: "usb".to_string(),
                platform: "android".to_string(),
            };
            *next_id += 1;
            out.push((dev, desc));
        }
        out
    }

    pub struct MtpUsbSession {
        _interface: Interface,
        ep_out: Endpoint<Bulk, Out>,
        ep_in: Endpoint<Bulk, In>,
        tx_id: u32,
        rx_buf: Vec<u8>,
        supports_partial: bool,
        supports_prop_value: bool,
    }

    impl MtpUsbSession {
        pub fn connect(udid: &str) -> Result<Self, BackupError> {
            let candidates = discover_usb_mtp_descriptors();
            let (dev_info, desc) = candidates
                .into_iter()
                .find(|(_, d)| d.udid == udid)
                .ok_or_else(|| BackupError::Device(format!("Android MTP device {udid} not found")))?;

            let device = dev_info
                .open()
                .wait()
                .map_err(|e| BackupError::Device(format!("USB open failed ({udid}): {e}")))?;
            let iface = device
                .claim_interface(desc.iface_num)
                .wait()
                .map_err(|e| {
                    BackupError::Device(format!(
                        "USB claim MTP interface {} failed (ensure Android File Transfer is closed): {e}",
                        desc.iface_num
                    ))
                })?;

            let (mut ep_in_addr, mut ep_out_addr) = (None, None);
            if let Some(alt) = iface.descriptor() {
                for ep in alt.endpoints() {
                    if ep.transfer_type() == TransferType::Bulk {
                        match ep.direction() {
                            Direction::In if ep_in_addr.is_none() => {
                                ep_in_addr = Some(ep.address());
                            }
                            Direction::Out if ep_out_addr.is_none() => {
                                ep_out_addr = Some(ep.address());
                            }
                            _ => {}
                        }
                    }
                }
            }
            let ep_out_addr = ep_out_addr.ok_or_else(|| {
                BackupError::Device("Android USB MTP interface missing Bulk OUT endpoint".into())
            })?;
            let ep_in_addr = ep_in_addr.ok_or_else(|| {
                BackupError::Device("Android USB MTP interface missing Bulk IN endpoint".into())
            })?;

            let ep_out = iface
                .endpoint::<Bulk, Out>(ep_out_addr)
                .map_err(|e| BackupError::Device(format!("open bulk OUT failed: {e}")))?;
            let ep_in = iface
                .endpoint::<Bulk, In>(ep_in_addr)
                .map_err(|e| BackupError::Device(format!("open bulk IN failed: {e}")))?;

            let mut sess = Self {
                _interface: iface,
                ep_out,
                ep_in,
                tx_id: 1,
                rx_buf: Vec::new(),
                supports_partial: false,
                supports_prop_value: false,
            };

            sess.open_session()?;
            if let Ok(info) = sess.get_device_info() {
                sess.supports_partial = info
                    .operations_supported
                    .contains(&PTP_OP_GET_PARTIAL_OBJECT);
                sess.supports_prop_value = info
                    .operations_supported
                    .contains(&MTP_OP_GET_OBJECT_PROP_VALUE);
            }
            Ok(sess)
        }

        fn next_tx(&mut self) -> u32 {
            let id = self.tx_id;
            self.tx_id = self.tx_id.wrapping_add(1).max(1);
            id
        }

        fn write_packet(&mut self, bytes: Vec<u8>) -> Result<(), BackupError> {
            let comp = self
                .ep_out
                .transfer_blocking(Buffer::from(bytes), MTP_IO_TIMEOUT);
            comp.into_result()
                .map(|_| ())
                .map_err(|e| BackupError::Device(format!("USB MTP write failed: {e}")))
        }

        fn read_more(&mut self, timeout: Duration) -> Result<usize, BackupError> {
            let comp = self.ep_in.transfer_blocking(Buffer::new(MTP_BULK_CHUNK), timeout);
            let buf = comp
                .into_result()
                .map_err(|e| BackupError::Device(format!("USB MTP read failed: {e}")))?;
            let n = buf.len();
            self.rx_buf.extend_from_slice(&buf[..n]);
            Ok(n)
        }

        fn read_exact_bytes(&mut self, needed: usize, timeout: Duration) -> Result<Vec<u8>, BackupError> {
            while self.rx_buf.len() < needed {
                let n = self.read_more(timeout)?;
                if n == 0 {
                    return Err(BackupError::Device("USB MTP unexpected EOF".into()));
                }
            }
            let out: Vec<u8> = self.rx_buf.drain(..needed).collect();
            Ok(out)
        }

        fn read_container_header(&mut self, timeout: Duration) -> Result<(u32, u16, u16, u32), BackupError> {
            let hdr = self.read_exact_bytes(12, timeout)?;
            let length = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
            let ctype = u16::from_le_bytes([hdr[4], hdr[5]]);
            let code = u16::from_le_bytes([hdr[6], hdr[7]]);
            let tx_id = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]);
            Ok((length, ctype, code, tx_id))
        }

        fn open_session(&mut self) -> Result<(), BackupError> {
            let (code, _, _) = self.ptp_transaction(PTP_OP_OPEN_SESSION, &[1])?;
            if code == PTP_RESP_SESSION_ALREADY_OPEN {
                let _ = self.ptp_transaction(PTP_OP_CLOSE_SESSION, &[]);
                let (retry_code, _, _) = self.ptp_transaction(PTP_OP_OPEN_SESSION, &[1])?;
                if retry_code != PTP_RESP_OK && retry_code != PTP_RESP_SESSION_ALREADY_OPEN {
                    return Err(BackupError::Device(format!(
                        "MTP OpenSession failed: 0x{retry_code:04X}"
                    )));
                }
                return Ok(());
            }
            if code != PTP_RESP_OK {
                return Err(BackupError::Device(format!(
                    "MTP OpenSession failed: 0x{code:04X}"
                )));
            }
            Ok(())
        }

        fn ptp_transaction(&mut self, op: u16, params: &[u32]) -> Result<(u16, Vec<u32>, Vec<u8>), BackupError> {
            for attempt in 0..3 {
                let tx_id = self.next_tx();
                let cmd = build_ptp_command(op, tx_id, params);
                self.write_packet(cmd)?;
                let mut data_payload = Vec::new();
                loop {
                    let (len, ctype, code, _resp_tx) = self.read_container_header(MTP_IO_TIMEOUT)?;
                    if ctype == PTP_CONTAINER_DATA {
                        if len < 12 {
                            return Err(BackupError::Device("malformed MTP data container".into()));
                        }
                        if len == u32::MAX {
                            // Unbounded length (>4GB): read until short packet.
                            loop {
                                let n = self.read_more(MTP_STREAM_TIMEOUT)?;
                                if n < MTP_BULK_CHUNK {
                                    break;
                                }
                            }
                            data_payload = std::mem::take(&mut self.rx_buf);
                        } else {
                            let body_len = (len as usize) - 12;
                            data_payload = self.read_exact_bytes(body_len, MTP_IO_TIMEOUT)?;
                        }
                    } else if ctype == PTP_CONTAINER_RESPONSE {
                        let body_len = (len as usize).saturating_sub(12);
                        let resp_body = if body_len > 0 {
                            self.read_exact_bytes(body_len, MTP_IO_TIMEOUT)?
                        } else {
                            Vec::new()
                        };
                        let resp_params: Vec<u32> = resp_body
                            .chunks_exact(4)
                            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                            .collect();
                        if code == PTP_RESP_DEVICE_BUSY && attempt < 2 {
                            std::thread::sleep(Duration::from_millis(120));
                            break;
                        }
                        return Ok((code, resp_params, data_payload));
                    } else {
                        let body_len = (len as usize).saturating_sub(12);
                        if body_len > 0 {
                            let _ = self.read_exact_bytes(body_len, MTP_IO_TIMEOUT)?;
                        }
                    }
                }
            }
            Err(BackupError::Device("MTP device busy after retries".into()))
        }

        fn ptp_ok_data(&mut self, op: u16, params: &[u32]) -> Result<Vec<u8>, BackupError> {
            let (code, _, data) = self.ptp_transaction(op, params)?;
            if code != PTP_RESP_OK {
                return Err(BackupError::Device(format!(
                    "MTP op 0x{op:04X} returned 0x{code:04X}"
                )));
            }
            Ok(data)
        }

        fn get_device_info(&mut self) -> Result<PtpDeviceInfo, BackupError> {
            let data = self.ptp_ok_data(PTP_OP_GET_DEVICE_INFO, &[])?;
            parse_ptp_device_info(&data)
                .ok_or_else(|| BackupError::Device("failed to parse MTP DeviceInfo".into()))
        }

        fn get_object_size_u64(&mut self, handle: u32) -> Option<u64> {
            if !self.supports_prop_value {
                return None;
            }
            let (code, _, data) = self
                .ptp_transaction(
                    MTP_OP_GET_OBJECT_PROP_VALUE,
                    &[handle, MTP_PROP_OBJECT_SIZE as u32],
                )
                .ok()?;
            if code != PTP_RESP_OK || data.len() < 8 {
                return None;
            }
            let mut off = 0;
            read_u64_le(&data, &mut off)
        }

        pub fn list_media(
            &mut self,
            filter: MediaFilter,
        ) -> Result<(Vec<RemoteMediaFile>, HashMap<String, u32>), BackupError> {
            let storage_data = self.ptp_ok_data(PTP_OP_GET_STORAGE_IDS, &[])?;
            let storage_ids = parse_ptp_u32_array(&storage_data).unwrap_or_default();

            let mut results = Vec::new();
            let mut handle_map = HashMap::new();
            let mut used_labels = HashSet::new();

            for sid in storage_ids {
                let raw_label = match self.ptp_ok_data(PTP_OP_GET_STORAGE_INFO, &[sid]) {
                    Ok(info_bytes) => parse_ptp_storage_label(&info_bytes, sid),
                    Err(_) => format!("Storage-{sid:08X}"),
                };
                let mut storage_label = raw_label.clone();
                if !used_labels.insert(storage_label.clone()) {
                    storage_label = format!("{raw_label}-{sid:08X}");
                    used_labels.insert(storage_label.clone());
                }

                let Ok(handles_bytes) =
                    self.ptp_ok_data(PTP_OP_GET_OBJECT_HANDLES, &[sid, 0, PTP_PARENT_ROOT])
                else {
                    continue;
                };
                let root_handles = parse_ptp_u32_array(&handles_bytes).unwrap_or_default();
                for handle in root_handles {
                    let Ok(obj_bytes) = self.ptp_ok_data(PTP_OP_GET_OBJECT_INFO, &[handle]) else {
                        continue;
                    };
                    let Some(obj) = parse_ptp_object_info(&obj_bytes) else {
                        continue;
                    };
                    if obj.object_format != PTP_FORMAT_ASSOCIATION
                        || !is_curated_android_root(&obj.filename)
                    {
                        continue;
                    }
                    let mut stack = vec![(handle, vec![obj.filename])];
                    while let Some((dir_handle, rel)) = stack.pop() {
                        let Ok(child_bytes) = self.ptp_ok_data(
                            PTP_OP_GET_OBJECT_HANDLES,
                            &[sid, 0, dir_handle],
                        ) else {
                            continue;
                        };
                        let child_handles =
                            parse_ptp_u32_array(&child_bytes).unwrap_or_default();
                        for ch in child_handles {
                            let Ok(ch_bytes) = self.ptp_ok_data(PTP_OP_GET_OBJECT_INFO, &[ch]) else {
                                continue;
                            };
                            let Some(ch_obj) = parse_ptp_object_info(&ch_bytes) else {
                                continue;
                            };
                            let is_dir = ch_obj.object_format == PTP_FORMAT_ASSOCIATION;
                            if should_skip_android_entry(&ch_obj.filename, is_dir) {
                                continue;
                            }
                            let mut next_rel = rel.clone();
                            next_rel.push(ch_obj.filename.clone());
                            if is_dir {
                                stack.push((ch, next_rel));
                            } else if is_supported_media(&ch_obj.filename, filter) {
                                let size = if ch_obj.compressed_size == u32::MAX {
                                    self.get_object_size_u64(ch)
                                        .unwrap_or(ch_obj.compressed_size as u64)
                                } else {
                                    ch_obj.compressed_size as u64
                                };
                                let seg_refs: Vec<&str> =
                                    next_rel.iter().map(String::as_str).collect();
                                let remote_path =
                                    format_android_remote_path(&storage_label, &seg_refs);
                                let mtime_secs = if ch_obj.capture_date_secs > 0 {
                                    ch_obj.capture_date_secs
                                } else {
                                    ch_obj.modification_date_secs
                                };
                                handle_map.insert(remote_path.clone(), ch);
                                results.push(RemoteMediaFile {
                                    remote_path,
                                    file_name: ch_obj.filename,
                                    size,
                                    mtime_secs,
                                });
                            }
                        }
                    }
                }
            }

            results.sort_by(|a, b| a.remote_path.cmp(&b.remote_path));
            Ok((results, handle_map))
        }

        pub fn read_prefix(
            &mut self,
            handle: u32,
            max_bytes: usize,
        ) -> Result<Vec<u8>, BackupError> {
            let want = max_bytes.min(u32::MAX as usize) as u32;
            if self.supports_partial {
                let (code, _, data) = self.ptp_transaction(
                    PTP_OP_GET_PARTIAL_OBJECT,
                    &[handle, 0, want],
                )?;
                if code == PTP_RESP_OK {
                    return Ok(data);
                }
                if code != PTP_RESP_OPERATION_NOT_SUPPORTED {
                    return Err(BackupError::Device(format!(
                        "MTP GetPartialObject failed: 0x{code:04X}"
                    )));
                }
                self.supports_partial = false;
            }
            // Fallback: full GetObject and truncate to `max_bytes`.
            let mut data = self.ptp_ok_data(PTP_OP_GET_OBJECT, &[handle])?;
            data.truncate(max_bytes);
            Ok(data)
        }

        pub fn stream_object_to_channel(
            &mut self,
            handle: u32,
            tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
        ) {
            let res: Result<(), BackupError> = (|| {
                let tx_id = self.next_tx();
                let cmd = build_ptp_command(PTP_OP_GET_OBJECT, tx_id, &[handle]);
                self.write_packet(cmd)?;
                loop {
                    let (len, ctype, _code, _rtx) =
                        self.read_container_header(MTP_STREAM_TIMEOUT)?;
                    if ctype == PTP_CONTAINER_DATA {
                        if len == u32::MAX {
                            loop {
                                if !self.rx_buf.is_empty() {
                                    let chunk = std::mem::take(&mut self.rx_buf);
                                    if tx.blocking_send(Ok(chunk)).is_err() {
                                        return Ok(());
                                    }
                                }
                                let comp = self
                                    .ep_in
                                    .transfer_blocking(Buffer::new(MTP_BULK_CHUNK), MTP_STREAM_TIMEOUT);
                                let buf = comp.into_result().map_err(|e| {
                                    BackupError::Device(format!("USB MTP stream failed: {e}"))
                                })?;
                                let n = buf.len();
                                if n > 0 && tx.blocking_send(Ok(buf.into_vec())).is_err() {
                                    return Ok(());
                                }
                                if n < MTP_BULK_CHUNK {
                                    break;
                                }
                            }
                        } else {
                            let mut remaining = (len as usize).saturating_sub(12);
                            while remaining > 0 {
                                if self.rx_buf.is_empty() {
                                    let n = self.read_more(MTP_STREAM_TIMEOUT)?;
                                    if n == 0 {
                                        return Err(BackupError::Device(
                                            "USB MTP unexpected stream EOF".into(),
                                        ));
                                    }
                                }
                                let take = remaining.min(self.rx_buf.len());
                                let chunk: Vec<u8> = self.rx_buf.drain(..take).collect();
                                remaining -= take;
                                if tx.blocking_send(Ok(chunk)).is_err() {
                                    // Receiver dropped early; drain remaining bytes so session stays in sync.
                                    while remaining > 0 {
                                        if self.rx_buf.is_empty() {
                                            let n = self.read_more(MTP_STREAM_TIMEOUT)?;
                                            if n == 0 {
                                                break;
                                            }
                                        }
                                        let drop_n = remaining.min(self.rx_buf.len());
                                        self.rx_buf.drain(..drop_n);
                                        remaining -= drop_n;
                                    }
                                    let _ = self.drain_response();
                                    return Ok(());
                                }
                            }
                        }
                    } else if ctype == PTP_CONTAINER_RESPONSE {
                        let body_len = (len as usize).saturating_sub(12);
                        if body_len > 0 {
                            let _ = self.read_exact_bytes(body_len, MTP_IO_TIMEOUT)?;
                        }
                        if _code != PTP_RESP_OK {
                            return Err(BackupError::Device(format!(
                                "MTP GetObject failed: 0x{_code:04X}"
                            )));
                        }
                        return Ok(());
                    } else {
                        let body_len = (len as usize).saturating_sub(12);
                        if body_len > 0 {
                            let _ = self.read_exact_bytes(body_len, MTP_IO_TIMEOUT)?;
                        }
                    }
                }
            })();

            if let Err(err) = res {
                let _ = tx.blocking_send(Err(std::io::Error::other(err.to_string())));
            }
        }

        fn drain_response(&mut self) -> Result<(), BackupError> {
            let (len, ctype, _, _) = self.read_container_header(MTP_IO_TIMEOUT)?;
            let body_len = (len as usize).saturating_sub(12);
            if body_len > 0 && ctype != PTP_CONTAINER_DATA {
                let _ = self.read_exact_bytes(body_len, MTP_IO_TIMEOUT)?;
            }
            Ok(())
        }

        pub fn delete_object(&mut self, handle: u32) -> Result<(), BackupError> {
            let (code, _, _) = self.ptp_transaction(PTP_OP_DELETE_OBJECT, &[handle, 0])?;
            if code != PTP_RESP_OK {
                return Err(BackupError::Device(format!(
                    "MTP DeleteObject failed: 0x{code:04X}"
                )));
            }
            Ok(())
        }
    }

    pub fn make_stream_reader() -> (
        tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
        ChannelAsyncRead,
    ) {
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        (tx, ChannelAsyncRead::new(rx))
    }
}

// ============================================================================
// Windows WPD (Windows Portable Devices COM API) backend
// ============================================================================

#[cfg(target_os = "windows")]
mod wpd {
    use std::collections::{HashMap, HashSet};
    use std::sync::mpsc as std_mpsc;

    use windows::Win32::Devices::PortableDevices::{
        IPortableDevice, IPortableDeviceContent, IPortableDeviceKeyCollection,
        IPortableDeviceManager, IPortableDevicePropVariantCollection, IPortableDeviceProperties,
        IPortableDeviceResources, IPortableDeviceValues, PORTABLE_DEVICE_DELETE_NO_RECURSION,
        PortableDevice, PortableDeviceKeyCollection, PortableDeviceManager,
        PortableDevicePropVariantCollection, PortableDeviceValues, WPD_CLIENT_MAJOR_VERSION,
        WPD_CLIENT_MINOR_VERSION, WPD_CLIENT_NAME, WPD_CLIENT_REVISION,
        WPD_CONTENT_TYPE_FOLDER, WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT, WPD_DEVICE_OBJECT_ID,
        WPD_OBJECT_CONTENT_TYPE, WPD_OBJECT_DATE_CREATED, WPD_OBJECT_DATE_MODIFIED,
        WPD_OBJECT_ID, WPD_OBJECT_NAME, WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_SIZE,
        WPD_RESOURCE_DEFAULT,
    };
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        CoTaskMemFree, CoUninitialize, STGM_READ,
    };
    use windows::Win32::System::Variant::VT_DATE;
    use windows::core::{PCWSTR, PWSTR};

    use crate::BackupError;
    use crate::device::{ConnectedDevice, RemoteMediaFile};
    use crate::sync::{MediaFilter, is_supported_media};

    use super::{
        ChannelAsyncRead, format_android_display_name, format_android_remote_path,
        is_curated_android_root, make_android_udid, ole_date_to_unix_secs, parse_ptp_datetime,
        should_skip_android_entry,
    };

    const WPD_STREAM_CHUNK: usize = 256 * 1024;

    struct ComGuard(bool);
    impl ComGuard {
        fn enter() -> Self {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            Self(hr.is_ok())
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    unsafe fn take_pwstr_free(pw: PWSTR) -> String {
        if pw.0.is_null() {
            return String::new();
        }
        let s = unsafe { pw.to_string().unwrap_or_default() };
        unsafe { CoTaskMemFree(Some(pw.0 as *const _)) };
        s
    }

    fn extract_pnp_vid_pid_serial(pnp_id: &str) -> (u16, u16, Option<String>) {
        let lower = pnp_id.to_ascii_lowercase();
        let parse_hex = |tag: &str| -> u16 {
            lower
                .find(tag)
                .and_then(|idx| lower.get(idx + tag.len()..idx + tag.len() + 4))
                .and_then(|hex| u16::from_str_radix(hex, 16).ok())
                .unwrap_or(0)
        };
        let vid = parse_hex("vid_");
        let pid = parse_hex("pid_");
        let mut parts = pnp_id.split('#');
        let _prefix = parts.next();
        let _hw = parts.next();
        let serial = parts
            .next()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('&') && !s.starts_with('{'))
            .map(str::to_string);
        (vid, pid, serial)
    }

    fn is_apple_pnp(pnp_id: &str) -> bool {
        let lower = pnp_id.to_ascii_lowercase();
        lower.contains("vid_05ac")
    }

    fn make_client_info() -> Result<IPortableDeviceValues, BackupError> {
        unsafe {
            let info: IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| BackupError::Device(format!("WPD client info create failed: {e}")))?;
            let app_name = to_wide("Universal PhotoBackup");
            let _ = info.SetStringValue(&WPD_CLIENT_NAME, PCWSTR(app_name.as_ptr()));
            let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_MAJOR_VERSION, 1);
            let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_MINOR_VERSION, 0);
            let _ = info.SetUnsignedIntegerValue(&WPD_CLIENT_REVISION, 0);
            Ok(info)
        }
    }

    fn open_wpd_device(pnp_id: &str) -> Result<IPortableDevice, BackupError> {
        unsafe {
            let dev: IPortableDevice =
                CoCreateInstance(&PortableDevice, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| BackupError::Device(format!("WPD PortableDevice failed: {e}")))?;
            let client_info = make_client_info()?;
            let wide_id = to_wide(pnp_id);
            dev.Open(PCWSTR(wide_id.as_ptr()), &client_info)
                .map_err(|e| BackupError::Device(format!("WPD Open failed ({pnp_id}): {e}")))?;
            Ok(dev)
        }
    }

    fn get_manager_string<F>(func: F) -> String
    where
        F: Fn(PWSTR, *mut u32) -> windows::core::Result<()>,
    {
        let mut len: u32 = 0;
        if func(PWSTR::null(), &mut len).is_err() || len <= 1 {
            return String::new();
        }
        let mut buf = vec![0u16; len as usize];
        if func(PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
            let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            String::from_utf16_lossy(&buf[..nul])
        } else {
            String::new()
        }
    }

    pub fn list_wpd_devices() -> Vec<ConnectedDevice> {
        let _com = ComGuard::enter();
        unsafe {
            let Ok(mgr) =
                CoCreateInstance::<_, IPortableDeviceManager>(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER)
            else {
                return Vec::new();
            };
            let _ = mgr.RefreshDeviceList();
            let mut count: u32 = 0;
            if mgr.GetDevices(std::ptr::null_mut(), &mut count).is_err() || count == 0 {
                return Vec::new();
            }
            let mut pnp_ptrs = vec![PWSTR::null(); count as usize];
            if mgr.GetDevices(pnp_ptrs.as_mut_ptr(), &mut count).is_err() {
                return Vec::new();
            }

            let mut out = Vec::new();
            let mut seen = HashSet::new();
            let mut next_id = 10_000u32;

            for ptr in pnp_ptrs.into_iter().take(count as usize) {
                let pnp_id = take_pwstr_free(ptr);
                if pnp_id.is_empty() || is_apple_pnp(&pnp_id) || is_non_phone_wpd_pnp(&pnp_id) {
                    continue;
                }
                let wide_id = to_wide(&pnp_id);
                let friendly = get_manager_string(|buf, len| {
                    mgr.GetDeviceFriendlyName(PCWSTR(wide_id.as_ptr()), buf, len)
                });
                let mfg = get_manager_string(|buf, len| {
                    mgr.GetDeviceManufacturer(PCWSTR(wide_id.as_ptr()), buf, len)
                });
                let (vid, pid, serial) = extract_pnp_vid_pid_serial(&pnp_id);
                let udid = make_android_udid(
                    serial.as_deref(),
                    (!mfg.is_empty()).then_some(mfg.as_str()),
                    (!friendly.is_empty()).then_some(friendly.as_str()),
                    vid,
                    pid,
                );
                if !seen.insert(udid.clone()) {
                    continue;
                }
                let name = format_android_display_name(
                    (!mfg.is_empty()).then_some(mfg.as_str()),
                    (!friendly.is_empty()).then_some(friendly.as_str()),
                    "Android Phone",
                );
                out.push(ConnectedDevice {
                    udid,
                    device_id: next_id,
                    name,
                    device_class: "Android".to_string(),
                    connection: "usb".to_string(),
                    platform: "android".to_string(),
                });
                next_id += 1;
            }
            out
        }
    }

    fn resolve_pnp_id_for_udid(udid: &str) -> Result<String, BackupError> {
        unsafe {
            let mgr: IPortableDeviceManager =
                CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| BackupError::Device(format!("WPD manager failed: {e}")))?;
            let _ = mgr.RefreshDeviceList();
            let mut count: u32 = 0;
            mgr.GetDevices(std::ptr::null_mut(), &mut count)
                .map_err(|e| BackupError::Device(format!("WPD GetDevices failed: {e}")))?;
            if count == 0 {
                return Err(BackupError::Device(format!("Android device {udid} not found")));
            }
            let mut pnp_ptrs = vec![PWSTR::null(); count as usize];
            mgr.GetDevices(pnp_ptrs.as_mut_ptr(), &mut count)
                .map_err(|e| BackupError::Device(format!("WPD GetDevices failed: {e}")))?;

            for ptr in pnp_ptrs.into_iter().take(count as usize) {
                let pnp_id = take_pwstr_free(ptr);
                if pnp_id.is_empty() || is_apple_pnp(&pnp_id) || is_non_phone_wpd_pnp(&pnp_id) {
                    continue;
                }
                let wide_id = to_wide(&pnp_id);
                let friendly = get_manager_string(|buf, len| {
                    mgr.GetDeviceFriendlyName(PCWSTR(wide_id.as_ptr()), buf, len)
                });
                let mfg = get_manager_string(|buf, len| {
                    mgr.GetDeviceManufacturer(PCWSTR(wide_id.as_ptr()), buf, len)
                });
                let (vid, pid, serial) = extract_pnp_vid_pid_serial(&pnp_id);
                let candidate = make_android_udid(
                    serial.as_deref(),
                    (!mfg.is_empty()).then_some(mfg.as_str()),
                    (!friendly.is_empty()).then_some(friendly.as_str()),
                    vid,
                    pid,
                );
                if candidate == udid || pnp_id == udid {
                    return Ok(pnp_id);
                }
            }
            Err(BackupError::Device(format!("Android device {udid} not found")))
        }
    }

    enum WpdCmd {
        ListMedia {
            filter: MediaFilter,
            reply: std_mpsc::Sender<Result<(Vec<RemoteMediaFile>, HashMap<String, String>), BackupError>>,
        },
        ReadPrefix {
            object_id: String,
            max_bytes: usize,
            reply: std_mpsc::Sender<Result<Vec<u8>, BackupError>>,
        },
        StreamObject {
            object_id: String,
            tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
        },
        DeleteObject {
            object_id: String,
            reply: std_mpsc::Sender<Result<(), BackupError>>,
        },
    }

    pub struct WpdActor {
        cmd_tx: std_mpsc::Sender<WpdCmd>,
        object_ids: tokio::sync::Mutex<HashMap<String, String>>,
    }

    impl WpdActor {
        pub fn connect(udid: &str) -> Result<Self, BackupError> {
            let udid = udid.to_string();
            let (cmd_tx, cmd_rx) = std_mpsc::channel::<WpdCmd>();
            let (init_tx, init_rx) = std_mpsc::channel::<Result<(), BackupError>>();

            std::thread::spawn(move || {
                let _com = ComGuard::enter();
                let init_res = (|| -> Result<(IPortableDevice, IPortableDeviceContent), BackupError> {
                    let pnp_id = resolve_pnp_id_for_udid(&udid)?;
                    let dev = open_wpd_device(&pnp_id)?;
                    let content = unsafe { dev.Content() }
                        .map_err(|e| BackupError::Device(format!("WPD Content failed: {e}")))?;
                    Ok((dev, content))
                })();

                let (_dev, content) = match init_res {
                    Ok(pair) => {
                        let _ = init_tx.send(Ok(()));
                        pair
                    }
                    Err(e) => {
                        let _ = init_tx.send(Err(e));
                        return;
                    }
                };

                while let Ok(cmd) = cmd_rx.recv() {
                    match cmd {
                        WpdCmd::ListMedia { filter, reply } => {
                            let _ = reply.send(wpd_list_media(&content, filter));
                        }
                        WpdCmd::ReadPrefix {
                            object_id,
                            max_bytes,
                            reply,
                        } => {
                            let _ = reply.send(wpd_read_prefix(&content, &object_id, max_bytes));
                        }
                        WpdCmd::StreamObject { object_id, tx } => {
                            wpd_stream_object(&content, &object_id, tx);
                        }
                        WpdCmd::DeleteObject { object_id, reply } => {
                            let _ = reply.send(wpd_delete_object(&content, &object_id));
                        }
                    }
                }
            });

            match init_rx.recv() {
                Ok(Ok(())) => Ok(Self {
                    cmd_tx,
                    object_ids: tokio::sync::Mutex::new(HashMap::new()),
                }),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(BackupError::Device("WPD worker thread exited".into())),
            }
        }

        pub async fn list_media(&self, filter: MediaFilter) -> Result<Vec<RemoteMediaFile>, BackupError> {
            let (tx, rx) = std_mpsc::channel();
            self.cmd_tx
                .send(WpdCmd::ListMedia { filter, reply: tx })
                .map_err(|_| BackupError::Device("WPD actor unavailable".into()))?;
            let (files, map) = tokio::task::spawn_blocking(move || rx.recv())
                .await
                .map_err(|e| BackupError::Device(format!("WPD list join failed: {e}")))?
                .map_err(|_| BackupError::Device("WPD list reply dropped".into()))??;
            *self.object_ids.lock().await = map;
            Ok(files)
        }

        async fn lookup_id(&self, remote_path: &str) -> Result<String, BackupError> {
            if let Some(id) = self.object_ids.lock().await.get(remote_path).cloned() {
                return Ok(id);
            }
            let _ = self.list_media(MediaFilter { include_videos: true, include_aae: true }).await?;
            self.object_ids
                .lock()
                .await
                .get(remote_path)
                .cloned()
                .ok_or_else(|| BackupError::Device(format!("WPD object not found: {remote_path}")))
        }

        pub async fn read_prefix(&self, remote_path: &str, max_bytes: usize) -> Result<Vec<u8>, BackupError> {
            let object_id = self.lookup_id(remote_path).await?;
            let (tx, rx) = std_mpsc::channel();
            self.cmd_tx
                .send(WpdCmd::ReadPrefix {
                    object_id,
                    max_bytes,
                    reply: tx,
                })
                .map_err(|_| BackupError::Device("WPD actor unavailable".into()))?;
            tokio::task::spawn_blocking(move || rx.recv())
                .await
                .map_err(|e| BackupError::Device(format!("WPD prefix join failed: {e}")))?
                .map_err(|_| BackupError::Device("WPD prefix reply dropped".into()))?
        }

        pub async fn open_reader(&self, remote_path: &str) -> Result<ChannelAsyncRead, BackupError> {
            let object_id = self.lookup_id(remote_path).await?;
            let (tx, rx) = tokio::sync::mpsc::channel(8);
            self.cmd_tx
                .send(WpdCmd::StreamObject { object_id, tx })
                .map_err(|_| BackupError::Device("WPD actor unavailable".into()))?;
            Ok(ChannelAsyncRead::new(rx))
        }

        pub async fn delete_remote_file(&self, remote_path: &str) -> Result<(), BackupError> {
            let object_id = self.lookup_id(remote_path).await?;
            let (tx, rx) = std_mpsc::channel();
            self.cmd_tx
                .send(WpdCmd::DeleteObject {
                    object_id,
                    reply: tx,
                })
                .map_err(|_| BackupError::Device("WPD actor unavailable".into()))?;
            tokio::task::spawn_blocking(move || rx.recv())
                .await
                .map_err(|e| BackupError::Device(format!("WPD delete join failed: {e}")))?
                .map_err(|_| BackupError::Device("WPD delete reply dropped".into()))?
        }
    }

    unsafe fn enum_child_ids(
        content: &IPortableDeviceContent,
        parent_id: PCWSTR,
    ) -> Result<Vec<String>, BackupError> {
        let enum_ids = unsafe { content.EnumObjects(0, parent_id, None) }
            .map_err(|e| BackupError::Device(format!("WPD EnumObjects failed: {e}")))?;
        let mut ids = Vec::new();
        loop {
            let mut batch = [PWSTR::null(); 32];
            let mut fetched: u32 = 0;
            let hr = unsafe { enum_ids.Next(&mut batch, &mut fetched) };
            for ptr in batch.into_iter().take(fetched as usize) {
                let s = unsafe { take_pwstr_free(ptr) };
                if !s.is_empty() {
                    ids.push(s);
                }
            }
            if fetched == 0 || hr.0 != 0 {
                break;
            }
        }
        Ok(ids)
    }

    fn prop_unix_secs(vals: &IPortableDeviceValues, key: &windows::Win32::Foundation::PROPERTYKEY) -> i64 {
        unsafe {
            if let Ok(pv) = vals.GetValue(key) {
                if pv.vt() == VT_DATE {
                    return ole_date_to_unix_secs(pv.Anonymous.Anonymous.Anonymous.date);
                }
            }
            if let Ok(pw) = vals.GetStringValue(key) {
                let s = take_pwstr_free(pw);
                return parse_ptp_datetime(&s);
            }
            0
        }
    }

    struct WpdMeta {
        name: String,
        is_dir: bool,
        size: u64,
        mtime_secs: i64,
    }

    fn read_wpd_meta(
        props: &IPortableDeviceProperties,
        keys: &IPortableDeviceKeyCollection,
        obj_id: &str,
    ) -> Option<WpdMeta> {
        unsafe {
            let wide = to_wide(obj_id);
            let vals = props.GetValues(PCWSTR(wide.as_ptr()), keys).ok()?;
            let orig_name = vals
                .GetStringValue(&WPD_OBJECT_ORIGINAL_FILE_NAME)
                .ok()
                .map(|pw| take_pwstr_free(pw))
                .unwrap_or_default();
            let obj_name = vals
                .GetStringValue(&WPD_OBJECT_NAME)
                .ok()
                .map(|pw| take_pwstr_free(pw))
                .unwrap_or_default();
            let name = if !orig_name.is_empty() {
                orig_name
            } else {
                obj_name
            };
            let ctype = vals
                .GetGuidValue(&WPD_OBJECT_CONTENT_TYPE)
                .unwrap_or_default();
            let is_dir = ctype == WPD_CONTENT_TYPE_FOLDER || ctype == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT;
            let size = vals.GetUnsignedLargeIntegerValue(&WPD_OBJECT_SIZE).unwrap_or(0);
            let created = prop_unix_secs(&vals, &WPD_OBJECT_DATE_CREATED);
            let modified = prop_unix_secs(&vals, &WPD_OBJECT_DATE_MODIFIED);
            let mtime_secs = if created > 0 { created } else { modified };
            Some(WpdMeta {
                name,
                is_dir,
                size,
                mtime_secs,
            })
        }
    }

    fn wpd_list_media(
        content: &IPortableDeviceContent,
        filter: MediaFilter,
    ) -> Result<(Vec<RemoteMediaFile>, HashMap<String, String>), BackupError> {
        unsafe {
            let props = content
                .Properties()
                .map_err(|e| BackupError::Device(format!("WPD Properties failed: {e}")))?;
            let keys: IPortableDeviceKeyCollection =
                CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| BackupError::Device(format!("WPD KeyCollection failed: {e}")))?;
            let _ = keys.Add(&WPD_OBJECT_NAME);
            let _ = keys.Add(&WPD_OBJECT_ORIGINAL_FILE_NAME);
            let _ = keys.Add(&WPD_OBJECT_CONTENT_TYPE);
            let _ = keys.Add(&WPD_OBJECT_SIZE);
            let _ = keys.Add(&WPD_OBJECT_DATE_CREATED);
            let _ = keys.Add(&WPD_OBJECT_DATE_MODIFIED);

            let storage_ids = enum_child_ids(content, WPD_DEVICE_OBJECT_ID)?;
            let mut results = Vec::new();
            let mut map = HashMap::new();
            let mut used_storages = HashSet::new();

            for sid in storage_ids {
                let raw_label = read_wpd_meta(&props, &keys, &sid)
                    .map(|m| m.name)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "Internal".to_string());
                let mut storage_label = raw_label.clone();
                if !used_storages.insert(storage_label.clone()) {
                    storage_label = format!("{raw_label}-{sid}");
                    used_storages.insert(storage_label.clone());
                }

                let wide_sid = to_wide(&sid);
                let Ok(top_ids) = enum_child_ids(content, PCWSTR(wide_sid.as_ptr())) else {
                    continue;
                };
                for tid in top_ids {
                    let Some(meta) = read_wpd_meta(&props, &keys, &tid) else {
                        continue;
                    };
                    if !meta.is_dir || !is_curated_android_root(&meta.name) {
                        continue;
                    }
                    let mut stack = vec![(tid, vec![meta.name])];
                    while let Some((dir_id, rel)) = stack.pop() {
                        let wide_dir = to_wide(&dir_id);
                        let Ok(children) = enum_child_ids(content, PCWSTR(wide_dir.as_ptr())) else {
                            continue;
                        };
                        for cid in children {
                            let Some(cmeta) = read_wpd_meta(&props, &keys, &cid) else {
                                continue;
                            };
                            if should_skip_android_entry(&cmeta.name, cmeta.is_dir) {
                                continue;
                            }
                            let mut next_rel = rel.clone();
                            next_rel.push(cmeta.name.clone());
                            if cmeta.is_dir {
                                stack.push((cid, next_rel));
                            } else if is_supported_media(&cmeta.name, filter) {
                                let seg_refs: Vec<&str> =
                                    next_rel.iter().map(String::as_str).collect();
                                let remote_path =
                                    format_android_remote_path(&storage_label, &seg_refs);
                                map.insert(remote_path.clone(), cid);
                                results.push(RemoteMediaFile {
                                    remote_path,
                                    file_name: cmeta.name,
                                    size: cmeta.size,
                                    mtime_secs: cmeta.mtime_secs,
                                });
                            }
                        }
                    }
                }
            }
            results.sort_by(|a, b| a.remote_path.cmp(&b.remote_path));
            Ok((results, map))
        }
    }

    fn wpd_read_prefix(
        content: &IPortableDeviceContent,
        object_id: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, BackupError> {
        unsafe {
            let resources: IPortableDeviceResources = content
                .Transfer()
                .map_err(|e| BackupError::Device(format!("WPD Transfer failed: {e}")))?;
            let wide_id = to_wide(object_id);
            let mut opt_buf: u32 = 0;
            let mut stream = None;
            resources
                .GetStream(
                    PCWSTR(wide_id.as_ptr()),
                    &WPD_RESOURCE_DEFAULT,
                    STGM_READ.0,
                    &mut opt_buf,
                    &mut stream,
                )
                .map_err(|e| BackupError::Device(format!("WPD GetStream failed: {e}")))?;
            let stream = stream
                .ok_or_else(|| BackupError::Device("WPD GetStream returned null IStream".into()))?;
            let mut out = vec![0u8; max_bytes];
            let mut total = 0usize;
            while total < max_bytes {
                let mut read_len: u32 = 0;
                let want = (max_bytes - total).min(u32::MAX as usize) as u32;
                let hr = stream.Read(
                    out[total..].as_mut_ptr().cast(),
                    want,
                    Some(&mut read_len),
                );
                if hr.is_err() {
                    return Err(BackupError::Device(format!("WPD stream read failed: {hr:?}")));
                }
                if read_len == 0 {
                    break;
                }
                total += read_len as usize;
            }
            out.truncate(total);
            Ok(out)
        }
    }

    fn wpd_stream_object(
        content: &IPortableDeviceContent,
        object_id: &str,
        tx: tokio::sync::mpsc::Sender<std::io::Result<Vec<u8>>>,
    ) {
        let res: Result<(), BackupError> = (|| unsafe {
            let resources: IPortableDeviceResources = content
                .Transfer()
                .map_err(|e| BackupError::Device(format!("WPD Transfer failed: {e}")))?;
            let wide_id = to_wide(object_id);
            let mut opt_buf: u32 = 0;
            let mut stream = None;
            resources
                .GetStream(
                    PCWSTR(wide_id.as_ptr()),
                    &WPD_RESOURCE_DEFAULT,
                    STGM_READ.0,
                    &mut opt_buf,
                    &mut stream,
                )
                .map_err(|e| BackupError::Device(format!("WPD GetStream failed: {e}")))?;
            let stream = stream
                .ok_or_else(|| BackupError::Device("WPD GetStream returned null IStream".into()))?;
            let chunk_size = (opt_buf as usize).clamp(64 * 1024, WPD_STREAM_CHUNK);
            loop {
                let mut buf = vec![0u8; chunk_size];
                let mut read_len: u32 = 0;
                let hr = stream.Read(
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    Some(&mut read_len),
                );
                if hr.is_err() {
                    return Err(BackupError::Device(format!("WPD stream read failed: {hr:?}")));
                }
                if read_len == 0 {
                    break;
                }
                buf.truncate(read_len as usize);
                if tx.blocking_send(Ok(buf)).is_err() {
                    break;
                }
            }
            Ok(())
        })();
        if let Err(err) = res {
            let _ = tx.blocking_send(Err(std::io::Error::other(err.to_string())));
        }
    }

    fn wpd_delete_object(
        content: &IPortableDeviceContent,
        object_id: &str,
    ) -> Result<(), BackupError> {
        unsafe {
            let vals: IPortableDeviceValues =
                CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| BackupError::Device(format!("WPD Values failed: {e}")))?;
            let wide_id = to_wide(object_id);
            vals.SetStringValue(&WPD_OBJECT_ID, PCWSTR(wide_id.as_ptr()))
                .map_err(|e| BackupError::Device(format!("WPD SetStringValue failed: {e}")))?;
            let pv = vals
                .GetValue(&WPD_OBJECT_ID)
                .map_err(|e| BackupError::Device(format!("WPD GetValue failed: {e}")))?;
            let coll: IPortableDevicePropVariantCollection = CoCreateInstance(
                &PortableDevicePropVariantCollection,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .map_err(|e| BackupError::Device(format!("WPD Collection failed: {e}")))?;
            coll.Add(&pv)
                .map_err(|e| BackupError::Device(format!("WPD Collection::Add failed: {e}")))?;
            content
                .Delete(
                    PORTABLE_DEVICE_DELETE_NO_RECURSION.0 as u32,
                    &coll,
                    std::ptr::null_mut(),
                )
                .map_err(|e| BackupError::Device(format!("WPD Delete failed: {e}")))?;
            Ok(())
        }
    }
}

// ============================================================================
// Public cross-platform Android discovery & MediaSource
// ============================================================================

/// Discovers connected Android MTP devices on macOS, Linux (GVfs + nusb), and Windows (WPD).
pub fn list_android_devices() -> Vec<ConnectedDevice> {
    #[cfg(target_os = "macos")]
    {
        let mut next_id = 10_000u32;
        usb_mtp::list_usb_mtp_devices(&mut next_id)
            .into_iter()
            .map(|(d, _)| d)
            .collect()
    }
    #[cfg(target_os = "linux")]
    {
        let mut next_id = 10_000u32;
        let gvfs_mounts = gvfs::list_mounts();
        let mut matched_gvfs = vec![false; gvfs_mounts.len()];
        let mut out = Vec::new();
        for (dev, desc) in usb_mtp::list_usb_mtp_devices(&mut next_id) {
            for (idx, gm) in gvfs_mounts.iter().enumerate() {
                if gvfs::mount_matches_usb(
                    gm,
                    desc.serial.as_deref(),
                    &desc.bus_id,
                    desc.device_address,
                ) {
                    matched_gvfs[idx] = true;
                }
            }
            out.push(dev);
        }
        for (idx, gm) in gvfs_mounts.iter().enumerate() {
            if !matched_gvfs[idx] {
                out.push(gvfs::mount_to_device(gm, next_id));
                next_id += 1;
            }
        }
        out
    }
    #[cfg(target_os = "windows")]
    {
        wpd::list_wpd_devices()
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        Vec::new()
    }
}

#[allow(dead_code)]
enum AndroidBackend {
    #[cfg(target_os = "linux")]
    Gvfs {
        mount_root: std::path::PathBuf,
        paths: Arc<Mutex<HashMap<String, std::path::PathBuf>>>,
    },
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    UsbMtp {
        session: Arc<std::sync::Mutex<usb_mtp::MtpUsbSession>>,
        handles: Arc<Mutex<HashMap<String, u32>>>,
    },
    #[cfg(target_os = "windows")]
    Wpd(Arc<wpd::WpdActor>),
}

/// Live Android MTP source implementing `MediaSource` across macOS, Linux, and Windows.
pub struct AndroidMediaSource {
    backend: AndroidBackend,
}

impl AndroidMediaSource {
    pub async fn connect_by_udid(udid: &str) -> Result<Self, BackupError> {
        let udid = udid.to_string();
        #[cfg(target_os = "linux")]
        {
            let usb_hint = usb_mtp::discover_usb_mtp_descriptors()
                .into_iter()
                .find(|(_, d)| d.udid == udid)
                .map(|(_, d)| (d.serial, d.bus_id, d.device_address));
            if let Some(mount) = gvfs::find_mount_for_udid(
                &udid,
                usb_hint
                    .as_ref()
                    .map(|(s, b, a)| (s, b.as_str(), *a)),
            ) {
                return Ok(Self {
                    backend: AndroidBackend::Gvfs {
                        mount_root: mount.path,
                        paths: Arc::new(Mutex::new(HashMap::new())),
                    },
                });
            }
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let sess = tokio::task::spawn_blocking(move || usb_mtp::MtpUsbSession::connect(&udid))
                .await
                .map_err(|e| BackupError::Device(format!("Android connect join failed: {e}")))??;
            Ok(Self {
                backend: AndroidBackend::UsbMtp {
                    session: Arc::new(std::sync::Mutex::new(sess)),
                    handles: Arc::new(Mutex::new(HashMap::new())),
                },
            })
        }
        #[cfg(target_os = "windows")]
        {
            let actor = tokio::task::spawn_blocking(move || wpd::WpdActor::connect(&udid))
                .await
                .map_err(|e| BackupError::Device(format!("WPD connect join failed: {e}")))??;
            Ok(Self {
                backend: AndroidBackend::Wpd(Arc::new(actor)),
            })
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
        {
            let _ = udid;
            Err(BackupError::Device(
                "Android MTP is not supported on this OS".into(),
            ))
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    async fn resolve_usb_handle(&self, remote_path: &str) -> Result<u32, BackupError> {
        #[allow(unreachable_patterns)]
        let handles = match &self.backend {
            AndroidBackend::UsbMtp { handles, .. } => handles,
            _ => return Err(BackupError::Device("not a USB MTP session".into())),
        };
        if let Some(h) = handles.lock().await.get(remote_path).copied() {
            return Ok(h);
        }
        let _ = self
            .list_media(MediaFilter {
                include_videos: true,
                include_aae: true,
            })
            .await?;
        handles
            .lock()
            .await
            .get(remote_path)
            .copied()
            .ok_or_else(|| BackupError::Device(format!("MTP handle not found for {remote_path}")))
    }
}

impl MediaSource for AndroidMediaSource {
    fn list_media(
        &self,
        filter: MediaFilter,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RemoteMediaFile>, BackupError>> + Send + '_>> {
        Box::pin(async move {
            match &self.backend {
                #[cfg(target_os = "linux")]
                AndroidBackend::Gvfs { mount_root, paths } => {
                    let root = mount_root.clone();
                    let (files, pairs) =
                        tokio::task::spawn_blocking(move || gvfs::list_media_in_mount(&root, filter))
                            .await
                            .map_err(|e| {
                                BackupError::Device(format!("GVfs list join failed: {e}"))
                            })??;
                    let mut guard = paths.lock().await;
                    guard.clear();
                    for (rp, pb) in pairs {
                        guard.insert(rp, pb);
                    }
                    Ok(files)
                }
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                AndroidBackend::UsbMtp { session, handles } => {
                    let sess = Arc::clone(session);
                    let (files, map) = tokio::task::spawn_blocking(move || {
                        let mut guard = sess
                            .lock()
                            .map_err(|_| BackupError::Device("MTP session lock poisoned".into()))?;
                        guard.list_media(filter)
                    })
                    .await
                    .map_err(|e| BackupError::Device(format!("MTP list join failed: {e}")))??;
                    *handles.lock().await = map;
                    Ok(files)
                }
                #[cfg(target_os = "windows")]
                AndroidBackend::Wpd(actor) => actor.list_media(filter).await,
            }
        })
    }

    fn list_media_cached(
        &self,
        filter: MediaFilter,
        _known: &HashMap<String, KnownFile>,
        _dir_cache: &HashMap<String, (i64, usize)>,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<(Vec<RemoteMediaFile>, Vec<(String, i64, usize)>), BackupError>>
                + Send
                + '_,
        >,
    > {
        Box::pin(async move {
            let files = self.list_media(filter).await?;
            Ok((files, Vec::new()))
        })
    }

    fn open_reader(
        &self,
        remote_path: &str,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedAsyncRead, BackupError>> + Send + '_>> {
        let remote_path = remote_path.to_string();
        Box::pin(async move {
            match &self.backend {
                #[cfg(target_os = "linux")]
                AndroidBackend::Gvfs { mount_root, paths } => {
                    let local_path = if let Some(p) = paths.lock().await.get(&remote_path).cloned() {
                        p
                    } else {
                        mount_root.join(remote_path.trim_start_matches('/'))
                    };
                    let file = tokio::fs::File::open(&local_path).await?;
                    Ok(Box::new(file) as BoxedAsyncRead)
                }
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                AndroidBackend::UsbMtp { session, .. } => {
                    let handle = self.resolve_usb_handle(&remote_path).await?;
                    let sess = Arc::clone(session);
                    let (tx, reader) = usb_mtp::make_stream_reader();
                    tokio::task::spawn_blocking(move || {
                        if let Ok(mut guard) = sess.lock() {
                            guard.stream_object_to_channel(handle, tx);
                        }
                    });
                    Ok(Box::new(reader) as BoxedAsyncRead)
                }
                #[cfg(target_os = "windows")]
                AndroidBackend::Wpd(actor) => {
                    let reader = actor.open_reader(&remote_path).await?;
                    Ok(Box::new(reader) as BoxedAsyncRead)
                }
            }
        })
    }

    fn read_prefix(
        &self,
        remote_path: &str,
        max_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, BackupError>> + Send + '_>> {
        let remote_path = remote_path.to_string();
        Box::pin(async move {
            match &self.backend {
                #[cfg(target_os = "linux")]
                AndroidBackend::Gvfs { mount_root, paths } => {
                    use tokio::io::AsyncReadExt;
                    let local_path = if let Some(p) = paths.lock().await.get(&remote_path).cloned() {
                        p
                    } else {
                        mount_root.join(remote_path.trim_start_matches('/'))
                    };
                    let file = tokio::fs::File::open(&local_path).await?;
                    let mut limited = file.take(max_bytes as u64);
                    let mut buf = Vec::with_capacity(max_bytes.min(65_536));
                    limited.read_to_end(&mut buf).await?;
                    Ok(buf)
                }
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                AndroidBackend::UsbMtp { session, .. } => {
                    let handle = self.resolve_usb_handle(&remote_path).await?;
                    let sess = Arc::clone(session);
                    tokio::task::spawn_blocking(move || {
                        let mut guard = sess
                            .lock()
                            .map_err(|_| BackupError::Device("MTP session lock poisoned".into()))?;
                        guard.read_prefix(handle, max_bytes)
                    })
                    .await
                    .map_err(|e| BackupError::Device(format!("MTP prefix join failed: {e}")))?
                }
                #[cfg(target_os = "windows")]
                AndroidBackend::Wpd(actor) => actor.read_prefix(&remote_path, max_bytes).await,
            }
        })
    }

    fn delete_remote_file(
        &self,
        remote_path: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(), BackupError>> + Send + '_>> {
        let remote_path = remote_path.to_string();
        Box::pin(async move {
            match &self.backend {
                #[cfg(target_os = "linux")]
                AndroidBackend::Gvfs { mount_root, paths } => {
                    let local_path = paths
                        .lock()
                        .await
                        .remove(&remote_path)
                        .unwrap_or_else(|| mount_root.join(remote_path.trim_start_matches('/')));
                    tokio::fs::remove_file(&local_path).await?;
                    Ok(())
                }
                #[cfg(any(target_os = "macos", target_os = "linux"))]
                AndroidBackend::UsbMtp { session, handles } => {
                    let handle = self.resolve_usb_handle(&remote_path).await?;
                    let sess = Arc::clone(session);
                    tokio::task::spawn_blocking(move || {
                        let mut guard = sess
                            .lock()
                            .map_err(|_| BackupError::Device("MTP session lock poisoned".into()))?;
                        guard.delete_object(handle)
                    })
                    .await
                    .map_err(|e| BackupError::Device(format!("MTP delete join failed: {e}")))??;
                    handles.lock().await.remove(&remote_path);
                    Ok(())
                }
                #[cfg(target_os = "windows")]
                AndroidBackend::Wpd(actor) => actor.delete_remote_file(&remote_path).await,
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_ptp_string(buf: &mut Vec<u8>, s: &str) {
        if s.is_empty() {
            buf.push(0);
            return;
        }
        let u16s: Vec<u16> = s.encode_utf16().chain(Some(0)).collect();
        buf.push(u16s.len() as u8);
        for c in u16s {
            buf.extend_from_slice(&c.to_le_bytes());
        }
    }

    #[test]
    fn android_udid_and_root_filtering() {
        assert!(!is_apple_usb_vendor(0x18D1));
        assert!(is_apple_usb_vendor(0x05AC));

        let udid = make_android_udid(Some("38101FDJH00123"), Some("Google"), Some("Pixel 8"), 0x18D1, 0x4EE1);
        assert_eq!(udid, "android:38101FDJH00123");
        assert!(is_android_udid(&udid));

        let fallback = make_android_udid(Some("0123456789ABCDEF"), Some("Acme"), Some("Phone"), 0x1234, 0x5678);
        assert!(fallback.starts_with("android:dev-"));

        assert!(is_curated_android_root("DCIM"));
        assert!(is_curated_android_root("Pictures"));
        assert!(is_curated_android_root("Movies"));
        assert!(is_curated_android_root("Download"));
        assert!(!is_curated_android_root("Android"));
        assert!(!is_curated_android_root("Alarms"));

        assert!(should_skip_android_entry(".thumbnails", true));
        assert!(should_skip_android_entry(".trashed-123.jpg", false));
        assert!(should_skip_android_entry("._IMG_001.jpg", false));
        assert!(should_skip_android_entry(".nomedia", false));
        assert!(should_skip_android_entry("Android", true));
        assert!(!should_skip_android_entry("Camera", true));
        assert!(!should_skip_android_entry("IMG_20260101.jpg", false));
    }

    #[test]
    fn ptp_parsers_decode_device_storage_and_object_info() {
        // u32 handle array
        let mut arr = Vec::new();
        arr.extend_from_slice(&2u32.to_le_bytes());
        arr.extend_from_slice(&0x0001_0001u32.to_le_bytes());
        arr.extend_from_slice(&42u32.to_le_bytes());
        assert_eq!(parse_ptp_u32_array(&arr).unwrap(), vec![0x0001_0001, 42]);

        // StorageInfo (26 fixed bytes + description + volume)
        let mut st = vec![0u8; 26];
        push_ptp_string(&mut st, "Internal shared storage");
        push_ptp_string(&mut st, "");
        assert_eq!(parse_ptp_storage_label(&st, 1), "Internal shared storage");

        // ObjectInfo (52 fixed bytes + filename + capture + mod + keywords)
        let mut obj = vec![0u8; 52];
        obj[0..4].copy_from_slice(&0x0001_0001u32.to_le_bytes());
        obj[4..6].copy_from_slice(&0x3801u16.to_le_bytes()); // JPEG
        obj[8..12].copy_from_slice(&1_234_567u32.to_le_bytes());
        obj[38..42].copy_from_slice(&99u32.to_le_bytes());
        push_ptp_string(&mut obj, "PXL_20260101_120000.jpg");
        push_ptp_string(&mut obj, "20260101T120000");
        push_ptp_string(&mut obj, "20260101T120500");
        push_ptp_string(&mut obj, "");
        let parsed = parse_ptp_object_info(&obj).unwrap();
        assert_eq!(parsed.storage_id, 0x0001_0001);
        assert_eq!(parsed.compressed_size, 1_234_567);
        assert_eq!(parsed.parent_object, 99);
        assert_eq!(parsed.filename, "PXL_20260101_120000.jpg");
        assert!(parsed.capture_date_secs > 1_767_000_000);

        // DeviceInfo
        let mut dev = Vec::new();
        dev.extend_from_slice(&100u16.to_le_bytes()); // std ver
        dev.extend_from_slice(&6u32.to_le_bytes()); // vendor ext
        dev.extend_from_slice(&100u16.to_le_bytes()); // vendor ext ver
        push_ptp_string(&mut dev, "microsoft.com: 1.0;");
        dev.extend_from_slice(&0u16.to_le_bytes()); // functional mode
        // ops: count=2
        dev.extend_from_slice(&2u32.to_le_bytes());
        dev.extend_from_slice(&0x1009u16.to_le_bytes());
        dev.extend_from_slice(&0x101Bu16.to_le_bytes());
        // 4 empty arrays
        for _ in 0..4 {
            dev.extend_from_slice(&0u32.to_le_bytes());
        }
        push_ptp_string(&mut dev, "Google");
        push_ptp_string(&mut dev, "Pixel 8");
        push_ptp_string(&mut dev, "1.0");
        push_ptp_string(&mut dev, "ABC123");
        let di = parse_ptp_device_info(&dev).unwrap();
        assert_eq!(di.operations_supported, vec![0x1009, 0x101B]);
        assert_eq!(di.manufacturer, "Google");
        assert_eq!(di.model, "Pixel 8");
        assert_eq!(di.serial_number, "ABC123");
    }

    #[test]
    fn filters_out_external_drives_and_volumes_from_wpd() {
        assert!(is_non_phone_wpd_pnp(
            r"\\?\swd#wpdbusenum#_??_usbstor#disk&ven_wd&prod_elements_2621&rev_1034#575841#{53f56307-b6bf-11d0-94f2-00a0c91efb8b}#{6ac27878-a6fa-4155-ba85-f98f491d4f33}"
        ));
        assert!(is_non_phone_wpd_pnp(
            r"\\?\swd#wpdbusenum#{12345678-0000-0000-0000-000000000000}#0000000000100000#{6ac27878-a6fa-4155-ba85-f98f491d4f33}"
        ));
        assert!(is_non_phone_wpd_pnp(r"\\?\scsi#disk&ven_samsung&prod_t7#1234"));
        assert!(!is_non_phone_wpd_pnp(
            r"\\?\usb#vid_18d1&pid_4ee1#abc123456#{6ac27878-a6fa-4155-ba85-f98f491d4f33}"
        ));
        assert!(!is_non_phone_wpd_pnp(
            r"\\?\usb#vid_04e8&pid_6860&mi_00#7&12345&0&0000#{6ac27878-a6fa-4155-ba85-f98f491d4f33}"
        ));
    }
}

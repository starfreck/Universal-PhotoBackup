use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::UNIX_EPOCH;

use idevice::IdeviceService;
use idevice::provider::UsbmuxdProvider;
use idevice::services::afc::{AfcClient, file::OwnedFileDescriptor, opcode::AfcFopenMode};
use idevice::services::lockdown::LockdownClient;
use idevice::usbmuxd::{Connection as UsbmuxdConnectionType, UsbmuxdAddr, UsbmuxdConnection};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, ReadBuf};
use tokio::sync::Mutex;

use crate::BackupError;
use crate::index::KnownFile;
use crate::sync::{MediaFilter, is_supported_media};

/// Checks if the host `usbmuxd` daemon / Apple Mobile Device Service is reachable.
pub async fn check_usbmuxd_health() -> Result<(), String> {
    UsbmuxdConnection::default()
        .await
        .map(|_| ())
        .map_err(|e| format!("usbmuxd not reachable: {e}"))
}

fn default_device_class() -> String {
    "iPhone".to_string()
}

fn default_connection() -> String {
    "usb".to_string()
}

fn default_platform() -> String {
    "ios".to_string()
}

/// Summary of a USB or Wi-Fi connected phone/tablet (iOS/iPadOS or Android MTP).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectedDevice {
    pub udid: String,
    pub device_id: u32,
    pub name: String,
    #[serde(default = "default_device_class")]
    pub device_class: String,
    #[serde(default = "default_connection")]
    pub connection: String,
    #[serde(default = "default_platform")]
    pub platform: String,
}

/// Lists all USB-connected iPhones and iPads via `usbmuxd`.
pub async fn list_connected_devices() -> Result<Vec<ConnectedDevice>, BackupError> {
    list_connected_devices_with_options(false).await
}

/// Lists iPhones and iPads via `usbmuxd` (USB always; Wi-Fi network devices when `allow_wifi` is true).
/// Deduplicates by UDID, preferring USB over Wi-Fi if both are present.
pub async fn list_connected_devices_with_options(
    allow_wifi: bool,
) -> Result<Vec<ConnectedDevice>, BackupError> {
    let mut mux = UsbmuxdConnection::default()
        .await
        .map_err(|e| BackupError::Device(format!("usbmuxd connect failed: {e}")))?;
    let mut devices = mux
        .get_devices()
        .await
        .map_err(|e| BackupError::Device(format!("usbmuxd list failed: {e}")))?;

    // Sort USB entries before Network entries so USB wins deduplication.
    devices.sort_by_key(|d| match d.connection_type {
        UsbmuxdConnectionType::Usb => 0,
        _ => 1,
    });

    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for dev in devices {
        let conn_label = match dev.connection_type {
            UsbmuxdConnectionType::Usb => "usb",
            UsbmuxdConnectionType::Network(_) if allow_wifi => "wifi",
            _ => continue,
        };
        if !seen.insert(dev.udid.clone()) {
            continue;
        }
        let provider = UsbmuxdProvider {
            addr: UsbmuxdAddr::default(),
            tag: 0,
            udid: dev.udid.clone(),
            device_id: dev.device_id,
            label: "universal-photobackup".into(),
        };
        let (name_opt, class_opt) = read_device_info(&provider).await;
        let name = name_opt.unwrap_or_else(|| dev.udid.clone());
        let device_class = class_opt.unwrap_or_else(default_device_class);

        out.push(ConnectedDevice {
            udid: dev.udid,
            device_id: dev.device_id,
            name,
            device_class,
            connection: conn_label.to_string(),
            platform: "ios".to_string(),
        });
    }
    Ok(out)
}

async fn read_device_info(provider: &UsbmuxdProvider) -> (Option<String>, Option<String>) {
    let Ok(mut lockdown) = LockdownClient::connect(provider).await else {
        return (None, None);
    };
    let name = lockdown
        .get_value(Some("DeviceName"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(|s| s.to_string()))
        .filter(|s| !s.trim().is_empty());
    let fallback_product = if name.is_none() {
        lockdown
            .get_value(Some("ProductType"), None)
            .await
            .ok()
            .and_then(|v| v.as_string().map(|s| s.to_string()))
    } else {
        None
    };
    let device_class = lockdown
        .get_value(Some("DeviceClass"), None)
        .await
        .ok()
        .and_then(|v| v.as_string().map(|s| s.to_string()));
    (name.or(fallback_product), device_class)
}

/// A media file discovered on an iPhone (or mock source).
#[derive(Debug, Clone)]
pub struct RemoteMediaFile {
    pub remote_path: String,
    pub file_name: String,
    pub size: u64,
    pub mtime_secs: i64,
}

pub type BoxedAsyncRead = Box<dyn AsyncRead + Unpin + Send>;

/// Abstraction over an iPhone AFC connection or a local mock directory.
pub trait MediaSource: Send + Sync {
    fn list_media(
        &self,
        filter: MediaFilter,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RemoteMediaFile>, BackupError>> + Send + '_>>;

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
    ) -> Pin<Box<dyn Future<Output = Result<BoxedAsyncRead, BackupError>> + Send + '_>>;

    /// Deletes `remote_path` from the device/source (only called after verified local backup).
    fn delete_remote_file(
        &self,
        _remote_path: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(), BackupError>> + Send + '_>> {
        Box::pin(async {
            Err(BackupError::Device(
                "device deletion not supported for this source".into(),
            ))
        })
    }

    /// Reads up to `max_bytes` from the start of `remote_path` (for fast EXIF/thumbnail extraction).
    fn read_prefix(
        &self,
        remote_path: &str,
        max_bytes: usize,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<u8>, BackupError>> + Send + '_>> {
        let remote_path = remote_path.to_string();
        Box::pin(async move {
            let reader = self.open_reader(&remote_path).await?;
            let mut limited = reader.take(max_bytes as u64);
            let mut buf = Vec::with_capacity(max_bytes.min(65_536));
            limited.read_to_end(&mut buf).await?;
            Ok(buf)
        })
    }
}

/// Live iPhone/iPad source using persistent Apple File Conduit (AFC) sessions over `usbmuxd` (USB or Wi-Fi).
pub struct AfcMediaSource {
    provider: UsbmuxdProvider,
    meta_client: Mutex<AfcClient>,
    stream_pool: Arc<Mutex<Vec<AfcClient>>>,
}

impl AfcMediaSource {
    /// Connects to the device with `udid` (preferring USB over Wi-Fi) and opens pooled AFC sessions.
    pub async fn connect_by_udid(udid: &str) -> Result<Self, BackupError> {
        let mut mux = UsbmuxdConnection::default()
            .await
            .map_err(|e| BackupError::Device(format!("usbmuxd connect failed: {e}")))?;
        let all = mux
            .get_devices()
            .await
            .map_err(|e| BackupError::Device(format!("device {udid} list failed: {e}")))?;
        let dev = all
            .iter()
            .filter(|d| d.udid == udid)
            .min_by_key(|d| match d.connection_type {
                UsbmuxdConnectionType::Usb => 0,
                _ => 1,
            })
            .cloned()
            .ok_or_else(|| BackupError::Device(format!("device {udid} not found")))?;

        let provider = UsbmuxdProvider {
            addr: UsbmuxdAddr::default(),
            tag: 0,
            udid: dev.udid,
            device_id: dev.device_id,
            label: "universal-photobackup".into(),
        };
        let meta_client = AfcClient::connect(&provider)
            .await
            .map_err(|e| BackupError::Device(format!("AFC connect failed: {e}")))?;
        let mut pooled = Vec::with_capacity(2);
        if let Ok(c1) = AfcClient::connect(&provider).await {
            pooled.push(c1);
        }

        Ok(Self {
            provider,
            meta_client: Mutex::new(meta_client),
            stream_pool: Arc::new(Mutex::new(pooled)),
        })
    }
}

/// Wraps `OwnedFileDescriptor` so the underlying `AfcClient` is returned to `pool` on close/drop,
/// avoiding a new `usbmuxd` + `lockdownd` handshake for every single photo.
struct PooledAfcReader {
    fd: Option<OwnedFileDescriptor>,
    pool: Arc<Mutex<Vec<AfcClient>>>,
}

impl AsyncRead for PooledAfcReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let Some(fd) = self.fd.as_mut() else {
            return Poll::Ready(Ok(()));
        };
        Pin::new(fd).poll_read(cx, buf)
    }
}

impl Drop for PooledAfcReader {
    fn drop(&mut self) {
        if let Some(fd) = self.fd.take() {
            let pool = Arc::clone(&self.pool);
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    if let Ok(client) = fd.close().await {
                        let mut guard = pool.lock().await;
                        if guard.len() < 2 {
                            guard.push(client);
                        }
                    }
                });
            }
        }
    }
}

impl MediaSource for AfcMediaSource {
    fn list_media(
        &self,
        filter: MediaFilter,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RemoteMediaFile>, BackupError>> + Send + '_>> {
        Box::pin(async move {
            let known = HashMap::new();
            let dir_cache = HashMap::new();
            let (files, _) = self.scan_dcim_cached(filter, &known, &dir_cache).await?;
            Ok(files)
        })
    }

    fn list_media_cached(
        &self,
        filter: MediaFilter,
        known: &HashMap<String, KnownFile>,
        dir_cache: &HashMap<String, (i64, usize)>,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<(Vec<RemoteMediaFile>, Vec<(String, i64, usize)>), BackupError>>
                + Send
                + '_,
        >,
    > {
        let known = known.clone();
        let dir_cache = dir_cache.clone();
        Box::pin(async move { self.scan_dcim_cached(filter, &known, &dir_cache).await })
    }

    fn open_reader(
        &self,
        remote_path: &str,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedAsyncRead, BackupError>> + Send + '_>> {
        let remote_path = remote_path.to_string();
        let provider = self.provider.clone();
        let pool = Arc::clone(&self.stream_pool);
        Box::pin(async move {
            let pooled = pool.lock().await.pop();
            let client = match pooled {
                Some(c) => c,
                None => AfcClient::connect(&provider)
                    .await
                    .map_err(|e| BackupError::Device(format!("AFC stream connect failed: {e}")))?,
            };
            let fd = match client.open_owned(remote_path.clone(), AfcFopenMode::RdOnly).await {
                Ok(fd) => fd,
                Err(_) => {
                    // Pooled socket may have gone stale; reconnect once.
                    let fresh = AfcClient::connect(&provider)
                        .await
                        .map_err(|e| BackupError::Device(format!("AFC reconnect failed: {e}")))?;
                    fresh
                        .open_owned(remote_path, AfcFopenMode::RdOnly)
                        .await
                        .map_err(|e| BackupError::Device(format!("AFC open failed: {e}")))?
                }
            };
            Ok(Box::new(PooledAfcReader {
                fd: Some(fd),
                pool,
            }) as BoxedAsyncRead)
        })
    }

    fn delete_remote_file(
        &self,
        remote_path: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(), BackupError>> + Send + '_>> {
        let remote_path = remote_path.to_string();
        Box::pin(async move {
            let mut client = self.meta_client.lock().await;
            client
                .remove(remote_path)
                .await
                .map_err(|e| BackupError::Device(format!("AFC remove failed: {e}")))
        })
    }
}

impl AfcMediaSource {
    async fn scan_dcim_cached(
        &self,
        filter: MediaFilter,
        known: &HashMap<String, KnownFile>,
        dir_cache: &HashMap<String, (i64, usize)>,
    ) -> Result<(Vec<RemoteMediaFile>, Vec<(String, i64, usize)>), BackupError> {
        let mut client = self.meta_client.lock().await;
        let mut results = Vec::new();
        let mut updated_dirs = Vec::new();
        let mut stack = vec!["/DCIM".to_string()];

        while let Some(dir) = stack.pop() {
            let entries = client
                .list_dir(&dir)
                .await
                .map_err(|err| BackupError::Device(format!("list_dir {dir} failed: {err}")))?;

            let dir_mtime = client
                .get_file_info(&dir)
                .await
                .map(|i| i.modified.and_utc().timestamp())
                .unwrap_or(0);

            // Fast path: if folder mtime & entry count match cache and all media files
            // inside are already in `known`, skip all per-file `get_file_info` USB calls.
            if dir != "/DCIM"
                && let Some(&(cached_mtime, cached_count)) = dir_cache.get(&dir)
                && cached_mtime == dir_mtime
                && cached_count == entries.len()
            {
                let mut all_hit = true;
                let mut cached_items = Vec::new();
                for name in &entries {
                    if name == "." || name == ".." {
                        continue;
                    }
                    if !is_supported_media(name, filter) {
                        continue;
                    }
                    let full_path = format!("{dir}/{name}");
                    if let Some(k) = known.get(&full_path) {
                        cached_items.push(RemoteMediaFile {
                            remote_path: full_path,
                            file_name: name.clone(),
                            size: k.file_size,
                            mtime_secs: k.mtime_secs,
                        });
                    } else {
                        all_hit = false;
                        break;
                    }
                }
                if all_hit {
                    results.extend(cached_items);
                    continue;
                }
            }

            for name in &entries {
                if name == "." || name == ".." {
                    continue;
                }
                let full_path = format!("{dir}/{name}");
                let info = match client.get_file_info(&full_path).await {
                    Ok(i) => i,
                    Err(_) => continue,
                };
                if info.st_ifmt == "S_IFDIR" {
                    stack.push(full_path);
                } else if info.st_ifmt == "S_IFREG" && is_supported_media(name, filter) {
                    results.push(RemoteMediaFile {
                        remote_path: full_path,
                        file_name: name.clone(),
                        size: info.size as u64,
                        mtime_secs: info.modified.and_utc().timestamp(),
                    });
                }
            }

            if dir != "/DCIM" {
                updated_dirs.push((dir, dir_mtime, entries.len()));
            }
        }

        results.sort_by(|a, b| a.remote_path.cmp(&b.remote_path));
        Ok((results, updated_dirs))
    }
}

/// Local directory source used for fast automated tests and offline IPC verification.
pub struct LocalMockSource {
    root: PathBuf,
}

impl LocalMockSource {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }
}

impl MediaSource for LocalMockSource {
    fn list_media(
        &self,
        filter: MediaFilter,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<RemoteMediaFile>, BackupError>> + Send + '_>> {
        Box::pin(async move {
            let mut results = Vec::new();
            collect_local_media(&self.root, &self.root, filter, &mut results)?;
            results.sort_by(|a, b| a.remote_path.cmp(&b.remote_path));
            Ok(results)
        })
    }

    fn open_reader(
        &self,
        remote_path: &str,
    ) -> Pin<Box<dyn Future<Output = Result<BoxedAsyncRead, BackupError>> + Send + '_>> {
        let rel = remote_path.trim_start_matches('/');
        let full = self.root.join(rel);
        Box::pin(async move {
            let file = tokio::fs::File::open(full).await?;
            Ok(Box::new(file) as BoxedAsyncRead)
        })
    }

    fn delete_remote_file(
        &self,
        remote_path: &str,
    ) -> Pin<Box<dyn Future<Output = Result<(), BackupError>> + Send + '_>> {
        let rel = remote_path.trim_start_matches('/');
        let full = self.root.join(rel);
        Box::pin(async move {
            if full.exists() {
                tokio::fs::remove_file(full).await?;
            }
            Ok(())
        })
    }
}

fn collect_local_media(
    base: &Path,
    dir: &Path,
    filter: MediaFilter,
    out: &mut Vec<RemoteMediaFile>,
) -> Result<(), BackupError> {
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let meta = entry.metadata()?;
        if meta.is_dir() {
            collect_local_media(base, &path, filter, out)?;
        } else if meta.is_file() {
            let file_name = entry.file_name().to_string_lossy().to_string();
            if !is_supported_media(&file_name, filter) {
                continue;
            }
            let rel = path
                .strip_prefix(base)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            let mtime_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            out.push(RemoteMediaFile {
                remote_path: format!("/{rel}"),
                file_name,
                size: meta.len(),
                mtime_secs,
            });
        }
    }
    Ok(())
}

//! Platform and package-type aware GitHub Releases update checker & installer.

use std::path::{Path, PathBuf};

use serde::Deserialize;

#[cfg(feature = "ai")]
const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/starfreck/Universal-PhotoBackup/releases/latest";

#[derive(Debug, Clone)]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub update_available: bool,
    pub release_notes: String,
    pub asset_name: String,
    pub asset_url: String,
    pub asset_size: u64,
    pub package_type: String,
    pub package_label: String,
    pub html_url: String,
}

#[cfg(feature = "ai")]
#[derive(Debug, Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Debug, Deserialize, Clone)]
pub struct GhAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

/// Parses `(major, minor, patch)` from `"v0.4.0"` or `"0.4.0"`.
pub fn parse_semver(v: &str) -> (u64, u64, u64) {
    let trimmed = v.trim().trim_start_matches(['v', 'V']);
    let core = trimmed.split(['-', '+']).next().unwrap_or(trimmed);
    let mut parts = core.split('.');
    let major = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let minor = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let patch = parts.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    (major, minor, patch)
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    parse_semver(latest) > parse_semver(current)
}

/// Detects `(package_type, human_label)` for the active OS, UI flavor, and install layout.
pub fn detect_package_type(flavor_hint: &str, exe_hint: Option<&str>) -> (String, String) {
    if cfg!(target_os = "macos") {
        return ("dmg".to_string(), "macOS App (.dmg)".to_string());
    }
    if cfg!(target_os = "windows") {
        let exe_path = exe_hint
            .map(PathBuf::from)
            .or_else(|| std::env::current_exe().ok());
        if let Some(dir) = exe_path.as_deref().and_then(|p| p.parent()) {
            if dir.join("unins000.exe").exists() {
                return (
                    "exe_setup".to_string(),
                    "Windows Installer (.exe)".to_string(),
                );
            }
        }
        return ("zip".to_string(), "Windows Portable (.zip)".to_string());
    }

    let flavor = if flavor_hint.eq_ignore_ascii_case("kde")
        || exe_hint.is_some_and(|e| e.to_ascii_lowercase().contains("kde"))
    {
        "kde"
    } else {
        "gnome"
    };
    let flavor_upper = if flavor == "kde" { "KDE" } else { "GNOME" };

    if std::env::var_os("APPIMAGE").is_some() {
        return (
            format!("{flavor}_appimage"),
            format!("Linux {flavor_upper} (AppImage)"),
        );
    }

    let exe_str = exe_hint
        .map(str::to_string)
        .or_else(|| std::env::current_exe().ok().map(|p| p.to_string_lossy().into_owned()));

    if let Some(exe) = &exe_str {
        if std::process::Command::new("dpkg")
            .args(["-S", exe])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return (format!("{flavor}_deb"), format!("Linux {flavor_upper} (.deb)"));
        }
        if std::process::Command::new("rpm")
            .args(["-qf", exe])
            .output()
            .is_ok_and(|o| o.status.success())
        {
            return (format!("{flavor}_rpm"), format!("Linux {flavor_upper} (.rpm)"));
        }
    }

    (
        format!("{flavor}_appimage"),
        format!("Linux {flavor_upper} (AppImage)"),
    )
}

/// Selects the exact release asset matching `package_type`.
pub fn select_matching_asset<'a>(assets: &'a [GhAsset], package_type: &str) -> Option<&'a GhAsset> {
    assets.iter().find(|a| {
        let n = a.name.to_ascii_lowercase();
        match package_type {
            "dmg" => n.ends_with(".dmg") && n.contains("macos"),
            "exe_setup" => n.ends_with(".exe") && n.contains("setup"),
            "zip" => n.ends_with(".zip") && n.contains("windows"),
            "gnome_appimage" => n.contains("gnome") && n.ends_with(".appimage"),
            "gnome_deb" => n.contains("gnome") && n.ends_with(".deb"),
            "gnome_rpm" => n.contains("gnome") && n.ends_with(".rpm"),
            "kde_appimage" => n.contains("kde") && n.ends_with(".appimage"),
            "kde_deb" => n.contains("kde") && n.ends_with(".deb"),
            "kde_rpm" => n.contains("kde") && n.ends_with(".rpm"),
            _ => false,
        }
    })
}

#[cfg(feature = "ai")]
fn updates_dir() -> PathBuf {
    let base = dirs::cache_dir().unwrap_or_else(std::env::temp_dir);
    let dir = base.join("uphotobackup").join("updates");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

#[cfg(feature = "ai")]
pub async fn check_for_updates(
    current_version: &str,
    flavor_hint: &str,
    exe_hint: Option<&str>,
) -> Result<UpdateCheckResult, String> {
    let (pkg_type, pkg_label) = detect_package_type(flavor_hint, exe_hint);
    let client = reqwest::Client::builder()
        .user_agent(format!("Universal-PhotoBackup/{}", crate::APP_VERSION))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let resp = client
        .get(GITHUB_LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Failed to reach GitHub Releases: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("GitHub API returned HTTP {}", resp.status()));
    }
    let bytes = resp
        .bytes()
        .await
        .map_err(|e| format!("Failed to read GitHub release body: {e}"))?;
    let rel: GhRelease = serde_json::from_slice(&bytes)
        .map_err(|e| format!("Invalid GitHub release JSON: {e}"))?;

    let latest_ver = rel.tag_name.trim_start_matches(['v', 'V']).to_string();
    let cur_ver = if current_version.trim().is_empty() {
        crate::APP_VERSION
    } else {
        current_version.trim()
    };
    let available = is_newer_version(&latest_ver, cur_ver);
    let asset = select_matching_asset(&rel.assets, &pkg_type);

    Ok(UpdateCheckResult {
        current_version: cur_ver.to_string(),
        latest_version: latest_ver,
        update_available: available,
        release_notes: rel.body.trim().to_string(),
        asset_name: asset.map(|a| a.name.clone()).unwrap_or_default(),
        asset_url: asset.map(|a| a.browser_download_url.clone()).unwrap_or_default(),
        asset_size: asset.map(|a| a.size).unwrap_or(0),
        package_type: pkg_type,
        package_label: pkg_label,
        html_url: rel.html_url,
    })
}

#[cfg(not(feature = "ai"))]
pub async fn check_for_updates(
    _current_version: &str,
    _flavor_hint: &str,
    _exe_hint: Option<&str>,
) -> Result<UpdateCheckResult, String> {
    Err("Update checking requires default network features".to_string())
}

#[cfg(feature = "ai")]
pub async fn download_and_install_update<F>(
    asset_url: &str,
    asset_name: &str,
    package_type: &str,
    current_exe_hint: Option<&str>,
    mut on_progress: F,
) -> Result<(String, Option<String>), String>
where
    F: FnMut(u64, u64),
{
    use tokio::io::AsyncWriteExt;

    if asset_url.trim().is_empty() || asset_name.trim().is_empty() {
        return Err("No matching release asset URL found for this package type.".to_string());
    }

    let safe_name = Path::new(asset_name)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Invalid asset filename".to_string())?;
    let dest_path = updates_dir().join(safe_name);
    let part_path = updates_dir().join(format!("{safe_name}.part"));

    let client = reqwest::Client::builder()
        .user_agent(format!("Universal-PhotoBackup/{}", crate::APP_VERSION))
        .build()
        .map_err(|e| format!("HTTP client error: {e}"))?;
    let mut resp = client
        .get(asset_url)
        .send()
        .await
        .map_err(|e| format!("Update download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Update download returned HTTP {}", resp.status()));
    }
    let total = resp.content_length().unwrap_or(0);
    let mut downloaded = 0u64;
    {
        let mut out = tokio::fs::File::create(&part_path)
            .await
            .map_err(|e| format!("Failed to create temp update file: {e}"))?;
        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| format!("Download stream error: {e}"))?
        {
            out.write_all(&chunk)
                .await
                .map_err(|e| format!("Write error: {e}"))?;
            downloaded += chunk.len() as u64;
            on_progress(downloaded, total);
        }
        out.flush().await.map_err(|e| format!("Flush error: {e}"))?;
    }
    std::fs::rename(&part_path, &dest_path)
        .map_err(|e| format!("Failed to finalize download: {e}"))?;

    let dest_clone = dest_path.clone();
    let pkg_owned = package_type.to_string();
    let exe_owned = current_exe_hint.map(str::to_string);
    tokio::task::spawn_blocking(move || {
        install_downloaded_package(&dest_clone, &pkg_owned, exe_owned.as_deref())
    })
    .await
    .map_err(|e| format!("Install task failed: {e}"))?
}

#[cfg(not(feature = "ai"))]
pub async fn download_and_install_update<F>(
    _asset_url: &str,
    _asset_name: &str,
    _package_type: &str,
    _current_exe_hint: Option<&str>,
    _on_progress: F,
) -> Result<(String, Option<String>), String>
where
    F: FnMut(u64, u64),
{
    Err("Update installation requires default network features".to_string())
}

#[cfg(feature = "ai")]
#[allow(unused_variables)]
fn install_downloaded_package(
    pkg_path: &Path,
    package_type: &str,
    current_exe_hint: Option<&str>,
) -> Result<(String, Option<String>), String> {
    if package_type == "dmg" {
        #[cfg(target_os = "macos")]
        {
            let mount_point = updates_dir().join("dmg_mount");
            let _ = std::fs::create_dir_all(&mount_point);
            let attach = std::process::Command::new("hdiutil")
                .args([
                    "attach",
                    pkg_path.to_str().unwrap_or_default(),
                    "-nobrowse",
                    "-quiet",
                    "-mountpoint",
                    mount_point.to_str().unwrap_or_default(),
                ])
                .status()
                .map_err(|e| format!("Failed to mount DMG: {e}"))?;
            if !attach.success() {
                return Err("hdiutil attach failed".to_string());
            }
            let src_app = mount_point.join("Universal PhotoBackup.app");
            let target_app = current_exe_hint
                .and_then(|e| {
                    Path::new(e)
                        .ancestors()
                        .find(|p| p.extension().is_some_and(|x| x == "app"))
                        .map(Path::to_path_buf)
                })
                .unwrap_or_else(|| PathBuf::from("/Applications/Universal PhotoBackup.app"));
            let copy_res = if src_app.exists() {
                let _ = std::fs::remove_dir_all(&target_app);
                std::process::Command::new("ditto")
                    .args([
                        src_app.to_str().unwrap_or_default(),
                        target_app.to_str().unwrap_or_default(),
                    ])
                    .status()
            } else {
                Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "Universal PhotoBackup.app not found in DMG",
                ))
            };
            let _ = std::process::Command::new("hdiutil")
                .args(["detach", mount_point.to_str().unwrap_or_default(), "-quiet"])
                .status();
            let status = copy_res.map_err(|e| format!("Failed to install .app: {e}"))?;
            if !status.success() {
                return Err("Failed to copy updated .app into Applications".to_string());
            }
            return Ok((
                "Update installed. Relaunching Universal PhotoBackup...".to_string(),
                Some(target_app.to_string_lossy().into_owned()),
            ));
        }
    }

    if package_type == "exe_setup" {
        #[cfg(target_os = "windows")]
        {
            std::process::Command::new(pkg_path)
                .args(["/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
                .spawn()
                .map_err(|e| format!("Failed to launch installer: {e}"))?;
            return Ok((
                "Installer started. App will close and restart automatically.".to_string(),
                None,
            ));
        }
    }

    if package_type == "zip" {
        #[cfg(target_os = "windows")]
        {
            let stage = updates_dir().join("win_stage");
            let _ = std::fs::remove_dir_all(&stage);
            std::fs::create_dir_all(&stage).map_err(|e| e.to_string())?;
            let f = std::fs::File::open(pkg_path).map_err(|e| e.to_string())?;
            let mut archive = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
            archive.extract(&stage).map_err(|e| e.to_string())?;

            let target_dir = current_exe_hint
                .and_then(|e| Path::new(e).parent().map(Path::to_path_buf))
                .ok_or_else(|| "Cannot locate application directory".to_string())?;
            let exe_path = current_exe_hint.unwrap_or("UniversalPhotoBackup.exe");
            let script_path = updates_dir().join("apply_update.cmd");
            let script = format!(
                "@echo off\r\ntimeout /t 2 /nobreak >nul\r\nxcopy /E /Y /I \"{}\\*\" \"{}\" >nul\r\nstart \"\" \"{}\"\r\n",
                stage.display(),
                target_dir.display(),
                exe_path
            );
            std::fs::write(&script_path, script).map_err(|e| e.to_string())?;
            std::process::Command::new("cmd")
                .args(["/C", "start", "/B", "", script_path.to_str().unwrap_or_default()])
                .spawn()
                .map_err(|e| format!("Failed to launch update script: {e}"))?;
            return Ok((
                "Portable update ready. Restarting Universal PhotoBackup...".to_string(),
                None,
            ));
        }
    }

    if package_type.ends_with("_appimage") {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(pkg_path)
                .map_err(|e| e.to_string())?
                .permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(pkg_path, perms).map_err(|e| e.to_string())?;

            if let Some(appimage_env) = std::env::var_os("APPIMAGE") {
                let target = PathBuf::from(&appimage_env);
                let tmp_next = target.with_extension("AppImage.new");
                std::fs::copy(pkg_path, &tmp_next).map_err(|e| format!("Copy AppImage: {e}"))?;
                std::fs::set_permissions(&tmp_next, std::fs::Permissions::from_mode(0o755))
                    .map_err(|e| e.to_string())?;
                std::fs::rename(&tmp_next, &target).map_err(|e| format!("Replace AppImage: {e}"))?;
                return Ok((
                    "AppImage updated. Relaunching...".to_string(),
                    Some(target.to_string_lossy().into_owned()),
                ));
            }
            return Ok((
                format!("Downloaded AppImage to {}", pkg_path.display()),
                Some(pkg_path.to_string_lossy().into_owned()),
            ));
        }
    }

    if package_type.ends_with("_deb") {
        #[cfg(target_os = "linux")]
        {
            let status = std::process::Command::new("pkexec")
                .args(["apt-get", "install", "-y", pkg_path.to_str().unwrap_or_default()])
                .status()
                .or_else(|_| {
                    std::process::Command::new("pkexec")
                        .args(["dpkg", "-i", pkg_path.to_str().unwrap_or_default()])
                        .status()
                })
                .map_err(|e| format!("Failed to run pkexec installer: {e}"))?;
            if !status.success() {
                return Err("Package installation cancelled or failed.".to_string());
            }
            return Ok((
                "Updated .deb package installed. Relaunching...".to_string(),
                current_exe_hint.map(str::to_string),
            ));
        }
    }

    if package_type.ends_with("_rpm") {
        #[cfg(target_os = "linux")]
        {
            let status = std::process::Command::new("pkexec")
                .args(["dnf", "install", "-y", pkg_path.to_str().unwrap_or_default()])
                .status()
                .or_else(|_| {
                    std::process::Command::new("pkexec")
                        .args(["rpm", "-Uvh", pkg_path.to_str().unwrap_or_default()])
                        .status()
                })
                .map_err(|e| format!("Failed to run pkexec rpm installer: {e}"))?;
            if !status.success() {
                return Err("RPM installation cancelled or failed.".to_string());
            }
            return Ok((
                "Updated .rpm package installed. Relaunching...".to_string(),
                current_exe_hint.map(str::to_string),
            ));
        }
    }

    Ok((
        format!("Downloaded update to {}", pkg_path.display()),
        None,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_prefixes_and_bumps() {
        assert!(is_newer_version("v0.4.0", "0.3.1"));
        assert!(is_newer_version("0.10.0", "0.9.9"));
        assert!(!is_newer_version("v0.4.0", "0.4.0"));
        assert!(!is_newer_version("0.3.9", "0.4.0"));
    }

    #[test]
    fn asset_matcher_picks_exact_platform_and_package_type() {
        let assets = vec![
            GhAsset { name: "universal-photobackup-gnome_0.4.0_amd64.deb".into(), browser_download_url: "u1".into(), size: 1 },
            GhAsset { name: "universal-photobackup-gnome-0.4.0-x86_64.AppImage".into(), browser_download_url: "u2".into(), size: 1 },
            GhAsset { name: "universal-photobackup-gnome-0.4.0-1.x86_64.rpm".into(), browser_download_url: "u3".into(), size: 1 },
            GhAsset { name: "universal-photobackup-kde_0.4.0_amd64.deb".into(), browser_download_url: "u4".into(), size: 1 },
            GhAsset { name: "universal-photobackup-kde-0.4.0-x86_64.AppImage".into(), browser_download_url: "u5".into(), size: 1 },
            GhAsset { name: "universal-photobackup-kde-0.4.0-1.x86_64.rpm".into(), browser_download_url: "u6".into(), size: 1 },
            GhAsset { name: "UniversalPhotoBackup-macOS.dmg".into(), browser_download_url: "u7".into(), size: 1 },
            GhAsset { name: "UniversalPhotoBackup-Setup-x64.exe".into(), browser_download_url: "u8".into(), size: 1 },
            GhAsset { name: "UniversalPhotoBackup-windows-x86_64.zip".into(), browser_download_url: "u9".into(), size: 1 },
        ];
        assert_eq!(select_matching_asset(&assets, "gnome_deb").unwrap().browser_download_url, "u1");
        assert_eq!(select_matching_asset(&assets, "gnome_appimage").unwrap().browser_download_url, "u2");
        assert_eq!(select_matching_asset(&assets, "gnome_rpm").unwrap().browser_download_url, "u3");
        assert_eq!(select_matching_asset(&assets, "kde_deb").unwrap().browser_download_url, "u4");
        assert_eq!(select_matching_asset(&assets, "kde_appimage").unwrap().browser_download_url, "u5");
        assert_eq!(select_matching_asset(&assets, "kde_rpm").unwrap().browser_download_url, "u6");
        assert_eq!(select_matching_asset(&assets, "dmg").unwrap().browser_download_url, "u7");
        assert_eq!(select_matching_asset(&assets, "exe_setup").unwrap().browser_download_url, "u8");
        assert_eq!(select_matching_asset(&assets, "zip").unwrap().browser_download_url, "u9");
    }
}

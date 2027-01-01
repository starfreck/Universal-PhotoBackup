//! Zero-download OS-native OCR text extraction for screenshots, receipts, and documents.

use std::path::Path;
use std::process::Command;

/// Extracts visible text from `local_path` using built-in OS OCR:
/// - macOS: bundled `ocr-helper` (Apple Vision `VNRecognizeTextRequest`)
/// - Windows: built-in `Windows.Media.Ocr.OcrEngine` via PowerShell
/// - Linux: `tesseract` if installed on `PATH`
pub fn extract_ocr_text(local_path: &Path) -> Option<String> {
    if !local_path.exists() {
        return None;
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let helper = dir.join("ocr-helper");
            if helper.exists()
                && let Ok(out) = Command::new(helper).arg(local_path).output()
                && out.status.success()
            {
                let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
                return if txt.is_empty() { None } else { Some(txt) };
            }
        }
        None
    }

    #[cfg(target_os = "windows")]
    {
        let p = local_path.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "Add-Type -AssemblyName System.Runtime.WindowsRuntime; \
             $f = [Windows.Storage.StorageFile]::GetFileFromPathAsync('{p}').GetAwaiter().GetResult(); \
             $s = $f.OpenAsync([Windows.Storage.FileAccessMode]::Read).GetAwaiter().GetResult(); \
             $d = [Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($s).GetAwaiter().GetResult(); \
             $b = $d.GetSoftwareBitmapAsync().GetAwaiter().GetResult(); \
             $e = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages(); \
             if ($e) {{ $r = $e.RecognizeAsync($b).GetAwaiter().GetResult(); Write-Output $r.Text }}"
        );
        if let Ok(out) = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &ps])
            .output()
            && out.status.success()
        {
            let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return if txt.is_empty() { None } else { Some(txt) };
        }
        None
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(out) = Command::new("tesseract")
            .arg(local_path)
            .arg("stdout")
            .arg("--psm")
            .arg("3")
            .output()
            && out.status.success()
        {
            let txt = String::from_utf8_lossy(&out.stdout).trim().to_string();
            return if txt.is_empty() { None } else { Some(txt) };
        }
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows", unix)))]
    {
        let _ = local_path;
        None
    }
}

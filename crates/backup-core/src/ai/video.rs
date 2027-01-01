//! Video keyframe extraction (up to 8 keyframes per .MOV/.MP4 video) for AI semantic search.

use std::fs;
use std::path::Path;
use std::process::Command;

use image::DynamicImage;

const MAX_KEYFRAMES_PER_VIDEO: usize = 8;

/// Extracts up to `MAX_KEYFRAMES_PER_VIDEO` timestamped frames `(timestamp_ms, DynamicImage)`.
///
/// Prefers `ffmpeg`/`ffprobe` when available across all OSes, and falls back to macOS
/// `qlmanage` or Linux `ffmpegthumbnailer` for poster frame (`t = 0`) extraction without failing.
pub fn extract_video_keyframes(video_path: &Path, scratch_dir: &Path) -> Vec<(u64, DynamicImage)> {
    let duration_secs = probe_duration_secs(video_path).unwrap_or(10.0).max(0.5);
    let timestamps_ms = compute_sample_timestamps_ms(duration_secs);

    let _ = fs::create_dir_all(scratch_dir);
    let mut frames = Vec::new();
    let tid = format!("{:?}", std::thread::current().id());

    if let Some(first) = extract_frame_with_ffmpeg(video_path, timestamps_ms[0], scratch_dir, &tid) {
        frames.push((timestamps_ms[0], first));
        for &ts_ms in &timestamps_ms[1..] {
            if let Some(img) = extract_frame_with_ffmpeg(video_path, ts_ms, scratch_dir, &tid) {
                frames.push((ts_ms, img));
            }
        }
        return frames;
    }

    // Fallback when ffmpeg is absent: extract poster frame via native/OS helper.
    if let Some(poster) = extract_poster_fallback(video_path, scratch_dir, &tid) {
        frames.push((0, poster));
    }
    frames
}

pub fn compute_sample_timestamps_ms(duration_secs: f64) -> Vec<u64> {
    if duration_secs <= 3.0 {
        return vec![((duration_secs * 0.25).max(0.1) * 1000.0) as u64];
    }
    let step = (duration_secs / MAX_KEYFRAMES_PER_VIDEO as f64).max(3.0);
    let mut out = Vec::new();
    let mut t = 0.5f64;
    while t < duration_secs && out.len() < MAX_KEYFRAMES_PER_VIDEO {
        out.push((t * 1000.0) as u64);
        t += step;
    }
    if out.is_empty() {
        out.push(500);
    }
    out
}

fn probe_duration_secs(video_path: &Path) -> Option<f64> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
        ])
        .arg(video_path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8_lossy(&out.stdout).trim().parse::<f64>().ok()
}

fn extract_frame_with_ffmpeg(
    video_path: &Path,
    ts_ms: u64,
    scratch_dir: &Path,
    tid: &str,
) -> Option<DynamicImage> {
    let tmp = scratch_dir.join(format!("vframe_{tid}_{ts_ms}.jpg"));
    let ss_arg = format!("{:.3}", ts_ms as f64 / 1000.0);
    let ok = Command::new("ffmpeg")
        .args(["-y", "-loglevel", "error", "-ss", &ss_arg])
        .arg("-i")
        .arg(video_path)
        .args(["-vframes", "1", "-vf", "scale='min(512,iw)':-1"])
        .arg(&tmp)
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let img = if ok && tmp.exists() {
        fs::read(&tmp).ok().and_then(|b| image::load_from_memory(&b).ok())
    } else {
        None
    };
    let _ = fs::remove_file(&tmp);
    img
}

fn extract_poster_fallback(
    video_path: &Path,
    scratch_dir: &Path,
    tid: &str,
) -> Option<DynamicImage> {
    if cfg!(target_os = "macos") {
        let ql_ok = Command::new("qlmanage")
            .args(["-t", "-s", "320", "-o"])
            .arg(scratch_dir)
            .arg(video_path)
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ql_ok && let Some(name) = video_path.file_name().and_then(|n| n.to_str()) {
            let generated = scratch_dir.join(format!("{name}.png"));
            if generated.exists() {
                let img = fs::read(&generated)
                    .ok()
                    .and_then(|b| image::load_from_memory(&b).ok());
                let _ = fs::remove_file(&generated);
                if img.is_some() {
                    return img;
                }
            }
        }
    }

    let tmp = scratch_dir.join(format!("vposter_{tid}.jpg"));
    let ok = Command::new("ffmpegthumbnailer")
        .arg("-i")
        .arg(video_path)
        .arg("-o")
        .arg(&tmp)
        .args(["-s", "320"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);
    let img = if ok && tmp.exists() {
        fs::read(&tmp).ok().and_then(|b| image::load_from_memory(&b).ok())
    } else {
        None
    };
    let _ = fs::remove_file(&tmp);
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_timestamps_cap_at_eight_and_space_evenly() {
        let short = compute_sample_timestamps_ms(1.5);
        assert_eq!(short.len(), 1);
        let medium = compute_sample_timestamps_ms(12.0);
        assert!(medium.len() >= 3 && medium.len() <= MAX_KEYFRAMES_PER_VIDEO);
        let long = compute_sample_timestamps_ms(120.0);
        assert_eq!(long.len(), MAX_KEYFRAMES_PER_VIDEO);
    }
}

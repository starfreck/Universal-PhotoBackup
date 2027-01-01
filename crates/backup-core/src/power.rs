//! Best-effort sleep prevention guard during long USB backups, imports, verifies, or AI indexing.

use std::process::{Child, Command, Stdio};

/// RAII guard that prevents system idle sleep while held alive.
pub struct SleepGuard {
    child: Option<Child>,
}

impl SleepGuard {
    pub fn acquire(reason: &str) -> Self {
        #[cfg(target_os = "macos")]
        {
            let pid = std::process::id().to_string();
            let child = Command::new("caffeinate")
                .args(["-i", "-w", &pid])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
            let _ = reason;
            return Self { child };
        }

        #[cfg(target_os = "windows")]
        {
            const ES_CONTINUOUS: u32 = 0x80000000;
            const ES_SYSTEM_REQUIRED: u32 = 0x00000001;
            unsafe extern "system" {
                fn SetThreadExecutionState(es_flags: u32) -> u32;
            }
            unsafe {
                let _ = SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED);
            }
            let _ = reason;
            return Self { child: None };
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let why = reason.replace(' ', "_");
            let child = Command::new("systemd-inhibit")
                .args([
                    "--what=sleep",
                    "--who=UniversalPhotoBackup",
                    &format!("--why={why}"),
                    "sleep",
                    "86400",
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok();
            return Self { child };
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows", unix)))]
        {
            let _ = reason;
            Self { child: None }
        }
    }
}

impl Drop for SleepGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(target_os = "windows")]
        {
            const ES_CONTINUOUS: u32 = 0x80000000;
            unsafe extern "system" {
                fn SetThreadExecutionState(es_flags: u32) -> u32;
            }
            unsafe {
                let _ = SetThreadExecutionState(ES_CONTINUOUS);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleep_guard_acquires_and_drops_cleanly() {
        let g = SleepGuard::acquire("unit_test");
        drop(g);
    }
}

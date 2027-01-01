#[cfg(feature = "ai")]
pub mod ai;
pub mod android;
pub mod device;
pub mod geo;
pub mod index;
pub mod ipc;
pub mod lock;
pub mod power;
pub mod sync;
pub mod thumbnails;
pub mod updater;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

use thiserror::Error;

/// Errors returned by the core backup engine.
#[derive(Debug, Error)]
pub enum BackupError {
    #[error("backup folder '{path}' is locked to another device (found UDID '{found}', expected '{expected}')")]
    FolderOwnedByOtherDevice {
        path: String,
        expected: String,
        found: String,
    },

    #[error("invalid UDID: {0}")]
    InvalidUdid(String),

    #[error("device error: {0}")]
    Device(String),

    #[error("database error: {0}")]
    Database(#[from] rusqlite::Error),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

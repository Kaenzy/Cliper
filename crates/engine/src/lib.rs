//! Cliper's recording engine: capture -> GPU convert -> hardware H.264 -> packet ring -> MP4.
//! It has no user interface and knows nothing about the app around it.

pub mod audio;
pub mod capture;
pub mod check;
pub mod clock;
pub mod convert;
#[cfg(feature = "game-hook")]
#[path = "../../game-hook/connect/direct.rs"]
pub mod direct;
pub mod encoder;
pub mod engine;
pub mod gpu;
pub mod mirror;
pub mod mp4;
mod pointer;
pub mod ring;
pub mod route;
pub mod standin;
pub mod sysinfo;

use std::fmt;

#[derive(Debug, Clone)]
pub struct Error {
    pub what: String,
    pub code: i32,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn new(what: impl Into<String>) -> Self {
        Error { what: what.into(), code: 0 }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.what)
    }
}

impl std::error::Error for Error {}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Error { what: format!("{} (0x{:08X})", e.message().trim(), e.code().0), code: e.code().0 }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error { what: e.to_string(), code: e.raw_os_error().unwrap_or(0) }
    }
}

/// Adds "while doing X" to an error without losing its code.
pub trait Context<T> {
    fn ctx(self, what: &str) -> Result<T>;
}

impl<T, E: Into<Error>> Context<T> for std::result::Result<T, E> {
    fn ctx(self, what: &str) -> Result<T> {
        self.map_err(|e| {
            let e: Error = e.into();
            Error { what: format!("{what}: {}", e.what), code: e.code }
        })
    }
}

/// Every engine thread uses COM and Media Foundation in the multithreaded apartment.
pub struct ComGuard;

impl ComGuard {
    pub fn new() -> Result<ComGuard> {
        use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_NOSOCKET, MF_VERSION};
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).ctx(
                "Windows media features are missing. On Windows N editions, install the Media Feature Pack",
            )?;
        }
        Ok(ComGuard)
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Media::MediaFoundation::MFShutdown();
            windows::Win32::System::Com::CoUninitialize();
        }
    }
}

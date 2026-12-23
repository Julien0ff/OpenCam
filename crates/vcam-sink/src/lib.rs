//! # vcam-sink
//!
//! Virtual Camera Sink abstraction and implementations for Linux (v4l2loopback)
//! and Windows (Media Foundation Virtual Camera).

pub mod converter;

#[cfg(target_os = "linux")]
pub mod linux;

#[cfg(target_os = "windows")]
pub mod windows;

use core_protocol::PixelFormat;
use serde::{Deserialize, Serialize};

pub const DEFAULT_VCAM_NAME: &str = "OpenCam Virtual Camera";

/// Longueur maximale du nom, en octets : le pilote Linux n'en garde pas plus.
const MAX_NAME_BYTES: usize = 31;

/// Rend un nom utilisable partout : lettres, chiffres, espaces et `- _ . ( )`.
/// Ces caractères ne demandent aucun échappement dans la commande Linux.
pub fn clean_vcam_name(name: &str) -> String {
    let mut clean = String::new();
    for c in name.trim().chars() {
        let allowed = c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '(' | ')');
        if allowed {
            if clean.len() + c.len_utf8() > MAX_NAME_BYTES {
                break;
            }
            clean.push(c);
        }
    }
    let clean = clean.trim();
    if clean.is_empty() { DEFAULT_VCAM_NAME.to_string() } else { clean.to_string() }
}

/// Nom de fichier de la DLL Windows, tiré de son contenu (FNV-1a 64 bits).
#[cfg(any(target_os = "windows", test))]
fn dll_file_name(content: &[u8]) -> String {
    let hash = content.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("opencam_vcam-{hash:016x}.dll")
}

/// Reconnaît nos DLL, y compris `opencam_vcam.dll` des versions 26.12 et antérieures.
#[cfg(any(target_os = "windows", test))]
fn is_our_dll(file_name: &str) -> bool {
    file_name.starts_with("opencam_vcam") && file_name.ends_with(".dll")
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VcamConfig {
    pub device_path: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub format: PixelFormat,
}

impl Default for VcamConfig {
    fn default() -> Self {
        Self {
            device_path: "/dev/video10".to_string(),
            width: 1920,
            height: 1080,
            fps: 30,
            format: PixelFormat::YUYV,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoopbackDeviceInfo {
    pub path: String,
    pub card_label: String,
    pub driver: String,
    pub bus_info: String,
    pub is_loopback: bool,
    pub is_available: bool,
}

#[derive(thiserror::Error, Debug)]
pub enum VcamError {
    #[error("Failed to open virtual camera device {device}: {source}")]
    DeviceOpenFailed {
        device: String,
        source: std::io::Error,
    },

    #[error("Device {0} is not a valid video output / loopback device")]
    NotAnOutputDevice(String),

    #[error("V4L2 ioctl '{call}' failed: {source}")]
    IoctlFailed {
        call: &'static str,
        source: std::io::Error,
    },

    #[error("Failed to write video frame to sink: {0}")]
    WriteFailed(std::io::Error),

    #[error("Virtual camera device is not open")]
    DeviceNotOpen,

    #[error("Unsupported platform for virtual camera sink")]
    UnsupportedPlatform,
}

/// Abstract interface for a virtual camera output device.
pub trait VirtualCameraSink: Send + Sync {
    /// Opens and configures the virtual camera device.
    fn open(&mut self, config: VcamConfig) -> Result<(), VcamError>;

    /// Writes an uncompressed video frame (matching configured pixel format and dimensions).
    fn write_frame(&mut self, frame: &[u8]) -> Result<(), VcamError>;

    /// Closes the device.
    fn close(&mut self) -> Result<(), VcamError>;

    /// Checks if device is currently open and ready to receive frames.
    fn is_open(&self) -> bool;

    /// Returns current active configuration, if open.
    fn config(&self) -> Option<&VcamConfig>;

    /// Returns device name or path.
    fn device_path(&self) -> &str;
}

/// Creates a new virtual camera sink suited for the current host operating system.
pub fn create_default_sink() -> Box<dyn VirtualCameraSink> {
    #[cfg(target_os = "linux")]
    {
        Box::new(linux::V4l2LoopbackSink::new())
    }
    #[cfg(target_os = "windows")]
    {
        Box::new(windows::WindowsMfVirtualCameraSink::new())
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        struct NullSink;
        impl VirtualCameraSink for NullSink {
            fn open(&mut self, _config: VcamConfig) -> Result<(), VcamError> {
                Err(VcamError::UnsupportedPlatform)
            }
            fn write_frame(&mut self, _frame: &[u8]) -> Result<(), VcamError> {
                Err(VcamError::UnsupportedPlatform)
            }
            fn close(&mut self) -> Result<(), VcamError> {
                Ok(())
            }
            fn is_open(&self) -> bool {
                false
            }
            fn config(&self) -> Option<&VcamConfig> {
                None
            }
            fn device_path(&self) -> &str {
                "null"
            }
        }
        Box::new(NullSink)
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_kept_when_valid_and_repaired_otherwise() {
        assert_eq!(clean_vcam_name("  Caméra de Foxy (salon) "), "Caméra de Foxy (salon)");
        assert_eq!(clean_vcam_name("a\"; $(reboot) `x` 'b', c\n"), "a (reboot) x b c");
        assert_eq!(clean_vcam_name(" \"\" "), DEFAULT_VCAM_NAME);
        let long = clean_vcam_name(&"é".repeat(40));
        assert_eq!(long, "é".repeat(15));
        assert_eq!(clean_vcam_name(DEFAULT_VCAM_NAME), DEFAULT_VCAM_NAME);
    }

    #[test]
    fn dll_name_follows_content_and_is_recognised() {
        assert_eq!(dll_file_name(b"a"), "opencam_vcam-af63dc4c8601ec8c.dll");
        assert_ne!(dll_file_name(b"a"), dll_file_name(b"b"));
        assert!(is_our_dll(&dll_file_name(b"a")));
        assert!(is_our_dll("opencam_vcam.dll"));
        assert!(!is_our_dll("settings.json"));
    }
}

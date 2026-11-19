//! User configuration (`%APPDATA%\ios-screen-mirror\config.toml`, §8.2 / §9).

use i18n::LangPref;
use serde::{Deserialize, Serialize};

/// Current schema version of `config.toml`.
pub const CONFIG_SCHEMA_VERSION: u32 = 1;
/// Current schema version of `trusted_devices.toml`.
pub const TRUSTED_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityCap {
    #[default]
    Auto,
    P1080,
    P1440,
    P2160,
}

impl QualityCap {
    /// Maximum (width, height) in landscape orientation; `None` = no cap.
    pub fn max_size(self) -> Option<(u32, u32)> {
        match self {
            QualityCap::Auto => None,
            QualityCap::P1080 => Some((1920, 1080)),
            QualityCap::P1440 => Some((2560, 1440)),
            QualityCap::P2160 => Some((3840, 2160)),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodecPref {
    #[default]
    Auto,
    H264Only,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LatencyMode {
    #[default]
    Low,
    SyncFirst,
}

/// Persistent GPU identity. LUIDs change every boot, so we key by PCI ids (§5.2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GpuId {
    pub vendor_id: u32,
    pub device_id: u32,
    pub sub_sys_id: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode", content = "id")]
pub enum DecodeGpu {
    #[default]
    Auto,
    Specific(GpuId),
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode", content = "id")]
pub enum AudioOutput {
    #[default]
    FollowSystem,
    /// Endpoint ID string from IMMDevice::GetId.
    Device(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "mode", content = "if_index")]
pub enum NetInterface {
    #[default]
    Auto,
    /// Interface index; mDNS and all sockets are restricted to it.
    Index(u32),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub schema_version: u32,
    // General
    /// Empty = use the computer name.
    pub device_name: String,
    pub language: LangPref,
    pub autostart: bool,
    pub interface: NetInterface,
    // Security
    pub require_pin: bool,
    pub allow_public_network: bool,
    // Video
    pub quality: QualityCap,
    pub fps: u32,
    pub codec: CodecPref,
    pub decode_gpu: DecodeGpu,
    // Audio
    pub audio_output: AudioOutput,
    pub latency: LatencyMode,
    // Window
    pub auto_fullscreen: bool,
    pub always_on_top: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            schema_version: CONFIG_SCHEMA_VERSION,
            device_name: String::new(),
            language: LangPref::System,
            autostart: false,
            interface: NetInterface::Auto,
            require_pin: true,
            allow_public_network: false,
            quality: QualityCap::Auto,
            fps: 60,
            codec: CodecPref::Auto,
            decode_gpu: DecodeGpu::Auto,
            audio_output: AudioOutput::FollowSystem,
            latency: LatencyMode::Low,
            auto_fullscreen: false,
            always_on_top: false,
        }
    }
}

impl Config {
    /// Clamp values that may have been hand-edited.
    pub fn sanitize(&mut self) {
        if self.fps != 30 && self.fps != 60 {
            self.fps = 60;
        }
        if !self.device_name.is_empty() {
            match validate_device_name(&self.device_name) {
                Ok(n) => self.device_name = n,
                Err(_) => self.device_name.clear(),
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NameError {
    #[error("name is empty")]
    Empty,
    #[error("name longer than 63 bytes")]
    TooLong,
    #[error("name contains '.', '@' or control characters")]
    InvalidChar,
}

/// Device name rules (§4.1): trimmed, 1–63 UTF-8 bytes, no `.`/`@`/control chars.
pub fn validate_device_name(raw: &str) -> Result<String, NameError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(NameError::Empty);
    }
    if name.len() > 63 {
        return Err(NameError::TooLong);
    }
    if name.chars().any(|c| c == '.' || c == '@' || c.is_control()) {
        return Err(NameError::InvalidChar);
    }
    Ok(name.to_owned())
}

/// Produce the n-th conflict-resolution name: `name (n)`, truncated on a char
/// boundary so the result still fits in 63 bytes.
pub fn conflict_name(base: &str, n: u32) -> String {
    let suffix = format!(" ({n})");
    let mut end = base.len().min(63 - suffix.len());
    while !base.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{}", &base[..end], suffix)
}

/// A paired iOS device (§4.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrustedDevice {
    /// Pairing identifier sent by iOS.
    pub pairing_id: String,
    pub name: String,
    /// Long-term Ed25519 public key, hex.
    pub public_key: String,
    /// RFC 3339 UTC.
    pub paired_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrustedDevices {
    pub schema_version: u32,
    #[serde(rename = "device")]
    pub devices: Vec<TrustedDevice>,
}

impl Default for TrustedDevices {
    fn default() -> Self {
        TrustedDevices {
            schema_version: TRUSTED_SCHEMA_VERSION,
            devices: Vec::new(),
        }
    }
}

impl TrustedDevices {
    pub fn find(&self, pairing_id: &str) -> Option<&TrustedDevice> {
        self.devices.iter().find(|d| d.pairing_id == pairing_id)
    }

    pub fn upsert(&mut self, dev: TrustedDevice) {
        match self
            .devices
            .iter_mut()
            .find(|d| d.pairing_id == dev.pairing_id)
        {
            Some(d) => *d = dev,
            None => self.devices.push(dev),
        }
    }

    pub fn remove(&mut self, pairing_id: &str) -> bool {
        let before = self.devices.len();
        self.devices.retain(|d| d.pairing_id != pairing_id);
        before != self.devices.len()
    }
}

/// Local machine identity (`%LOCALAPPDATA%\ios-screen-mirror\identity.toml`).
/// The format must stay compatible across all versions (§9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IdentityFile {
    /// `AA:BB:CC:DD:EE:FF`
    pub device_id: String,
    /// UUID string advertised as `pi`.
    pub pi: String,
    /// Ed25519 secret key, encrypted with DPAPI (Windows) and hex encoded.
    pub ed25519_secret_protected: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_rules() {
        assert_eq!(validate_device_name("  My PC ").unwrap(), "My PC");
        assert_eq!(validate_device_name(""), Err(NameError::Empty));
        assert_eq!(validate_device_name("a.b"), Err(NameError::InvalidChar));
        assert_eq!(validate_device_name("a@b"), Err(NameError::InvalidChar));
        assert_eq!(
            validate_device_name(&"x".repeat(64)),
            Err(NameError::TooLong)
        );
        // 21 CJK chars = 63 bytes
        assert!(validate_device_name(&"中".repeat(21)).is_ok());
        assert!(validate_device_name(&"中".repeat(22)).is_err());
    }

    #[test]
    fn conflict_names_fit() {
        let n = conflict_name(&"中".repeat(21), 2);
        assert!(n.len() <= 63);
        assert!(n.ends_with(" (2)"));
    }

    #[test]
    fn config_roundtrip() {
        let c = Config {
            decode_gpu: DecodeGpu::Specific(GpuId {
                vendor_id: 0x8086,
                device_id: 0x3e92,
                sub_sys_id: 1,
            }),
            audio_output: AudioOutput::Device("{0.0.0.00000000}.{abc}".into()),
            ..Config::default()
        };
        let s = toml::to_string(&c).unwrap();
        let back: Config = toml::from_str(&s).unwrap();
        assert_eq!(c, back);
    }
}

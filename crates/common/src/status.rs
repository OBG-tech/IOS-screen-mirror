//! Runtime status shared between the main process (tray tooltip) and the
//! settings window (§8.1, §8.5 `get_status` / `status_changed`).

use crate::config::GpuId;
use serde::{Deserialize, Serialize};

/// A problem shown in the tray. Ordered by severity via [`Problem::severity`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Problem {
    // warnings
    PublicNetwork,
    CpuDecode,
    GpuFallback,
    AudioFallback,
    NewerConfig,
    // errors
    MdnsFailed,
    NoPorts,
    FirewallMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Warning,
    Error,
}

impl Problem {
    pub fn severity(self) -> Severity {
        match self {
            Problem::MdnsFailed | Problem::NoPorts | Problem::FirewallMissing => Severity::Error,
            _ => Severity::Warning,
        }
    }

    pub fn text_key(self) -> i18n::Key {
        use i18n::Key;
        match self {
            Problem::PublicNetwork => Key::WarnPublicNetwork,
            Problem::CpuDecode => Key::WarnCpuDecode,
            Problem::GpuFallback => Key::WarnGpuFallback,
            Problem::AudioFallback => Key::WarnAudioFallback,
            Problem::NewerConfig => Key::WarnNewerConfig,
            Problem::MdnsFailed => Key::ErrMdns,
            Problem::NoPorts => Key::ErrPorts,
            Problem::FirewallMissing => Key::ErrFirewall,
        }
    }
}

/// Pick the most severe problem (errors before warnings, then declaration order).
pub fn worst(problems: &[Problem]) -> Option<Problem> {
    problems.iter().copied().max_by(|a, b| {
        a.severity()
            .cmp(&b.severity())
            .then_with(|| (*b as u8).cmp(&(*a as u8)))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    H264,
    H265,
}

impl VideoCodec {
    pub fn label(self) -> &'static str {
        match self {
            VideoCodec::H264 => "H.264",
            VideoCodec::H265 => "H.265",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub device_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub codec: VideoCodec,
    pub cpu_decode: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Ports {
    pub control: u16,
    pub video: u16,
    pub event: u16,
    pub timing: u16,
    pub audio_data: u16,
    pub audio_control: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkCategory {
    Public,
    Private,
    Domain,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallKind {
    Installed,
    Portable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub version: String,
    pub install_kind: InstallKind,
    /// Name actually advertised (after conflict renaming).
    pub advertised_name: String,
    #[serde(default)]
    pub refreshing_discovery: bool,
    pub ports: Ports,
    pub firewall_ok: bool,
    pub network: NetworkCategory,
    pub session: Option<SessionInfo>,
    pub problems: Vec<Problem>,
    pub log_dir: String,
}

/// Decode capability of one adapter (§5.2.1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuInfo {
    pub id: GpuId,
    pub name: String,
    pub h264: bool,
    pub h264_max: (u32, u32),
    pub hevc: bool,
    pub hevc_max: (u32, u32),
    pub hevc_main10: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuList {
    pub gpus: Vec<GpuInfo>,
    /// True when the system HEVC decoder MFT is present (HEVC Video Extensions).
    pub hevc_extension: bool,
    /// True when no adapter can decode H.264 in hardware (§5.2.2).
    pub cpu_only: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worst_prefers_errors() {
        assert_eq!(
            worst(&[Problem::CpuDecode, Problem::NoPorts]),
            Some(Problem::NoPorts)
        );
        assert_eq!(
            worst(&[Problem::AudioFallback, Problem::PublicNetwork]),
            Some(Problem::PublicNetwork)
        );
        assert_eq!(worst(&[]), None);
    }
}

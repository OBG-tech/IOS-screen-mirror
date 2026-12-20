//! IPC protocol between the main process and its clients (§8.5).
//!
//! Framing: 4-byte little-endian length + UTF-8 JSON, max 1 MiB per message.
//!
//! A client uses two connections: one strictly request/response, and one that
//! sends `hello` + `subscribe` and afterwards only receives `status_changed`
//! pushes. (Synchronous pipe handles serialize reads and writes, so mixing
//! pushes into a connection with a blocked reader could deadlock.)
//! Transport-agnostic: works on any `Read`/`Write` (named pipe on Windows,
//! in-memory buffers in tests).

use crate::config::{Config, TrustedDevice};
use crate::status::{AudioDeviceInfo, GpuList, Status};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::io::{self, Read, Write};

pub const PROTOCOL_VERSION: u32 = 1;
pub const MAX_MESSAGE: usize = 1 << 20;

/// Pipe name for a given user SID string: `\\.\pipe\ios-screen-mirror-<SID>`.
pub fn pipe_name(user_sid: &str) -> String {
    format!(r"\\.\pipe\{}-{}", crate::APP_NAME, user_sid)
}

/// Client → main process.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Request {
    Hello {
        protocol_version: u32,
        app_version: String,
    },
    /// Turn this connection into a push-only `status_changed` stream.
    Subscribe,
    GetConfig,
    SetConfig {
        config: Config,
    },
    ListAudioDevices,
    ListGpus,
    GetStatus,
    RefreshDiscovery,
    TrustedDevices,
    RemoveTrustedDevice {
        pairing_id: String,
    },
    FixFirewall,
    /// Confirmed "use on Public network anyway" (§4.2).
    AllowPublicNetwork {
        allow: bool,
    },
    /// Portable "remove system changes" (§15.10).
    Cleanup {
        purge: bool,
    },
    Shutdown,
}

/// Main process → client.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Response {
    HelloOk {
        app_version: String,
    },
    Config {
        config: Config,
    },
    AudioDevices {
        devices: Vec<AudioDeviceInfo>,
    },
    Gpus {
        list: GpuList,
    },
    Status {
        status: Status,
    },
    TrustedDevices {
        devices: Vec<TrustedDevice>,
    },
    Ok,
    Error {
        code: ErrorCode,
        message: String,
    },
    /// Unsolicited push.
    StatusChanged {
        status: Status,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    VersionMismatch,
    InvalidRequest,
    InvalidConfig,
    Failed,
}

pub fn write_message<W: Write, T: Serialize>(w: &mut W, msg: &T) -> io::Result<()> {
    let body = serde_json::to_vec(msg).map_err(io::Error::other)?;
    if body.len() > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "ipc message too large",
        ));
    }
    let mut frame = Vec::with_capacity(4 + body.len());
    frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
    frame.extend_from_slice(&body);
    w.write_all(&frame)?;
    w.flush()
}

pub fn read_message<R: Read, T: DeserializeOwned>(r: &mut R) -> io::Result<T> {
    let mut len = [0u8; 4];
    r.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ipc message too large",
        ));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    serde_json::from_slice(&body).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_roundtrip() {
        let mut buf = Vec::new();
        let req = Request::Hello {
            protocol_version: PROTOCOL_VERSION,
            app_version: "0.0.1".into(),
        };
        write_message(&mut buf, &req).unwrap();
        write_message(&mut buf, &Request::GetStatus).unwrap();
        let mut r = &buf[..];
        assert_eq!(read_message::<_, Request>(&mut r).unwrap(), req);
        assert_eq!(
            read_message::<_, Request>(&mut r).unwrap(),
            Request::GetStatus
        );
        let mut buf = Vec::new();
        write_message(&mut buf, &Request::RefreshDiscovery).unwrap();
        assert_eq!(
            read_message::<_, Request>(&mut &buf[..]).unwrap(),
            Request::RefreshDiscovery
        );
    }

    #[test]
    fn rejects_oversize() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&((MAX_MESSAGE as u32) + 1).to_le_bytes());
        assert!(read_message::<_, Request>(&mut &buf[..]).is_err());
    }
}

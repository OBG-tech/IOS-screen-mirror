//! AirPlay screen-mirroring receiver: protocol layer.
//!
//! This crate is deliberately free of Windows APIs so it can be unit-tested on
//! any platform (design §3.2, §14). Media output and UI decisions are delegated
//! to the embedding application through the traits in [`receiver`].

pub mod audio_stream;
pub mod crypto;
pub mod discovery_txt;
pub mod fairplay;
pub mod identity;
pub mod info;
pub mod mirror_stream;
pub mod net;
pub mod pairing;
pub mod receiver;
mod rng;
pub mod rtsp;
pub mod timing;

pub use identity::DeviceIdentity;
pub use receiver::{
    Admission, AudioFormat, AudioSink, ConnectRequest, EndReason, MediaSinks, PeerInfo, Receiver,
    ReceiverConfig, ReceiverDelegate, SessionStart, VideoCodecConfig, VideoSink,
};

/// `srcvers` / `Server: AirTunes/<ver>` advertised to iOS.
pub const SOURCE_VERSION: &str = "220.68";
/// Model string; iOS keys capabilities on it (§4.1).
pub const MODEL: &str = "AppleTV3,2";

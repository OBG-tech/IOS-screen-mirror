//! NTP-style clock synchronisation with the iOS timing port (§7).
//!
//! We send a 32-byte request (type 0x52) every 3 s and receive a reply (0x53)
//! carrying iOS receive/transmit times. The offset `ios - local` is estimated
//! from the sample with the lowest round-trip time among recent ones, then
//! smoothed, which rejects Wi-Fi latency spikes.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const PACKET_LEN: usize = 32;
pub const INTERVAL: Duration = Duration::from_secs(3);
const NTP_UNIX_OFFSET: u64 = 2_208_988_800;

/// 32.32 fixed-point NTP time.
pub type NtpTime = u64;

pub fn ntp_now() -> NtpTime {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    to_ntp(d)
}

pub fn to_ntp(since_unix: Duration) -> NtpTime {
    let secs = since_unix.as_secs() + NTP_UNIX_OFFSET;
    let frac = ((since_unix.subsec_nanos() as u64) << 32) / 1_000_000_000;
    (secs << 32) | frac
}

/// Convert a signed NTP delta to nanoseconds.
pub fn ntp_delta_nanos(delta: i64) -> i64 {
    ((delta as i128 * 1_000_000_000) >> 32) as i64
}

pub fn build_request(transmit: NtpTime) -> [u8; PACKET_LEN] {
    let mut b = [0u8; PACKET_LEN];
    b[0] = 0x80;
    b[1] = 0xD2;
    b[2..4].copy_from_slice(&7u16.to_be_bytes());
    b[24..32].copy_from_slice(&transmit.to_be_bytes());
    b
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reply {
    /// Our transmit time echoed back.
    pub origin: NtpTime,
    pub receive: NtpTime,
    pub transmit: NtpTime,
}

pub fn parse_reply(b: &[u8]) -> Option<Reply> {
    if b.len() < PACKET_LEN || b[1] & 0x7F != 0x53 {
        return None;
    }
    let rd = |o: usize| u64::from_be_bytes(b[o..o + 8].try_into().unwrap());
    Some(Reply {
        origin: rd(8),
        receive: rd(16),
        transmit: rd(24),
    })
}

#[derive(Debug, Clone, Copy)]
struct Sample {
    offset: i64,
    rtt: i64,
}

/// Clock offset estimator.
#[derive(Debug, Clone)]
pub struct ClockSync {
    window: [Option<Sample>; 8],
    pos: usize,
    offset: Option<i64>,
}

impl Default for ClockSync {
    fn default() -> Self {
        ClockSync {
            window: [None; 8],
            pos: 0,
            offset: None,
        }
    }
}

impl ClockSync {
    /// Feed a reply received at local time `t4`.
    pub fn on_reply(&mut self, r: &Reply, t4: NtpTime) {
        let t1 = r.origin as i64;
        let t2 = r.receive as i64;
        let t3 = r.transmit as i64;
        let t4 = t4 as i64;
        let rtt = t4.wrapping_sub(t1).wrapping_sub(t3.wrapping_sub(t2));
        if rtt < 0 {
            return;
        }
        let offset = (t2.wrapping_sub(t1) / 2).wrapping_add(t3.wrapping_sub(t4) / 2);
        self.window[self.pos] = Some(Sample { offset, rtt });
        self.pos = (self.pos + 1) % self.window.len();
        let best = self
            .window
            .iter()
            .flatten()
            .min_by_key(|s| s.rtt)
            .unwrap()
            .offset;
        self.offset = Some(match self.offset {
            None => best,
            // EMA with alpha = 1/4
            Some(prev) => prev + (best - prev) / 4,
        });
    }

    /// `ios_time - local_time` in NTP units, once at least one sample exists.
    pub fn offset(&self) -> Option<i64> {
        self.offset
    }

    /// Map an iOS NTP timestamp to the local NTP clock.
    pub fn to_local(&self, ios: NtpTime) -> Option<NtpTime> {
        self.offset.map(|o| (ios as i64).wrapping_sub(o) as u64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f64) -> u64 {
        (s * 4294967296.0) as u64
    }

    #[test]
    fn offset_estimate() {
        let mut c = ClockSync::default();
        // iOS is 10 s ahead; symmetric 5 ms path.
        let t1 = secs(1000.0);
        let r = Reply {
            origin: t1,
            receive: secs(1010.005),
            transmit: secs(1010.006),
        };
        c.on_reply(&r, secs(1000.011));
        let off = c.offset().unwrap();
        assert!((ntp_delta_nanos(off) - 10_000_000_000).abs() < 1_000_000);
        let local = c.to_local(secs(1010.5)).unwrap();
        assert!((ntp_delta_nanos(local as i64 - secs(1000.5) as i64)).abs() < 1_000_000);
    }

    #[test]
    fn packets() {
        let req = build_request(42);
        assert_eq!(req[1], 0xD2);
        let mut rep = [0u8; 32];
        rep[0] = 0x80;
        rep[1] = 0xD3;
        rep[8..16].copy_from_slice(&42u64.to_be_bytes());
        assert_eq!(parse_reply(&rep).unwrap().origin, 42);
    }
}

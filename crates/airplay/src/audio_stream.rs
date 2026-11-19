//! Mirror audio over RTP/UDP (§6.1): packet parsing, reordering jitter buffer,
//! retransmission requests and sync packets.

/// AAC-ELD frame size in samples (44.1 kHz).
pub const SAMPLES_PER_FRAME: u32 = 480;
pub const SAMPLE_RATE: u32 = 44_100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RtpHeader {
    pub payload_type: u8,
    pub marker: bool,
    pub seq: u16,
    pub timestamp: u32,
    pub ssrc: u32,
}

pub const RTP_HEADER_LEN: usize = 12;

pub fn parse_rtp(pkt: &[u8]) -> Option<(RtpHeader, &[u8])> {
    if pkt.len() < RTP_HEADER_LEN || pkt[0] >> 6 != 2 {
        return None;
    }
    let h = RtpHeader {
        payload_type: pkt[1] & 0x7F,
        marker: pkt[1] & 0x80 != 0,
        seq: u16::from_be_bytes([pkt[2], pkt[3]]),
        timestamp: u32::from_be_bytes(pkt[4..8].try_into().unwrap()),
        ssrc: u32::from_be_bytes(pkt[8..12].try_into().unwrap()),
    };
    Some((h, &pkt[RTP_HEADER_LEN..]))
}

/// Messages arriving on the audio control port.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ControlPacket<'a> {
    /// Time sync: RTP timestamp `rtp_now` corresponds to iOS NTP time `ntp`.
    Sync {
        rtp_now: u32,
        ntp: u64,
        rtp_next: u32,
    },
    /// Retransmitted audio packet (inner RTP packet).
    Resend(&'a [u8]),
    Unknown(u8),
}

pub fn parse_control(pkt: &[u8]) -> Option<ControlPacket<'_>> {
    if pkt.len() < 4 {
        return None;
    }
    match pkt[1] & 0x7F {
        0x54 if pkt.len() >= 20 => Some(ControlPacket::Sync {
            rtp_now: u32::from_be_bytes(pkt[4..8].try_into().unwrap()),
            ntp: u64::from_be_bytes(pkt[8..16].try_into().unwrap()),
            rtp_next: u32::from_be_bytes(pkt[16..20].try_into().unwrap()),
        }),
        0x56 => Some(ControlPacket::Resend(&pkt[4..])),
        t => Some(ControlPacket::Unknown(t)),
    }
}

/// Build a retransmit request for `count` packets starting at `first`.
pub fn resend_request(req_seq: u16, first: u16, count: u16) -> [u8; 8] {
    let mut b = [0u8; 8];
    b[0] = 0x80;
    b[1] = 0x55 | 0x80;
    b[2..4].copy_from_slice(&req_seq.to_be_bytes());
    b[4..6].copy_from_slice(&first.to_be_bytes());
    b[6..8].copy_from_slice(&count.to_be_bytes());
    b
}

/// Output of the jitter buffer.
#[derive(Debug, PartialEq, Eq)]
pub enum Pop<'a> {
    Frame {
        seq: u16,
        timestamp: u32,
        payload: &'a [u8],
    },
    /// Packet given up on; the consumer should play silence for one frame.
    Lost { seq: u16, timestamp: u32 },
}

const SLOTS: usize = 512;
const MAX_FRAME: usize = 2048;

struct Slot {
    filled: bool,
    seq: u16,
    timestamp: u32,
    len: usize,
    data: Box<[u8; MAX_FRAME]>,
}

/// Fixed-capacity reordering buffer with preallocated slots (no per-packet
/// allocation, §2.1).
pub struct JitterBuffer {
    slots: Vec<Slot>,
    next_seq: Option<u16>,
    next_ts: u32,
    highest: u16,
    /// How many packets ahead of a hole we wait before declaring it lost.
    max_wait: u16,
    /// Highest sequence for which a resend was already requested.
    requested_up_to: Option<u16>,
}

fn seq_lt(a: u16, b: u16) -> bool {
    (b.wrapping_sub(a) as i16) > 0
}

impl JitterBuffer {
    /// `target_ms`: latency budget, converted to a packet count.
    pub fn new(target_ms: u32) -> Self {
        let frame_ms = SAMPLES_PER_FRAME as f32 * 1000.0 / SAMPLE_RATE as f32;
        let max_wait = ((target_ms as f32 / frame_ms).ceil() as u16).clamp(2, (SLOTS / 2) as u16);
        let slots = (0..SLOTS)
            .map(|_| Slot {
                filled: false,
                seq: 0,
                timestamp: 0,
                len: 0,
                data: Box::new([0u8; MAX_FRAME]),
            })
            .collect();
        JitterBuffer {
            slots,
            next_seq: None,
            next_ts: 0,
            highest: 0,
            max_wait,
            requested_up_to: None,
        }
    }

    pub fn reset(&mut self) {
        for s in &mut self.slots {
            s.filled = false;
        }
        self.next_seq = None;
        self.requested_up_to = None;
    }

    /// Insert a (decrypted) payload. Late duplicates are ignored.
    pub fn insert(&mut self, seq: u16, timestamp: u32, payload: &[u8]) {
        if payload.len() > MAX_FRAME {
            return;
        }
        match self.next_seq {
            None => {
                self.next_seq = Some(seq);
                self.next_ts = timestamp;
                self.highest = seq;
            }
            Some(next) => {
                if seq_lt(seq, next) {
                    return; // already played or skipped
                }
                if seq.wrapping_sub(next) as usize >= SLOTS {
                    // Far jump (sender restart / long outage): resync.
                    self.reset();
                    self.next_seq = Some(seq);
                    self.next_ts = timestamp;
                    self.highest = seq;
                }
            }
        }
        if seq_lt(self.highest, seq) {
            self.highest = seq;
        }
        let slot = &mut self.slots[seq as usize % SLOTS];
        slot.filled = true;
        slot.seq = seq;
        slot.timestamp = timestamp;
        slot.len = payload.len();
        slot.data[..payload.len()].copy_from_slice(payload);
    }

    /// Ranges `(first, count)` that are missing and not yet requested.
    pub fn missing_ranges(&mut self, out: &mut Vec<(u16, u16)>) {
        out.clear();
        let Some(next) = self.next_seq else { return };
        let mut s = match self.requested_up_to {
            Some(r) if !seq_lt(r, next) => r.wrapping_add(1),
            _ => next,
        };
        while seq_lt(s, self.highest) {
            if !self.slot_has(s) {
                let first = s;
                let mut count = 0u16;
                while seq_lt(s, self.highest) && !self.slot_has(s) {
                    count += 1;
                    s = s.wrapping_add(1);
                }
                out.push((first, count));
            } else {
                s = s.wrapping_add(1);
            }
        }
        if !out.is_empty() {
            self.requested_up_to = Some(self.highest.wrapping_sub(1));
        }
    }

    fn slot_has(&self, seq: u16) -> bool {
        let s = &self.slots[seq as usize % SLOTS];
        s.filled && s.seq == seq
    }

    /// Next in-order frame, or a loss if we have waited `max_wait` packets.
    pub fn pop(&mut self) -> Option<Pop<'_>> {
        let next = self.next_seq?;
        if self.slot_has(next) {
            self.next_seq = Some(next.wrapping_add(1));
            let idx = next as usize % SLOTS;
            self.slots[idx].filled = false;
            let ts = self.slots[idx].timestamp;
            self.next_ts = ts.wrapping_add(SAMPLES_PER_FRAME);
            let s = &self.slots[idx];
            return Some(Pop::Frame {
                seq: next,
                timestamp: ts,
                payload: &s.data[..s.len],
            });
        }
        if seq_lt(next, self.highest) && self.highest.wrapping_sub(next) >= self.max_wait {
            self.next_seq = Some(next.wrapping_add(1));
            let ts = self.next_ts;
            self.next_ts = ts.wrapping_add(SAMPLES_PER_FRAME);
            return Some(Pop::Lost {
                seq: next,
                timestamp: ts,
            });
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(jb: &mut JitterBuffer) -> Vec<(u16, bool)> {
        let mut v = Vec::new();
        while let Some(p) = jb.pop() {
            match p {
                Pop::Frame { seq, .. } => v.push((seq, true)),
                Pop::Lost { seq, .. } => v.push((seq, false)),
            }
        }
        v
    }

    #[test]
    fn reorders() {
        let mut jb = JitterBuffer::new(40);
        jb.insert(10, 0, b"a");
        jb.insert(12, 960, b"c");
        assert_eq!(drain(&mut jb), vec![(10, true)]);
        let mut miss = Vec::new();
        jb.missing_ranges(&mut miss);
        assert_eq!(miss, vec![(11, 1)]);
        jb.missing_ranges(&mut miss);
        assert!(miss.is_empty(), "not requested twice");
        jb.insert(11, 480, b"b");
        assert_eq!(drain(&mut jb), vec![(11, true), (12, true)]);
    }

    #[test]
    fn gives_up_after_wait() {
        let mut jb = JitterBuffer::new(40); // ~4 packets
        jb.insert(0, 0, b"x");
        for s in 2..8 {
            jb.insert(s, s as u32 * 480, b"y");
        }
        let out = drain(&mut jb);
        assert_eq!(out[0], (0, true));
        assert_eq!(out[1], (1, false));
        assert!(out[2..].iter().all(|x| x.1));
    }

    #[test]
    fn wraps() {
        let mut jb = JitterBuffer::new(40);
        jb.insert(65535, 0, b"a");
        jb.insert(0, 480, b"b");
        assert_eq!(drain(&mut jb), vec![(65535, true), (0, true)]);
    }

    #[test]
    fn rtp_and_control() {
        let mut p = vec![0x80, 0xE0, 0x00, 0x05, 0, 0, 1, 0, 0, 0, 0, 9];
        p.extend_from_slice(b"pay");
        let (h, pl) = parse_rtp(&p).unwrap();
        assert_eq!(
            (h.seq, h.timestamp, h.payload_type, h.marker),
            (5, 256, 0x60, true)
        );
        assert_eq!(pl, b"pay");
        let mut c = vec![0x80, 0xD6, 0, 1];
        c.extend_from_slice(&p);
        assert_eq!(parse_control(&c), Some(ControlPacket::Resend(&p[..])));
        assert_eq!(resend_request(1, 2, 3), [0x80, 0xD5, 0, 1, 0, 2, 0, 3]);
    }
}

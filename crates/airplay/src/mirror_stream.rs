//! Mirror video stream framing (§5.1): 128-byte header + payload.
//!
//! Header layout (little endian, from UxPlay):
//! * `0..4`   payload size
//! * `4..6`   payload type: 0 = video frame, 1 = codec parameters, 5 = heartbeat
//! * `6..8`   option flags
//! * `8..16`  NTP timestamp (iOS clock, 32.32 fixed point)
//! * codec packets: `40..48` source width/height (f32), `56..64` width/height (f32)

use std::io::{self, Read};

pub const HEADER_LEN: usize = 128;
/// Upper bound for a single payload (a 4K HEVC IDR frame is well below this).
pub const MAX_PAYLOAD: usize = 16 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketKind {
    Video,
    CodecConfig,
    Heartbeat,
    Other(u16),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PacketHeader {
    pub payload_len: usize,
    pub kind: PacketKind,
    pub option: u16,
    pub ntp_timestamp: u64,
    /// Present for codec packets.
    pub width: f32,
    pub height: f32,
}

impl PacketHeader {
    pub fn parse(h: &[u8; HEADER_LEN]) -> Self {
        let payload_len = u32::from_le_bytes(h[0..4].try_into().unwrap()) as usize;
        let ty = u16::from_le_bytes(h[4..6].try_into().unwrap());
        let option = u16::from_le_bytes(h[6..8].try_into().unwrap());
        let ntp_timestamp = u64::from_le_bytes(h[8..16].try_into().unwrap());
        let kind = match ty & 0xFF {
            0 => PacketKind::Video,
            1 => PacketKind::CodecConfig,
            5 => PacketKind::Heartbeat,
            _ => PacketKind::Other(ty),
        };
        let width = f32::from_le_bytes(h[56..60].try_into().unwrap());
        let height = f32::from_le_bytes(h[60..64].try_into().unwrap());
        PacketHeader {
            payload_len,
            kind,
            option,
            ntp_timestamp,
            width,
            height,
        }
    }
}

/// Reads packets into a reusable buffer (no per-frame allocation, §2.1).
pub struct PacketReader<R> {
    inner: R,
    header: [u8; HEADER_LEN],
    payload: Vec<u8>,
}

impl<R: Read> PacketReader<R> {
    pub fn new(inner: R) -> Self {
        PacketReader {
            inner,
            header: [0; HEADER_LEN],
            payload: Vec::with_capacity(512 * 1024),
        }
    }

    /// Returns the header and a mutable view of the (still encrypted) payload.
    pub fn next_packet(&mut self) -> io::Result<(PacketHeader, &mut [u8])> {
        self.inner.read_exact(&mut self.header)?;
        let h = PacketHeader::parse(&self.header);
        if h.payload_len > MAX_PAYLOAD {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "mirror payload too large",
            ));
        }
        self.payload.resize(h.payload_len, 0);
        self.inner.read_exact(&mut self.payload)?;
        Ok((h, &mut self.payload[..]))
    }
}

/// Rewrite 4-byte big-endian NAL length prefixes into Annex-B start codes in
/// place. Returns false if the buffer is not a valid length-prefixed stream.
pub fn avcc_to_annexb_in_place(buf: &mut [u8]) -> bool {
    let mut i = 0;
    while i + 4 <= buf.len() {
        let len = u32::from_be_bytes(buf[i..i + 4].try_into().unwrap()) as usize;
        if len == 0 || i + 4 + len > buf.len() {
            return false;
        }
        buf[i..i + 4].copy_from_slice(&[0, 0, 0, 1]);
        i += 4 + len;
    }
    i == buf.len()
}

/// Iterate NAL unit types (H.264: low 5 bits) of an Annex-B buffer produced by
/// [`avcc_to_annexb_in_place`] — used to detect IDR frames.
pub fn h264_has_idr(annexb: &[u8]) -> bool {
    let mut i = 0;
    while i + 4 < annexb.len() {
        if annexb[i..i + 4] == [0, 0, 0, 1] {
            if annexb[i + 4] & 0x1F == 5 {
                return true;
            }
            i += 4;
        } else {
            i += 1;
        }
    }
    false
}

pub fn hevc_has_irap(annexb: &[u8]) -> bool {
    let mut i = 0;
    while i + 4 < annexb.len() {
        if annexb[i..i + 4] == [0, 0, 0, 1] {
            let t = (annexb[i + 4] >> 1) & 0x3F;
            if (16..=21).contains(&t) {
                return true;
            }
            i += 4;
        } else {
            i += 1;
        }
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecParams {
    /// SPS/PPS lists from an avcC record.
    H264 {
        sps: Vec<Vec<u8>>,
        pps: Vec<Vec<u8>>,
    },
    /// VPS/SPS/PPS from an hvcC record.
    H265 {
        vps: Vec<Vec<u8>>,
        sps: Vec<Vec<u8>>,
        pps: Vec<Vec<u8>>,
    },
}

impl CodecParams {
    /// Annex-B byte stream of all parameter sets, prepended to the next IDR.
    pub fn to_annexb(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut push = |sets: &Vec<Vec<u8>>| {
            for s in sets {
                out.extend_from_slice(&[0, 0, 0, 1]);
                out.extend_from_slice(s);
            }
        };
        match self {
            CodecParams::H264 { sps, pps } => {
                push(sps);
                push(pps);
            }
            CodecParams::H265 { vps, sps, pps } => {
                push(vps);
                push(sps);
                push(pps);
            }
        }
        out
    }

    pub fn is_hevc(&self) -> bool {
        matches!(self, CodecParams::H265 { .. })
    }
}

fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
    if b.len() < n {
        return None;
    }
    let (a, rest) = b.split_at(n);
    *b = rest;
    Some(a)
}

fn be16(b: &mut &[u8]) -> Option<usize> {
    take(b, 2).map(|x| u16::from_be_bytes([x[0], x[1]]) as usize)
}

/// Parse an `avcC` (AVCDecoderConfigurationRecord).
pub fn parse_avcc(mut b: &[u8]) -> Option<CodecParams> {
    let hdr = take(&mut b, 6)?;
    if hdr[0] != 1 {
        return None;
    }
    let nsps = (hdr[5] & 0x1F) as usize;
    let mut sps = Vec::with_capacity(nsps);
    for _ in 0..nsps {
        let n = be16(&mut b)?;
        sps.push(take(&mut b, n)?.to_vec());
    }
    let npps = *take(&mut b, 1)?.first()? as usize;
    let mut pps = Vec::with_capacity(npps);
    for _ in 0..npps {
        let n = be16(&mut b)?;
        pps.push(take(&mut b, n)?.to_vec());
    }
    if sps.is_empty() || pps.is_empty() {
        return None;
    }
    Some(CodecParams::H264 { sps, pps })
}

/// Parse an `hvcC` (HEVCDecoderConfigurationRecord).
pub fn parse_hvcc(mut b: &[u8]) -> Option<CodecParams> {
    let _fixed = take(&mut b, 22)?;
    let narrays = *take(&mut b, 1)?.first()? as usize;
    let (mut vps, mut sps, mut pps) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..narrays {
        let t = take(&mut b, 1)?[0] & 0x3F;
        let n = be16(&mut b)?;
        for _ in 0..n {
            let len = be16(&mut b)?;
            let nal = take(&mut b, len)?.to_vec();
            match t {
                32 => vps.push(nal),
                33 => sps.push(nal),
                34 => pps.push(nal),
                _ => {}
            }
        }
    }
    if vps.is_empty() || sps.is_empty() || pps.is_empty() {
        return None;
    }
    Some(CodecParams::H265 { vps, sps, pps })
}

/// Codec packet payload: try avcC, then hvcC (HEVC field layout is
/// verification item §16 #6).
pub fn parse_codec_payload(b: &[u8]) -> Option<CodecParams> {
    if b.first() == Some(&1) {
        if let Some(p) = parse_avcc(b) {
            return Some(p);
        }
        return parse_hvcc(b);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annexb_rewrite() {
        let mut b = vec![0, 0, 0, 2, 0x65, 0xAA, 0, 0, 0, 1, 0x41];
        assert!(avcc_to_annexb_in_place(&mut b));
        assert_eq!(b, vec![0, 0, 0, 1, 0x65, 0xAA, 0, 0, 0, 1, 0x41]);
        assert!(h264_has_idr(&b));
        let mut bad = vec![0, 0, 0, 9, 1];
        assert!(!avcc_to_annexb_in_place(&mut bad));
    }

    #[test]
    fn avcc_parse() {
        let rec = [
            1, 0x64, 0, 0x28, 0xFF, 0xE1, 0, 3, 0x67, 1, 2, 1, 0, 2, 0x68, 9,
        ];
        let p = parse_codec_payload(&rec).unwrap();
        assert_eq!(
            p,
            CodecParams::H264 {
                sps: vec![vec![0x67, 1, 2]],
                pps: vec![vec![0x68, 9]]
            }
        );
        assert_eq!(
            p.to_annexb(),
            vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 9]
        );
    }

    #[test]
    fn header_parse() {
        let mut h = [0u8; HEADER_LEN];
        h[0..4].copy_from_slice(&100u32.to_le_bytes());
        h[4] = 1;
        h[56..60].copy_from_slice(&1920f32.to_le_bytes());
        h[60..64].copy_from_slice(&1080f32.to_le_bytes());
        let p = PacketHeader::parse(&h);
        assert_eq!(p.kind, PacketKind::CodecConfig);
        assert_eq!(p.payload_len, 100);
        assert_eq!(p.width, 1920.0);
    }

    #[test]
    fn reader_reuses_buffer() {
        let mut data = Vec::new();
        for i in 0..2u8 {
            let mut h = [0u8; HEADER_LEN];
            h[0..4].copy_from_slice(&3u32.to_le_bytes());
            data.extend_from_slice(&h);
            data.extend_from_slice(&[i; 3]);
        }
        let mut r = PacketReader::new(&data[..]);
        assert_eq!(r.next_packet().unwrap().1, &[0, 0, 0]);
        assert_eq!(r.next_packet().unwrap().1, &[1, 1, 1]);
        assert!(r.next_packet().is_err());
    }
}

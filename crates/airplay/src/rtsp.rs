//! Minimal RTSP/1.0 + HTTP/1.1 request parser and response writer.
//!
//! AirPlay control connections carry both RTSP (`SETUP`, `RECORD`, …) and
//! HTTP (`GET /info`, `POST /pair-setup`, …) requests with identical framing.

use std::io::{self, BufRead, Read, Write};

const MAX_HEADER_LINE: usize = 8 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_BODY: usize = 1 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub uri: String,
    pub protocol: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn cseq(&self) -> Option<&str> {
        self.header("CSeq")
    }

    /// Path without query string.
    pub fn path(&self) -> &str {
        self.uri.split('?').next().unwrap_or("")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("connection closed")]
    Closed,
    #[error("io: {0}")]
    Io(#[from] io::Error),
    #[error("malformed request: {0}")]
    Malformed(&'static str),
}

fn read_line<R: BufRead>(r: &mut R, buf: &mut Vec<u8>) -> Result<usize, ParseError> {
    buf.clear();
    let n = Read::take(&mut *r, MAX_HEADER_LINE as u64).read_until(b'\n', buf)?;
    if n > 0 && buf.last() != Some(&b'\n') {
        return Err(ParseError::Malformed("header line too long"));
    }
    while matches!(buf.last(), Some(b'\n') | Some(b'\r')) {
        buf.pop();
    }
    Ok(n)
}

/// Read one request. Returns `ParseError::Closed` on clean EOF before a request.
pub fn read_request<R: BufRead>(r: &mut R) -> Result<Request, ParseError> {
    let mut line = Vec::with_capacity(128);
    // Skip stray empty lines between requests.
    loop {
        let n = read_line(r, &mut line)?;
        if n == 0 {
            return Err(ParseError::Closed);
        }
        if !line.is_empty() {
            break;
        }
    }
    let start =
        std::str::from_utf8(&line).map_err(|_| ParseError::Malformed("request line not utf-8"))?;
    let mut parts = start.split(' ');
    let method = parts
        .next()
        .filter(|s| !s.is_empty())
        .ok_or(ParseError::Malformed("method"))?
        .to_owned();
    let uri = parts.next().ok_or(ParseError::Malformed("uri"))?.to_owned();
    let protocol = parts
        .next()
        .ok_or(ParseError::Malformed("protocol"))?
        .to_owned();
    if !(protocol.starts_with("RTSP/") || protocol.starts_with("HTTP/")) {
        return Err(ParseError::Malformed("unknown protocol"));
    }

    let mut headers = Vec::new();
    loop {
        let n = read_line(r, &mut line)?;
        if n == 0 {
            return Err(ParseError::Malformed("eof in headers"));
        }
        if line.is_empty() {
            break;
        }
        if headers.len() >= MAX_HEADERS {
            return Err(ParseError::Malformed("too many headers"));
        }
        let s =
            std::str::from_utf8(&line).map_err(|_| ParseError::Malformed("header not utf-8"))?;
        let (k, v) = s
            .split_once(':')
            .ok_or(ParseError::Malformed("header without colon"))?;
        headers.push((k.trim().to_owned(), v.trim().to_owned()));
    }

    let mut req = Request {
        method,
        uri,
        protocol,
        headers,
        body: Vec::new(),
    };
    if let Some(len) = req.header("Content-Length") {
        let len: usize = len
            .parse()
            .map_err(|_| ParseError::Malformed("content-length"))?;
        if len > MAX_BODY {
            return Err(ParseError::Malformed("body too large"));
        }
        req.body = vec![0u8; len];
        r.read_exact(&mut req.body)?;
    }
    Ok(req)
}

#[derive(Debug, Clone)]
pub struct Response {
    pub status: u16,
    pub reason: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Response {
    pub fn new(status: u16) -> Self {
        Response {
            status,
            reason: reason(status),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    pub fn ok() -> Self {
        Self::new(200)
    }

    pub fn header(mut self, k: &str, v: impl Into<String>) -> Self {
        self.headers.push((k.to_owned(), v.into()));
        self
    }

    pub fn body(mut self, content_type: &str, body: Vec<u8>) -> Self {
        self.headers
            .push(("Content-Type".into(), content_type.to_owned()));
        self.body = body;
        self
    }

    /// Serialize, echoing the request's protocol and CSeq.
    pub fn write_to<W: Write>(&self, w: &mut W, req: &Request) -> io::Result<()> {
        let mut out = Vec::with_capacity(256 + self.body.len());
        write!(out, "{} {} {}\r\n", req.protocol, self.status, self.reason)?;
        if let Some(cseq) = req.cseq() {
            write!(out, "CSeq: {cseq}\r\n")?;
        }
        write!(out, "Server: AirTunes/{}\r\n", crate::SOURCE_VERSION)?;
        for (k, v) in &self.headers {
            write!(out, "{k}: {v}\r\n")?;
        }
        write!(out, "Content-Length: {}\r\n\r\n", self.body.len())?;
        out.extend_from_slice(&self.body);
        w.write_all(&out)?;
        w.flush()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        453 => "Not Enough Bandwidth",
        455 => "Method Not Valid In This State",
        470 => "Connection Authorization Required",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        _ => "Unknown",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_two_requests() {
        let raw = b"GET /info RTSP/1.0\r\nCSeq: 1\r\nX-Apple-ProtocolVersion: 1\r\n\r\n\
POST /pair-setup RTSP/1.0\r\nCSeq: 2\r\nContent-Length: 4\r\n\r\nabcd";
        let mut r = &raw[..];
        let a = read_request(&mut r).unwrap();
        assert_eq!(a.method, "GET");
        assert_eq!(a.path(), "/info");
        assert_eq!(a.cseq(), Some("1"));
        let b = read_request(&mut r).unwrap();
        assert_eq!(b.body, b"abcd");
        assert!(matches!(read_request(&mut r), Err(ParseError::Closed)));
    }

    #[test]
    fn rejects_garbage() {
        let mut r = &b"HELLO\r\n\r\n"[..];
        assert!(read_request(&mut r).is_err());
    }

    #[test]
    fn response_echoes_cseq() {
        let req = read_request(&mut &b"OPTIONS * RTSP/1.0\r\nCSeq: 7\r\n\r\n"[..]).unwrap();
        let mut out = Vec::new();
        Response::ok()
            .header("Public", "SETUP")
            .write_to(&mut out, &req)
            .unwrap();
        let s = String::from_utf8(out).unwrap();
        assert!(s.starts_with("RTSP/1.0 200 OK\r\nCSeq: 7\r\n"));
        assert!(s.ends_with("Content-Length: 0\r\n\r\n"));
    }
}

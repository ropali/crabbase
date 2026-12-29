//! Blocking HTTP/1.1 SSE client for the e2e tests.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::server::TestServer;

#[derive(Debug, Clone)]
pub struct SseFrame {
    pub event: String,
    pub id: Option<String>,
    pub data: Value,
}

fn parse_sse_frame(raw: &str) -> Option<SseFrame> {
    let mut event = None;
    let mut id = None;
    let mut data = String::new();
    for line in raw.lines() {
        let line = line.trim_end_matches('\r');
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        if let Some(value) = line.strip_prefix("event:") {
            event = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("id:") {
            id = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(value.strip_prefix(' ').unwrap_or(value));
        }
    }
    let event = event?;
    let data = serde_json::from_str(&data).unwrap_or(Value::Null);
    Some(SseFrame { event, id, data })
}

enum ParsedSseFrame {
    Frame(SseFrame),
    Skip,
    NeedMore,
}

pub struct SseConnection {
    reader: BufReader<TcpStream>,
    chunked: bool,
    /// Raw bytes for the chunked HTTP body (chunk framing retained).
    chunk_raw: Vec<u8>,
    /// Decoded SSE body bytes, not yet parsed into frames.
    body: Vec<u8>,
    eof: bool,
    pub status: u16,
    pub headers: HashMap<String, String>,
    /// Non-change frames skipped while waiting for a `change` event.
    skipped: Vec<String>,
}

impl SseConnection {
    pub fn connect(port: u16, path: &str, headers: &[(&str, &str)]) -> Self {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect SSE");
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut request = format!(
            "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAccept: text/event-stream\r\nConnection: keep-alive\r\n"
        );
        for (name, value) in headers {
            request.push_str(&format!("{name}: {value}\r\n"));
        }
        request.push_str("\r\n");
        stream.write_all(request.as_bytes()).unwrap();
        stream.flush().unwrap();

        let mut reader = BufReader::new(stream);
        let mut status_line = String::new();
        reader.read_line(&mut status_line).expect("read status");
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .expect("SSE status code");
        let mut response_headers = HashMap::new();
        loop {
            let mut line = String::new();
            let n = reader.read_line(&mut line).expect("read SSE header");
            if n == 0 || line == "\r\n" || line == "\n" {
                break;
            }
            if let Some((name, value)) = line.split_once(':') {
                response_headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_string());
            }
        }
        let chunked = response_headers
            .get("transfer-encoding")
            .is_some_and(|value| value.to_ascii_lowercase().contains("chunked"));
        reader
            .get_mut()
            .set_read_timeout(Some(Duration::from_millis(250)))
            .unwrap();
        Self {
            reader,
            chunked,
            chunk_raw: Vec::new(),
            body: Vec::new(),
            eof: false,
            status,
            headers: response_headers,
            skipped: Vec::new(),
        }
    }

    /// Decode every complete HTTP chunk currently buffered. Partial headers or
    /// payloads stay in `chunk_raw` until the next read fills them in.
    fn decode_chunks(&mut self) -> std::io::Result<()> {
        loop {
            let Some(line_end) = self.chunk_raw.windows(2).position(|w| w == b"\r\n") else {
                return Ok(());
            };
            let line = String::from_utf8_lossy(&self.chunk_raw[..line_end]);
            let size_hex = line.split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(size_hex, 16).map_err(|_| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "bad SSE chunk size")
            })?;
            if size == 0 {
                self.eof = true;
                self.chunk_raw.clear();
                return Ok(());
            }
            let payload_start = line_end + 2;
            let needed = payload_start
                .checked_add(size)
                .and_then(|value| value.checked_add(2))
                .ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::InvalidData, "SSE chunk too large")
                })?;
            if self.chunk_raw.len() < needed {
                return Ok(());
            }
            if &self.chunk_raw[payload_start + size..needed] != b"\r\n" {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "missing CRLF after SSE chunk",
                ));
            }
            self.body
                .extend_from_slice(&self.chunk_raw[payload_start..payload_start + size]);
            self.chunk_raw.drain(..needed);
        }
    }

    /// Take one complete SSE frame from the decoded body. Supports both `\n\n`
    /// and `\r\n\r\n` separators; incomplete bytes stay buffered.
    fn take_complete_frame(&mut self) -> ParsedSseFrame {
        let lf = self
            .body
            .windows(2)
            .position(|w| w == b"\n\n")
            .map(|pos| (pos, 2));
        let crlf = self
            .body
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .map(|pos| (pos, 4));
        let (pos, delim_len) = match (lf, crlf) {
            (Some(a), Some(b)) => {
                if a.0 <= b.0 {
                    a
                } else {
                    b
                }
            }
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => return ParsedSseFrame::NeedMore,
        };
        let raw = self.body[..pos].to_vec();
        self.body.drain(..pos + delim_len);
        match parse_sse_frame(&String::from_utf8_lossy(&raw)) {
            Some(frame) => ParsedSseFrame::Frame(frame),
            None => ParsedSseFrame::Skip,
        }
    }

    pub fn next_frame(&mut self, timeout: Duration) -> Option<SseFrame> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.take_complete_frame() {
                ParsedSseFrame::Frame(frame) => return Some(frame),
                ParsedSseFrame::Skip => continue,
                ParsedSseFrame::NeedMore => {}
            }
            if self.eof || Instant::now() >= deadline {
                return None;
            }

            let remaining = deadline.saturating_duration_since(Instant::now());
            let wait = remaining.min(Duration::from_millis(250));
            let wait = wait.max(Duration::from_millis(1));
            if self.reader.get_mut().set_read_timeout(Some(wait)).is_err() {
                return None;
            }

            let mut tmp = [0u8; 4096];
            match self.reader.read(&mut tmp) {
                Ok(0) => {
                    self.eof = true;
                }
                Ok(n) => {
                    if self.chunked {
                        self.chunk_raw.extend_from_slice(&tmp[..n]);
                        if self.decode_chunks().is_err() {
                            self.eof = true;
                        }
                    } else {
                        self.body.extend_from_slice(&tmp[..n]);
                    }
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                    ) => {}
                Err(_) => {
                    self.eof = true;
                }
            }
        }
    }

    pub fn next_change(&mut self, timeout: Duration) -> Option<SseFrame> {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return None;
            }
            let frame = self.next_frame(remaining)?;
            if frame.event == "change" {
                return Some(frame);
            }
            self.skipped
                .push(format!("event={} data={}", frame.event, frame.data));
        }
    }

    pub fn expect_change(
        &mut self,
        timeout: Duration,
        label: &str,
        server: &TestServer,
    ) -> SseFrame {
        match self.next_change(timeout) {
            Some(frame) => frame,
            None => panic!(
                "{label}: no change frame within {timeout:?}; skipped frames: {:?}; eof={}\n{}",
                self.skipped,
                self.eof,
                server.log_tail()
            ),
        }
    }
}

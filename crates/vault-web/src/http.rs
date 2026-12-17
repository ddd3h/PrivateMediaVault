use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use vault_core::library::MediaRead;

const MAX_HEADER: usize = 16 * 1024;
const MAX_BODY: usize = 4 * 1024;
const COPY_BUF: usize = 64 * 1024;

pub const CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; media-src 'self'; \
    form-action 'self'; base-uri 'none'; frame-ancestors 'none'";

pub struct Request {
    pub method: String,
    pub path: String,
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub peer: IpAddr,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    pub fn query_param(&self, key: &str) -> Option<String> {
        form_urlencoded::parse(self.query.as_bytes())
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    }

    pub fn cookie(&self, name: &str) -> Option<String> {
        let raw = self.header("cookie")?;
        for part in raw.split(';') {
            let part = part.trim();
            if let Some((k, v)) = part.split_once('=') {
                if k.trim() == name {
                    return Some(v.trim().to_string());
                }
            }
        }
        None
    }

}

/// Read one HTTP/1.x request. `Err(0)` means closed/ignored; `Err(status)` is an HTTP error.
pub fn read_request<R: Read>(reader: &mut R, peer: IpAddr, stop: &AtomicBool) -> Result<Request, u16> {
    let mut buf: Vec<u8> = Vec::with_capacity(2048);
    let mut tmp = [0u8; 2048];
    let head_end;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(0);
        }
        if let Some(pos) = find_header_end(&buf) {
            head_end = pos;
            break;
        }
        if buf.len() >= MAX_HEADER {
            return Err(431);
        }
        match reader.read(&mut tmp) {
            Ok(0) => return Err(0),
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(0),
        }
    }

    let (method, target, headers) = {
        let mut hdrs = [httparse::EMPTY_HEADER; 64];
        let mut req = httparse::Request::new(&mut hdrs);
        match req.parse(&buf[..head_end]) {
            Ok(httparse::Status::Complete(_)) => {}
            _ => return Err(400),
        }
        let method = req.method.ok_or(400u16)?.to_string();
        let target = req.path.ok_or(400u16)?.to_string();
        let mut headers = Vec::with_capacity(req.headers.len());
        for h in req.headers.iter() {
            if h.name.is_empty() {
                break;
            }
            headers.push((h.name.to_ascii_lowercase(), String::from_utf8_lossy(h.value).into_owned()));
        }
        (method, target, headers)
    };
    if !method.eq_ignore_ascii_case("GET")
        && !method.eq_ignore_ascii_case("HEAD")
        && !method.eq_ignore_ascii_case("POST")
    {
        return Err(405);
    }
    if !target.starts_with('/') || target.len() > 2048 {
        return Err(400);
    }
    if headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && !v.trim().is_empty()) {
        return Err(400);
    }

    let content_length = match headers.iter().find(|(k, _)| k == "content-length") {
        Some((_, v)) => v.trim().parse::<usize>().map_err(|_| 400u16)?,
        None => 0,
    };
    if content_length > MAX_BODY {
        return Err(413);
    }
    let is_post = method.eq_ignore_ascii_case("POST");
    let body = if is_post {
        while buf.len() < head_end + content_length {
            if stop.load(Ordering::Relaxed) {
                return Err(0);
            }
            match reader.read(&mut tmp) {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&tmp[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(0),
            }
        }
        if buf.len() < head_end + content_length {
            return Err(400);
        }
        buf[head_end..head_end + content_length].to_vec()
    } else {
        Vec::new()
    };

    let (raw_path, query) = match target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (target, String::new()),
    };
    Ok(Request { method, path: raw_path, query, headers, body, peer })
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|p| p + 4)
}

pub enum Body {
    Bytes(Vec<u8>),
    Stream { reader: Box<dyn MediaRead>, start: u64, len: u64 },
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Body,
}

impl Response {
    pub fn empty(status: u16) -> Self {
        Self { status, headers: Vec::new(), body: Body::Bytes(Vec::new()) }
    }

    pub fn html(status: u16, html: String) -> Self {
        Self::bytes(status, "text/html; charset=utf-8", html.into_bytes())
    }

    pub fn bytes(status: u16, content_type: &str, bytes: Vec<u8>) -> Self {
        let mut r = Self { status, headers: Vec::new(), body: Body::Bytes(bytes) };
        r.headers.push(("Content-Type".into(), content_type.into()));
        r
    }

    pub fn redirect(to: &str) -> Self {
        let mut r = Self::empty(303);
        r.headers.push(("Location".into(), to.into()));
        r
    }

    pub fn header(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }
}

pub fn write_response<W: Write>(
    writer: &mut W,
    method: &str,
    resp: Response,
    stop: &AtomicBool,
) -> io::Result<()> {
    let head_only = method.eq_ignore_ascii_case("HEAD");
    let body_len = match &resp.body {
        Body::Bytes(b) => b.len() as u64,
        Body::Stream { len, .. } => *len,
    };
    let mut head = String::with_capacity(512);
    head.push_str(&format!("HTTP/1.1 {} {}\r\n", resp.status, reason(resp.status)));
    let has = |name: &str| resp.headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name));
    if !has("Content-Length") {
        head.push_str(&format!("Content-Length: {body_len}\r\n"));
    }
    if !has("Connection") {
        head.push_str("Connection: close\r\n");
    }
    if !has("Cache-Control") {
        head.push_str("Cache-Control: no-store\r\n");
    }
    if !has("X-Content-Type-Options") {
        head.push_str("X-Content-Type-Options: nosniff\r\n");
    }
    if !has("Referrer-Policy") {
        head.push_str("Referrer-Policy: no-referrer\r\n");
    }
    if !has("Content-Security-Policy") {
        head.push_str(&format!("Content-Security-Policy: {CSP}\r\n"));
    }
    if !has("X-Frame-Options") {
        head.push_str("X-Frame-Options: DENY\r\n");
    }
    for (k, v) in &resp.headers {
        if !k.eq_ignore_ascii_case("Content-Length") {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
    }
    head.push_str("\r\n");
    writer.write_all(head.as_bytes())?;

    if head_only {
        writer.flush()?;
        return Ok(());
    }
    match resp.body {
        Body::Bytes(bytes) => {
            writer.write_all(&bytes)?;
        }
        Body::Stream { mut reader, start, len } => {
            if len > 0 {
                reader
                    .seek(SeekFrom::Start(start))
                    .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
                let mut remaining = len;
                let mut buf = vec![0u8; COPY_BUF];
                while remaining > 0 {
                    if stop.load(Ordering::Relaxed) {
                        return Err(io::Error::new(io::ErrorKind::Interrupted, "server stopping"));
                    }
                    let want = remaining.min(buf.len() as u64) as usize;
                    let n = reader.read(&mut buf[..want]).map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
                    if n == 0 {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "media stream ended early"));
                    }
                    writer.write_all(&buf[..n])?;
                    remaining -= n as u64;
                }
            }
        }
    }
    writer.flush()
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        206 => "Partial Content",
        303 => "See Other",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        416 => "Range Not Satisfiable",
        421 => "Misdirected Request",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        _ => "OK",
    }
}

/// Format a `Retry-After` value in whole seconds.
pub fn seconds(d: Duration) -> u64 {
    d.as_secs().max(1)
}

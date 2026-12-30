use crate::auth::{Attempts, Sessions};
use crate::http::{self, Body, Request, Response};
use crate::pages;
use crate::tls;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::collections::HashMap;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use vault_core::{media, search, Library, MediaType};

pub const DEFAULT_PORT: u16 = 47820;
const MAX_CONNECTIONS: usize = 24;
const PAGE_LIMIT: i64 = 60;

#[derive(Clone, Debug)]
pub struct ServerInfo {
    /// Primary URL to show to the user (first LAN address).
    pub url: String,
    pub urls: Vec<String>,
    pub port: u16,
}

struct Shared {
    lib: Library,
    tls: Arc<ServerConfig>,
    sessions: Mutex<Sessions>,
    attempts: Mutex<Attempts>,
    /// Password verification is expensive (Argon2id/SQLCipher), so serialize it.
    verify_lock: Mutex<()>,
    stop: Arc<AtomicBool>,
    hostnames: Vec<String>,
    streams: Mutex<HashMap<u64, TcpStream>>,
    workers: Mutex<Vec<JoinHandle<()>>>,
    next_id: AtomicU64,
}

pub struct WebServer {
    info: ServerInfo,
    shared: Arc<Shared>,
    accept: Option<JoinHandle<()>>,
}

impl WebServer {
    /// Start serving `lib` on the local network. Only encrypted libraries with a password
    /// can be served. The caller must keep the returned value alive while the library is open.
    pub fn start(lib: Library, cert_dir: PathBuf) -> Result<Self, String> {
        if !lib.has_password() {
            return Err("このライブラリにはパスワードがないため公開できません".into());
        }
        let ips = tls::local_addresses();
        let hostnames = tls::local_hostnames();
        let (cert_der, key_der) = tls::load_or_create_cert(&cert_dir, &ips, &hostnames)?;

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cert = CertificateDer::from(cert_der);
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key_der));
        let config = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| format!("HTTPS を開始できません: {e}"))?
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .map_err(|e| format!("HTTPS を開始できません: {e}"))?;

        let listener = match TcpListener::bind((Ipv4Addr::UNSPECIFIED, DEFAULT_PORT)) {
            Ok(l) => l,
            Err(_) => TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0))
                .map_err(|e| format!("ローカルネットワークのポートを開けません: {e}"))?,
        };
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();

        let display_ips: Vec<IpAddr> = if ips.is_empty() {
            vec![IpAddr::V4(Ipv4Addr::LOCALHOST)]
        } else {
            ips
        };
        let urls: Vec<String> = display_ips.iter().map(|ip| format!("https://{ip}:{port}")).collect();
        let url = urls.first().cloned().unwrap_or_else(|| format!("https://localhost:{port}"));

        let shared = Arc::new(Shared {
            lib,
            tls: Arc::new(config),
            sessions: Mutex::new(Sessions::default()),
            attempts: Mutex::new(Attempts::default()),
            verify_lock: Mutex::new(()),
            stop: Arc::new(AtomicBool::new(false)),
            hostnames,
            streams: Mutex::new(HashMap::new()),
            workers: Mutex::new(Vec::new()),
            next_id: AtomicU64::new(1),
        });
        let accept_shared = shared.clone();
        let accept = thread::spawn(move || accept_loop(accept_shared, listener));

        Ok(Self { info: ServerInfo { url, urls, port }, shared, accept: Some(accept) })
    }

    pub fn info(&self) -> &ServerInfo {
        &self.info
    }

    pub fn url(&self) -> &str {
        &self.info.url
    }

    /// Stop accepting connections, interrupt active streams and wait for all worker threads
    /// (and their database connections/keys) to finish. Safe to call more than once.
    pub fn stop(&mut self) {
        let Some(accept) = self.accept.take() else { return };
        self.shared.stop.store(true, Ordering::SeqCst);
        let _ = accept.join();
        {
            let streams = self.shared.streams.lock().unwrap_or_else(|e| e.into_inner());
            for s in streams.values() {
                let _ = s.shutdown(Shutdown::Both);
            }
        }
        let handles: Vec<JoinHandle<()>> = {
            let mut w = self.shared.workers.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *w)
        };
        for h in handles {
            let _ = h.join();
        }
        self.shared.sessions.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

impl Drop for WebServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn accept_loop(shared: Arc<Shared>, listener: TcpListener) {
    loop {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        match listener.accept() {
            Ok((stream, peer)) => {
                if !is_lan_peer(peer.ip()) {
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_nodelay(true);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));

                let id = shared.next_id.fetch_add(1, Ordering::Relaxed);
                let mut added = false;
                {
                    let mut streams = shared.streams.lock().unwrap_or_else(|e| e.into_inner());
                    if streams.len() < MAX_CONNECTIONS {
                        if let Ok(clone) = stream.try_clone() {
                            streams.insert(id, clone);
                            added = true;
                        }
                    }
                }
                if !added {
                    let _ = stream.shutdown(Shutdown::Both);
                    continue;
                }

                // Reap finished worker handles so a long session does not accumulate them.
                let finished: Vec<JoinHandle<()>> = {
                    let mut workers = shared.workers.lock().unwrap_or_else(|e| e.into_inner());
                    let old = std::mem::take(&mut *workers);
                    let mut keep = Vec::with_capacity(old.len() + 1);
                    let mut done = Vec::new();
                    for h in old {
                        if h.is_finished() {
                            done.push(h);
                        } else {
                            keep.push(h);
                        }
                    }
                    *workers = keep;
                    done
                };
                for h in finished {
                    let _ = h.join();
                }

                let worker_shared = shared.clone();
                let handle = thread::spawn(move || {
                    if let Ok(conn) = ServerConnection::new(worker_shared.tls.clone()) {
                        let mut tls = StreamOwned::new(conn, stream);
                        handle_request(&worker_shared, &mut tls);
                    }
                    worker_shared.streams.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
                });
                shared.workers.lock().unwrap_or_else(|e| e.into_inner()).push(handle);
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(_) => {
                if shared.stop.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// Only loopback, private LAN, link-local and CGNAT peers are served.
fn is_lan_peer(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(v6) => v6.is_loopback(),
    }
}

fn handle_request(shared: &Arc<Shared>, tls: &mut StreamOwned<ServerConnection, TcpStream>) {
    let peer = tls
        .sock
        .peer_addr()
        .map(|a| a.ip())
        .unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
    let req = match http::read_request(tls, peer, &shared.stop) {
        Ok(r) => r,
        Err(0) => return,
        Err(status) => {
            let resp = Response::html(
                status,
                pages::error_page("エラー", &format!("リクエストを処理できませんでした ({status})")),
            );
            let _ = http::write_response(tls, "GET", resp, &shared.stop);
            let _ = tls.conn.send_close_notify();
            let _ = tls.flush();
            return;
        }
    };
    let resp = if host_allowed(shared, &req) {
        route(shared, &req)
    } else {
        Response::html(421, pages::error_page("エラー", "このホスト名ではアクセスできません。"))
    };
    let _ = http::write_response(tls, &req.method, resp, &shared.stop);
    let _ = tls.conn.send_close_notify();
    let _ = tls.flush();
}

fn host_allowed(shared: &Shared, req: &Request) -> bool {
    let Some(host) = req.header("host") else { return false };
    let host = host.trim();
    let name = if let Some(rest) = host.strip_prefix('[') {
        match rest.split_once(']') {
            Some((ip, _)) => ip,
            None => return false,
        }
    } else {
        host.split(':').next().unwrap_or(host)
    };
    let lower = name.trim_end_matches('.').to_ascii_lowercase();
    if lower.parse::<IpAddr>().is_ok() {
        return true;
    }
    shared.hostnames.iter().any(|h| h.eq_ignore_ascii_case(&lower))
}

fn valid_session(shared: &Shared, req: &Request) -> bool {
    let Some(token) = req.cookie("pmv_session") else { return false };
    if token.len() != 64 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let mut sessions = shared.sessions.lock().unwrap_or_else(|e| e.into_inner());
    sessions.is_valid(&token)
}

fn route(shared: &Shared, req: &Request) -> Response {
    let method = req.method.to_ascii_uppercase();
    let path = req.path.as_str();
    if (method == "GET" || method == "HEAD") && path == "/style.css" {
        return Response::bytes(200, "text/css; charset=utf-8", pages::CSS.as_bytes().to_vec());
    }
    if (method == "GET" || method == "HEAD") && path == "/login" {
        if valid_session(shared, req) {
            return Response::redirect("/");
        }
        return Response::html(200, pages::login_page(None, None));
    }
    if method == "POST" && path == "/login" {
        return login(shared, req);
    }
    if method == "POST" && path == "/logout" {
        if let Some(token) = req.cookie("pmv_session") {
            shared.sessions.lock().unwrap_or_else(|e| e.into_inner()).remove(&token);
        }
        return Response::redirect("/login").header(
            "Set-Cookie",
            "pmv_session=; Secure; HttpOnly; SameSite=Strict; Path=/; Max-Age=0",
        );
    }

    if !valid_session(shared, req) {
        return if method == "GET" || method == "HEAD" {
            Response::redirect("/login")
        } else {
            Response::html(401, pages::error_page("ログインが必要です", "ログインしてください。"))
        };
    }

    match (method.as_str(), path) {
        ("GET" | "HEAD", "/") => videos_page(shared, req),
        ("GET" | "HEAD", p) if p.starts_with("/play/") => play_page(shared, req, &p["/play/".len()..]),
        ("GET" | "HEAD", p) if p.starts_with("/thumb/") => thumb_page(shared, &p["/thumb/".len()..]),
        ("GET" | "HEAD", p) if p.starts_with("/media/") => media_route(shared, req, &p["/media/".len()..]),
        _ => not_found(),
    }
}

fn login(shared: &Shared, req: &Request) -> Response {
    let ip = req.peer;
    if let Some(rem) = shared.attempts.lock().unwrap_or_else(|e| e.into_inner()).blocked_for(ip) {
        let secs = http::seconds(rem);
        return Response::html(429, pages::login_page(None, Some(secs))).header("Retry-After", secs.to_string());
    }
    let password = form_urlencoded::parse(&req.body)
        .find(|(k, _)| k == "password")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    let password = zeroize::Zeroizing::new(password);
    let ok = if password.is_empty() {
        false
    } else {
        let _guard = shared.verify_lock.lock().unwrap_or_else(|e| e.into_inner());
        shared.lib.verify_password(password.as_str()).unwrap_or(false)
    };
    if ok {
        shared.attempts.lock().unwrap_or_else(|e| e.into_inner()).record_success(ip);
        let token = shared.sessions.lock().unwrap_or_else(|e| e.into_inner()).create();
        Response::redirect("/").header(
            "Set-Cookie",
            format!("pmv_session={token}; Secure; HttpOnly; SameSite=Strict; Path=/"),
        )
    } else {
        shared.attempts.lock().unwrap_or_else(|e| e.into_inner()).record_failure(ip);
        Response::html(401, pages::login_page(Some("パスワードが違います"), None))
    }
}

fn internal_error() -> Response {
    Response::html(500, pages::error_page("エラー", "データを読み込めませんでした。"))
}

fn not_found() -> Response {
    Response::html(404, pages::error_page("見つかりません", "ページまたは動画が見つかりません。"))
}

fn list_state(req: &Request) -> pages::ListState {
    let query = req.query_param("q").unwrap_or_default();
    let query: String = query.trim().chars().take(pages::MAX_QUERY).collect();
    let category = req.query_param("category").filter(|c| query.is_empty() && !c.is_empty());
    let page = req
        .query_param("page")
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(1)
        .clamp(1, 1_000_000);
    pages::ListState { query, category, page }
}

fn videos_page(shared: &Shared, req: &Request) -> Response {
    let Ok(conn) = shared.lib.open_connection() else { return internal_error() };
    let Ok((categories, all)) = media::categories_with_video_counts(&conn) else { return internal_error() };
    let nav = pages::Nav { categories, total: all, state: list_state(req) };
    let state = &nav.state;
    // The category may have been deleted on the Mac since the link was made.
    if state.category.is_some() && nav.category_name().is_none() {
        return Response::redirect("/");
    }
    // Every condition must match, so a `type:` in the search text cannot bring up other media.
    let query = format!("type:video {}", state.query);
    let offset = (state.page - 1).saturating_mul(PAGE_LIMIT);
    let Ok((items, total)) =
        search::search_in_category(&conn, &query, state.category.as_deref(), PAGE_LIMIT, offset)
    else {
        return internal_error();
    };
    let total_pages = ((total + PAGE_LIMIT - 1) / PAGE_LIMIT).max(1);
    if state.page > total_pages && total > 0 {
        return Response::redirect(&format!("/{}", state.params(total_pages)));
    }
    Response::html(200, pages::videos_page(&items, total_pages, total, &nav))
}

fn find_video(shared: &Shared, raw_id: &str) -> Option<vault_core::MediaItem> {
    let id = pages::decode_segment(raw_id)?;
    if id.is_empty() || id.len() > 256 {
        return None;
    }
    let conn = shared.lib.open_connection().ok()?;
    let item = media::get(&conn, &id).ok()??;
    (item.media_type == MediaType::Video).then_some(item)
}

fn play_page(shared: &Shared, req: &Request, raw_id: &str) -> Response {
    let Some(item) = find_video(shared, raw_id) else { return not_found() };
    let Ok(conn) = shared.lib.open_connection() else { return internal_error() };
    let Ok((categories, total)) = media::categories_with_video_counts(&conn) else { return internal_error() };
    let nav = pages::Nav { categories, total, state: list_state(req) };
    let mime = vault_core::thumbnail::mime_for(Path::new(&item.original_filename));
    Response::html(200, pages::play_page(&item, mime, &nav))
}

fn thumb_page(shared: &Shared, raw_id: &str) -> Response {
    let Some(item) = find_video(shared, raw_id) else { return not_found() };
    let Some(thumb_ref) = item.thumbnail_path.as_deref() else { return not_found() };
    let Ok(conn) = shared.lib.open_connection() else { return internal_error() };
    match shared.lib.read_with(&conn, thumb_ref) {
        Ok(bytes) if !bytes.is_empty() => Response::bytes(200, "image/jpeg", bytes),
        Ok(_) => not_found(),
        Err(_) => not_found(),
    }
}

fn media_route(shared: &Shared, req: &Request, raw_id: &str) -> Response {
    let Some(item) = find_video(shared, raw_id) else { return not_found() };
    let Ok(reader) = shared.lib.open_reader(&item.file_path) else { return not_found() };
    let total = reader.len();
    let mime = vault_core::thumbnail::mime_for(Path::new(&item.original_filename));

    let range = match req.header("range") {
        Some(value) => match parse_range(value, total) {
            Ok(Some(r)) => Some(r),
            Ok(None) => None,
            Err(()) => {
                return Response::empty(416).header("Content-Range", format!("bytes */{total}"));
            }
        },
        None => None,
    };
    let (status, start, len, content_range) = match range {
        Some((a, b)) => (206, a, b - a + 1, Some(format!("bytes {a}-{b}/{total}"))),
        None => (200, 0, total, None),
    };
    let mut resp = Response {
        status,
        headers: vec![
            ("Content-Type".into(), mime.into()),
            ("Accept-Ranges".into(), "bytes".into()),
        ],
        body: Body::Stream { reader, start, len },
    };
    if let Some(cr) = content_range {
        resp.headers.push(("Content-Range".into(), cr));
    }
    resp
}

/// Parse a single HTTP byte range. `Ok(None)` means ignore the header and send the whole file.
fn parse_range(value: &str, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let value = value.trim();
    let Some(rest) = value.strip_prefix("bytes=") else { return Ok(None) };
    if rest.contains(',') {
        return Ok(None);
    }
    let Some((a, b)) = rest.split_once('-') else { return Err(()) };
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() {
        let suffix: u64 = b.parse().map_err(|_| ())?;
        if suffix == 0 || len == 0 {
            return Err(());
        }
        let n = suffix.min(len);
        return Ok(Some((len - n, len - 1)));
    }
    let start: u64 = a.parse().map_err(|_| ())?;
    if start >= len {
        return Err(());
    }
    let end = if b.is_empty() {
        len - 1
    } else {
        let e: u64 = b.parse().map_err(|_| ())?;
        if e < start {
            return Err(());
        }
        e.min(len - 1)
    };
    Ok(Some((start, end)))
}

#[cfg(test)]
mod tests {
    use super::parse_range;

    #[test]
    fn parses_byte_ranges() {
        assert_eq!(parse_range("bytes=0-99", 1000), Ok(Some((0, 99))));
        assert_eq!(parse_range("bytes=900-", 1000), Ok(Some((900, 999))));
        assert_eq!(parse_range("bytes=-100", 1000), Ok(Some((900, 999))));
        assert_eq!(parse_range("bytes=0-5000", 1000), Ok(Some((0, 999))));
        assert_eq!(parse_range("bytes=1000-", 1000), Err(()));
        assert_eq!(parse_range("items=0-1", 1000), Ok(None));
        assert_eq!(parse_range("bytes=-0", 1000), Err(()));
    }
}

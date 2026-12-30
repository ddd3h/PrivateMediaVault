use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, StreamOwned};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::sync::Arc;
use vault_core::thumbnail::NoVideo;
use vault_core::{media, ImportOptions, Library};
use vault_web::WebServer;

#[derive(Debug)]
struct NoVerifier;

impl rustls::client::danger::ServerCertVerifier for NoVerifier {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    fn verify_tls13_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
    }

    #[allow(deprecated)]
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        rustls::crypto::ring::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[derive(Debug)]
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

fn request(port: u16, raw: &str) -> Reply {
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .unwrap()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(NoVerifier))
        .with_no_client_auth();
    let tcp = TcpStream::connect(("127.0.0.1", port)).unwrap();
    tcp.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    tcp.set_write_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
    let conn = ClientConnection::new(Arc::new(config), ServerName::try_from("127.0.0.1").unwrap()).unwrap();
    let mut tls = StreamOwned::new(conn, tcp);
    tls.write_all(raw.as_bytes()).unwrap();
    tls.flush().unwrap();
    let mut buf = Vec::new();
    tls.read_to_end(&mut buf).unwrap();
    let split = buf.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8_lossy(&buf[..split]);
    let mut lines = head.split("\r\n");
    let status = lines.next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect();
    Reply { status, headers, body: buf[split + 4..].to_vec() }
}

fn get(port: u16, path: &str, cookie: Option<&str>) -> Reply {
    let mut raw = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    if let Some(c) = cookie {
        raw.push_str(&format!("Cookie: pmv_session={c}\r\n"));
    }
    raw.push_str("\r\n");
    request(port, &raw)
}

fn login(port: u16, password: &str) -> Reply {
    let body = format!("password={password}");
    let raw = format!(
        "POST /login HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{}",
        body.len(),
        body
    );
    request(port, &raw)
}

fn session_of(reply: &Reply) -> Option<String> {
    reply
        .header("set-cookie")?
        .split(';')
        .next()?
        .strip_prefix("pmv_session=")
        .map(String::from)
}

struct Fixture {
    _dir: tempfile::TempDir,
    lib: Library,
    video_id: String,
    video_bytes: Vec<u8>,
    image_id: String,
}

fn fixture(kind: &str) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let lib = match kind {
        "container" => Library::create_container(&dir.path().join("library.pmvault"), "correct-horse").unwrap(),
        "vault" => Library::create_vault(&dir.path().join("vault"), "correct-horse").unwrap(),
        _ => unreachable!(),
    };
    let src = dir.path().join("sample.mp4");
    let video_bytes: Vec<u8> = (0..4000u32).map(|i| (i * 13 % 251) as u8).collect();
    std::fs::write(&src, &video_bytes).unwrap();
    let conn = lib.open_connection().unwrap();
    let result = media::import_files(
        &conn,
        &lib,
        &NoVideo,
        &[src],
        &ImportOptions::default(),
        &mut |_| {},
    );
    assert_eq!(result.imported.len(), 1, "import failed: {:?}", result.failures);
    let (items, _) = media::list(&conn, None, 10, 0).unwrap();
    let video_id = items[0].id.clone();
    media::set_thumbnail(&conn, &lib, &video_id, &[0xff, 0xd8, 0xff, 0xd9]).unwrap();

    let image_id = "image-1".to_string();
    conn.execute(
        "INSERT INTO media (id, title, original_filename, file_path, media_type, mime_type, file_size, thumbnail_path) \
         VALUES (?1, 'a photo', 'photo.jpg', 'pmv:image-1', 'image', 'image/jpeg', 3, NULL)",
        [&image_id],
    )
    .unwrap();
    drop(conn);
    Fixture { _dir: dir, lib, video_id, video_bytes, image_id }
}

fn start(fixture: &Fixture) -> (WebServer, tempfile::TempDir) {
    let cert_dir = tempfile::tempdir().unwrap();
    let server = WebServer::start(fixture.lib.clone(), cert_dir.path().to_path_buf()).unwrap();
    (server, cert_dir)
}

#[test]
fn requires_login_and_serves_only_videos() {
    let fx = fixture("container");
    let (mut server, _cert) = start(&fx);
    let port = server.info().port;

    let unauth = get(port, "/", None);
    assert_eq!(unauth.status, 303);
    assert_eq!(unauth.header("location"), Some("/login"));
    let unauth_media = get(port, &format!("/media/{}", fx.video_id), None);
    assert_eq!(unauth_media.status, 303);
    assert!(unauth_media.body.is_empty());

    let wrong = login(port, "wrong-password");
    assert_eq!(wrong.status, 401);
    assert!(session_of(&wrong).is_none());

    let ok = login(port, "correct-horse");
    assert_eq!(ok.status, 303);
    let cookie = session_of(&ok).expect("session cookie");
    let sc = ok.header("set-cookie").unwrap();
    assert!(sc.contains("Secure"));
    assert!(sc.contains("HttpOnly"));
    assert!(sc.contains("SameSite=Strict"));

    let list = get(port, "/", Some(&cookie));
    assert_eq!(list.status, 200);
    let html = String::from_utf8_lossy(&list.body);
    assert!(html.contains("sample"), "title missing in list");
    assert!(html.contains(&format!("/play/{}", fx.video_id)));
    assert!(!html.contains("a photo"), "image must not appear");

    let play = get(port, &format!("/play/{}", fx.video_id), Some(&cookie));
    assert_eq!(play.status, 200);
    assert!(String::from_utf8_lossy(&play.body).contains("<video"));

    let thumb = get(port, &format!("/thumb/{}", fx.video_id), Some(&cookie));
    assert_eq!(thumb.status, 200);
    assert_eq!(thumb.body, vec![0xff, 0xd8, 0xff, 0xd9]);

    let image_play = get(port, &format!("/play/{}", fx.image_id), Some(&cookie));
    assert_eq!(image_play.status, 404);
    let image_media = get(port, &format!("/media/{}", fx.image_id), Some(&cookie));
    assert_eq!(image_media.status, 404);

    // Full stream.
    let full = get(port, &format!("/media/{}", fx.video_id), Some(&cookie));
    assert_eq!(full.status, 200);
    assert_eq!(full.header("content-type"), Some("video/mp4"));
    assert_eq!(full.header("accept-ranges"), Some("bytes"));
    assert_eq!(full.body, fx.video_bytes);

    // Byte ranges, as requested by mobile video players.
    let range = request(
        port,
        &format!(
            "GET /media/{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nRange: bytes=10-19\r\nCookie: pmv_session={cookie}\r\n\r\n",
            fx.video_id
        ),
    );
    assert_eq!(range.status, 206);
    assert_eq!(range.header("content-range"), Some("bytes 10-19/4000"));
    assert_eq!(range.header("content-length"), Some("10"));
    assert_eq!(range.body, fx.video_bytes[10..20]);

    let suffix = request(
        port,
        &format!(
            "GET /media/{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nRange: bytes=-100\r\nCookie: pmv_session={cookie}\r\n\r\n",
            fx.video_id
        ),
    );
    assert_eq!(suffix.status, 206);
    assert_eq!(suffix.header("content-range"), Some("bytes 3900-3999/4000"));
    assert_eq!(suffix.body, fx.video_bytes[3900..4000]);

    let bad_range = request(
        port,
        &format!(
            "GET /media/{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nRange: bytes=5000-\r\nCookie: pmv_session={cookie}\r\n\r\n",
            fx.video_id
        ),
    );
    assert_eq!(bad_range.status, 416);
    assert_eq!(bad_range.header("content-range"), Some("bytes */4000"));

    let head = request(
        port,
        &format!(
            "HEAD /media/{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nCookie: pmv_session={cookie}\r\n\r\n",
            fx.video_id
        ),
    );
    assert_eq!(head.status, 200);
    assert_eq!(head.header("content-length"), Some("4000"));
    assert!(head.body.is_empty());

    // Bad session cookie is rejected.
    let forged = get(port, "/", Some(&"0".repeat(64)));
    assert_eq!(forged.status, 303);

    // Logout invalidates the session.
    let logout = request(
        port,
        &format!(
            "POST /logout HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: 0\r\nCookie: pmv_session={cookie}\r\n\r\n"
        ),
    );
    assert_eq!(logout.status, 303);
    let after = get(port, "/", Some(&cookie));
    assert_eq!(after.status, 303);

    // Stopping closes the listener and invalidates all sessions.
    server.stop();
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    drop(server);
}

#[test]
fn sidebar_filters_videos_by_category_and_search() {
    let fx = fixture("container");
    let conn = fx.lib.open_connection().unwrap();
    let src = fx._dir.path().join("beach.mp4");
    std::fs::write(&src, b"another video").unwrap();
    let result = media::import_files(&conn, &fx.lib, &NoVideo, &[src], &ImportOptions::default(), &mut |_| {});
    assert_eq!(result.imported.len(), 1, "import failed: {:?}", result.failures);
    let category = media::create_category(&conn, "旅行 <海>", None).unwrap();
    // The image is in the category too, but must not be listed or counted.
    conn.execute(
        "UPDATE media SET category_id = ?1 WHERE title = 'beach' OR id = ?2",
        [&category.id, &fx.image_id],
    )
    .unwrap();
    drop(conn);

    let (server, _cert) = start(&fx);
    let port = server.info().port;
    let cookie = session_of(&login(port, "correct-horse")).expect("session cookie");
    let page = |path: &str| {
        let r = get(port, path, Some(&cookie));
        assert_eq!(r.status, 200, "{path}");
        String::from_utf8_lossy(&r.body).into_owned()
    };
    let in_category = format!("/?category={}", category.id);

    let all = page("/");
    assert!(all.contains("beach") && all.contains("sample"));
    assert!(all.contains("name=\"q\""));
    assert!(all.contains(&format!(
        "href=\"{in_category}\"><span class=\"name\">旅行 &lt;海&gt;</span><span class=\"count\">1</span>"
    )));

    let filtered = page(&in_category);
    assert!(filtered.contains("beach"));
    assert!(!filtered.contains("sample") && !filtered.contains("a photo"));

    // Playing a video and going back keeps the category.
    let play = page(&format!("/play/{}?category={}", fx.video_id, category.id));
    assert!(play.contains(&format!("class=\"back\" href=\"{in_category}\"")));

    let found = page("/?q=sampl");
    assert!(found.contains("sample") && !found.contains("beach"));
    assert!(found.contains(&format!("/play/{}?q=sampl", fx.video_id)));

    // Images stay hidden even when asked for.
    assert!(!page("/?q=type%3Aimage").contains("a photo"));

    let gone = get(port, "/?category=deleted", Some(&cookie));
    assert_eq!((gone.status, gone.header("location")), (303, Some("/")));
    let past_end = get(port, "/?q=sampl&page=9", Some(&cookie));
    assert_eq!((past_end.status, past_end.header("location")), (303, Some("/?q=sampl")));
    assert_eq!(get(port, "/?q=sampl", None).status, 303);
}

#[test]
fn works_for_vault_library_and_rejects_unknown_host() {
    let fx = fixture("vault");
    let (mut server, _cert) = start(&fx);
    let port = server.info().port;

    let ok = login(port, "correct-horse");
    assert_eq!(ok.status, 303);
    let cookie = session_of(&ok).unwrap();
    let media = get(port, &format!("/media/{}", fx.video_id), Some(&cookie));
    assert_eq!(media.status, 200);
    assert_eq!(media.body, fx.video_bytes);

    let bad_host = request(
        port,
        &format!("GET / HTTP/1.1\r\nHost: evil.example\r\nCookie: pmv_session={cookie}\r\n\r\n"),
    );
    assert_eq!(bad_host.status, 421);
    server.stop();
}

#[test]
fn throttles_repeated_login_failures() {
    let fx = fixture("container");
    let (mut server, _cert) = start(&fx);
    let port = server.info().port;
    for _ in 0..5 {
        assert_eq!(login(port, "wrong-password").status, 401);
    }
    let blocked = login(port, "correct-horse");
    assert_eq!(blocked.status, 429);
    assert!(blocked.header("retry-after").is_some());
    server.stop();
}

#[test]
fn refuses_plain_folder_libraries() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("plain");
    let lib = Library::create_plain(&root).unwrap();
    let cert_dir = tempfile::tempdir().unwrap();
    let err = match WebServer::start(lib, cert_dir.path().to_path_buf()) {
        Ok(_) => panic!("plain folder library must not be served"),
        Err(e) => e,
    };
    assert!(!err.is_empty());
}

#[test]
fn persists_certificate_for_same_addresses() {
    let fx = fixture("container");
    let cert_dir = tempfile::tempdir().unwrap();
    let p = cert_dir.path();
    let first = {
        let server = WebServer::start(fx.lib.clone(), p.to_path_buf()).unwrap();
        assert!(Path::new(&p.join("lan-cert.der")).is_file());
        let cert = std::fs::read(p.join("lan-cert.der")).unwrap();
        drop(server);
        cert
    };
    let server = WebServer::start(fx.lib.clone(), p.to_path_buf()).unwrap();
    let second = std::fs::read(p.join("lan-cert.der")).unwrap();
    assert_eq!(first, second);
    drop(server);
}

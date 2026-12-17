use vault_core::MediaItem;

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

pub fn encode_segment(s: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0f) as usize] as char);
        }
    }
    out
}

pub fn decode_segment(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return None;
                }
                let hi = (bytes[i + 1] as char).to_digit(16)?;
                let lo = (bytes[i + 2] as char).to_digit(16)?;
                out.push(((hi << 4) | lo) as u8);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn layout(title: &str, body: &str, logged_in: bool) -> String {
    let logout = if logged_in {
        "<form class=\"logout\" method=\"post\" action=\"/logout\"><button type=\"submit\">ログアウト</button></form>"
    } else {
        ""
    };
    format!(
        "<!doctype html>\n<html lang=\"ja\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{title}</title>\n<link rel=\"stylesheet\" href=\"/style.css\">\n</head>\n\
         <body>\n<header class=\"bar\"><a class=\"brand\" href=\"/\">Private Media Vault</a>{logout}</header>\n\
         <main>{body}</main>\n</body>\n</html>\n",
        title = escape_html(title),
    )
}

pub fn error_page(title: &str, message: &str) -> String {
    let body = format!(
        "<section class=\"panel\"><h1>{}</h1><p class=\"muted\">{}</p><p><a class=\"btn\" href=\"/\">一覧へ戻る</a></p></section>",
        escape_html(title),
        escape_html(message)
    );
    layout(title, &body, false)
}

pub fn login_page(error: Option<&str>, retry: Option<u64>) -> String {
    let message = if let Some(secs) = retry {
        format!("試行回数が多すぎます。{secs}秒ほど待ってからもう一度お試しください。")
    } else if let Some(e) = error {
        e.to_string()
    } else {
        String::new()
    };
    let err = if message.is_empty() {
        String::new()
    } else {
        format!("<p class=\"error\">{}</p>", escape_html(&message))
    };
    let body = format!(
        "<section class=\"panel login\">\
         <h1>Private Media Vault</h1>\
         <p class=\"muted\">ライブラリのパスワードを入力してください</p>\
         {err}\
         <form method=\"post\" action=\"/login\">\
         <label for=\"pw\">パスワード</label>\
         <input id=\"pw\" name=\"password\" type=\"password\" autocomplete=\"current-password\" autofocus required>\
         <button class=\"btn primary\" type=\"submit\">ログイン</button>\
         </form>\
         <p class=\"hint\">このサイトはこのローカルネットワーク内だけに公開されています。パスワードは保存されません。</p>\
         </section>"
    );
    layout("ログイン — Private Media Vault", &body, false)
}

pub fn videos_page(items: &[MediaItem], page: i64, total_pages: i64, total: i64) -> String {
    let mut cards = String::new();
    for item in items {
        let id = encode_segment(&item.id);
        let title = escape_html(&item.title);
        let thumb = match &item.thumbnail_path {
            Some(_) => format!(
                "<img src=\"/thumb/{id}\" alt=\"\" loading=\"lazy\" decoding=\"async\">"
            ),
            None => "<div class=\"no-thumb\">▶</div>".to_string(),
        };
        let mut badges = String::new();
        if let Some(d) = item.duration {
            badges.push_str(&format!("<span class=\"badge\">{}</span>", fmt_duration(d)));
        }
        if let Some(b) = resolution_badge(item.height) {
            badges.push_str(&format!("<span class=\"badge res\">{b}</span>"));
        }
        cards.push_str(&format!(
            "<a class=\"card\" href=\"/play/{id}\">\
             <div class=\"thumb\">{thumb}<div class=\"badges\">{badges}</div></div>\
             <div class=\"title\">{title}</div></a>\n"
        ));
    }
    if cards.is_empty() {
        cards.push_str("<p class=\"muted empty\">動画がありません</p>");
    }

    let mut nav = String::new();
    if total_pages > 1 {
        nav.push_str("<nav class=\"pager\">");
        if page > 1 {
            nav.push_str(&format!("<a class=\"btn\" href=\"/?page={}\">← 前へ</a>", page - 1));
        }
        nav.push_str(&format!("<span class=\"muted\">{} / {} ページ</span>", page, total_pages));
        if page < total_pages {
            nav.push_str(&format!("<a class=\"btn\" href=\"/?page={}\">次へ →</a>", page + 1));
        }
        nav.push_str("</nav>");
    }

    let body = format!(
        "<section class=\"list-head\"><h1>動画</h1><p class=\"muted\">{total}件</p></section>\
         <div class=\"grid\">{cards}</div>{nav}"
    );
    layout("動画一覧 — Private Media Vault", &body, true)
}

pub fn play_page(item: &MediaItem, mime: &str) -> String {
    let id = encode_segment(&item.id);
    let title = escape_html(&item.title);
    let poster = if item.thumbnail_path.is_some() {
        format!(" poster=\"/thumb/{id}\"")
    } else {
        String::new()
    };
    let meta = format!(
        "{} · {}",
        item.width.map(|w| w.to_string()).unwrap_or_else(|| "?".into()),
        item.height.map(|h| h.to_string()).unwrap_or_else(|| "?".into())
    );
    let body = format!(
        "<section class=\"player\">\
         <p><a class=\"back\" href=\"/\">← 動画一覧</a></p>\
         <video controls playsinline preload=\"metadata\"{poster}>\
         <source src=\"/media/{id}\" type=\"{mime}\">\
         このブラウザでは再生できません。</video>\
         <h1>{title}</h1>\
         <p class=\"muted\">{meta}</p>\
         </section>"
    );
    layout(&format!("{title} — Private Media Vault"), &body, true)
}

fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

fn resolution_badge(h: Option<i64>) -> Option<&'static str> {
    let h = h?;
    Some(match h {
        h if h >= 2160 => "4K",
        h if h >= 1440 => "2K",
        h if h >= 1080 => "1080p",
        h if h >= 720 => "720p",
        h if h >= 480 => "480p",
        _ => return None,
    })
}

pub const CSS: &str = r#"
:root { color-scheme: dark; --bg:#0a0a0f; --surface:#12121a; --raised:#1a1a26; --border:#1e1e2e; --text:#e2e8f0; --muted:#64748b; --accent:#7c3aed; }
* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; background: var(--bg); color: var(--text); font-family: -apple-system, BlinkMacSystemFont, "Hiragino Sans", "Noto Sans JP", sans-serif; }
a { color: inherit; text-decoration: none; }
.bar { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 12px 16px; background: var(--surface); border-bottom: 1px solid var(--border); position: sticky; top: 0; z-index: 2; }
.brand { font-weight: 700; font-size: 15px; }
.logout button { background: transparent; color: var(--muted); border: 1px solid var(--border); border-radius: 8px; padding: 6px 10px; font-size: 12px; }
main { max-width: 1100px; margin: 0 auto; padding: 16px; }
.panel { max-width: 380px; margin: 48px auto; background: var(--surface); border: 1px solid var(--border); border-radius: 16px; padding: 26px; }
.panel h1 { font-size: 20px; margin: 0 0 8px; }
.login form { display: flex; flex-direction: column; gap: 8px; margin-top: 16px; }
label { font-size: 12px; color: var(--muted); }
input[type=password] { width: 100%; padding: 12px; border-radius: 10px; border: 1px solid var(--border); background: var(--bg); color: var(--text); font-size: 16px; }
.btn { display: inline-block; text-align: center; padding: 10px 14px; border-radius: 10px; border: 1px solid var(--border); background: var(--raised); font-size: 14px; }
.btn.primary { background: var(--accent); border-color: var(--accent); color: #fff; font-weight: 600; margin-top: 6px; }
.muted { color: var(--muted); font-size: 13px; }
.error { color: #f87171; font-size: 13px; margin: 10px 0 0; }
.hint { color: var(--muted); font-size: 11px; line-height: 1.6; margin: 18px 0 0; }
.list-head { display: flex; align-items: baseline; gap: 12px; margin: 4px 0 14px; }
.list-head h1 { font-size: 20px; margin: 0; }
.empty { padding: 40px 0; text-align: center; }
.grid { display: grid; grid-template-columns: repeat(auto-fill, minmax(150px, 1fr)); gap: 12px; }
.card { display: block; background: var(--surface); border: 1px solid var(--border); border-radius: 12px; overflow: hidden; }
.card:active { border-color: var(--accent); }
.thumb { position: relative; aspect-ratio: 16 / 10; background: var(--raised); }
.thumb img { width: 100%; height: 100%; object-fit: cover; display: block; }
.no-thumb { width: 100%; height: 100%; display: flex; align-items: center; justify-content: center; color: var(--muted); font-size: 28px; }
.badges { position: absolute; left: 6px; right: 6px; bottom: 6px; display: flex; justify-content: space-between; gap: 4px; pointer-events: none; }
.badge { background: rgba(0,0,0,0.68); color: #fff; border-radius: 5px; padding: 2px 5px; font-size: 10px; }
.badge.res { background: rgba(124,58,237,0.9); }
.title { padding: 8px 9px; font-size: 13px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.pager { display: flex; align-items: center; justify-content: center; gap: 14px; margin: 22px 0 8px; }
.player video { width: 100%; max-height: 78vh; background: #000; border-radius: 12px; display: block; }
.player h1 { font-size: 17px; margin: 14px 0 4px; word-break: break-word; }
.back { color: var(--muted); font-size: 13px; }
"#;

use vault_core::{Category, MediaItem};

/// Longest accepted search text, in characters.
pub const MAX_QUERY: usize = 200;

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

/// What the video list shows: a search or a category, and the page of it. Links carry it along,
/// so paging and coming back from a video keep the same list.
#[derive(Clone, Default)]
pub struct ListState {
    pub query: String,
    pub category: Option<String>,
    pub page: i64,
}

impl ListState {
    /// Query string that opens page `page` of this list; empty for the start page.
    pub fn params(&self, page: i64) -> String {
        let mut parts = Vec::new();
        if !self.query.is_empty() {
            parts.push(format!("q={}", encode_segment(&self.query)));
        } else if let Some(c) = &self.category {
            parts.push(format!("category={}", encode_segment(c)));
        }
        if page > 1 {
            parts.push(format!("page={page}"));
        }
        if parts.is_empty() {
            String::new()
        } else {
            format!("?{}", parts.join("&"))
        }
    }
}

/// Contents of the sidebar, which is only shown after login.
pub struct Nav {
    /// Categories with their number of videos.
    pub categories: Vec<(Category, i64)>,
    /// Number of all videos.
    pub total: i64,
    pub state: ListState,
}

impl Nav {
    /// Name of the selected category, if it exists.
    pub fn category_name(&self) -> Option<&str> {
        let id = self.state.category.as_deref()?;
        self.categories.iter().find(|(c, _)| c.id == id).map(|(c, _)| c.name.as_str())
    }

    fn html(&self) -> String {
        let item = |href: &str, name: &str, count: i64, active: bool| {
            format!(
                "<a class=\"item{}\"{} href=\"{}\"><span class=\"name\">{}</span><span class=\"count\">{count}</span></a>\n",
                if active { " active" } else { "" },
                if active { " aria-current=\"true\"" } else { "" },
                escape_html(href),
                escape_html(name),
            )
        };
        let all_active = self.state.query.is_empty() && self.state.category.is_none();
        let all = item("/", "すべての動画", self.total, all_active);
        let mut categories = String::new();
        for (c, count) in &self.categories {
            let state = ListState { category: Some(c.id.clone()), ..Default::default() };
            let active = self.state.query.is_empty() && self.state.category.as_deref() == Some(&c.id);
            categories.push_str(&item(&format!("/{}", state.params(1)), &c.name, *count, active));
        }
        if categories.is_empty() {
            categories.push_str("<p class=\"muted none\">カテゴリーがありません</p>");
        }
        format!(
            "<aside class=\"side\">\
             <form class=\"search\" method=\"get\" action=\"/\" role=\"search\">\
             <input type=\"search\" name=\"q\" value=\"{query}\" placeholder=\"動画を検索\" aria-label=\"動画を検索\" enterkeyhint=\"search\" autocomplete=\"off\" maxlength=\"{MAX_QUERY}\">\
             <button class=\"btn\" type=\"submit\">検索</button></form>\
             <nav aria-label=\"カテゴリー\">{all}<h2>カテゴリー</h2>{categories}</nav>\
             </aside>\n",
            query = escape_html(&self.state.query),
        )
    }
}

/// Page frame. With `nav` the visitor is logged in: the sidebar and the logout button are shown.
/// The sidebar opens with a checkbox and CSS, since the content security policy allows no scripts.
fn layout(title: &str, body: &str, nav: Option<&Nav>) -> String {
    let (toggle, menu, logout, scrim, side) = match nav {
        Some(nav) => (
            "<input class=\"menu-toggle\" type=\"checkbox\" id=\"menu\" autocomplete=\"off\" aria-label=\"メニュー\">\n",
            "<label class=\"menu-btn\" for=\"menu\" title=\"メニュー\">☰</label>",
            "<form class=\"logout\" method=\"post\" action=\"/logout\"><button type=\"submit\">ログアウト</button></form>",
            "<label class=\"scrim\" for=\"menu\"></label>\n",
            nav.html(),
        ),
        None => ("", "", "", "", String::new()),
    };
    format!(
        "<!doctype html>\n<html lang=\"ja\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"referrer\" content=\"no-referrer\">\n\
         <title>{title}</title>\n<link rel=\"stylesheet\" href=\"/style.css\">\n</head>\n\
         <body>\n{toggle}<header class=\"bar\">{menu}<a class=\"brand\" href=\"/\">Private Media Vault</a>{logout}</header>\n\
         {scrim}<div class=\"shell\">{side}<main>{body}</main></div>\n</body>\n</html>\n",
        title = escape_html(title),
    )
}

pub fn error_page(title: &str, message: &str) -> String {
    let body = format!(
        "<section class=\"panel\"><h1>{}</h1><p class=\"muted\">{}</p><p><a class=\"btn\" href=\"/\">一覧へ戻る</a></p></section>",
        escape_html(title),
        escape_html(message)
    );
    layout(title, &body, None)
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
    layout("ログイン — Private Media Vault", &body, None)
}

pub fn videos_page(items: &[MediaItem], total_pages: i64, total: i64, nav: &Nav) -> String {
    let page = nav.state.page;
    let link = |path: &str, page: i64| escape_html(&format!("{path}{}", nav.state.params(page)));
    let mut cards = String::new();
    for item in items {
        let id = encode_segment(&item.id);
        let href = link(&format!("/play/{id}"), page);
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
            "<a class=\"card\" href=\"{href}\">\
             <div class=\"thumb\">{thumb}<div class=\"badges\">{badges}</div></div>\
             <div class=\"title\">{title}</div></a>\n"
        ));
    }
    if cards.is_empty() {
        let msg = if !nav.state.query.is_empty() { "条件に合う動画がありません" } else { "動画がありません" };
        cards.push_str(&format!("<p class=\"muted empty\">{msg}</p>"));
    }

    let mut pager = String::new();
    if total_pages > 1 {
        pager.push_str("<nav class=\"pager\">");
        if page > 1 {
            pager.push_str(&format!("<a class=\"btn\" href=\"{}\">← 前へ</a>", link("/", page - 1)));
        }
        pager.push_str(&format!("<span class=\"muted\">{} / {} ページ</span>", page, total_pages));
        if page < total_pages {
            pager.push_str(&format!("<a class=\"btn\" href=\"{}\">次へ →</a>", link("/", page + 1)));
        }
        pager.push_str("</nav>");
    }

    let heading = if !nav.state.query.is_empty() {
        format!("「{}」の検索結果", escape_html(&nav.state.query))
    } else {
        escape_html(nav.category_name().unwrap_or("動画"))
    };
    let body = format!(
        "<section class=\"list-head\"><h1>{heading}</h1><p class=\"muted\">{total}件</p></section>\
         <div class=\"grid\">{cards}</div>{pager}"
    );
    layout("動画一覧 — Private Media Vault", &body, Some(nav))
}

pub fn play_page(item: &MediaItem, mime: &str, nav: &Nav) -> String {
    let id = encode_segment(&item.id);
    let title = escape_html(&item.title);
    let back = escape_html(&format!("/{}", nav.state.params(nav.state.page)));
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
         <p><a class=\"back\" href=\"{back}\">← 動画一覧</a></p>\
         <video controls playsinline preload=\"metadata\"{poster}>\
         <source src=\"/media/{id}\" type=\"{mime}\">\
         このブラウザでは再生できません。</video>\
         <h1>{title}</h1>\
         <p class=\"muted\">{meta}</p>\
         </section>"
    );
    layout(&format!("{} — Private Media Vault", item.title), &body, Some(nav))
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
.bar { display: flex; align-items: center; justify-content: space-between; gap: 10px; height: 56px; padding: 0 16px; background: var(--surface); border-bottom: 1px solid var(--border); position: sticky; top: 0; z-index: 2; }
.brand { font-weight: 700; font-size: 15px; flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
main { max-width: 1100px; margin: 0 auto; padding: 16px; }
.menu-toggle { position: fixed; top: 8px; left: 8px; width: 40px; height: 40px; margin: 0; opacity: 0; pointer-events: none; }
.menu-btn { flex: none; display: flex; align-items: center; justify-content: center; width: 40px; height: 40px; margin-left: -8px; border-radius: 10px; font-size: 22px; color: var(--text); cursor: pointer; }
.menu-btn:active { background: var(--raised); }
.menu-toggle:focus-visible ~ .bar .menu-btn { outline: 2px solid var(--accent); }
.scrim { position: fixed; inset: 0; z-index: 3; background: rgba(0,0,0,0.6); opacity: 0; visibility: hidden; transition: opacity 0.2s, visibility 0.2s; }
.side { position: fixed; top: 0; bottom: 0; left: 0; z-index: 4; width: min(290px, 84vw); padding: 16px 12px calc(16px + env(safe-area-inset-bottom)); overflow-y: auto; overscroll-behavior: contain; background: var(--surface); border-right: 1px solid var(--border); transform: translateX(-100%); visibility: hidden; transition: transform 0.2s, visibility 0.2s; }
.menu-toggle:checked ~ .scrim { opacity: 1; visibility: visible; }
.menu-toggle:checked ~ .shell .side { transform: none; visibility: visible; }
body:has(.menu-toggle:checked) { overflow: hidden; }
.search { display: flex; gap: 6px; margin-bottom: 14px; }
.search input { flex: 1; min-width: 0; padding: 10px 12px; border-radius: 10px; border: 1px solid var(--border); background: var(--bg); color: var(--text); font-size: 16px; }
.search .btn { flex: none; color: var(--text); }
.side h2 { margin: 18px 10px 6px; font-size: 12px; color: var(--muted); }
.item { display: flex; align-items: center; gap: 8px; min-height: 44px; padding: 8px 10px; border-radius: 10px; font-size: 15px; }
.item .name { flex: 1; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; }
.item .count { color: var(--muted); font-size: 12px; }
.item:active { background: var(--raised); }
.item.active { background: rgba(124,58,237,0.28); font-weight: 600; }
.item.active .count { color: var(--text); }
.none { margin: 6px 10px; }
.logout button { background: transparent; color: var(--muted); border: 1px solid var(--border); border-radius: 8px; padding: 6px 10px; font-size: 12px; }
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
.list-head h1 { font-size: 20px; margin: 0; overflow-wrap: anywhere; }
.list-head .muted { flex: none; margin: 0; }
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
@media (min-width: 900px) {
  .menu-toggle, .menu-btn, .scrim { display: none; }
  .shell { display: flex; align-items: flex-start; }
  .side { position: sticky; top: 56px; bottom: auto; flex: none; width: 250px; height: calc(100vh - 56px); transform: none; visibility: visible; z-index: 1; }
  .shell main { flex: 1; min-width: 0; }
  body:has(.menu-toggle:checked) { overflow: visible; }
}
@media (prefers-reduced-motion: reduce) { .side, .scrim { transition: none; } }
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn nav(query: &str, category: Option<&str>, page: i64) -> Nav {
        let cat = Category { id: "c1".into(), name: "旅行 & <海>".into(), parent_id: None, sort_order: 0 };
        let state = ListState { query: query.into(), category: category.map(String::from), page };
        Nav { categories: vec![(cat, 3)], total: 7, state }
    }

    #[test]
    fn links_keep_the_category_and_search() {
        assert_eq!(nav("", None, 1).state.params(1), "");
        assert_eq!(nav("", None, 1).state.params(2), "?page=2");
        assert_eq!(nav("", Some("c1"), 1).state.params(2), "?category=c1&page=2");
        // A search covers all videos, so it wins over a category.
        assert_eq!(nav("a b&c", Some("c1"), 1).state.params(1), "?q=a%20b%26c");

        let html = videos_page(&[], 3, 130, &nav("", Some("c1"), 2));
        assert!(html.contains("href=\"/?category=c1\">← 前へ"));
        assert!(html.contains("href=\"/?category=c1&amp;page=3\">次へ →"));
        assert!(html.contains("<h1>旅行 &amp; &lt;海&gt;</h1>"));
    }

    #[test]
    fn search_text_is_escaped() {
        let html = videos_page(&[], 1, 0, &nav("\"><script>", None, 1));
        assert!(!html.contains("<script"));
        assert!(html.contains("value=\"&quot;&gt;&lt;script&gt;\""));
        assert!(html.contains("条件に合う動画がありません"));
    }

    #[test]
    fn sidebar_needs_login() {
        assert!(!login_page(None, None).contains("class=\"side\""));
        assert!(!error_page("a", "b").contains("class=\"side\""));
    }
}

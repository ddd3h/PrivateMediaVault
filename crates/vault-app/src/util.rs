pub fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

pub fn resolution_badge(h: Option<i64>) -> Option<&'static str> {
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

pub fn split_tags(s: &str) -> Vec<String> {
    s.split(|c| c == ',' || c == '、')
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect()
}

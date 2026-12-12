pub fn fmt_duration(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

/// Human-readable size in binary units (`1.4 GB`).
pub fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut unit = 0;
    while v >= 1024.0 && unit + 1 < UNITS.len() {
        v /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} {}", UNITS[0])
    } else if v >= 10.0 {
        format!("{v:.0} {}", UNITS[unit])
    } else {
        format!("{v:.1} {}", UNITS[unit])
    }
}

/// Human-readable remaining time (`45秒`, `2分30秒`, `1時間5分`).
pub fn fmt_eta(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s < 60 {
        format!("{s}秒")
    } else if s < 3600 {
        let (m, sec) = (s / 60, s % 60);
        if sec == 0 {
            format!("{m}分")
        } else {
            format!("{m}分{sec}秒")
        }
    } else {
        let (h, m) = (s / 3600, (s % 3600) / 60);
        if m == 0 {
            format!("{h}時間")
        } else {
            format!("{h}時間{m}分")
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_and_remaining_time() {
        assert_eq!(fmt_bytes(0), "0 B");
        assert_eq!(fmt_bytes(999), "999 B");
        assert_eq!(fmt_bytes(1024), "1.0 KB");
        assert_eq!(fmt_bytes(1536), "1.5 KB");
        assert_eq!(fmt_bytes(10 << 20), "10 MB");
        assert_eq!(fmt_bytes(3 << 30), "3.0 GB");
        assert_eq!(fmt_eta(0.4), "0秒");
        assert_eq!(fmt_eta(45.0), "45秒");
        assert_eq!(fmt_eta(60.0), "1分");
        assert_eq!(fmt_eta(125.0), "2分5秒");
        assert_eq!(fmt_eta(3660.0), "1時間1分");
    }
}

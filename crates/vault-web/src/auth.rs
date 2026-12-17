use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

const SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);
const MAX_SESSIONS: usize = 32;

/// In-memory login sessions. Nothing is ever written to disk.
#[derive(Default)]
pub struct Sessions {
    map: HashMap<String, Instant>,
}

impl Sessions {
    pub fn create(&mut self) -> String {
        self.prune();
        if self.map.len() >= MAX_SESSIONS {
            if let Some(oldest) = self.map.iter().min_by_key(|(_, exp)| **exp).map(|(k, _)| k.clone()) {
                self.map.remove(&oldest);
            }
        }
        let mut bytes = [0u8; 32];
        let _ = getrandom::getrandom(&mut bytes);
        let token = hex(&bytes);
        self.map.insert(token.clone(), Instant::now() + SESSION_TTL);
        token
    }

    pub fn is_valid(&mut self, token: &str) -> bool {
        let now = Instant::now();
        match self.map.get(token) {
            Some(expires) if now < *expires => true,
            Some(_) => {
                self.map.remove(token);
                false
            }
            None => false,
        }
    }

    pub fn remove(&mut self, token: &str) {
        self.map.remove(token);
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }

    fn prune(&mut self) {
        let now = Instant::now();
        self.map.retain(|_, expires| now < *expires);
    }
}

fn hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(DIGITS[(b >> 4) as usize] as char);
        out.push(DIGITS[(b & 0x0f) as usize] as char);
    }
    out
}

const MAX_FAILURES: u32 = 5;
const BLOCK_TIME: Duration = Duration::from_secs(30);
const FAILURE_WINDOW: Duration = Duration::from_secs(10 * 60);
const MAX_TRACKED: usize = 256;

#[derive(Clone, Copy)]
struct Attempt {
    failures: u32,
    last: Instant,
    blocked_until: Option<Instant>,
}

/// In-memory per-IP login throttling. No access log is kept.
#[derive(Default)]
pub struct Attempts {
    map: HashMap<IpAddr, Attempt>,
}

impl Attempts {
    pub fn blocked_for(&mut self, ip: IpAddr) -> Option<Duration> {
        let now = Instant::now();
        self.prune(now);
        let entry = self.map.get(&ip)?;
        let until = entry.blocked_until?;
        if until > now {
            Some(until - now)
        } else {
            self.map.remove(&ip);
            None
        }
    }

    pub fn record_failure(&mut self, ip: IpAddr) {
        let now = Instant::now();
        self.prune(now);
        if self.map.len() >= MAX_TRACKED && !self.map.contains_key(&ip) {
            return;
        }
        let entry = self.map.entry(ip).or_insert(Attempt { failures: 0, last: now, blocked_until: None });
        if entry.blocked_until.is_some_and(|u| u > now) {
            return;
        }
        entry.failures = entry.failures.saturating_add(1);
        entry.last = now;
        entry.blocked_until = None;
        if entry.failures >= MAX_FAILURES {
            entry.failures = 0;
            entry.blocked_until = Some(now + BLOCK_TIME);
        }
    }

    pub fn record_success(&mut self, ip: IpAddr) {
        self.map.remove(&ip);
    }

    pub fn prune(&mut self, now: Instant) {
        self.map.retain(|_, e| {
            let blocked = e.blocked_until.is_some_and(|u| u > now);
            let recent = now.duration_since(e.last) < FAILURE_WINDOW;
            blocked || recent
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_tokens_are_random_and_removable() {
        let mut s = Sessions::default();
        let a = s.create();
        let b = s.create();
        assert_ne!(a, b);
        assert!(s.is_valid(&a));
        s.remove(&a);
        assert!(!s.is_valid(&a));
        s.clear();
        assert!(!s.is_valid(&b));
    }

    #[test]
    fn blocks_after_repeated_failures() {
        let mut a = Attempts::default();
        let ip: IpAddr = "192.168.1.20".parse().unwrap();
        for _ in 0..4 {
            a.record_failure(ip);
            assert!(a.blocked_for(ip).is_none());
        }
        a.record_failure(ip);
        assert!(a.blocked_for(ip).is_some());
        a.record_success(ip);
        assert!(a.blocked_for(ip).is_none());
    }
}

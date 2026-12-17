//! Local-network HTTPS site for watching an unlocked library's videos.
//!
//! The server binds only to the local network while a library is unlocked, requires the
//! library password to log in, keeps sessions and rate-limit counters in memory only, and
//! serves decrypted media as a stream without writing plaintext files.

mod auth;
mod http;
mod pages;
mod server;
mod tls;

pub use server::{ServerInfo, WebServer, DEFAULT_PORT};

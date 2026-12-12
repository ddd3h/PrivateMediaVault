//! Encrypted folder library ("workspace"): every media file is its own encrypted file.
//!
//! ```text
//! MyVault/
//!   vault.pmv            key file: Argon2id salt + master key wrapped by the password
//!   library.db           SQLCipher database (metadata, tags, search), keyed from the master key
//!   blobs/ab/<name>.bin  one encrypted file per media / thumbnail
//! ```
//!
//! Key hierarchy: password --Argon2id--> KEK --XChaCha20-Poly1305--> master key (random).
//! Changing the password only re-wraps the master key; no media is touched.
//! Blob file: 32-byte header (magic, version, 16-byte salt) followed by 1 MiB chunks, each sealed
//! with XChaCha20-Poly1305 under a per-file key (HKDF of the master key and the salt). The nonce
//! carries the chunk index and the AAD marks the final chunk, so reordering and truncation fail.

use crate::{Error, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use zeroize::Zeroizing;

pub const KEY_FILE: &str = "vault.pmv";
pub const DB_FILE: &str = "library.db";
const BLOB_DIR: &str = "blobs";
const MAGIC: &[u8; 8] = b"PMVBLOB\x01";
const HEADER: u64 = 32;
const TAG: usize = 16;
const KDF_MEM_KIB: u32 = 64 * 1024;
const KDF_ITER: u32 = 3;
const WRAP_AAD: &[u8] = b"pmv-master-key-v1";

pub type MasterKey = Zeroizing<[u8; 32]>;

fn other(msg: &str) -> Error {
    Error::Other(msg.to_string())
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).map_err(|_| other("乱数を生成できません"))?;
    Ok(b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn derive(mk: &MasterKey, salt: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0u8; 32]);
    Hkdf::<Sha256>::new(Some(salt), &mk[..]).expand(info, &mut out[..]).expect("32 bytes");
    out
}

/// SQLCipher raw key (`x'..'`); the master key is already uniformly random, so no password KDF.
pub fn db_key(mk: &MasterKey) -> Zeroizing<String> {
    let k = derive(mk, b"pmv-db", b"database key");
    Zeroizing::new(format!("x'{}'", hex(&k[..])))
}

fn kek(password: &str, salt: &[u8], mem: u32, iter: u32) -> Result<Zeroizing<[u8; 32]>> {
    let params = Params::new(mem, iter, 1, Some(32)).map_err(|_| other("鍵導出の設定が不正です"))?;
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut out[..])
        .map_err(|_| other("鍵導出に失敗しました"))?;
    Ok(out)
}

fn wrap(mk: &MasterKey, password: &str) -> Result<serde_json::Value> {
    let salt = random::<16>()?;
    let nonce = random::<24>()?;
    let k = kek(password, &salt, KDF_MEM_KIB, KDF_ITER)?;
    let ct = XChaCha20Poly1305::new(Key::from_slice(&k[..]))
        .encrypt(XNonce::from_slice(&nonce), Payload { msg: &mk[..], aad: WRAP_AAD })
        .map_err(|_| other("鍵を保護できません"))?;
    Ok(serde_json::json!({
        "format": "pmvault-dir",
        "version": 1,
        "kdf": { "alg": "argon2id", "m": KDF_MEM_KIB, "t": KDF_ITER, "p": 1, "salt": hex(&salt) },
        "wrapped": { "nonce": hex(&nonce), "ct": hex(&ct) },
    }))
}

fn write_key_file(dir: &Path, v: &serde_json::Value) -> Result<()> {
    let tmp = dir.join(format!("{KEY_FILE}.tmp"));
    {
        let mut f = File::create(&tmp)?;
        f.write_all(serde_json::to_string_pretty(v)?.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(tmp, dir.join(KEY_FILE))?;
    Ok(())
}

pub fn is_vault_dir(dir: &Path) -> bool {
    dir.join(KEY_FILE).is_file()
}

/// Create the key file for a new vault folder and return the fresh master key.
pub fn create(dir: &Path, password: &str) -> Result<MasterKey> {
    if is_vault_dir(dir) {
        return Err(other("このフォルダには既にライブラリがあります"));
    }
    if dir.exists() && fs::read_dir(dir)?.next().is_some() {
        return Err(other("空のフォルダを選んでください"));
    }
    fs::create_dir_all(dir.join(BLOB_DIR))?;
    let mk = Zeroizing::new(random::<32>()?);
    write_key_file(dir, &wrap(&mk, password)?)?;
    Ok(mk)
}

/// Unwrap the master key; `BadPassword` when the password is wrong.
pub fn unlock(dir: &Path, password: &str) -> Result<MasterKey> {
    let v: serde_json::Value = serde_json::from_slice(&fs::read(dir.join(KEY_FILE))?)?;
    let bad = || other("鍵ファイルが壊れています");
    let kdf = &v["kdf"];
    let salt = unhex(kdf["salt"].as_str().ok_or_else(bad)?).ok_or_else(bad)?;
    let m = kdf["m"].as_u64().ok_or_else(bad)? as u32;
    let t = kdf["t"].as_u64().ok_or_else(bad)? as u32;
    let nonce = unhex(v["wrapped"]["nonce"].as_str().ok_or_else(bad)?).filter(|n| n.len() == 24).ok_or_else(bad)?;
    let ct = unhex(v["wrapped"]["ct"].as_str().ok_or_else(bad)?).ok_or_else(bad)?;
    let k = kek(password, &salt, m, t)?;
    let pt = XChaCha20Poly1305::new(Key::from_slice(&k[..]))
        .decrypt(XNonce::from_slice(&nonce), Payload { msg: &ct, aad: WRAP_AAD })
        .map_err(|_| Error::BadPassword)?;
    let pt = Zeroizing::new(pt);
    let arr: [u8; 32] = pt[..].try_into().map_err(|_| bad())?;
    Ok(Zeroizing::new(arr))
}

/// Re-wrap the master key under a new password (instant; media files are untouched).
pub fn rewrap(dir: &Path, mk: &MasterKey, new_password: &str) -> Result<()> {
    write_key_file(dir, &wrap(mk, new_password)?)
}

// ---- blob files -----------------------------------------------------------------------------

fn safe_name(name: &str) -> Result<&str> {
    let ok = !name.is_empty()
        && name.len() < 128
        && !name.starts_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.');
    if ok { Ok(name) } else { Err(other("bad media reference")) }
}

pub fn blob_path(dir: &Path, name: &str) -> Result<PathBuf> {
    let name = safe_name(name)?;
    let shard: String = name.chars().take(2).collect();
    Ok(dir.join(BLOB_DIR).join(shard).join(format!("{name}.bin")))
}

fn cipher_for(mk: &MasterKey, salt: &[u8]) -> XChaCha20Poly1305 {
    let k = derive(mk, salt, b"blob key");
    XChaCha20Poly1305::new(Key::from_slice(&k[..]))
}

fn nonce_for(idx: u64) -> [u8; 24] {
    let mut n = [0u8; 24];
    n[16..].copy_from_slice(&idx.to_le_bytes());
    n
}

fn seal(c: &XChaCha20Poly1305, idx: u64, last: bool, msg: &[u8]) -> Result<Vec<u8>> {
    c.encrypt(XNonce::from_slice(&nonce_for(idx)), Payload { msg, aad: &[last as u8] })
        .map_err(|_| other("暗号化に失敗しました"))
}

fn read_full(r: &mut dyn Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Threads used to seal one blob's chunks in parallel (each seals one chunk per batch).
fn seal_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).clamp(1, 8)
}

/// Encrypt `size` bytes from `src` into the blob called `name`. Written to a temp file and
/// renamed, so a crash never leaves a readable half-file.
pub fn put(dir: &Path, mk: &MasterKey, name: &str, src: &mut dyn Read, size: u64, chunk: usize) -> Result<()> {
    put_with_progress(dir, mk, name, src, size, chunk, &mut |_| {})
}

/// `put` that reports the plaintext bytes written so far.
pub fn put_with_progress(
    dir: &Path,
    mk: &MasterKey,
    name: &str,
    src: &mut dyn Read,
    size: u64,
    chunk: usize,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<()> {
    let path = blob_path(dir, name)?;
    fs::create_dir_all(path.parent().expect("shard dir"))?;
    let tmp = path.with_extension("bin.tmp");
    let result = (|| -> Result<()> {
        let salt = random::<16>()?;
        let c = cipher_for(mk, &salt);
        let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
        let mut header = [0u8; HEADER as usize];
        header[..8].copy_from_slice(MAGIC);
        header[16..].copy_from_slice(&salt);
        f.write_all(&header)?;
        let n_chunks = size.div_ceil(chunk as u64).max(1);
        // Read a batch of chunks, seal them on parallel threads, write them in order.
        // The file layout is the same as sealing one chunk at a time.
        let batch = if n_chunks > 1 { seal_threads() } else { 1 };
        let mut buf = Zeroizing::new(vec![0u8; chunk * batch]);
        let mut idx = 0u64;
        let mut written = 0u64;
        while idx < n_chunks {
            let count = (n_chunks - idx).min(batch as u64);
            let want = ((idx + count) * chunk as u64).min(size) - idx * chunk as u64;
            let want = want as usize;
            if read_full(src, &mut buf[..want])? != want {
                return Err(other("読み込み中にファイルが変更されました"));
            }
            let pieces: Vec<&[u8]> = if want == 0 { vec![&[][..]] } else { buf[..want].chunks(chunk).collect() };
            let last_of = |i: usize| idx + i as u64 + 1 == n_chunks;
            let sealed: Vec<Result<Vec<u8>>> = if pieces.len() == 1 {
                vec![seal(&c, idx, last_of(0), pieces[0])]
            } else {
                std::thread::scope(|s| {
                    let c = &c;
                    let handles: Vec<_> = pieces
                        .iter()
                        .enumerate()
                        .map(|(i, piece)| s.spawn(move || seal(c, idx + i as u64, last_of(i), piece)))
                        .collect();
                    handles
                        .into_iter()
                        .map(|h| h.join().unwrap_or_else(|_| Err(other("暗号化に失敗しました"))))
                        .collect()
                })
            };
            for part in sealed {
                f.write_all(&part?)?;
            }
            written += want as u64;
            on_bytes(written);
            idx += count;
        }
        f.sync_all()?;
        Ok(())
    })();
    match result {
        Ok(()) => {
            if let Err(e) = fs::rename(&tmp, &path) {
                let _ = fs::remove_file(&tmp);
                return Err(e.into());
            }
            if let Some(parent) = path.parent() {
                if let Ok(d) = File::open(parent) {
                    let _ = d.sync_all();
                }
            }
            Ok(())
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

pub fn remove(dir: &Path, name: &str) {
    if let Ok(p) = blob_path(dir, name) {
        let _ = fs::remove_file(p);
    }
}

/// Delete temp files left by a crash.
pub fn clean_temp(dir: &Path) {
    let Ok(shards) = fs::read_dir(dir.join(BLOB_DIR)) else { return };
    for shard in shards.flatten() {
        if let Ok(files) = fs::read_dir(shard.path()) {
            for f in files.flatten() {
                if f.path().extension().is_some_and(|e| e == "tmp") {
                    let _ = fs::remove_file(f.path());
                }
            }
        }
    }
}

pub fn plain_len(file_len: u64, chunk: usize) -> u64 {
    let enc = file_len.saturating_sub(HEADER);
    let unit = (chunk + TAG) as u64;
    (enc / unit) * chunk as u64 + (enc % unit).saturating_sub(TAG as u64)
}

const CACHE_CHUNKS: usize = 6;

/// Seekable decrypting reader over one blob file.
pub struct BlobFile {
    f: File,
    c: XChaCha20Poly1305,
    chunk: usize,
    size: u64,
    pos: u64,
    n_chunks: u64,
    cache: Vec<(u64, std::sync::Arc<Vec<u8>>)>,
}

impl BlobFile {
    pub fn open(dir: &Path, mk: &MasterKey, name: &str, chunk: usize) -> Result<Self> {
        let mut f = File::open(blob_path(dir, name)?)?;
        let file_len = f.metadata()?.len();
        let mut header = [0u8; HEADER as usize];
        f.read_exact(&mut header).map_err(|_| other("メディアファイルが壊れています"))?;
        if &header[..8] != MAGIC {
            return Err(other("メディアファイルが壊れています"));
        }
        let size = plain_len(file_len, chunk);
        Ok(Self {
            f,
            c: cipher_for(mk, &header[16..]),
            chunk,
            size,
            pos: 0,
            n_chunks: size.div_ceil(chunk as u64).max(1),
            cache: Vec::new(),
        })
    }

    pub fn len(&self) -> u64 {
        self.size
    }

    fn chunk_at(&mut self, idx: u64) -> io::Result<std::sync::Arc<Vec<u8>>> {
        if let Some(i) = self.cache.iter().position(|(k, _)| *k == idx) {
            let hit = self.cache.remove(i);
            let data = hit.1.clone();
            self.cache.push(hit);
            return Ok(data);
        }
        let last = idx + 1 == self.n_chunks;
        let plain = if last { (self.size - idx * self.chunk as u64) as usize } else { self.chunk };
        let mut enc = vec![0u8; plain + TAG];
        self.f.seek(SeekFrom::Start(HEADER + idx * (self.chunk + TAG) as u64))?;
        self.f.read_exact(&mut enc)?;
        let data = self
            .c
            .decrypt(XNonce::from_slice(&nonce_for(idx)), Payload { msg: &enc, aad: &[last as u8] })
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "decrypt failed"))?;
        let data = std::sync::Arc::new(data);
        if self.cache.len() >= CACHE_CHUNKS {
            self.cache.remove(0);
        }
        self.cache.push((idx, data.clone()));
        Ok(data)
    }
}

impl Read for BlobFile {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size || out.is_empty() {
            return Ok(0);
        }
        let idx = self.pos / self.chunk as u64;
        let off = (self.pos % self.chunk as u64) as usize;
        let chunk = self.chunk_at(idx)?;
        let n = out.len().min(chunk.len().saturating_sub(off));
        out[..n].copy_from_slice(&chunk[off..off + n]);
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for BlobFile {
    fn seek(&mut self, p: SeekFrom) -> io::Result<u64> {
        let new = match p {
            SeekFrom::Start(n) => n as i128,
            SeekFrom::End(d) => self.size as i128 + d as i128,
            SeekFrom::Current(d) => self.pos as i128 + d as i128,
        };
        if new < 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "seek before start"));
        }
        self.pos = new as u64;
        Ok(self.pos)
    }
}

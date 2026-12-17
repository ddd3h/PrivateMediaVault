use std::fs;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

/// Non-loopback IPv4 addresses on this machine, private LAN ranges first.
pub fn local_addresses() -> Vec<IpAddr> {
    let mut out: Vec<Ipv4Addr> = Vec::new();
    unsafe {
        let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut ifap) != 0 {
            return vec![];
        }
        let mut cur = ifap;
        while !cur.is_null() {
            let ifa = &*cur;
            cur = ifa.ifa_next;
            if ifa.ifa_addr.is_null() || (ifa.ifa_flags & libc::IFF_LOOPBACK as u32) != 0 {
                continue;
            }
            let sa = ifa.ifa_addr;
            if (*sa).sa_family as i32 != libc::AF_INET {
                continue;
            }
            let sin = &*(sa as *const libc::sockaddr_in);
            let ip = Ipv4Addr::from(sin.sin_addr.s_addr.to_ne_bytes());
            if ip.is_loopback() || ip.is_unspecified() || ip.is_link_local() || ip.is_broadcast() {
                continue;
            }
            if !out.contains(&ip) {
                out.push(ip);
            }
        }
        libc::freeifaddrs(ifap);
    }
    out.sort_by_key(|ip| {
        if ip.is_private() {
            0
        } else {
            1
        }
    });
    out.into_iter().map(IpAddr::V4).collect()
}

pub fn hostname() -> Option<String> {
    let mut buf = [0u8; 256];
    let r = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) };
    if r != 0 {
        return None;
    }
    let bytes = buf.split(|b| *b == 0).next().unwrap_or(&[]);
    let name = String::from_utf8_lossy(bytes).trim().to_string();
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

pub fn local_hostnames() -> Vec<String> {
    let mut names = vec!["localhost".to_string()];
    if let Some(h) = hostname() {
        let h = h.to_lowercase();
        if !names.contains(&h) {
            names.push(h.clone());
        }
        if !h.ends_with(".local") {
            let local = format!("{h}.local");
            if !names.contains(&local) {
                names.push(local);
            }
        }
    }
    names
}

/// Load the locally persisted self-signed certificate, regenerating it when the set of
/// names/IPs changed (for example after a DHCP lease change).
pub fn load_or_create_cert(
    dir: &Path,
    ips: &[IpAddr],
    hostnames: &[String],
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut san: Vec<String> = ips.iter().map(|ip| ip.to_string()).collect();
    for h in hostnames {
        if !san.contains(h) {
            san.push(h.clone());
        }
    }
    san.push("127.0.0.1".into());
    san.sort();
    san.dedup();
    let stamp = san.join("\n");

    let cert_path = dir.join("lan-cert.der");
    let key_path = dir.join("lan-key.der");
    let stamp_path = dir.join("lan-cert.txt");
    let now = time::OffsetDateTime::now_utc();
    let expiry_line = |stamp: &str| -> Option<i64> {
        stamp.lines().find_map(|l| l.strip_prefix("expires=")).and_then(|v| v.parse().ok())
    };
    if let (Ok(cert), Ok(key), Ok(old)) = (fs::read(&cert_path), fs::read(&key_path), fs::read_to_string(&stamp_path)) {
        let valid_expiry = expiry_line(&old).is_some_and(|ts| ts > now.unix_timestamp() + 24 * 60 * 60);
        let same_names = old.lines().take(san.len()).collect::<Vec<_>>().join("\n") == stamp;
        if same_names && valid_expiry && !cert.is_empty() && !key.is_empty() {
            return Ok((cert, key));
        }
    }

    fs::create_dir_all(dir).map_err(|e| format!("証明書フォルダを作成できません: {e}"))?;
    let mut params = rcgen::CertificateParams::new(san.clone()).map_err(|e| format!("証明書を作成できません: {e}"))?;
    // Apple platforms reject server certificates with very long validity. Keep this within
    // 397 days and regenerate automatically before it expires.
    let not_after = now + time::Duration::days(397);
    params.not_before = now - time::Duration::days(1);
    params.not_after = not_after;
    params.key_usages = vec![rcgen::KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
    params.distinguished_name.push(rcgen::DnType::CommonName, "Private Media Vault LAN");
    let key_pair = rcgen::KeyPair::generate().map_err(|e| format!("鍵を作成できません: {e}"))?;
    let cert = params.self_signed(&key_pair).map_err(|e| format!("証明書を作成できません: {e}"))?;
    let cert_der = cert.der().to_vec();
    let key_der = key_pair.serialize_der();
    write_private(&key_path, &key_der, 0o600)?;
    write_private(&cert_path, &cert_der, 0o644)?;
    let stored_stamp = format!("{stamp}\nexpires={}\n", not_after.unix_timestamp());
    write_private(&stamp_path, stored_stamp.as_bytes(), 0o644)?;
    Ok((cert_der, key_der))
}

fn write_private(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    let mut opts = fs::OpenOptions::new();
    opts.create(true).truncate(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(mode);
    }
    let mut f = opts.open(path).map_err(|e| format!("証明書を保存できません: {e}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(fs::Permissions::from_mode(mode));
    }
    f.write_all(bytes).map_err(|e| format!("証明書を保存できません: {e}"))?;
    f.flush().map_err(|e| format!("証明書を保存できません: {e}"))?;
    Ok(())
}

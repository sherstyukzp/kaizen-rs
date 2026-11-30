//! HTTPS for the server. With `tls = true` and no certificate configured, a
//! self-signed certificate is created once in `<data-dir>/tls/`. Apps trust it
//! through the SHA-256 fingerprint in the pairing QR code, so it never needs
//! to be renewed or issued by a CA.

use std::path::{Path, PathBuf};

use kaizen_client::pin::fingerprint;

use crate::config::FileConfig;

pub struct Tls {
    pub cert_pem: Vec<u8>,
    pub key_pem: Vec<u8>,
    /// Lowercase hex SHA-256 of the leaf certificate.
    pub fingerprint: String,
    /// Self-signed (pin it) rather than a CA certificate from the config.
    pub self_signed: bool,
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn leaf_fingerprint(cert_pem: &[u8], path: &Path) -> Result<String, String> {
    let der = rustls_pemfile::certs(&mut &cert_pem[..])
        .next()
        .ok_or_else(|| format!("{}: no certificate in the file", path.display()))?
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(fingerprint(&der))
}

/// Names the self-signed certificate is valid for. Pinning ignores names,
/// but browsers and curl show them.
fn subject_names() -> Vec<String> {
    let host = crate::net::hostname();
    let mut names = vec![
        "localhost".to_owned(),
        host.clone(),
        format!("{host}.local"),
        "127.0.0.1".to_owned(),
    ];
    names.extend(crate::net::lan_addresses().iter().map(ToString::to_string));
    names.dedup();
    names
}

fn create_self_signed(cert: &Path, key: &Path) -> Result<(), String> {
    let certified =
        rcgen::generate_simple_self_signed(subject_names()).map_err(|e| e.to_string())?;
    if let Some(dir) = cert.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    write_private(key, certified.signing_key.serialize_pem().as_bytes())?;
    std::fs::write(cert, certified.cert.pem()).map_err(|e| format!("{}: {e}", cert.display()))
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)
            .map_err(err)?;
        f.write_all(bytes).map_err(err)
    }
    #[cfg(not(unix))]
    std::fs::write(path, bytes).map_err(err)
}

pub fn self_signed_paths(data_dir: &Path) -> (PathBuf, PathBuf) {
    let dir = data_dir.join("tls");
    (dir.join("cert.pem"), dir.join("key.pem"))
}

/// The certificate to serve, creating a self-signed one on first use.
/// `None` when TLS is off.
pub fn load(data_dir: &Path, cfg: &FileConfig) -> Result<Option<Tls>, String> {
    if !cfg.tls {
        return Ok(None);
    }
    let (cert, key, self_signed) = match (&cfg.tls_cert, &cfg.tls_key) {
        (Some(c), Some(k)) => (c.clone(), k.clone(), false),
        (None, None) => {
            let (c, k) = self_signed_paths(data_dir);
            if !c.exists() || !k.exists() {
                let _ = std::fs::remove_file(&c);
                let _ = std::fs::remove_file(&k);
                create_self_signed(&c, &k)?;
            }
            (c, k, true)
        }
        _ => return Err("config.toml: set both tls_cert and tls_key, or neither".into()),
    };
    let cert_pem = read(&cert)?;
    let fingerprint = leaf_fingerprint(&cert_pem, &cert)?;
    Ok(Some(Tls {
        key_pem: read(&key)?,
        cert_pem,
        fingerprint,
        self_signed,
    }))
}

/// `ab:cd:...` in upper case, the way browsers show it.
pub fn display_fingerprint(fp: &str) -> String {
    fp.as_bytes()
        .chunks(2)
        .map(|c| String::from_utf8_lossy(c).to_ascii_uppercase())
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_once_and_keeps_the_fingerprint() {
        let dir = std::env::temp_dir().join(format!("kaizen-tls-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cfg = FileConfig {
            tls: true,
            ..FileConfig::default()
        };
        let first = load(&dir, &cfg).unwrap().unwrap();
        let again = load(&dir, &cfg).unwrap().unwrap();
        assert!(first.self_signed);
        assert_eq!(first.fingerprint, again.fingerprint);
        assert_eq!(first.fingerprint.len(), 64);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(self_signed_paths(&dir).1)
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(load(&dir, &FileConfig::default()).unwrap().is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fingerprint_display() {
        assert_eq!(display_fingerprint("abcd01"), "AB:CD:01");
    }
}

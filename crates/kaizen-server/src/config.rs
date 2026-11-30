//! Where data lives and how the server is configured.
//!
//! Everything sits in one data directory: `kaizen.db`, `config.toml` and
//! `backups/`. Values come from, in order of precedence: command-line flags,
//! `KAIZEN_*` environment variables, `config.toml`, defaults.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT_PORT: u16 = 8420;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FileConfig {
    pub server_name: String,
    pub bind: String,
    pub port: u16,
    pub open_registration: bool,
    /// Announce the server on the local network (mDNS `_kaizen._tcp`).
    pub mdns: bool,
    /// Daily automatic backups to keep in `backups/` (0 turns them off).
    pub backups_keep: usize,
    /// Serve HTTPS. Without `tls_cert`/`tls_key` a self-signed certificate
    /// is created in `tls/` and apps pin it from the pairing QR code.
    pub tls: bool,
    pub tls_cert: Option<PathBuf>,
    pub tls_key: Option<PathBuf>,
}

impl Default for FileConfig {
    fn default() -> Self {
        Self {
            server_name: "Kaizen".into(),
            bind: "0.0.0.0".into(),
            port: DEFAULT_PORT,
            open_registration: false,
            mdns: true,
            backups_keep: 7,
            tls: false,
            tls_cert: None,
            tls_key: None,
        }
    }
}

impl FileConfig {
    pub fn load(data_dir: &Path) -> Result<Self, String> {
        let path = data_dir.join("config.toml");
        match std::fs::read_to_string(&path) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }
}

/// `~/.kaizen` for a user install. Service installs pass `--data-dir`
/// (e.g. `/var/lib/kaizen`).
pub fn default_data_dir() -> PathBuf {
    dirs::home_dir()
        .map(|h| h.join(".kaizen"))
        .unwrap_or_else(|| PathBuf::from(".kaizen"))
}

pub fn db_path(data_dir: &Path) -> PathBuf {
    data_dir.join("kaizen.db")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_file_uses_defaults() {
        let c: FileConfig = toml::from_str("port = 9000").unwrap();
        assert_eq!(c.port, 9000);
        assert_eq!(c.bind, "0.0.0.0");
        assert!(
            toml::from_str::<FileConfig>("prot = 1").is_err(),
            "typos are errors"
        );
    }
}

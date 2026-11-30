//! The saved sign-in shared by the CLI and the desktop app:
//! `<config dir>/kaizen/cli.json`, readable only by the owner.
//! `KAIZEN_SERVER`, `KAIZEN_TOKEN` and `KAIZEN_FINGERPRINT` override it, which
//! is handy for scripts and CI.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    pub server: Option<String>,
    pub token: Option<String>,
    pub email: Option<String>,
    pub server_name: Option<String>,
    /// SHA-256 of a self-signed server certificate, from the pairing link.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

pub fn path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("kaizen")
        .join("cli.json")
}

impl SavedSession {
    pub fn load() -> Self {
        let mut c: SavedSession = std::fs::read_to_string(path())
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default();
        if let Ok(s) = std::env::var("KAIZEN_SERVER") {
            c.server = Some(s);
        }
        if let Ok(t) = std::env::var("KAIZEN_TOKEN") {
            c.token = Some(t);
        }
        if let Ok(f) = std::env::var("KAIZEN_FINGERPRINT") {
            c.fingerprint = Some(f);
        }
        c
    }

    pub fn save(&self) -> Result<(), String> {
        let p = path();
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        write_private(&p, &text).map_err(|e| format!("{}: {e}", p.display()))
    }

    /// A client for the saved server and token, honouring the pinned
    /// certificate. `None` when not signed in.
    pub fn client(&self) -> Option<crate::Result<crate::Client>> {
        let (server, token) = (self.server.as_deref()?, self.token.as_deref()?);
        let client = match self.fingerprint.as_deref() {
            Some(fp) => crate::Client::pinned(server, fp),
            None => crate::Client::new(server),
        };
        Some(client.map(|c| c.with_token(token)))
    }

    pub fn clear() -> Result<(), String> {
        match std::fs::remove_file(path()) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        }
    }
}

#[cfg(unix)]
fn write_private(p: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(p)?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    f.write_all(text.as_bytes())
}

#[cfg(not(unix))]
fn write_private(p: &std::path::Path, text: &str) -> std::io::Result<()> {
    std::fs::write(p, text)
}

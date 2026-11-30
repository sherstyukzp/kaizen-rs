//! `kaizen-server update`: replaces this binary (and the `kaizen` CLI next to
//! it) with the latest GitHub release, after checking its SHA-256.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};

const REPO: &str = "sherstyukzp/kaizen-rs";
const TARGET: &str = env!("KAIZEN_TARGET");
const BINARIES: [&str; 2] = ["kaizen-server", "kaizen"];

#[derive(Debug, Deserialize)]
struct Release {
    tag_name: String,
    assets: Vec<Asset>,
}

#[derive(Debug, Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// `(major, minor, patch)` from `v1.2.3` or `1.2.3-rc.1` (pre-release ignored).
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let core = s.trim_start_matches('v').split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|p| p.parse::<u64>().ok());
    let v = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(v)
}

/// Package managers own their binaries; updating behind their back breaks them.
fn managed_by(exe: &Path) -> Option<&'static str> {
    let s = exe.to_string_lossy();
    if s.contains("/Cellar/") || s.contains("/homebrew/") || s.contains("/linuxbrew/") {
        Some("brew upgrade kaizen")
    } else if s.starts_with("/usr/bin/") {
        Some("sudo apt install ./kaizen_<version>_<arch>.deb (from the releases page)")
    } else {
        None
    }
}

/// Reads one file out of a `.tar.gz`.
pub fn extract(archive: &[u8], name: &str) -> Result<Vec<u8>, String> {
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive));
    for entry in tar.entries().map_err(|e| e.to_string())? {
        let mut entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path().map_err(|e| e.to_string())?.into_owned();
        if path.file_name().is_some_and(|n| n == name) {
            let mut out = Vec::new();
            entry.read_to_end(&mut out).map_err(|e| e.to_string())?;
            return Ok(out);
        }
    }
    Err(format!("{name} is not in the archive"))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The checksum for `file` from a `sha256sum` listing.
pub fn checksum_for<'a>(sums: &'a str, file: &str) -> Option<&'a str> {
    sums.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        let (sha, name) = (it.next()?, it.next()?);
        (name.trim_start_matches('*') == file).then_some(sha)
    })
}

/// Writes next to `dest` and renames over it, so a running binary is never
/// half-written.
fn replace(dest: &Path, bytes: &[u8]) -> Result<(), String> {
    let name = dest
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("kaizen");
    let tmp = dest.with_file_name(format!(".{name}.new"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, dest).map_err(|e| format!("{}: {e}", dest.display()))
}

async fn get(http: &reqwest::Client, url: &str) -> Result<reqwest::Response, String> {
    let resp = http
        .get(url)
        .send()
        .await
        .map_err(|e| format!("{url}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("{url}: HTTP {}", resp.status()));
    }
    Ok(resp)
}

pub async fn run(check_only: bool, version: Option<String>) -> Result<(), String> {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| e.to_string())?;
    let current = env!("CARGO_PKG_VERSION");

    let _ = rustls::crypto::ring::default_provider().install_default();
    let http = reqwest::Client::builder()
        .user_agent(concat!("kaizen-server/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    let url = match &version {
        Some(v) => format!(
            "https://api.github.com/repos/{REPO}/releases/tags/v{}",
            v.trim_start_matches('v')
        ),
        None => format!("https://api.github.com/repos/{REPO}/releases/latest"),
    };
    let resp = get(&http, &url).await.map_err(|e| {
        if e.ends_with("404 Not Found") {
            format!("no release found at github.com/{REPO}/releases (none published yet, or the repository is private)")
        } else {
            e
        }
    })?;
    let release: Release = resp.json().await.map_err(|e| e.to_string())?;
    let latest = release.tag_name.trim_start_matches('v').to_owned();
    let newer = parse_version(&latest) > parse_version(current);
    println!("Installed: {current}\nRelease:   {latest}");
    if version.is_none() && !newer {
        println!("Up to date.");
        return Ok(());
    }
    if check_only {
        println!("Run `kaizen-server update` to install {latest}.");
        return Ok(());
    }
    if let Some(how) = managed_by(&exe) {
        return Err(format!(
            "installed by a package manager; update with: {how}"
        ));
    }
    if cfg!(windows) {
        return Err(format!(
            "download kaizen-{TARGET}.zip from https://github.com/{REPO}/releases/tag/{}",
            release.tag_name
        ));
    }

    let asset_name = format!("kaizen-{TARGET}.tar.gz");
    let find = |name: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name == name)
            .map(|a| a.browser_download_url.clone())
            .ok_or_else(|| format!("release {latest} has no {name}"))
    };
    let sums = get(&http, &find("SHA256SUMS")?)
        .await?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let want = checksum_for(&sums, &asset_name)
        .ok_or_else(|| format!("{asset_name} is not in SHA256SUMS"))?
        .to_owned();
    println!("Downloading {asset_name}...");
    let archive = get(&http, &find(&asset_name)?)
        .await?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    if sha256_hex(&archive) != want {
        return Err(format!(
            "checksum mismatch for {asset_name}; nothing was changed"
        ));
    }

    let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
    // Extract everything first so a bad archive changes nothing.
    let mut files: Vec<(PathBuf, Vec<u8>)> = Vec::new();
    for name in BINARIES {
        let dest = dir.join(name);
        if name == "kaizen-server" || dest.exists() {
            files.push((dest, extract(&archive, name)?));
        }
    }
    for (dest, bytes) in &files {
        replace(dest, bytes).map_err(|e| {
            if e.contains("ermission denied") {
                format!("{e}\nRun it with sudo.")
            } else {
                e
            }
        })?;
        println!("Updated {}", dest.display());
    }
    match crate::service::restart() {
        Ok(true) => println!("Restarted the service. Now running {latest}."),
        Ok(false) => println!("Restart kaizen-server to run {latest}."),
        Err(e) => println!("Updated, but the restart failed ({e}). Restart the service by hand."),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("0.10.0-rc.1"), Some((0, 10, 0)));
        assert_eq!(parse_version("1.2"), None);
        assert!(parse_version("0.10.0") > parse_version("0.9.9"));
    }

    #[test]
    fn checksums() {
        let sums = "aa  kaizen-x.tar.gz\nbb *kaizen-y.tar.gz\n";
        assert_eq!(checksum_for(sums, "kaizen-y.tar.gz"), Some("bb"));
        assert_eq!(checksum_for(sums, "kaizen-z.tar.gz"), None);
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn package_managers() {
        assert!(
            managed_by(Path::new(
                "/opt/homebrew/Cellar/kaizen/0.1.0/bin/kaizen-server"
            ))
            .is_some()
        );
        assert!(managed_by(Path::new("/usr/bin/kaizen-server")).is_some());
        assert!(managed_by(Path::new("/usr/local/bin/kaizen-server")).is_none());
    }

    #[test]
    fn extracts_from_tar_gz() {
        let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
            Vec::new(),
            flate2::Compression::fast(),
        ));
        let mut header = tar::Header::new_gnu();
        header.set_size(5);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "./kaizen", &b"hello"[..])
            .unwrap();
        let gz = builder.into_inner().unwrap().finish().unwrap();
        assert_eq!(extract(&gz, "kaizen").unwrap(), b"hello");
        assert!(extract(&gz, "kaizen-server").is_err());
    }
}

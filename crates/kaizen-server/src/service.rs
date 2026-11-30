//! Installing the server as a background service: systemd on Linux
//! (Raspberry Pi OS, Debian, Ubuntu...), launchd on macOS.

use std::path::{Path, PathBuf};
use std::process::Command;

pub const UNIT_NAME: &str = "kaizen-server";
pub const LAUNCHD_LABEL: &str = "net.usekaizen.server";
/// Where a system-wide install keeps its data.
pub const SYSTEM_DATA_DIR: &str = "/var/lib/kaizen";
/// The account a system-wide service runs as.
pub const SYSTEM_USER: &str = "kaizen";

/// How the service is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// A system service that runs at boot without anyone logged in (Linux,
    /// as root). Data in `/var/lib/kaizen`, runs as user `kaizen`.
    System,
    /// A service of the current user.
    User,
}

#[derive(Debug, Clone)]
pub struct Plan {
    pub scope: Scope,
    pub exe: PathBuf,
    pub data_dir: PathBuf,
    pub unit_path: PathBuf,
    pub unit: String,
}

fn is_root() -> bool {
    #[cfg(unix)]
    {
        // `id -u` keeps this crate free of unsafe libc calls.
        Command::new("id")
            .arg("-u")
            .output()
            .ok()
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .is_some_and(|s| s.trim() == "0")
    }
    #[cfg(not(unix))]
    {
        false
    }
}

pub fn systemd_unit(exe: &Path, data_dir: &Path, scope: &Scope) -> String {
    let (user_line, wanted_by, hardening) = match scope {
        Scope::System => (
            format!("User={SYSTEM_USER}\nGroup={SYSTEM_USER}\n"),
            "multi-user.target",
            format!(
                "NoNewPrivileges=true\nProtectSystem=strict\nProtectHome=true\nPrivateTmp=true\n\
                 ReadWritePaths={}\n",
                data_dir.display()
            ),
        ),
        Scope::User => (
            String::new(),
            "default.target",
            "NoNewPrivileges=true\n".to_owned(),
        ),
    };
    format!(
        "[Unit]\n\
         Description=Kaizen server\n\
         Documentation=https://github.com/sherstyukzp/kaizen-rs\n\
         After=network-online.target\n\
         Wants=network-online.target\n\
         \n\
         [Service]\n\
         Type=simple\n\
         {user_line}\
         Environment=KAIZEN_DATA_DIR={data}\n\
         ExecStart={exe} serve\n\
         Restart=on-failure\n\
         RestartSec=5\n\
         {hardening}\
         \n\
         [Install]\n\
         WantedBy={wanted_by}\n",
        data = data_dir.display(),
        exe = exe.display(),
    )
}

pub fn launchd_plist(exe: &Path, data_dir: &Path) -> String {
    let log = data_dir.join("server.log");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key><string>{LAUNCHD_LABEL}</string>
    <key>ProgramArguments</key>
    <array><string>{exe}</string><string>serve</string></array>
    <key>EnvironmentVariables</key>
    <dict><key>KAIZEN_DATA_DIR</key><string>{data}</string></dict>
    <key>RunAtLoad</key><true/>
    <key>KeepAlive</key><true/>
    <key>StandardOutPath</key><string>{log}</string>
    <key>StandardErrorPath</key><string>{log}</string>
</dict>
</plist>
"#,
        exe = exe.display(),
        data = data_dir.display(),
        log = log.display(),
    )
}

/// What `install` would do on this machine.
pub fn plan(data_dir: Option<&Path>, user_scope: bool) -> Result<Plan, String> {
    let exe = std::env::current_exe()
        .and_then(|p| p.canonicalize())
        .map_err(|e| format!("cannot find own path: {e}"))?;
    if cfg!(target_os = "macos") {
        let home = dirs::home_dir().ok_or("no home directory")?;
        let data_dir = data_dir.map_or_else(crate::config::default_data_dir, Path::to_path_buf);
        return Ok(Plan {
            scope: Scope::User,
            unit_path: home
                .join("Library/LaunchAgents")
                .join(format!("{LAUNCHD_LABEL}.plist")),
            unit: launchd_plist(&exe, &data_dir),
            exe,
            data_dir,
        });
    }
    if cfg!(target_os = "linux") {
        let scope = if is_root() && !user_scope {
            Scope::System
        } else {
            Scope::User
        };
        let (data_dir, unit_path) = match scope {
            Scope::System => (
                data_dir.map_or_else(|| PathBuf::from(SYSTEM_DATA_DIR), Path::to_path_buf),
                PathBuf::from(format!("/etc/systemd/system/{UNIT_NAME}.service")),
            ),
            Scope::User => (
                data_dir.map_or_else(crate::config::default_data_dir, Path::to_path_buf),
                dirs::config_dir()
                    .ok_or("no config directory")?
                    .join("systemd/user")
                    .join(format!("{UNIT_NAME}.service")),
            ),
        };
        return Ok(Plan {
            unit: systemd_unit(&exe, &data_dir, &scope),
            scope,
            exe,
            data_dir,
            unit_path,
        });
    }
    Err("installing as a service is supported on Linux and macOS; on Windows run `kaizen-server serve` for now".into())
}

fn run(cmd: &str, args: &[&str]) -> Result<(), String> {
    let status = Command::new(cmd)
        .args(args)
        .status()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("`{cmd} {}` failed ({status})", args.join(" ")))
    }
}

fn ensure_system_user(data_dir: &Path) -> Result<(), String> {
    let exists = Command::new("id")
        .arg(SYSTEM_USER)
        .output()
        .is_ok_and(|o| o.status.success());
    if !exists {
        run(
            "useradd",
            &[
                "--system",
                "--home-dir",
                &data_dir.to_string_lossy(),
                "--shell",
                "/usr/sbin/nologin",
                SYSTEM_USER,
            ],
        )?;
    }
    std::fs::create_dir_all(data_dir).map_err(|e| format!("{}: {e}", data_dir.display()))?;
    run(
        "chown",
        &[
            "-R",
            &format!("{SYSTEM_USER}:{SYSTEM_USER}"),
            &data_dir.to_string_lossy(),
        ],
    )
}

pub fn install(plan: &Plan) -> Result<(), String> {
    if let Some(dir) = plan.unit_path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    if cfg!(target_os = "macos") {
        std::fs::create_dir_all(&plan.data_dir).map_err(|e| e.to_string())?;
        std::fs::write(&plan.unit_path, &plan.unit).map_err(|e| e.to_string())?;
        let path = plan.unit_path.to_string_lossy();
        let _ = run("launchctl", &["unload", &path]);
        return run("launchctl", &["load", "-w", &path]);
    }
    match plan.scope {
        Scope::System => {
            ensure_system_user(&plan.data_dir)?;
            std::fs::write(&plan.unit_path, &plan.unit).map_err(|e| e.to_string())?;
            run("systemctl", &["daemon-reload"])?;
            run("systemctl", &["enable", "--now", UNIT_NAME])
        }
        Scope::User => {
            std::fs::create_dir_all(&plan.data_dir).map_err(|e| e.to_string())?;
            std::fs::write(&plan.unit_path, &plan.unit).map_err(|e| e.to_string())?;
            run("systemctl", &["--user", "daemon-reload"])?;
            run("systemctl", &["--user", "enable", "--now", UNIT_NAME])?;
            // Keep the service running after logout and start it at boot.
            if let Ok(user) = std::env::var("USER") {
                let _ = run("loginctl", &["enable-linger", &user]);
            }
            Ok(())
        }
    }
}

/// Stops and removes the service. The data directory is kept.
pub fn uninstall(plan: &Plan) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        let _ = run(
            "launchctl",
            &["unload", "-w", &plan.unit_path.to_string_lossy()],
        );
    } else {
        let user: &[&str] = if plan.scope == Scope::User {
            &["--user"]
        } else {
            &[]
        };
        let _ = run(
            "systemctl",
            &[user, &["disable", "--now", UNIT_NAME]].concat(),
        );
    }
    if plan.unit_path.exists() {
        std::fs::remove_file(&plan.unit_path).map_err(|e| e.to_string())?;
    }
    if cfg!(target_os = "linux") {
        let user: &[&str] = if plan.scope == Scope::User {
            &["--user"]
        } else {
            &[]
        };
        let _ = run("systemctl", &[user, &["daemon-reload"]].concat());
    }
    Ok(())
}

/// Restarts the installed service so it runs a new binary. `Ok(false)` when
/// no service is installed.
pub fn restart() -> Result<bool, String> {
    let Some(unit) = installed_unit() else {
        return Ok(false);
    };
    if unit.extension().is_some_and(|e| e == "plist") {
        let target = format!("gui/{}/{LAUNCHD_LABEL}", current_uid()?);
        run("launchctl", &["kickstart", "-k", &target])?;
    } else if unit.starts_with("/etc") || unit.starts_with("/lib") || unit.starts_with("/usr") {
        run("systemctl", &["restart", UNIT_NAME])?;
    } else {
        run("systemctl", &["--user", "restart", UNIT_NAME])?;
    }
    Ok(true)
}

fn current_uid() -> Result<String, String> {
    let out = std::process::Command::new("id")
        .arg("-u")
        .output()
        .map_err(|e| format!("id -u: {e}"))?;
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// After a command run as root on a system install, gives the data files
/// back to the service account (SQLite may have created `-wal`/`-shm` files).
pub fn fix_ownership(data_dir: &Path) {
    if cfg!(target_os = "linux") && is_root() && data_dir == Path::new(SYSTEM_DATA_DIR) {
        let _ = run(
            "chown",
            &[
                "-R",
                &format!("{SYSTEM_USER}:{SYSTEM_USER}"),
                &data_dir.to_string_lossy(),
            ],
        );
    }
}

/// Whether a unit file is installed, and where.
pub fn installed_unit() -> Option<PathBuf> {
    // /etc is where `install` writes; /lib is where the .deb puts it.
    let mut candidates: Vec<PathBuf> = [
        "/etc/systemd/system",
        "/lib/systemd/system",
        "/usr/lib/systemd/system",
    ]
    .iter()
    .map(|d| PathBuf::from(format!("{d}/{UNIT_NAME}.service")))
    .collect();
    if let Some(c) = dirs::config_dir() {
        candidates.push(c.join("systemd/user").join(format!("{UNIT_NAME}.service")));
    }
    if let Some(h) = dirs::home_dir() {
        candidates.push(
            h.join("Library/LaunchAgents")
                .join(format!("{LAUNCHD_LABEL}.plist")),
        );
    }
    // is_file: a masked unit (apt remove leaves a link to /dev/null) is not installed.
    candidates.into_iter().find(|p| p.is_file())
}

/// The data directory an installed service uses, read from its unit file.
pub fn installed_data_dir() -> Option<PathBuf> {
    let text = std::fs::read_to_string(installed_unit()?).ok()?;
    if let Some(line) = text
        .lines()
        .find_map(|l| l.strip_prefix("Environment=KAIZEN_DATA_DIR="))
    {
        return Some(PathBuf::from(line.trim()));
    }
    let start = text.find("<key>KAIZEN_DATA_DIR</key><string>")?
        + "<key>KAIZEN_DATA_DIR</key><string>".len();
    let end = text[start..].find("</string>")? + start;
    Some(PathBuf::from(&text[start..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_unit_runs_as_kaizen_with_hardening() {
        let u = systemd_unit(
            Path::new("/usr/local/bin/kaizen-server"),
            Path::new("/var/lib/kaizen"),
            &Scope::System,
        );
        assert!(u.contains("ExecStart=/usr/local/bin/kaizen-server serve\n"));
        assert!(u.contains("User=kaizen\n"));
        assert!(u.contains("ReadWritePaths=/var/lib/kaizen\n"));
        assert!(u.contains("WantedBy=multi-user.target\n"));
    }

    /// The .deb ships this unit; it must match what `install` would write.
    /// `UPDATE_PACKAGING=1 cargo test` rewrites it.
    #[test]
    fn deb_unit_is_current() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../packaging/deb/kaizen-server.service"
        );
        let want = systemd_unit(
            Path::new("/usr/bin/kaizen-server"),
            Path::new(SYSTEM_DATA_DIR),
            &Scope::System,
        );
        if std::env::var_os("UPDATE_PACKAGING").is_some() {
            std::fs::write(path, &want).unwrap();
        }
        assert_eq!(
            std::fs::read_to_string(path).unwrap_or_default(),
            want,
            "run UPDATE_PACKAGING=1 cargo test"
        );
    }

    #[test]
    fn user_unit_has_no_user_line() {
        let u = systemd_unit(
            Path::new("/home/pi/bin/kaizen-server"),
            Path::new("/home/pi/.kaizen"),
            &Scope::User,
        );
        assert!(!u.contains("User="));
        assert!(u.contains("Environment=KAIZEN_DATA_DIR=/home/pi/.kaizen\n"));
        assert!(u.contains("WantedBy=default.target\n"));
    }

    #[test]
    fn plist_sets_data_dir() {
        let p = launchd_plist(
            Path::new("/opt/homebrew/bin/kaizen-server"),
            Path::new("/Users/me/.kaizen"),
        );
        assert!(
            p.contains("<string>/opt/homebrew/bin/kaizen-server</string><string>serve</string>")
        );
        assert!(p.contains("<key>KAIZEN_DATA_DIR</key><string>/Users/me/.kaizen</string>"));
    }
}

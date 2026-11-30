//! `kaizen-server`: the self-hosted Kaizen backend.

mod backups;
mod config;
mod net;
mod service;
mod tls;
mod update;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use chrono::Utc;
use clap::{Args, Parser, Subcommand};
use kaizen_api::{ApiConfig, AppState};
use kaizen_store::Store;
use tokio::net::TcpListener;

use crate::config::FileConfig;

#[derive(Parser)]
#[command(name = "kaizen-server", version, about = "Self-hosted Kaizen server")]
struct Cli {
    /// Directory with the database, config.toml and backups.
    #[arg(long, global = true, env = "KAIZEN_DATA_DIR")]
    data_dir: Option<PathBuf>,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the server in the foreground.
    Serve(ServeArgs),
    /// Manage accounts.
    #[command(subcommand)]
    User(UserCommand),
    /// Create a one-time invite code for a new account.
    Invite {
        /// Days until the code expires.
        #[arg(long, default_value_t = 7)]
        days: u32,
    },
    /// Install as a background service that starts at boot (systemd or
    /// launchd). As root on Linux it runs as user `kaizen` with data in
    /// /var/lib/kaizen.
    Install {
        /// Install for the current user even when run as root.
        #[arg(long)]
        user: bool,
        /// Print what would be installed and do nothing.
        #[arg(long)]
        dry_run: bool,
    },
    /// Stop and remove the background service. Data is kept.
    Uninstall,
    /// Show whether the server is installed and running, and its addresses.
    Status,
    /// Show a QR code that signs a phone or computer in to an account.
    Pair {
        /// The account to pair (default: the only account, or the admin).
        #[arg(long)]
        email: Option<String>,
    },
    /// Write a consistent copy of the database. Safe while the server runs.
    Backup {
        /// Output file (default: <data-dir>/backups/kaizen-<time>.db).
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Install the latest release from GitHub (checksum-verified) and restart
    /// the service.
    Update {
        /// Only report whether a newer release exists.
        #[arg(long)]
        check: bool,
        /// Install this version instead of the latest, e.g. 0.2.0.
        #[arg(long)]
        version: Option<String>,
    },
}

#[derive(Args)]
struct ServeArgs {
    /// Address to listen on.
    #[arg(long, env = "KAIZEN_BIND")]
    bind: Option<String>,
    /// Port to listen on.
    #[arg(long, short, env = "KAIZEN_PORT")]
    port: Option<u16>,
    /// Name shown to apps when they connect.
    #[arg(long, env = "KAIZEN_SERVER_NAME")]
    name: Option<String>,
    /// Let anyone register (otherwise new accounts need an invite).
    #[arg(long, env = "KAIZEN_OPEN_REGISTRATION")]
    open_registration: Option<bool>,
}

#[derive(Subcommand)]
enum UserCommand {
    /// Create an account. The password is asked for, or read from
    /// KAIZEN_PASSWORD.
    Add {
        #[arg(long)]
        email: String,
        #[arg(long)]
        name: Option<String>,
        /// Make the account an admin (the first account always is).
        #[arg(long)]
        admin: bool,
    },
    /// List accounts.
    List,
    /// Set a new password (asked for, or read from KAIZEN_PASSWORD).
    ResetPassword {
        #[arg(long)]
        email: String,
    },
}

type Result<T, E = String> = std::result::Result<T, E>;

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_env("KAIZEN_LOG")
                .unwrap_or_else(|_| "info,sqlx=warn,tower_http=info".into()),
        )
        .init();
    // Ring keeps cross builds free of C toolchains; used by TLS and `update`.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let cli = Cli::parse();
    let explicit_dir = cli.data_dir.clone();
    // Without --data-dir, commands act on the installed service's data.
    let data_dir = cli
        .data_dir
        .or_else(service::installed_data_dir)
        .unwrap_or_else(config::default_data_dir);
    let result = match cli.command {
        Command::Serve(args) => serve(&data_dir, args).await,
        Command::User(cmd) => user(&data_dir, cmd).await,
        Command::Invite { days } => invite(&data_dir, days).await,
        Command::Backup { out } => backup(&data_dir, out).await,
        Command::Update { check, version } => update::run(check, version).await,
        Command::Install { user, dry_run } => install(explicit_dir.as_deref(), user, dry_run),
        Command::Uninstall => uninstall(),
        Command::Status => status(&data_dir).await,
        Command::Pair { email } => pair(&data_dir, email).await,
    };
    service::fix_ownership(&data_dir);
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn open_store(data_dir: &Path) -> Result<Store> {
    std::fs::create_dir_all(data_dir).map_err(|e| format!("{}: {e}", data_dir.display()))?;
    let path = config::db_path(data_dir);
    Store::open(&path)
        .await
        .map_err(|e| format!("open {}: {e}", path.display()))
}

async fn serve(data_dir: &Path, args: ServeArgs) -> Result<()> {
    let file = FileConfig::load(data_dir)?;
    let tls = tls::load(data_dir, &file)?;
    let bind = args.bind.unwrap_or(file.bind);
    let port = args.port.unwrap_or(file.port);
    let api = ApiConfig {
        server_name: args.name.unwrap_or(file.server_name),
        open_registration: args.open_registration.unwrap_or(file.open_registration),
    };
    let store = open_store(data_dir).await?;
    if store.count_users().await.map_err(|e| e.to_string())? == 0 {
        tracing::warn!(
            "no accounts yet: the first account registered becomes the admin \
             (or run `kaizen-server user add --email ...`)"
        );
    }
    tokio::spawn(housekeeping(
        store.clone(),
        data_dir.join("backups"),
        file.backups_keep,
    ));
    let _mdns = if file.mdns {
        let id = store.server_id().await.map_err(|e| e.to_string())?;
        match net::advertise(&api.server_name, port, &id.to_string(), tls.is_some()) {
            Ok(a) => Some(a),
            Err(e) => {
                tracing::warn!(error = %e, "mDNS announcement failed; apps need the address typed in");
                None
            }
        }
    } else {
        None
    };

    let state = AppState::new(store.clone(), api);
    let app = kaizen_api::router(state.clone()).merge(kaizen_mcp::router(state));
    let addr: SocketAddr = format!("{bind}:{port}")
        .parse()
        .map_err(|e| format!("bad address {bind}:{port}: {e}"))?;
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("listen on {addr}: {e}"))?;
    tracing::info!(%addr, data_dir = %data_dir.display(), https = tls.is_some(), "kaizen-server {} listening", env!("CARGO_PKG_VERSION"));
    match tls {
        None => axum::serve(listener, app)
            .with_graceful_shutdown(shutdown_signal())
            .await
            .map_err(|e| e.to_string())?,
        Some(tls) => {
            if tls.self_signed {
                tracing::info!(fingerprint = %tls.fingerprint, "serving a self-signed certificate; apps pin it when paired");
            }
            let config = axum_server::tls_rustls::RustlsConfig::from_pem(tls.cert_pem, tls.key_pem)
                .await
                .map_err(|e| format!("TLS certificate: {e}"))?;
            let handle = axum_server::Handle::new();
            let on_signal = handle.clone();
            tokio::spawn(async move {
                shutdown_signal().await;
                on_signal.graceful_shutdown(Some(Duration::from_secs(10)));
            });
            let std_listener = listener.into_std().map_err(|e| e.to_string())?;
            axum_server::from_tcp_rustls(std_listener, config)
                .map_err(|e| e.to_string())?
                .handle(handle)
                .serve(app.into_make_service())
                .await
                .map_err(|e| e.to_string())?;
        }
    }
    store.close().await;
    tracing::info!("stopped");
    Ok(())
}

/// Hourly: today's automatic backup if it is missing, and cleanup of old
/// idempotency results.
async fn housekeeping(store: Store, backup_dir: PathBuf, backups_keep: usize) {
    let mut tick = tokio::time::interval(Duration::from_secs(60 * 60));
    loop {
        tick.tick().await;
        let today = chrono::Local::now().date_naive();
        match backups::run(&store, &backup_dir, today, backups_keep).await {
            Ok(Some(path)) => tracing::info!(path = %path.display(), "wrote daily backup"),
            Ok(None) => {}
            Err(e) => tracing::warn!(error = %e, "daily backup failed"),
        }
        let cutoff = Utc::now() - chrono::Duration::days(30);
        match store.prune_mutations(cutoff).await {
            Ok(n) if n > 0 => tracing::info!(pruned = n, "pruned old mutation results"),
            Ok(_) => {}
            Err(e) => tracing::warn!(error = %e, "housekeeping failed"),
        }
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = term => {},
    }
    tracing::info!("shutting down");
}

fn read_password() -> Result<String> {
    if let Ok(p) = std::env::var("KAIZEN_PASSWORD") {
        return Ok(p);
    }
    let first = rpassword::prompt_password("Password: ").map_err(|e| e.to_string())?;
    let again = rpassword::prompt_password("Repeat password: ").map_err(|e| e.to_string())?;
    if first != again {
        return Err("passwords do not match".into());
    }
    if first.chars().count() < 8 {
        return Err("password must be at least 8 characters".into());
    }
    Ok(first)
}

async fn user(data_dir: &Path, cmd: UserCommand) -> Result<()> {
    let store = open_store(data_dir).await?;
    let err = |e: kaizen_store::Error| e.to_string();
    match cmd {
        UserCommand::Add { email, name, admin } => {
            let password = read_password()?;
            let hash = kaizen_api::hash_password(&password).map_err(|e| e.to_string())?;
            let first = store.count_users().await.map_err(err)? == 0;
            let user = store
                .create_user(&email, &hash, name.as_deref(), admin || first)
                .await
                .map_err(err)?;
            println!(
                "Created {}{}",
                user.email,
                if user.is_admin { " (admin)" } else { "" }
            );
        }
        UserCommand::List => {
            for u in store.list_users().await.map_err(err)? {
                println!(
                    "{}\t{}\t{}{}",
                    u.email,
                    u.display_name.unwrap_or_default(),
                    u.created_at.format("%Y-%m-%d"),
                    if u.is_admin { "\tadmin" } else { "" }
                );
            }
        }
        UserCommand::ResetPassword { email } => {
            let user = store
                .user_by_email(&email)
                .await
                .map_err(err)?
                .ok_or_else(|| format!("no account {email}"))?;
            let password = read_password()?;
            let hash = kaizen_api::hash_password(&password).map_err(|e| e.to_string())?;
            store.set_password(user.id, &hash).await.map_err(err)?;
            println!("Password changed for {}", user.email);
        }
    }
    store.close().await;
    Ok(())
}

async fn invite(data_dir: &Path, days: u32) -> Result<()> {
    let store = open_store(data_dir).await?;
    let admin = store
        .list_users()
        .await
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|u| u.is_admin)
        .ok_or("create an admin first: kaizen-server user add --email ...")?;
    let code = kaizen_api::new_secret("inv_");
    let expires = Utc::now() + chrono::Duration::days(i64::from(days.clamp(1, 90)));
    store
        .create_invite(admin.id, &kaizen_api::secret_hash(&code), expires)
        .await
        .map_err(|e| e.to_string())?;
    println!("{code}");
    eprintln!("Valid until {}", expires.format("%Y-%m-%d %H:%M UTC"));
    store.close().await;
    Ok(())
}

fn install(data_dir: Option<&Path>, user_scope: bool, dry_run: bool) -> Result<()> {
    let plan = service::plan(data_dir, user_scope)?;
    if dry_run {
        println!("# {}\n{}", plan.unit_path.display(), plan.unit);
        return Ok(());
    }
    service::install(&plan)?;
    println!("Installed {} ({:?})", plan.unit_path.display(), plan.scope);
    println!("Binary: {}", plan.exe.display());
    println!("Data: {}", plan.data_dir.display());
    println!(
        "Next: run `kaizen-server user add --email you@example.com`, then `kaizen-server pair`."
    );
    Ok(())
}

fn uninstall() -> Result<()> {
    let unit = service::installed_unit().ok_or("no service is installed")?;
    let scope = if unit.starts_with("/etc") {
        service::Scope::System
    } else {
        service::Scope::User
    };
    let plan = service::Plan {
        scope,
        exe: PathBuf::new(),
        data_dir: PathBuf::new(),
        unit_path: unit.clone(),
        unit: String::new(),
    };
    service::uninstall(&plan)?;
    println!("Removed {}. Data was kept.", unit.display());
    Ok(())
}

/// Asks the local server for /v1/info, trusting its own certificate.
async fn probe(port: u16, tls: Option<&tls::Tls>) -> Option<serde_json::Value> {
    let client = match tls {
        Some(t) => {
            kaizen_client::Client::pinned(&format!("https://127.0.0.1:{port}"), &t.fingerprint)
        }
        None => kaizen_client::Client::new(&format!("http://127.0.0.1:{port}")),
    }
    .ok()?;
    tokio::time::timeout(Duration::from_secs(3), client.info())
        .await
        .ok()?
        .ok()
}

async fn status(data_dir: &Path) -> Result<()> {
    let file = FileConfig::load(data_dir)?;
    match service::installed_unit() {
        Some(p) => println!("Service:  installed ({})", p.display()),
        None => println!("Service:  not installed (run `kaizen-server install`)"),
    }
    println!("Data:     {}", data_dir.display());
    let tls = tls::load(data_dir, &file)?;
    match probe(file.port, tls.as_ref()).await {
        Some(info) => {
            println!(
                "Server:   running, {} {} on port {}",
                info["name"].as_str().unwrap_or("Kaizen"),
                info["version"].as_str().unwrap_or("?"),
                file.port
            );
            if info["needs_setup"] == true {
                println!("          no accounts yet: run `kaizen-server user add --email ...`");
            }
        }
        None => println!("Server:   not reachable on port {}", file.port),
    }
    let addrs = net::lan_addresses();
    if addrs.is_empty() {
        println!("Network:  no LAN address found");
    }
    for ip in addrs {
        println!(
            "Address:  {}",
            net::server_url(ip, file.port, tls.is_some())
        );
    }
    match &tls {
        Some(t) if t.self_signed => println!(
            "TLS:      self-signed, SHA-256 {}",
            tls::display_fingerprint(&t.fingerprint)
        ),
        Some(_) => println!("TLS:      certificate from config.toml"),
        None => println!("TLS:      off (set `tls = true` in config.toml to turn on)"),
    }
    Ok(())
}

async fn pair(data_dir: &Path, email: Option<String>) -> Result<()> {
    let file = FileConfig::load(data_dir)?;
    let store = open_store(data_dir).await?;
    let err = |e: kaizen_store::Error| e.to_string();
    let user = match email {
        Some(e) => store
            .user_by_email(&e)
            .await
            .map_err(err)?
            .ok_or_else(|| format!("no account {e}"))?,
        None => {
            let users = store.list_users().await.map_err(err)?;
            match users.len() {
                0 => {
                    return Err(
                        "no accounts yet: run `kaizen-server user add --email ...` first".into(),
                    );
                }
                1 => users.into_iter().next().ok_or("no accounts")?,
                _ => return Err("several accounts: pass --email".into()),
            }
        }
    };
    let code = kaizen_api::issue_pair_code(&store, user.id)
        .await
        .map_err(|e| e.to_string())?;
    store.close().await;

    let tls = tls::load(data_dir, &file)?;
    let https = tls.is_some();
    let pin = tls
        .as_ref()
        .filter(|t| t.self_signed)
        .map(|t| t.fingerprint.as_str());
    let addrs = net::lan_addresses();
    let url = addrs.first().map_or_else(
        || {
            format!(
                "{}://localhost:{}",
                if https { "https" } else { "http" },
                file.port
            )
        },
        |ip| net::server_url(*ip, file.port, https),
    );
    let link = net::pair_link(&url, &code.code, &file.server_name, pin);
    if let Some(qr) = net::qr_for_terminal(&link) {
        println!("{qr}");
    }
    println!("Scan with the Kaizen app, or enter by hand:");
    println!("  Server: {url}");
    for ip in addrs.iter().skip(1) {
        println!("          {}", net::server_url(*ip, file.port, https));
    }
    println!("  Code:   {}", code.code);
    if let Some(fp) = pin {
        println!("  Certificate SHA-256: {}", tls::display_fingerprint(fp));
    }
    println!("Signs in as {}. Valid for 10 minutes, once.", user.email);
    println!("On a computer:  kaizen pair '{link}'");
    Ok(())
}

async fn backup(data_dir: &Path, out: Option<PathBuf>) -> Result<()> {
    let store = open_store(data_dir).await?;
    let out = match out {
        Some(p) => p,
        None => {
            let dir = data_dir.join("backups");
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            dir.join(format!("kaizen-{}.db", Utc::now().format("%Y%m%d-%H%M%S")))
        }
    };
    if out.exists() {
        return Err(format!("{} already exists", out.display()));
    }
    store.backup_to(&out).await.map_err(|e| e.to_string())?;
    store.close().await;
    println!("{}", out.display());
    Ok(())
}

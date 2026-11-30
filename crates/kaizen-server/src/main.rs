//! `kaizen-server`: the self-hosted Kaizen backend.

mod config;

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
    /// Write a consistent copy of the database. Safe while the server runs.
    Backup {
        /// Output file (default: <data-dir>/backups/kaizen-<time>.db).
        #[arg(long)]
        out: Option<PathBuf>,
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
    let cli = Cli::parse();
    let data_dir = cli.data_dir.unwrap_or_else(config::default_data_dir);
    let result = match cli.command {
        Command::Serve(args) => serve(&data_dir, args).await,
        Command::User(cmd) => user(&data_dir, cmd).await,
        Command::Invite { days } => invite(&data_dir, days).await,
        Command::Backup { out } => backup(&data_dir, out).await,
    };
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
    tokio::spawn(housekeeping(store.clone()));

    let state = AppState::new(store.clone(), api);
    let app = kaizen_api::router(state.clone()).merge(kaizen_mcp::router(state));
    let addr: SocketAddr = format!("{bind}:{port}")
        .parse()
        .map_err(|e| format!("bad address {bind}:{port}: {e}"))?;
    let listener = TcpListener::bind(addr)
        .await
        .map_err(|e| format!("listen on {addr}: {e}"))?;
    tracing::info!(%addr, data_dir = %data_dir.display(), "kaizen-server {} listening", env!("CARGO_PKG_VERSION"));
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await
        .map_err(|e| e.to_string())?;
    store.close().await;
    tracing::info!("stopped");
    Ok(())
}

/// Daily cleanup of old idempotency results.
async fn housekeeping(store: Store) {
    let mut tick = tokio::time::interval(Duration::from_secs(24 * 60 * 60));
    loop {
        tick.tick().await;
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

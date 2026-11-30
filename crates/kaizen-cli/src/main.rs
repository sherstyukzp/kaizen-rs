//! `kaizen`: Kaizen from the terminal.

mod config;
mod render;

use std::process::ExitCode;
use std::time::Duration;

use chrono::{Days, Local, NaiveDate};
use clap::{Parser, Subcommand};
use kaizen_client::{Client, Error};
use serde_json::{Value, json};

use crate::config::CliConfig;

#[derive(Parser)]
#[command(
    name = "kaizen",
    version,
    about = "Kaizen from the terminal: tasks, habits, goals and notes"
)]
struct Cli {
    /// Print raw JSON (for scripts).
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Find Kaizen servers on the local network.
    Discover,
    /// Sign in with email and password. Without SERVER, looks on the LAN.
    Login {
        server: Option<String>,
        #[arg(long)]
        email: Option<String>,
        /// SHA-256 of the server's self-signed certificate (`kaizen-server status`).
        #[arg(long)]
        fingerprint: Option<String>,
    },
    /// Sign in with a pairing code from `kaizen-server pair`, or the whole
    /// `kaizen://pair?...` link.
    Pair {
        /// Server address, or the pairing link.
        server_or_link: String,
        code: Option<String>,
        /// SHA-256 of the server's self-signed certificate (`kaizen-server status`).
        #[arg(long)]
        fingerprint: Option<String>,
    },
    /// Create an account (the first one on a server becomes the admin).
    Register {
        server: String,
        #[arg(long)]
        email: String,
        #[arg(long)]
        invite: Option<String>,
        /// SHA-256 of the server's self-signed certificate (`kaizen-server status`).
        #[arg(long)]
        fingerprint: Option<String>,
    },
    /// Sign out on the server and forget the token here.
    Logout,
    /// Who am I signed in as, and where.
    Whoami,
    /// Today: overdue and today's tasks, habits due, active goals.
    Today {
        #[arg(long)]
        date: Option<String>,
    },
    /// List tasks: inbox, upcoming, open (default) or completed.
    Tasks {
        #[arg(default_value = "open")]
        list: String,
    },
    /// Add a task.
    Add {
        title: Vec<String>,
        /// Due date: YYYY-MM-DD, today, tomorrow.
        #[arg(long)]
        due: Option<String>,
        /// Day to do it: YYYY-MM-DD, today, tomorrow.
        #[arg(long = "on")]
        scheduled: Option<String>,
        /// none, low, medium, high.
        #[arg(long, short)]
        priority: Option<String>,
        #[arg(long)]
        notes: Option<String>,
    },
    /// Complete a task, found by id or by words of its title.
    Done { query: Vec<String> },
    /// Mark a completed task as not done.
    Undo { query: Vec<String> },
    /// Habits with today's status and streaks.
    Habits {
        #[arg(long)]
        date: Option<String>,
    },
    /// Log a habit, found by id or name.
    Log {
        habit: Vec<String>,
        /// Amount, for habits with a target.
        #[arg(long, short)]
        value: Option<f64>,
        /// Mark as skipped instead of done.
        #[arg(long)]
        skip: bool,
        #[arg(long)]
        date: Option<String>,
    },
    /// Goals with progress.
    Goals,
    /// Create a note. Use `-` as content to read it from stdin.
    Note {
        title: String,
        #[arg(long, short)]
        content: Option<String>,
    },
    /// Write all your data as JSON (to stdout or --out).
    Export {
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
    /// Run an MCP server on stdin/stdout that forwards to the Kaizen
    /// server, for AI apps that only speak stdio MCP.
    Mcp,
}

type Result<T, E = String> = std::result::Result<T, E>;

fn api_err(e: Error) -> String {
    if e.is_unauthorized() {
        "not signed in (or the token was revoked): run `kaizen login`".into()
    } else {
        e.to_string()
    }
}

fn device_name() -> String {
    let host = std::env::var("HOSTNAME")
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "computer".into());
    format!("kaizen CLI on {host}")
}

fn parse_day(s: &str) -> Result<NaiveDate> {
    let today = Local::now().date_naive();
    match s.trim().to_lowercase().as_str() {
        "today" => Ok(today),
        "tomorrow" => Ok(today.checked_add_days(Days::new(1)).unwrap_or(today)),
        "yesterday" => Ok(today.checked_sub_days(Days::new(1)).unwrap_or(today)),
        other => NaiveDate::parse_from_str(other, "%Y-%m-%d")
            .map_err(|_| format!("dates are YYYY-MM-DD, today or tomorrow (got {s:?})")),
    }
}

fn client(cfg: &CliConfig) -> Result<Client> {
    let server = cfg
        .server
        .as_deref()
        .ok_or("not signed in: run `kaizen login`")?;
    let token = cfg
        .token
        .as_deref()
        .ok_or("not signed in: run `kaizen login`")?;
    connect(server, cfg.fingerprint.as_deref()).map(|c| c.with_token(token))
}

fn connect(server: &str, fingerprint: Option<&str>) -> Result<Client> {
    match fingerprint {
        Some(fp) => Client::pinned(server, fp),
        None => Client::new(server),
    }
    .map_err(api_err)
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn prompt(label: &str) -> Result<String> {
    use std::io::Write;
    print!("{label}");
    std::io::stdout().flush().map_err(|e| e.to_string())?;
    let mut s = String::new();
    std::io::stdin()
        .read_line(&mut s)
        .map_err(|e| e.to_string())?;
    Ok(s.trim().to_owned())
}

async fn pick_server(server: Option<String>) -> Result<String> {
    if let Some(s) = server {
        return Ok(s);
    }
    eprintln!("Looking for Kaizen servers on the network...");
    let found = tokio::task::spawn_blocking(|| kaizen_client::discover(Duration::from_secs(3)))
        .await
        .map_err(|e| e.to_string())?;
    match found.as_slice() {
        [] => Err("no server found; pass its address, e.g. `kaizen login 192.168.1.5`".into()),
        [one] => {
            eprintln!("Found {} at {}", one.name, one.url);
            Ok(one.url.clone())
        }
        many => {
            for (i, f) in many.iter().enumerate() {
                eprintln!("  {}. {} ({})", i + 1, f.name, f.url);
            }
            let n: usize = prompt("Which one? ")?
                .parse()
                .map_err(|_| "pick a number".to_owned())?;
            many.get(n.wrapping_sub(1))
                .map(|f| f.url.clone())
                .ok_or_else(|| "no such server".into())
        }
    }
}

async fn save_session(
    client: &Client,
    session: kaizen_client::Session,
    fingerprint: Option<String>,
    json_out: bool,
) -> Result<()> {
    let info = client.info().await.map_err(api_err)?;
    let cfg = CliConfig {
        server: Some(client.base_url().to_owned()),
        token: Some(session.token),
        email: session.user["email"].as_str().map(str::to_owned),
        server_name: info["name"].as_str().map(str::to_owned),
        fingerprint,
    };
    cfg.save()?;
    if json_out {
        println!("{}", json!({"server": cfg.server, "email": cfg.email}));
    } else {
        println!(
            "Signed in to {} as {}",
            cfg.server_name.as_deref().unwrap_or("Kaizen"),
            cfg.email.as_deref().unwrap_or("?")
        );
    }
    Ok(())
}

struct PairLink {
    server: String,
    code: String,
    fingerprint: Option<String>,
}

/// Parses `kaizen://pair?server=...&code=...[&fp=...]`.
fn parse_pair_link(link: &str) -> Option<PairLink> {
    let query = link.strip_prefix("kaizen://pair?")?;
    let mut server = None;
    let mut code = None;
    let mut fingerprint = None;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        let v = percent_decode(v);
        match k {
            "server" => server = Some(v),
            "code" => code = Some(v),
            "fp" => fingerprint = Some(v),
            _ => {}
        }
    }
    Some(PairLink {
        server: server?,
        code: code?,
        fingerprint,
    })
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) =
                u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or(""), 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Finds one record among `items` by id (or its end) or by title words.
fn find_one<'a>(items: &'a [Value], query: &str, field: &str) -> Result<&'a Value> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Err("say which one: an id or words from the title".into());
    }
    let by_id: Vec<&Value> = items
        .iter()
        .filter(|v| {
            let id = v["id"].as_str().unwrap_or("").to_lowercase();
            id == q || (q.len() >= 4 && (id.ends_with(&q) || id.starts_with(&q)))
        })
        .collect();
    let matches = if by_id.is_empty() {
        items
            .iter()
            .filter(|v| v[field].as_str().unwrap_or("").to_lowercase().contains(&q))
            .collect()
    } else {
        by_id
    };
    match matches.as_slice() {
        [one] => Ok(one),
        [] => Err(format!("nothing matches {query:?}")),
        many => {
            let names: Vec<String> = many
                .iter()
                .take(5)
                .map(|v| {
                    format!(
                        "  {}  {}",
                        render::short_id(v),
                        v[field].as_str().unwrap_or("")
                    )
                })
                .collect();
            Err(format!(
                "{} items match {query:?}; be more specific:\n{}",
                many.len(),
                names.join("\n")
            ))
        }
    }
}

async fn run(cli: Cli) -> Result<()> {
    let cfg = CliConfig::load();
    let json_out = cli.json;
    let print = |v: &Value, human: &dyn Fn(&Value)| {
        if json_out {
            println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        } else {
            human(v);
        }
    };
    match cli.command {
        Command::Discover => {
            let found =
                tokio::task::spawn_blocking(|| kaizen_client::discover(Duration::from_secs(3)))
                    .await
                    .map_err(|e| e.to_string())?;
            let v: Vec<Value> = found
                .iter()
                .map(|f| json!({"name": f.name, "url": f.url, "id": f.server_id, "version": f.version}))
                .collect();
            print(&json!(v), &|_| {
                if found.is_empty() {
                    println!("No Kaizen servers found on this network.");
                }
                for f in &found {
                    println!(
                        "{}  {}  {}",
                        f.name,
                        f.url,
                        f.version.as_deref().unwrap_or("")
                    );
                }
            });
        }
        Command::Login {
            server,
            email,
            fingerprint,
        } => {
            let fingerprint = fingerprint.or(cfg.fingerprint.clone());
            let server = pick_server(server.or(cfg.server.clone())).await?;
            let client = connect(&server, fingerprint.as_deref())?;
            client.info().await.map_err(api_err)?;
            let email = match email {
                Some(e) => e,
                None => prompt("Email: ")?,
            };
            let password = rpassword::prompt_password("Password: ").map_err(|e| e.to_string())?;
            let session = client
                .login(&email, &password, &device_name())
                .await
                .map_err(api_err)?;
            save_session(&client, session, fingerprint, json_out).await?;
        }
        Command::Pair {
            server_or_link,
            code,
            fingerprint,
        } => {
            let link = match (parse_pair_link(&server_or_link), code) {
                (Some(link), _) => link,
                (None, Some(code)) => PairLink {
                    server: server_or_link,
                    code,
                    fingerprint: None,
                },
                (None, None) => {
                    return Err("give the server and the code, or the kaizen://pair link".into());
                }
            };
            let (server, code) = (link.server, link.code);
            let fingerprint = fingerprint.or(link.fingerprint);
            let client = connect(&server, fingerprint.as_deref())?;
            let session = client
                .pair(&code, &device_name())
                .await
                .map_err(|e| match e {
                    Error::Api { status: 401, .. } => {
                        "the code is wrong, used or expired: run `kaizen-server pair` again".into()
                    }
                    other => api_err(other),
                })?;
            save_session(&client, session, fingerprint, json_out).await?;
        }
        Command::Register {
            server,
            email,
            invite,
            fingerprint,
        } => {
            let client = connect(&server, fingerprint.as_deref())?;
            let password = rpassword::prompt_password("Choose a password (8+ characters): ")
                .map_err(|e| e.to_string())?;
            let session = client
                .register(&email, &password, invite.as_deref(), &device_name())
                .await
                .map_err(api_err)?;
            save_session(&client, session, fingerprint, json_out).await?;
        }
        Command::Logout => {
            if let Ok(c) = client(&cfg) {
                let _ = c.post("/v1/auth/logout", json!({})).await;
            }
            CliConfig::clear()?;
            if !json_out {
                println!("Signed out.");
            }
        }
        Command::Whoami => {
            let me = client(&cfg)?.get("/v1/me").await.map_err(api_err)?;
            print(&me, &|me| {
                println!(
                    "{} on {} ({})",
                    me["email"].as_str().unwrap_or("?"),
                    cfg.server_name.as_deref().unwrap_or("Kaizen"),
                    cfg.server.as_deref().unwrap_or("?")
                );
            });
        }
        Command::Today { date } => {
            let path = match date {
                Some(d) => format!("/v1/views/today?date={}", parse_day(&d)?),
                None => "/v1/views/today".into(),
            };
            let v = client(&cfg)?.get(&path).await.map_err(api_err)?;
            print(&v, &render::today);
        }
        Command::Tasks { list } => {
            let c = client(&cfg)?;
            let v = match list.as_str() {
                "inbox" => c.get("/v1/views/inbox").await,
                "upcoming" => c.get("/v1/views/upcoming").await,
                "open" | "all" | "completed" => c.get("/v1/tasks").await,
                other => {
                    return Err(format!(
                        "unknown list {other:?}: inbox, upcoming, open, completed"
                    ));
                }
            }
            .map_err(api_err)?;
            let v = match list.as_str() {
                "open" | "all" => json!(
                    v.as_array()
                        .into_iter()
                        .flatten()
                        .filter(|t| t["completed_at"].is_null())
                        .collect::<Vec<_>>()
                ),
                "completed" => json!(
                    v.as_array()
                        .into_iter()
                        .flatten()
                        .filter(|t| !t["completed_at"].is_null())
                        .collect::<Vec<_>>()
                ),
                _ => v,
            };
            print(&v, &|v| {
                render::tasks(v.as_array().map_or(&[][..], Vec::as_slice))
            });
        }
        Command::Add {
            title,
            due,
            scheduled,
            priority,
            notes,
        } => {
            let title = title.join(" ");
            let mut body = json!({ "title": title });
            if let Some(d) = due {
                body["due_date"] = json!(parse_day(&d)?);
            }
            if let Some(d) = scheduled {
                body["scheduled_date"] = json!(parse_day(&d)?);
            }
            if let Some(p) = priority {
                body["priority"] = json!(p);
            }
            if let Some(n) = notes {
                body["notes"] = json!(n);
            }
            let t = client(&cfg)?
                .post("/v1/tasks", body)
                .await
                .map_err(api_err)?;
            print(&t, &|t| {
                println!(
                    "Added {}  {}",
                    render::short_id(t),
                    t["title"].as_str().unwrap_or("")
                )
            });
        }
        Command::Done { query } => complete(&cfg, &query.join(" "), true, json_out).await?,
        Command::Undo { query } => complete(&cfg, &query.join(" "), false, json_out).await?,
        Command::Habits { date } => {
            let path = match date {
                Some(d) => format!("/v1/views/habits?date={}", parse_day(&d)?),
                None => "/v1/views/habits".into(),
            };
            let v = client(&cfg)?.get(&path).await.map_err(api_err)?;
            print(&v, &|v| {
                render::habits(v.as_array().map_or(&[][..], Vec::as_slice))
            });
        }
        Command::Log {
            habit,
            value,
            skip,
            date,
        } => {
            let c = client(&cfg)?;
            let habits = c.get("/v1/habits").await.map_err(api_err)?;
            let list = habits.as_array().cloned().unwrap_or_default();
            let h = find_one(&list, &habit.join(" "), "title")?;
            let day = match date {
                Some(d) => parse_day(&d)?,
                None => Local::now().date_naive(),
            };
            c.post(
                "/v1/habit-entries",
                json!({
                    "habit_id": h["id"], "date": day,
                    "status": if skip { "skipped" } else { "completed" },
                    "value": value.unwrap_or(1.0),
                }),
            )
            .await
            .map_err(api_err)?;
            let statuses = c
                .get(&format!("/v1/views/habits?date={day}"))
                .await
                .map_err(api_err)?;
            let status = statuses
                .as_array()
                .into_iter()
                .flatten()
                .find(|s| s["id"] == h["id"])
                .cloned()
                .unwrap_or(Value::Null);
            print(&status, &|s| {
                println!(
                    "{} {}  streak {}",
                    if s["completed"] == true {
                        "✓"
                    } else if skip {
                        "–"
                    } else {
                        "·"
                    },
                    s["title"].as_str().unwrap_or(""),
                    s["streak"]
                );
            });
        }
        Command::Goals => {
            let v = client(&cfg)?
                .get("/v1/views/goals?status=active")
                .await
                .map_err(api_err)?;
            print(&v, &|v| {
                render::goals(v.as_array().map_or(&[][..], Vec::as_slice))
            });
        }
        Command::Note { title, content } => {
            let content = match content.as_deref() {
                Some("-") => {
                    let mut s = String::new();
                    std::io::Read::read_to_string(&mut std::io::stdin(), &mut s)
                        .map_err(|e| e.to_string())?;
                    s
                }
                Some(c) => c.to_owned(),
                None => String::new(),
            };
            let n = client(&cfg)?
                .post("/v1/notes", json!({"title": title, "content": content}))
                .await
                .map_err(api_err)?;
            print(&n, &|n| {
                println!(
                    "Saved note {}  {}",
                    render::short_id(n),
                    n["title"].as_str().unwrap_or("")
                )
            });
        }
        Command::Export { out } => {
            let c = client(&cfg)?;
            let mut since = 0u64;
            let mut records = Vec::new();
            loop {
                let page = c
                    .get(&format!("/v1/sync/pull?since={since}&limit=2000"))
                    .await
                    .map_err(api_err)?;
                records.extend(
                    page["records"]
                        .as_array()
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|r| r["deleted"] != true),
                );
                since = page["next_since"].as_u64().unwrap_or(since);
                if page["has_more"] != true {
                    break;
                }
            }
            let doc = json!({ "format": "kaizen-export-1", "exported_at": chrono::Utc::now(), "records": records });
            let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
            match out {
                Some(p) => {
                    std::fs::write(&p, text).map_err(|e| format!("{}: {e}", p.display()))?;
                    eprintln!("Wrote {} records to {}", records.len(), p.display());
                }
                None => println!("{text}"),
            }
        }
        Command::Mcp => mcp_bridge(&cfg).await?,
    }
    Ok(())
}

async fn complete(cfg: &CliConfig, query: &str, done: bool, json_out: bool) -> Result<()> {
    let c = client(cfg)?;
    let tasks = c.get("/v1/tasks").await.map_err(api_err)?;
    let candidates: Vec<Value> = tasks
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| t["completed_at"].is_null() == done)
        .cloned()
        .collect();
    let t = find_one(&candidates, query, "title")?;
    let id = t["id"].as_str().unwrap_or_default();
    let completed_at = if done {
        json!(chrono::Utc::now())
    } else {
        Value::Null
    };
    let updated = c
        .patch(
            &format!("/v1/tasks/{id}"),
            json!({"completed_at": completed_at, "version": t["version"]}),
        )
        .await
        .map_err(api_err)?;
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&updated).unwrap_or_default()
        );
    } else {
        println!(
            "{} {}",
            if done { "✓" } else { "○" },
            updated["title"].as_str().unwrap_or("")
        );
    }
    Ok(())
}

/// Forwards newline-delimited JSON-RPC from stdin to `/mcp` and writes the
/// replies to stdout.
async fn mcp_bridge(cfg: &CliConfig) -> Result<()> {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let c = client(cfg)?;
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut stdout = tokio::io::stdout();
    let mut session: Option<String> = None;
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        if line.trim().is_empty() {
            continue;
        }
        let id = serde_json::from_str::<Value>(&line)
            .ok()
            .map(|v| v["id"].clone());
        match c.mcp_post(&line, session.as_deref()).await {
            Ok((messages, new_session)) => {
                if new_session.is_some() {
                    session = new_session;
                }
                for m in messages {
                    let mut out = m.to_string();
                    out.push('\n');
                    stdout
                        .write_all(out.as_bytes())
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
            Err(e) => {
                // Answer requests so the client does not hang.
                if let Some(id) = id.filter(|i| !i.is_null()) {
                    let err = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": api_err(e)}});
                    stdout
                        .write_all(format!("{err}\n").as_bytes())
                        .await
                        .map_err(|e| e.to_string())?;
                }
            }
        }
        stdout.flush().await.map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_links_parse() {
        let l = parse_pair_link(
            "kaizen://pair?server=http%3A%2F%2F192.168.1.10%3A8420&code=ABCD-EFGH-JKMN&name=K",
        )
        .unwrap();
        assert_eq!(l.server, "http://192.168.1.10:8420");
        assert_eq!(l.code, "ABCD-EFGH-JKMN");
        assert!(l.fingerprint.is_none());
        let l =
            parse_pair_link("kaizen://pair?server=https%3A%2F%2Fpi%3A8420&code=C&fp=ab12").unwrap();
        assert_eq!(l.fingerprint.as_deref(), Some("ab12"));
        assert!(parse_pair_link("https://example.com").is_none());
    }

    #[test]
    fn find_by_id_suffix_or_title() {
        let items = vec![
            json!({"id": "01a2-aaaa-111111", "title": "Buy milk"}),
            json!({"id": "01a2-aaaa-222222", "title": "Buy bread"}),
        ];
        assert_eq!(
            find_one(&items, "222222", "title").unwrap()["title"],
            "Buy bread"
        );
        assert_eq!(
            find_one(&items, "milk", "title").unwrap()["title"],
            "Buy milk"
        );
        assert!(
            find_one(&items, "buy", "title")
                .unwrap_err()
                .contains("2 items")
        );
        assert!(find_one(&items, "cheese", "title").is_err());
    }
}

//! Kaizen desktop: Today, inbox, upcoming, habits and goals from a Kaizen
//! server. Signs in with a pairing code (or email and password) and shares
//! the saved session with the `kaizen` CLI.
//!
//! Network calls run on a small Tokio runtime; results come back to the UI
//! thread through `slint::invoke_from_event_loop`.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::NaiveDate;
use kaizen_client::session::SavedSession;
use kaizen_client::{Client, Error, parse_pair_link};
use serde_json::{Value, json};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel, Weak};

slint::include_modules!();

const REFRESH_EVERY: Duration = Duration::from_secs(60);

#[derive(Default)]
struct State {
    client: Option<Client>,
    /// The server's "today" for the signed-in user (their time zone).
    today: Option<NaiveDate>,
}

type Shared = Arc<Mutex<State>>;

fn message(e: &Error) -> String {
    match e {
        Error::Api { status: 401, .. } => "Signed out on the server. Sign in again.".into(),
        Error::Api { message, .. } => message.clone(),
        Error::Network(m) => format!("Cannot reach the server: {m}"),
        Error::Decode(m) => format!("Unexpected answer from the server: {m}"),
    }
}

fn device_name() -> String {
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .map(|h| h.trim().to_owned())
        .filter(|h| !h.is_empty());
    match host {
        Some(h) => format!("Kaizen desktop on {h}"),
        None => "Kaizen desktop".into(),
    }
}

fn priority(v: &Value) -> i32 {
    match v["priority"].as_str() {
        Some("high") => 3,
        Some("medium") => 2,
        Some("low") => 1,
        _ => 0,
    }
}

fn task_row(t: &Value, today: Option<NaiveDate>) -> TaskRow {
    let due = t["due_date"]
        .as_str()
        .and_then(|d| d.parse::<NaiveDate>().ok());
    let scheduled = t["scheduled_date"]
        .as_str()
        .and_then(|d| d.parse::<NaiveDate>().ok());
    let overdue = matches!((due, today), (Some(d), Some(t)) if d < t);
    let detail = match (due, scheduled) {
        (Some(d), _) => format!("Due {}", d.format("%a %-d %b")),
        (None, Some(s)) => s.format("%a %-d %b").to_string(),
        _ => String::new(),
    };
    TaskRow {
        id: t["id"].as_str().unwrap_or_default().into(),
        title: t["title"].as_str().unwrap_or_default().into(),
        detail: detail.into(),
        done: !t["completed_at"].is_null(),
        overdue,
        priority: priority(t),
    }
}

fn habit_row(h: &Value) -> HabitRow {
    HabitRow {
        id: h["id"].as_str().unwrap_or_default().into(),
        title: h["title"].as_str().unwrap_or_default().into(),
        done: h["completed"] == true,
        streak: h["streak"]
            .as_i64()
            .unwrap_or(0)
            .try_into()
            .unwrap_or(i32::MAX),
        scheduled: h["scheduled"] != false,
    }
}

fn goal_row(g: &Value) -> GoalRow {
    let progress = g["progress"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0);
    let detail = match g["days_remaining"].as_i64() {
        Some(d) if d >= 0 => format!("{d} days left"),
        Some(_) => "Past the target date".into(),
        None => String::new(),
    };
    GoalRow {
        title: g["title"].as_str().unwrap_or_default().into(),
        progress: progress as f32,
        detail: detail.into(),
    }
}

fn rows(v: &Value, f: impl Fn(&Value) -> TaskRow) -> Vec<TaskRow> {
    v.as_array()
        .map(|a| a.iter().map(f).collect())
        .unwrap_or_default()
}

/// Everything the window shows, fetched off the UI thread.
struct Snapshot {
    today: NaiveDate,
    overdue: Vec<TaskRow>,
    today_tasks: Vec<TaskRow>,
    inbox: Vec<TaskRow>,
    upcoming: Vec<TaskRow>,
    habits: Vec<HabitRow>,
    goals: Vec<GoalRow>,
}

async fn fetch(client: &Client) -> Result<Snapshot, Error> {
    let (view, inbox, upcoming) = tokio::try_join!(
        client.get("/v1/views/today"),
        client.get("/v1/views/inbox"),
        client.get("/v1/views/upcoming"),
    )?;
    let today = view["date"]
        .as_str()
        .and_then(|d| d.parse().ok())
        .unwrap_or_else(|| chrono::Local::now().date_naive());
    let t = Some(today);
    Ok(Snapshot {
        today,
        overdue: rows(&view["overdue"], |v| task_row(v, t)),
        today_tasks: rows(&view["tasks"], |v| task_row(v, t)),
        inbox: rows(&inbox, |v| task_row(v, t)),
        upcoming: rows(&upcoming, |v| task_row(v, t)),
        habits: view["habits"]
            .as_array()
            .map(|a| a.iter().map(habit_row).collect())
            .unwrap_or_default(),
        goals: view["goals"]
            .as_array()
            .map(|a| a.iter().map(goal_row).collect())
            .unwrap_or_default(),
    })
}

fn model<T: Clone + 'static>(v: Vec<T>) -> ModelRc<T> {
    ModelRc::from(Rc::new(VecModel::from(v)))
}

fn show(app: &AppWindow, s: Snapshot) {
    app.set_date_title(s.today.format("%A, %-d %B").to_string().into());
    app.set_overdue(model(s.overdue));
    app.set_today(model(s.today_tasks));
    app.set_inbox(model(s.inbox));
    app.set_upcoming(model(s.upcoming));
    app.set_habits(model(s.habits));
    app.set_goals(model(s.goals));
    app.set_status(format!("Updated {}", chrono::Local::now().format("%H:%M")).into());
}

/// Runs `work` on the runtime, then `done` with its result on the UI thread.
fn run<T, F, D>(rt: &tokio::runtime::Handle, ui: &Weak<AppWindow>, work: F, done: D)
where
    T: Send + 'static,
    F: std::future::Future<Output = T> + Send + 'static,
    D: FnOnce(&AppWindow, T) + Send + 'static,
{
    let ui = ui.clone();
    rt.spawn(async move {
        let result = work.await;
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(app) = ui.upgrade() {
                done(&app, result);
            }
        });
    });
}

fn refresh(rt: &tokio::runtime::Handle, ui: &Weak<AppWindow>, state: &Shared) {
    let Some(client) = state.lock().unwrap().client.clone() else {
        return;
    };
    if let Some(app) = ui.upgrade() {
        app.set_busy(true);
    }
    let state = state.clone();
    run(
        rt,
        ui,
        async move { fetch(&client).await },
        move |app, r| {
            app.set_busy(false);
            match r {
                Ok(s) => {
                    state.lock().unwrap().today = Some(s.today);
                    app.set_error(SharedString::new());
                    show(app, s);
                }
                Err(Error::Api { status: 401, .. }) => sign_out(app, &state),
                Err(e) => app.set_error(message(&e).into()),
            }
        },
    );
}

fn sign_out(app: &AppWindow, state: &Shared) {
    state.lock().unwrap().client = None;
    let _ = SavedSession::clear();
    app.set_signed_in(false);
    app.set_account(SharedString::new());
}

fn signed_in(
    app: &AppWindow,
    rt: &tokio::runtime::Handle,
    state: &Shared,
    client: Client,
    session: &SavedSession,
) {
    app.set_account(
        format!(
            "{} · {}",
            session.email.as_deref().unwrap_or(""),
            session.server_name.as_deref().unwrap_or("Kaizen")
        )
        .into(),
    );
    app.set_error(SharedString::new());
    app.set_signed_in(true);
    state.lock().unwrap().client = Some(client);
    refresh(rt, &app.as_weak(), state);
}

/// Signs in with `sign_in`, saves the session and switches to the main view.
fn connect<F, Fut>(
    app: &AppWindow,
    rt: &tokio::runtime::Handle,
    state: &Shared,
    server: String,
    fingerprint: Option<String>,
    sign_in: F,
) where
    F: FnOnce(Client) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<kaizen_client::Session, Error>> + Send,
{
    app.set_busy(true);
    app.set_error(SharedString::new());
    let fp = fingerprint.clone();
    let work = async move {
        let client = match fp.as_deref() {
            Some(fp) => Client::pinned(&server, fp)?,
            None => Client::new(&server)?,
        };
        let info = client.info().await?;
        let session = sign_in(client.clone()).await?;
        Ok::<_, Error>((client, session, info))
    };
    let (rt2, state2) = (rt.clone(), state.clone());
    run(rt, &app.as_weak(), work, move |app, r| {
        app.set_busy(false);
        match r {
            Ok((client, session, info)) => {
                let saved = SavedSession {
                    server: Some(client.base_url().to_owned()),
                    token: Some(session.token.clone()),
                    email: session.user["email"].as_str().map(str::to_owned),
                    server_name: info["name"].as_str().map(str::to_owned),
                    fingerprint,
                };
                if let Err(e) = saved.save() {
                    app.set_error(format!("Signed in, but could not save the session: {e}").into());
                }
                let client = client.with_token(session.token);
                signed_in(app, &rt2, &state2, client, &saved);
            }
            Err(e) => app.set_error(
                match e {
                    Error::Api { status: 401, .. } => {
                        "Wrong credentials, or the code is used or expired.".into()
                    }
                    other => message(&other),
                }
                .into(),
            ),
        }
    });
}

fn main() -> Result<(), slint::PlatformError> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("start the network runtime");
    let rt = runtime.handle().clone();
    let state: Shared = Arc::default();
    let app = AppWindow::new()?;

    let saved = SavedSession::load();
    app.set_server(saved.server.clone().unwrap_or_default().into());
    if let Some(Ok(client)) = saved.client() {
        signed_in(&app, &rt, &state, client, &saved);
    }

    app.on_pair({
        let (ui, rt, state) = (app.as_weak(), rt.clone(), state.clone());
        move |server, code| {
            let Some(app) = ui.upgrade() else { return };
            let (server, code, fp) = match parse_pair_link(server.trim()) {
                Some(link) => (link.server, link.code, link.fingerprint),
                None => (server.trim().to_owned(), code.trim().to_owned(), None),
            };
            if server.is_empty() || code.is_empty() {
                app.set_error("Enter the server address and the pairing code.".into());
                return;
            }
            let name = device_name();
            connect(&app, &rt, &state, server, fp, move |c| async move {
                c.pair(&code, &name).await
            });
        }
    });

    app.on_login({
        let (ui, rt, state) = (app.as_weak(), rt.clone(), state.clone());
        move |server, email, password| {
            let Some(app) = ui.upgrade() else { return };
            let (server, email, password) = (
                server.trim().to_owned(),
                email.trim().to_owned(),
                password.to_string(),
            );
            if server.is_empty() || email.is_empty() || password.is_empty() {
                app.set_error("Enter the server address, email and password.".into());
                return;
            }
            let name = device_name();
            connect(&app, &rt, &state, server, None, move |c| async move {
                c.login(&email, &password, &name).await
            });
        }
    });

    app.on_sign_out({
        let (ui, rt, state) = (app.as_weak(), rt.clone(), state.clone());
        move || {
            let Some(app) = ui.upgrade() else { return };
            if let Some(c) = state.lock().unwrap().client.clone() {
                rt.spawn(async move {
                    let _ = c.post("/v1/auth/logout", json!({})).await;
                });
            }
            sign_out(&app, &state);
        }
    });

    app.on_refresh({
        let (ui, rt, state) = (app.as_weak(), rt.clone(), state.clone());
        move || refresh(&rt, &ui, &state)
    });

    app.on_add_task({
        let (ui, rt, state) = (app.as_weak(), rt.clone(), state.clone());
        move |title| {
            let title = title.trim().to_owned();
            let Some(client) = state.lock().unwrap().client.clone() else {
                return;
            };
            if title.is_empty() {
                return;
            }
            let (rt2, state2) = (rt.clone(), state.clone());
            run(
                &rt,
                &ui,
                async move { client.post("/v1/tasks", json!({ "title": title })).await },
                move |app, r| match r {
                    Ok(_) => refresh(&rt2, &app.as_weak(), &state2),
                    Err(e) => app.set_error(message(&e).into()),
                },
            );
        }
    });

    app.on_toggle_task({
        let (ui, rt, state) = (app.as_weak(), rt.clone(), state.clone());
        move |id, done| {
            let Some(client) = state.lock().unwrap().client.clone() else {
                return;
            };
            let completed_at = if done {
                json!(chrono::Utc::now())
            } else {
                Value::Null
            };
            let (rt2, state2) = (rt.clone(), state.clone());
            run(
                &rt,
                &ui,
                async move {
                    client
                        .patch(
                            &format!("/v1/tasks/{id}"),
                            json!({ "completed_at": completed_at }),
                        )
                        .await
                },
                move |app, r| match r {
                    Ok(_) => refresh(&rt2, &app.as_weak(), &state2),
                    Err(e) => app.set_error(message(&e).into()),
                },
            );
        }
    });

    app.on_toggle_habit({
        let (ui, rt, state) = (app.as_weak(), rt.clone(), state.clone());
        move |id, done| {
            let (client, today) = {
                let s = state.lock().unwrap();
                (s.client.clone(), s.today)
            };
            let Some(client) = client else { return };
            let day = today.unwrap_or_else(|| chrono::Local::now().date_naive());
            let id = id.to_string();
            let (rt2, state2) = (rt.clone(), state.clone());
            run(
                &rt,
                &ui,
                async move {
                    if done {
                        client
                            .post(
                                "/v1/habit-entries",
                                json!({"habit_id": id, "date": day, "status": "completed", "value": 1.0}),
                            )
                            .await?;
                    } else {
                        let entries = client.get("/v1/habit-entries").await?;
                        let day = day.to_string();
                        for e in entries.as_array().into_iter().flatten() {
                            if e["habit_id"] == id.as_str() && e["date"] == day.as_str() {
                                let eid = e["id"].as_str().unwrap_or_default();
                                client.delete(&format!("/v1/habit-entries/{eid}")).await?;
                            }
                        }
                    }
                    Ok::<_, Error>(())
                },
                move |app, r| match r {
                    Ok(()) => refresh(&rt2, &app.as_weak(), &state2),
                    Err(e) => app.set_error(message(&e).into()),
                },
            );
        }
    });

    // Picks up changes from the phone and the CLI.
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated, REFRESH_EVERY, {
        let (ui, rt, state) = (app.as_weak(), rt.clone(), state.clone());
        move || refresh(&rt, &ui, &state)
    });

    app.run()?;
    drop(runtime);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_rows() {
        let today = NaiveDate::from_ymd_opt(2026, 11, 30);
        let t = json!({"id": "a", "title": "Pay rent", "due_date": "2026-11-28", "priority": "high", "completed_at": null});
        let row = task_row(&t, today);
        assert!(row.overdue);
        assert!(!row.done);
        assert_eq!(row.priority, 3);
        assert_eq!(row.detail.as_str(), "Due Sat 28 Nov");
    }

    #[test]
    fn goal_rows_clamp_progress() {
        let g = goal_row(&json!({"title": "Run", "progress": 1.7, "days_remaining": 3}));
        assert!((g.progress - 1.0).abs() < f32::EPSILON);
        assert_eq!(g.detail.as_str(), "3 days left");
    }
}

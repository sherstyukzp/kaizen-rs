//! Kaizen tools for AI assistants over the Model Context Protocol.
//!
//! Served at `/mcp` (streamable HTTP) by `kaizen-server`. Clients
//! authenticate with the same bearer tokens as the REST API; an API key from
//! `POST /v1/me/api-keys` is the usual choice. Every write goes through the
//! same store path as the apps, so changes sync to every device.

mod params;

use std::sync::Arc;

use axum::Router;
use chrono::{Days, NaiveDate, Utc};
use kaizen_api::{AppState, Auth};
use kaizen_domain::{EntityKind, GoalStatus, HabitEntryStatus, Id, SmartList, new_id};
use kaizen_store::Store;
use kaizen_sync::{Mutation, MutationStatus, Record};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{ErrorData, RoleServer, ServerHandler, tool, tool_handler, tool_router};
use serde::Serialize;
use serde_json::{Map, Value, json};

pub use params::*;

type ToolResult = Result<CallToolResult, ErrorData>;

const INSTRUCTIONS: &str = "Kaizen is a personal planner: tasks, habits, goals, notes, \
life areas, tags and people. Start with get_daily_summary to see today. Ids are UUIDs \
returned by the list tools. Dates are YYYY-MM-DD; 'today' and 'tomorrow' also work. \
Changes sync to the user's phone and computer right away.";

/// Who is calling: the authenticated user.
#[derive(Debug, Clone, Copy)]
pub struct Caller {
    pub author: kaizen_store::Author,
    pub read_only: bool,
}

impl Caller {
    fn user(&self) -> uuid::Uuid {
        self.author.user_id
    }
}

#[derive(Clone)]
pub struct KaizenMcp {
    store: Store,
    /// For transports without HTTP auth (stdio): the user to act as.
    fixed_caller: Option<Caller>,
    tool_router: ToolRouter<Self>,
}

/// `/mcp` with bearer-token auth, ready to merge into the server's router.
pub fn router(state: AppState) -> Router {
    let store = state.store.clone();
    let service = StreamableHttpService::new(
        move || Ok(KaizenMcp::new(store.clone(), None)),
        Arc::new(LocalSessionManager::default()),
        // Self-hosted servers are reached by LAN names and IPs, so Host
        // validation is off; every request needs a bearer token anyway,
        // which DNS rebinding cannot supply.
        StreamableHttpServerConfig::default().disable_allowed_hosts(),
    );
    Router::new()
        .nest_service("/mcp", service)
        .layer(axum::middleware::from_fn_with_state(
            state,
            kaizen_api::require_auth,
        ))
}

fn ok(value: impl Serialize) -> ToolResult {
    Ok(CallToolResult::success(vec![ContentBlock::json(value)?]))
}

/// A failure the model should read and act on (not a protocol error).
fn fail(message: impl Into<String>) -> ToolResult {
    Ok(CallToolResult::error(vec![ContentBlock::text(
        message.into(),
    )]))
}

fn internal(e: impl std::fmt::Display) -> ErrorData {
    ErrorData::internal_error(e.to_string(), None)
}

/// A record as the tools return it: `{"id", "version", ...fields}`.
fn item(r: &Record) -> Value {
    let mut out = Map::new();
    out.insert("id".into(), Value::String(r.id.to_string()));
    out.insert("version".into(), r.version.into());
    if let Some(Value::Object(d)) = &r.data {
        for (k, v) in d {
            out.insert(k.clone(), v.clone());
        }
    }
    Value::Object(out)
}

fn parse_id(field: &str, s: &str) -> Result<Id, String> {
    s.trim()
        .parse()
        .map_err(|_| format!("{field} must be a UUID from a list tool, got {s:?}"))
}

fn parse_date(s: &str, today: NaiveDate) -> Result<NaiveDate, String> {
    match s.trim().to_lowercase().as_str() {
        "" | "today" => Ok(today),
        "tomorrow" => Ok(today.checked_add_days(Days::new(1)).unwrap_or(today)),
        "yesterday" => Ok(today.checked_sub_days(Days::new(1)).unwrap_or(today)),
        other => NaiveDate::parse_from_str(other, "%Y-%m-%d")
            .map_err(|_| format!("dates are YYYY-MM-DD, 'today' or 'tomorrow', got {s:?}")),
    }
}

/// Resolves `date`-like fields of a write: "today" → "2026-11-30".
fn resolve_dates(
    data: &mut Map<String, Value>,
    fields: &[&str],
    today: NaiveDate,
) -> Result<(), String> {
    for f in fields {
        if let Some(Value::String(s)) = data.get(*f) {
            let d = parse_date(s, today)?;
            data.insert((*f).to_owned(), Value::String(d.to_string()));
        }
    }
    Ok(())
}

impl KaizenMcp {
    pub fn new(store: Store, fixed_caller: Option<Caller>) -> Self {
        Self {
            store,
            fixed_caller,
            tool_router: Self::tool_router(),
        }
    }

    fn caller(&self, ctx: &RequestContext<RoleServer>) -> Result<Caller, ErrorData> {
        let from_http = ctx
            .extensions
            .get::<axum::http::request::Parts>()
            .and_then(|p| p.extensions.get::<Auth>())
            .map(|auth| Caller {
                author: auth.author(),
                read_only: auth.read_only(),
            });
        from_http
            .or(self.fixed_caller)
            .ok_or_else(|| ErrorData::invalid_request("not authenticated", None))
    }

    fn writer(
        &self,
        ctx: &RequestContext<RoleServer>,
    ) -> Result<Result<Caller, String>, ErrorData> {
        let caller = self.caller(ctx)?;
        Ok(if caller.read_only {
            Err("this API key is read-only".into())
        } else {
            Ok(caller)
        })
    }

    async fn today(&self, caller: Caller) -> Result<NaiveDate, ErrorData> {
        self.store.today(caller.user()).await.map_err(internal)
    }

    async fn apply(
        &self,
        caller: Caller,
        m: Mutation,
    ) -> Result<Result<Record, String>, ErrorData> {
        let r = self
            .store
            .apply(caller.author, &m)
            .await
            .map_err(internal)?;
        Ok(match r.status {
            MutationStatus::Applied => r.record.ok_or_else(|| "no record".to_owned()),
            MutationStatus::Conflict => {
                Err("the item changed meanwhile; read it again and retry".into())
            }
            MutationStatus::Rejected => Err(r.error.unwrap_or_else(|| "rejected".into())),
        })
    }

    async fn create(
        &self,
        ctx: &RequestContext<RoleServer>,
        kind: EntityKind,
        data: Value,
    ) -> ToolResult {
        let caller = match self.writer(ctx)? {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        match self
            .apply(caller, Mutation::upsert(kind, new_id(), 0, data))
            .await?
        {
            Ok(r) => ok(item(&r)),
            Err(e) => fail(e),
        }
    }

    /// Merges `patch` into the live record `id` of `kind`.
    async fn patch(
        &self,
        ctx: &RequestContext<RoleServer>,
        kind: EntityKind,
        id: &str,
        patch: Map<String, Value>,
    ) -> ToolResult {
        let caller = match self.writer(ctx)? {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        let id = match parse_id("id", id) {
            Ok(id) => id,
            Err(e) => return fail(e),
        };
        let Some(cur) = self
            .store
            .get(caller.user(), id)
            .await
            .map_err(internal)?
            .filter(|r| r.kind == kind && !r.deleted)
        else {
            return fail(format!("no {kind} with id {id}"));
        };
        let mut data = match cur.data {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        data.extend(patch);
        match self
            .apply(
                caller,
                Mutation::upsert(kind, id, cur.version, Value::Object(data)),
            )
            .await?
        {
            Ok(r) => ok(item(&r)),
            Err(e) => fail(e),
        }
    }
}

/// Turns a params struct into a JSON object without its `None` fields, so
/// an update only touches what the model passed.
fn present_fields(params: impl Serialize) -> Map<String, Value> {
    fn strip(m: Map<String, Value>) -> Map<String, Value> {
        m.into_iter()
            .filter(|(_, v)| !v.is_null())
            .map(|(k, v)| match v {
                Value::Object(inner) => (k, Value::Object(strip(inner))),
                other => (k, other),
            })
            .collect()
    }
    match serde_json::to_value(params) {
        Ok(Value::Object(m)) => strip(m),
        _ => Map::new(),
    }
}

#[tool_router]
impl KaizenMcp {
    // ----- overview -----

    #[tool(
        description = "The day at a glance: overdue tasks, tasks for the day, habits due with their status and streaks, and active goals with progress. Use this first."
    )]
    async fn get_daily_summary(
        &self,
        Parameters(p): Parameters<DateParam>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let today = self.today(caller).await?;
        let date = match parse_date(p.date.as_deref().unwrap_or("today"), today) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        ok(self
            .store
            .today_view(caller.user(), date)
            .await
            .map_err(internal)?)
    }

    // ----- tasks -----

    #[tool(
        description = "List tasks. filter: 'today' (scheduled or due today), 'overdue', 'inbox' (unsorted), 'upcoming' (scheduled later), 'open' (all not completed), 'completed' (latest 50)."
    )]
    async fn list_tasks(
        &self,
        Parameters(p): Parameters<ListTasksParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let user = caller.user();
        let today = self.today(caller).await?;
        let s = &self.store;
        let tasks = match p.filter.as_deref().unwrap_or("today") {
            "today" => s.today_view(user, today).await.map(|v| v.tasks),
            "overdue" => s.today_view(user, today).await.map(|v| v.overdue),
            "inbox" => s.inbox(user).await,
            "upcoming" => s.upcoming(user, today).await,
            "open" | "all" => s.open_tasks(user).await,
            "completed" => s.completed_tasks(user, 50).await,
            other => return fail(format!("unknown filter {other:?}")),
        }
        .map_err(internal)?;
        ok(tasks)
    }

    #[tool(description = "Search open tasks by words in the title or notes.")]
    async fn search_tasks(
        &self,
        Parameters(p): Parameters<SearchParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        ok(self
            .store
            .search_tasks(
                caller.user(),
                &p.query,
                p.include_completed.unwrap_or(false),
            )
            .await
            .map_err(internal)?)
    }

    #[tool(
        description = "Create a task. Without a goal or life area it lands in the inbox. priority: none, low, medium, high."
    )]
    async fn create_task(
        &self,
        Parameters(p): Parameters<TaskFields>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let today = self.today(caller).await?;
        let mut data = present_fields(p);
        if let Err(e) = resolve_dates(&mut data, &["due_date", "scheduled_date"], today) {
            return fail(e);
        }
        self.create(&ctx, EntityKind::Task, Value::Object(data))
            .await
    }

    #[tool(
        description = "Change a task. Pass only the fields to change; other fields stay as they are."
    )]
    async fn update_task(
        &self,
        Parameters(p): Parameters<UpdateTaskParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let today = self.today(caller).await?;
        let mut data = present_fields(&p.fields);
        if let Err(e) = resolve_dates(&mut data, &["due_date", "scheduled_date"], today) {
            return fail(e);
        }
        self.patch(&ctx, EntityKind::Task, &p.id, data).await
    }

    #[tool(description = "Mark a task as done.")]
    async fn complete_task(
        &self,
        Parameters(p): Parameters<IdParam>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let mut data = Map::new();
        data.insert("completed_at".into(), json!(Utc::now()));
        self.patch(&ctx, EntityKind::Task, &p.id, data).await
    }

    #[tool(description = "Mark a completed task as not done again.")]
    async fn uncomplete_task(
        &self,
        Parameters(p): Parameters<IdParam>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let mut data = Map::new();
        data.insert("completed_at".into(), Value::Null);
        self.patch(&ctx, EntityKind::Task, &p.id, data).await
    }

    // ----- habits -----

    #[tool(
        description = "List habits with their status on a date (default today): scheduled, completed, logged value, current streak, 30-day completion rate."
    )]
    async fn list_habits(
        &self,
        Parameters(p): Parameters<DateParam>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let today = self.today(caller).await?;
        let date = match parse_date(p.date.as_deref().unwrap_or("today"), today) {
            Ok(d) => d,
            Err(e) => return fail(e),
        };
        ok(self
            .store
            .habit_statuses(caller.user(), date)
            .await
            .map_err(internal)?)
    }

    #[tool(
        description = "Log a habit for a day (default today). status: completed (default), skipped, failed. value: amount for habits with a target, e.g. 2 for two cups."
    )]
    async fn log_habit(
        &self,
        Parameters(p): Parameters<LogHabitParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = match self.writer(&ctx)? {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        let today = self.today(caller).await?;
        let (habit_id, date) = match (
            parse_id("habit_id", &p.habit_id),
            parse_date(p.date.as_deref().unwrap_or("today"), today),
        ) {
            (Ok(h), Ok(d)) => (h, d),
            (Err(e), _) | (_, Err(e)) => return fail(e),
        };
        let status = match p.status.as_deref().unwrap_or("completed") {
            "completed" => HabitEntryStatus::Completed,
            "skipped" => HabitEntryStatus::Skipped,
            "failed" => HabitEntryStatus::Failed,
            other => return fail(format!("unknown status {other:?}")),
        };
        if self
            .store
            .get_entity::<kaizen_domain::Habit>(caller.user(), habit_id)
            .await
            .map_err(internal)?
            .is_none()
        {
            return fail(format!("no habit with id {habit_id}"));
        }
        let entry = json!({ "habit_id": habit_id, "date": date, "status": status, "value": p.value.unwrap_or(1.0) });
        if let Err(e) = self
            .apply(
                caller,
                Mutation::upsert(EntityKind::HabitEntry, new_id(), 0, entry),
            )
            .await?
        {
            return fail(e);
        }
        ok(self
            .store
            .habit_status(caller.user(), habit_id, date)
            .await
            .map_err(internal)?)
    }

    #[tool(
        description = "Create a habit. frequency: weekly (weekdays like [\"Mon\",\"Wed\"]), monthly (month_days 1-31) or interval (every interval_days days from start_date). Optional target {count, unit, period} for amounts like 8 cups a day."
    )]
    async fn create_habit(
        &self,
        Parameters(p): Parameters<HabitFields>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let today = self.today(caller).await?;
        let mut data = present_fields(p);
        if let Err(e) = resolve_dates(&mut data, &["start_date"], today) {
            return fail(e);
        }
        self.create(&ctx, EntityKind::Habit, Value::Object(data))
            .await
    }

    #[tool(description = "Change a habit. Pass only the fields to change.")]
    async fn update_habit(
        &self,
        Parameters(p): Parameters<UpdateHabitParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let today = self.today(caller).await?;
        let mut data = present_fields(&p.fields);
        if let Err(e) = resolve_dates(&mut data, &["start_date"], today) {
            return fail(e);
        }
        self.patch(&ctx, EntityKind::Habit, &p.id, data).await
    }

    // ----- goals -----

    #[tool(
        description = "List goals with computed progress (0..1), current value, linked task counts and days remaining. status: active (default), completed, paused, cancelled, all."
    )]
    async fn list_goals(
        &self,
        Parameters(p): Parameters<ListGoalsParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let status = match p.status.as_deref().unwrap_or("active") {
            "all" => None,
            "active" => Some(GoalStatus::Active),
            "completed" => Some(GoalStatus::Completed),
            "paused" => Some(GoalStatus::Paused),
            "cancelled" => Some(GoalStatus::Cancelled),
            other => return fail(format!("unknown status {other:?}")),
        };
        let today = self.today(caller).await?;
        ok(self
            .store
            .goal_statuses(caller.user(), status, today)
            .await
            .map_err(internal)?)
    }

    #[tool(
        description = "Create a goal. progress_type: completed_tasks (default; progress = share of linked tasks done), numeric, money, percentage, weight, distance, time, custom. For measured goals set progress_start and progress_target, and progress_label for the unit."
    )]
    async fn create_goal(
        &self,
        Parameters(p): Parameters<GoalFields>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let today = self.today(caller).await?;
        let mut data = present_fields(p);
        if let Err(e) = resolve_dates(&mut data, &["start_date", "target_date"], today) {
            return fail(e);
        }
        self.create(&ctx, EntityKind::Goal, Value::Object(data))
            .await
    }

    #[tool(
        description = "Change a goal, including its status (active, completed, paused, cancelled). Pass only the fields to change."
    )]
    async fn update_goal(
        &self,
        Parameters(p): Parameters<UpdateGoalParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let today = self.today(caller).await?;
        let mut data = present_fields(&p.fields);
        if let Err(e) = resolve_dates(&mut data, &["start_date", "target_date"], today) {
            return fail(e);
        }
        self.patch(&ctx, EntityKind::Goal, &p.id, data).await
    }

    #[tool(
        description = "Record the current value of a measured goal on a date (default today), e.g. savings now 5200. The latest entry by date becomes the goal's current value."
    )]
    async fn log_goal_progress(
        &self,
        Parameters(p): Parameters<GoalProgressParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let today = self.today(caller).await?;
        let (goal_id, date) = match (
            parse_id("goal_id", &p.goal_id),
            parse_date(p.date.as_deref().unwrap_or("today"), today),
        ) {
            (Ok(g), Ok(d)) => (g, d),
            (Err(e), _) | (_, Err(e)) => return fail(e),
        };
        if self
            .store
            .get_entity::<kaizen_domain::Goal>(caller.user(), goal_id)
            .await
            .map_err(internal)?
            .is_none()
        {
            return fail(format!("no goal with id {goal_id}"));
        }
        let data = json!({ "goal_id": goal_id, "date": date, "value": p.value, "note": p.note.unwrap_or_default() });
        self.create(&ctx, EntityKind::GoalProgressEntry, data).await
    }

    // ----- notes -----

    #[tool(
        description = "List notes without their content: pinned first, then most recently changed. filter: all (default), pinned, favorites."
    )]
    async fn list_notes(
        &self,
        Parameters(p): Parameters<ListNotesParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let notes = self.store.notes(caller.user()).await.map_err(internal)?;
        let filter = p.filter.as_deref().unwrap_or("all");
        let out: Vec<Value> = notes
            .iter()
            .filter(|n| match filter {
                "pinned" => n.data.is_pinned,
                "favorites" => n.data.is_favorite,
                _ => true,
            })
            .take(p.limit.unwrap_or(50) as usize)
            .map(|n| {
                json!({
                    "id": n.id, "title": n.data.display_title(), "is_pinned": n.data.is_pinned,
                    "is_favorite": n.data.is_favorite, "updated_at": n.updated_at,
                })
            })
            .collect();
        ok(out)
    }

    #[tool(description = "Read a note with its full Markdown content.")]
    async fn get_note(
        &self,
        Parameters(p): Parameters<IdParam>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let id = match parse_id("id", &p.id) {
            Ok(id) => id,
            Err(e) => return fail(e),
        };
        match self
            .store
            .get(caller.user(), id)
            .await
            .map_err(internal)?
            .filter(|r| r.kind == EntityKind::Note && !r.deleted)
        {
            Some(r) => ok(item(&r)),
            None => fail(format!("no note with id {id}")),
        }
    }

    #[tool(description = "Search notes by words in the title or content.")]
    async fn search_notes(
        &self,
        Parameters(p): Parameters<SearchParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        ok(self
            .store
            .search_notes(caller.user(), &p.query)
            .await
            .map_err(internal)?)
    }

    #[tool(description = "Create a Markdown note.")]
    async fn create_note(
        &self,
        Parameters(p): Parameters<NoteFields>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        self.create(&ctx, EntityKind::Note, Value::Object(present_fields(p)))
            .await
    }

    #[tool(
        description = "Change a note. Pass only the fields to change; content replaces the whole text."
    )]
    async fn update_note(
        &self,
        Parameters(p): Parameters<UpdateNoteParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        self.patch(&ctx, EntityKind::Note, &p.id, present_fields(&p.fields))
            .await
    }

    // ----- organizing -----

    #[tool(
        description = "List life areas, tags, people or smart lists. kind: life_area, tag, person, smart_list."
    )]
    async fn list_items(
        &self,
        Parameters(p): Parameters<KindParam>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let kind = match EntityKind::parse(&p.kind) {
            Some(
                k @ (EntityKind::LifeArea
                | EntityKind::Tag
                | EntityKind::Person
                | EntityKind::SmartList),
            ) => k,
            _ => return fail("kind must be life_area, tag, person or smart_list"),
        };
        let records = self
            .store
            .list(caller.user(), kind)
            .await
            .map_err(internal)?;
        ok(records.iter().map(item).collect::<Vec<_>>())
    }

    #[tool(
        description = "Create a life area, tag, person or smart list. kind: life_area, tag, person, smart_list. data: the fields, e.g. {\"name\": \"Health\"}; smart lists take filters like tag_ids, priorities, scheduled ('today', 'next7_days', 'has_date', 'no_date'), keywords and match_all."
    )]
    async fn create_item(
        &self,
        Parameters(p): Parameters<CreateItemParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let kind = match EntityKind::parse(&p.kind) {
            Some(
                k @ (EntityKind::LifeArea
                | EntityKind::Tag
                | EntityKind::Person
                | EntityKind::SmartList),
            ) => k,
            _ => return fail("kind must be life_area, tag, person or smart_list"),
        };
        self.create(&ctx, kind, Value::Object(p.data)).await
    }

    #[tool(description = "Open tasks that match a smart list's filters.")]
    async fn get_smart_list_tasks(
        &self,
        Parameters(p): Parameters<IdParam>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let id = match parse_id("id", &p.id) {
            Ok(id) => id,
            Err(e) => return fail(e),
        };
        let Some((_, list)) = self
            .store
            .get_entity::<SmartList>(caller.user(), id)
            .await
            .map_err(internal)?
        else {
            return fail(format!("no smart list with id {id}"));
        };
        let today = self.today(caller).await?;
        ok(self
            .store
            .smart_list_tasks(caller.user(), &list, today)
            .await
            .map_err(internal)?)
    }

    #[tool(
        description = "Archive or unarchive any item by id (task, goal, habit, note, life area, tag, person). Archived items are hidden but kept."
    )]
    async fn archive_item(
        &self,
        Parameters(p): Parameters<ArchiveParams>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = self.caller(&ctx)?;
        let id = match parse_id("id", &p.id) {
            Ok(id) => id,
            Err(e) => return fail(e),
        };
        let Some(r) = self
            .store
            .get(caller.user(), id)
            .await
            .map_err(internal)?
            .filter(|r| !r.deleted)
        else {
            return fail(format!("no item with id {id}"));
        };
        let mut data = Map::new();
        let value = if p.archived.unwrap_or(true) {
            json!(Utc::now())
        } else {
            Value::Null
        };
        data.insert("archived_at".into(), value);
        self.patch(&ctx, r.kind, &p.id, data).await
    }

    #[tool(
        description = "Delete any item by id permanently (it disappears from every device). Prefer archive_item unless the user asks to delete."
    )]
    async fn delete_item(
        &self,
        Parameters(p): Parameters<IdParam>,
        ctx: RequestContext<RoleServer>,
    ) -> ToolResult {
        let caller = match self.writer(&ctx)? {
            Ok(c) => c,
            Err(e) => return fail(e),
        };
        let id = match parse_id("id", &p.id) {
            Ok(id) => id,
            Err(e) => return fail(e),
        };
        let Some(r) = self
            .store
            .get(caller.user(), id)
            .await
            .map_err(internal)?
            .filter(|r| !r.deleted)
        else {
            return fail(format!("no item with id {id}"));
        };
        match self
            .apply(caller, Mutation::delete(r.kind, id, r.version))
            .await?
        {
            Ok(_) => ok(json!({ "deleted": id, "kind": r.kind })),
            Err(e) => fail(e),
        }
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for KaizenMcp {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions(INSTRUCTIONS)
            .with_server_info(Implementation::new("kaizen", env!("CARGO_PKG_VERSION")))
    }
}

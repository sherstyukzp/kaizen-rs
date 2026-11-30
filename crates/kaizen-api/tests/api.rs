use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use kaizen_api::{ApiConfig, AppState, router};
use kaizen_store::Store;
use serde_json::{Value, json};
use tower::ServiceExt;

struct Client {
    app: Router,
    token: Option<String>,
}

impl Client {
    async fn new() -> Self {
        let store = Store::in_memory().await.unwrap();
        Self {
            app: router(AppState::new(store, ApiConfig::default())),
            token: None,
        }
    }

    fn with_token(&self, token: &str) -> Self {
        Self {
            app: self.app.clone(),
            token: Some(token.to_owned()),
        }
    }

    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        let mut req = Request::builder().method(method).uri(uri);
        if let Some(t) = &self.token {
            req = req.header("authorization", format!("Bearer {t}"));
        }
        let req = match body {
            Some(b) => req
                .header("content-type", "application/json")
                .body(Body::from(b.to_string())),
            None => req.body(Body::empty()),
        }
        .unwrap();
        let res = self.app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let json = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes)
                .unwrap_or(Value::String(String::from_utf8_lossy(&bytes).into()))
        };
        (status, json)
    }

    async fn get(&self, uri: &str) -> (StatusCode, Value) {
        self.call("GET", uri, None).await
    }

    async fn post(&self, uri: &str, body: Value) -> (StatusCode, Value) {
        self.call("POST", uri, Some(body)).await
    }

    /// Registers the first user (the admin) and returns a signed-in client.
    async fn admin(&self) -> Client {
        let (s, v) = self
            .post(
                "/v1/auth/register",
                json!({"email":"admin@home.lan","password":"password123","device_name":"test"}),
            )
            .await;
        assert_eq!(s, StatusCode::CREATED, "{v}");
        self.with_token(v["token"].as_str().unwrap())
    }
}

#[tokio::test]
async fn info_reports_setup_state() {
    let c = Client::new().await;
    let (s, v) = c.get("/v1/info").await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(v["needs_setup"], true);
    assert_eq!(v["api"], "v1");
    c.admin().await;
    let (_, v) = c.get("/v1/info").await;
    assert_eq!(v["needs_setup"], false);
    assert_eq!(v["registration"], "invite");
}

#[tokio::test]
async fn first_user_is_admin_and_others_need_an_invite() {
    let c = Client::new().await;
    let admin = c.admin().await;
    let (_, me) = admin.get("/v1/me").await;
    assert_eq!(me["is_admin"], true);
    assert!(me.get("password_hash").is_none());

    let (s, _) = c
        .post(
            "/v1/auth/register",
            json!({"email":"kid@home.lan","password":"password123"}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let (s, inv) = admin.post("/v1/admin/invites", json!({})).await;
    assert_eq!(s, StatusCode::CREATED);
    let code = inv["code"].as_str().unwrap();
    let (s, v) = c
        .post(
            "/v1/auth/register",
            json!({"email":"kid@home.lan","password":"password123","invite_code":code}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["user"]["is_admin"], false);
    let kid = c.with_token(v["token"].as_str().unwrap());
    let (s, _) = kid.post("/v1/admin/invites", json!({})).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // The invite is used up.
    let (s, _) = c
        .post(
            "/v1/auth/register",
            json!({"email":"other@home.lan","password":"password123","invite_code":code}),
        )
        .await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn login_logout_and_bad_credentials() {
    let c = Client::new().await;
    c.admin().await;
    let (s, _) = c
        .post(
            "/v1/auth/login",
            json!({"email":"admin@home.lan","password":"wrong-password"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = c
        .post(
            "/v1/auth/login",
            json!({"email":"nobody@home.lan","password":"password123"}),
        )
        .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, v) = c
        .post(
            "/v1/auth/login",
            json!({"email":"ADMIN@home.lan","password":"password123","device_name":"cli"}),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    let me = c.with_token(v["token"].as_str().unwrap());
    let (_, tokens) = me.get("/v1/me/tokens").await;
    assert_eq!(tokens.as_array().unwrap().len(), 2);
    let (s, _) = me.post("/v1/auth/logout", json!({})).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = me.get("/v1/me").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _) = c.get("/v1/me").await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn crud_with_versions() {
    let c = Client::new().await.admin().await;
    let (s, t) = c
        .post("/v1/tasks", json!({"title":"Buy milk","priority":"high"}))
        .await;
    assert_eq!(s, StatusCode::CREATED, "{t}");
    assert_eq!(t["version"], 1);
    assert_eq!(t["is_inbox"], true);
    let id = t["id"].as_str().unwrap().to_owned();

    let (s, t) = c
        .call(
            "PATCH",
            &format!("/v1/tasks/{id}"),
            Some(json!({"notes":"2 l"})),
        )
        .await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(t["version"], 2);
    assert_eq!(t["title"], "Buy milk");
    assert_eq!(t["notes"], "2 l");

    // A write based on version 1 is now stale.
    let (s, err) = c
        .call(
            "PATCH",
            &format!("/v1/tasks/{id}"),
            Some(json!({"notes":"x","version":1})),
        )
        .await;
    assert_eq!(s, StatusCode::CONFLICT);
    assert_eq!(err["error"]["code"], "version_conflict");
    assert_eq!(err["error"]["current"]["version"], 2);

    let (s, err) = c
        .call(
            "PATCH",
            &format!("/v1/tasks/{id}"),
            Some(json!({"title":""})),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(err["error"]["field"], "title");

    let (_, list) = c.get("/v1/tasks").await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    // A task is not a goal.
    let (s, _) = c.get(&format!("/v1/goals/{id}")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (s, _) = c.call("DELETE", &format!("/v1/tasks/{id}"), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _) = c.get(&format!("/v1/tasks/{id}")).await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = c.get("/v1/unknown").await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn archived_records_are_hidden_unless_asked() {
    let c = Client::new().await.admin().await;
    c.post("/v1/tags", json!({"name":"work"})).await;
    c.post(
        "/v1/tags",
        json!({"name":"old","archived_at":"2026-01-01T00:00:00Z"}),
    )
    .await;
    let (_, live) = c.get("/v1/tags").await;
    assert_eq!(live.as_array().unwrap().len(), 1);
    let (_, all) = c.get("/v1/tags?archived=true").await;
    assert_eq!(all.as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn crud_writes_reach_sync_and_sync_writes_reach_views() {
    let c = Client::new().await.admin().await;
    c.call(
        "PUT",
        "/v1/settings",
        Some(json!({"time_zone":"Europe/Kyiv"})),
    )
    .await;
    let (_, s) = c.get("/v1/settings").await;
    assert_eq!(s["time_zone"], "Europe/Kyiv");

    let (_, t) = c
        .post(
            "/v1/tasks",
            json!({"title":"via REST","scheduled_date":"2026-11-30"}),
        )
        .await;
    let (_, pull) = c.get("/v1/sync/pull?since=0").await;
    let records = pull["records"].as_array().unwrap();
    assert_eq!(records.len(), 2);
    assert!(
        records
            .iter()
            .any(|r| r["id"] == t["id"] && r["kind"] == "task")
    );

    let habit = kaizen_domain::new_id();
    let (s, push) = c
        .post(
            "/v1/sync/push",
            json!({"mutations":[
                {"mutation_id": kaizen_domain::new_id(), "kind":"habit","id":habit,"op":"upsert",
                 "data":{"title":"Walk","weekdays":["Mon"]}},
                {"mutation_id": kaizen_domain::new_id(), "kind":"habit_entry","id":kaizen_domain::new_id(),
                 "op":"upsert","data":{"habit_id":habit,"date":"2026-11-30"}}
            ]}),
        )
        .await;
    assert_eq!(s, StatusCode::OK, "{push}");
    assert!(
        push["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|r| r["status"] == "applied")
    );

    let (_, today) = c.get("/v1/views/today?date=2026-11-30").await;
    assert_eq!(today["tasks"][0]["title"], "via REST");
    assert_eq!(today["habits"][0]["title"], "Walk");
    assert_eq!(today["habits"][0]["completed"], true);
    let (_, pull2) = c
        .get(&format!("/v1/sync/pull?since={}", pull["next_since"]))
        .await;
    assert_eq!(pull2["records"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn read_only_api_key_cannot_write() {
    let c = Client::new().await.admin().await;
    let (s, k) = c
        .post(
            "/v1/me/api-keys",
            json!({"name":"dashboard","scopes":["read"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{k}");
    let key = c.with_token(k["key"].as_str().unwrap());
    let (s, _) = key.get("/v1/tasks").await;
    assert_eq!(s, StatusCode::OK);
    let (s, _) = key.post("/v1/tasks", json!({"title":"x"})).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    let (_, full) = c.post("/v1/me/api-keys", json!({"name":"claude"})).await;
    let full = c.with_token(full["key"].as_str().unwrap());
    let (s, _) = full.post("/v1/tasks", json!({"title":"x"})).await;
    assert_eq!(s, StatusCode::CREATED);
    // Keys cannot mint more keys.
    let (s, _) = full.post("/v1/me/api-keys", json!({"name":"y"})).await;
    assert_eq!(s, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn goal_view_computes_progress() {
    let c = Client::new().await.admin().await;
    let (_, g) = c
        .post("/v1/goals", json!({"title":"Save","progress_type":"money","progress_start":1000,"progress_target":10000}))
        .await;
    let gid = g["id"].as_str().unwrap();
    c.post(
        "/v1/goal-progress",
        json!({"goal_id":gid,"date":"2026-11-01","value":2500}),
    )
    .await;
    c.post(
        "/v1/goal-progress",
        json!({"goal_id":gid,"date":"2026-11-20","value":5000}),
    )
    .await;
    let (_, goals) = c.get("/v1/views/goals?status=active").await;
    assert_eq!(goals[0]["current_value"], 5000.0);
    assert_eq!(goals[0]["progress"], 0.5);
}

#[tokio::test]
async fn pairing_signs_in_a_new_device_once() {
    let c = Client::new().await;
    let admin = c.admin().await;
    let (s, p) = admin.post("/v1/me/pair-codes", json!({})).await;
    assert_eq!(s, StatusCode::CREATED);
    let code = p["code"].as_str().unwrap().to_lowercase();
    let (s, v) = c
        .post(
            "/v1/auth/pair",
            json!({"code": code, "device_name": "iPhone"}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{v}");
    assert_eq!(v["user"]["email"], "admin@home.lan");
    let phone = c.with_token(v["token"].as_str().unwrap());
    assert_eq!(phone.get("/v1/me").await.0, StatusCode::OK);
    let (s, _) = c.post("/v1/auth/pair", json!({"code": code})).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn device_key_sees_today_and_toggles_but_nothing_else() {
    let c = Client::new().await.admin().await;
    let (_, today) = c.get("/v1/views/today").await;
    let date = today["date"].as_str().unwrap().to_owned();
    let long = "A very long task title that will not fit on a small e-ink screen";
    let (_, t) = c
        .post("/v1/tasks", json!({"title": long, "scheduled_date": date}))
        .await;
    let (_, w) = c
        .post(
            "/v1/habits",
            json!({"title":"Water","frequency":"interval","interval_days":1,
                   "target":{"count":8,"unit":"cup","period":"day"}}),
        )
        .await;
    let (s, k) = c
        .post(
            "/v1/me/api-keys",
            json!({"name":"e-ink","scopes":["device"]}),
        )
        .await;
    assert_eq!(s, StatusCode::CREATED, "{k}");
    let dev = c.with_token(k["key"].as_str().unwrap());

    let (s, v) = dev.get("/v1/device/today").await;
    assert_eq!(s, StatusCode::OK, "{v}");
    assert_eq!(v["tasks_open"], 1);
    assert_eq!(v["habits_total"], 1);
    assert_eq!(v["habits_done"], 0);
    let title = v["tasks"][0]["title"].as_str().unwrap();
    assert_eq!(title.chars().count(), 40);
    assert!(title.ends_with('…'));
    assert_eq!(v["habits"][0]["target"], 8.0);

    // The habit button fills the daily target, and a second press undoes it.
    let hid = w["id"].as_str().unwrap();
    let (s, h) = dev
        .post(&format!("/v1/device/habits/{hid}/toggle"), json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{h}");
    assert_eq!(h["done"], true);
    assert_eq!(h["value"], 8.0);
    let (_, v) = dev.get("/v1/device/today").await;
    assert_eq!(v["habits_done"], 1);
    let (_, h) = dev
        .post(&format!("/v1/device/habits/{hid}/toggle"), json!({}))
        .await;
    assert_eq!(h["done"], false);
    assert_eq!(h["value"], 0.0);

    // The task button completes the task; the change reaches the full API.
    let tid = t["id"].as_str().unwrap();
    let (s, r) = dev
        .post(&format!("/v1/device/tasks/{tid}/toggle"), json!({}))
        .await;
    assert_eq!(s, StatusCode::OK, "{r}");
    assert_eq!(r["done"], true);
    let (_, full) = c.get(&format!("/v1/tasks/{tid}")).await;
    assert!(full["completed_at"].is_string(), "{full}");
    let (_, v) = dev.get("/v1/device/today").await;
    assert_eq!(v["tasks_open"], 0);

    // Unknown ids are 404; everything outside /v1/device is forbidden.
    let missing = "0190a0a0-0000-7000-8000-000000000000";
    let (s, _) = dev
        .post(&format!("/v1/device/habits/{missing}/toggle"), json!({}))
        .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
    let (s, _) = dev.get("/v1/tasks").await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = dev.get("/v1/sync/pull?since=0").await;
    assert_eq!(s, StatusCode::FORBIDDEN);
    let (s, _) = dev.post("/v1/tasks", json!({"title":"x"})).await;
    assert_eq!(s, StatusCode::FORBIDDEN);

    // A full device token can use the device routes too.
    let (s, _) = c.get("/v1/device/today").await;
    assert_eq!(s, StatusCode::OK);
    // Mixed or unknown scopes are refused.
    let (s, _) = c
        .post(
            "/v1/me/api-keys",
            json!({"name":"x","scopes":["read","device"]}),
        )
        .await;
    assert_eq!(s, StatusCode::UNPROCESSABLE_ENTITY);
}

//! Talks to `/mcp` over HTTP like an MCP client would.

use axum::Router;
use axum::body::Body;
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use kaizen_api::{ApiConfig, AppState, new_secret, secret_hash};
use kaizen_domain::Task;
use kaizen_store::{NewToken, Store, TokenKind};
use serde_json::{Value, json};
use tower::ServiceExt;

struct Mcp {
    app: Router,
    token: String,
    session: Option<String>,
    next_id: u64,
}

impl Mcp {
    async fn new(store: &Store, scopes: &[String]) -> Self {
        let user = match store.user_by_email("me@home.lan").await.unwrap() {
            Some(u) => u,
            None => store
                .create_user("me@home.lan", "h", None, true)
                .await
                .unwrap(),
        };
        let token = new_secret("kz_");
        store
            .create_token(NewToken {
                user_id: user.id,
                kind: TokenKind::ApiKey,
                name: "test",
                secret_hash: &secret_hash(&token),
                scopes,
                expires_at: None,
            })
            .await
            .unwrap();
        let app = kaizen_mcp::router(AppState::new(store.clone(), ApiConfig::default()));
        let mut mcp = Self {
            app,
            token,
            session: None,
            next_id: 1,
        };
        let init = mcp
            .rpc(
                "initialize",
                json!({"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"test","version":"1"}}),
            )
            .await;
        assert!(
            init["result"]["instructions"]
                .as_str()
                .unwrap()
                .contains("Kaizen")
        );
        mcp.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
            .await;
        mcp
    }

    async fn send(&mut self, body: Value) -> (StatusCode, String) {
        let mut req = Request::post("/mcp")
            .header("host", "kaizen.local:8420")
            .header("authorization", format!("Bearer {}", self.token))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream");
        if let Some(s) = &self.session {
            req = req.header("mcp-session-id", s);
        }
        let res = self
            .app
            .clone()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        if let Some(s) = res.headers().get("mcp-session-id") {
            self.session = Some(s.to_str().unwrap().to_owned());
        }
        let status = res.status();
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Sends a request and returns the JSON-RPC response from the SSE body.
    async fn rpc(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let (status, body) = self
            .send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body.lines()
            .filter_map(|l| l.strip_prefix("data:"))
            .filter_map(|d| serde_json::from_str::<Value>(d.trim()).ok())
            .find(|v| v["id"] == id)
            .unwrap_or_else(|| panic!("no response in {body}"))
    }

    /// Calls a tool and returns its JSON result, or the error text.
    async fn call(&mut self, tool: &str, args: Value) -> Result<Value, String> {
        let r = self
            .rpc("tools/call", json!({"name": tool, "arguments": args}))
            .await;
        let result = &r["result"];
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        if result["isError"] == true {
            Err(text)
        } else {
            Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
        }
    }
}

#[tokio::test]
async fn requires_a_token() {
    let store = Store::in_memory().await.unwrap();
    let app = kaizen_mcp::router(AppState::new(store, ApiConfig::default()));
    let res = app
        .oneshot(Request::post("/mcp").body(Body::from("{}")).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn lists_tools_with_english_descriptions() {
    let store = Store::in_memory().await.unwrap();
    let mut mcp = Mcp::new(&store, &[]).await;
    let r = mcp.rpc("tools/list", json!({})).await;
    let tools = r["result"]["tools"].as_array().unwrap();
    let names: Vec<_> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for expected in [
        "get_daily_summary",
        "create_task",
        "log_habit",
        "log_goal_progress",
        "create_note",
        "delete_item",
    ] {
        assert!(
            names.contains(&expected),
            "{expected} missing from {names:?}"
        );
    }
    assert!(
        tools
            .iter()
            .all(|t| t["description"].as_str().is_some_and(|d| d.is_ascii()))
    );
}

#[tokio::test]
async fn task_and_habit_round_trip() {
    let store = Store::in_memory().await.unwrap();
    let mut mcp = Mcp::new(&store, &[]).await;

    let t = mcp
        .call(
            "create_task",
            json!({"title":"Write tests","scheduled_date":"today","priority":"high"}),
        )
        .await
        .unwrap();
    let id = t["id"].as_str().unwrap().to_owned();
    let today = mcp
        .call("list_tasks", json!({"filter":"today"}))
        .await
        .unwrap();
    assert_eq!(today[0]["title"], "Write tests");

    mcp.call("complete_task", json!({"id": id})).await.unwrap();
    let user = store
        .user_by_email("me@home.lan")
        .await
        .unwrap()
        .unwrap()
        .id;
    let (_, task) = store
        .get_entity::<Task>(user, id.parse().unwrap())
        .await
        .unwrap()
        .unwrap();
    assert!(task.is_completed());

    let h = mcp
        .call(
            "create_habit",
            json!({"title":"Water","weekdays":["Mon","Tue","Wed","Thu","Fri","Sat","Sun"],
                                     "target":{"count":3,"unit":"cup"}}),
        )
        .await
        .unwrap();
    let hid = h["id"].as_str().unwrap();
    let s = mcp
        .call("log_habit", json!({"habit_id": hid, "value": 2}))
        .await
        .unwrap();
    assert_eq!(s["completed"], false);
    let s = mcp
        .call("log_habit", json!({"habit_id": hid}))
        .await
        .unwrap();
    assert_eq!(s["completed"], true);
    assert_eq!(s["streak"], 1);

    let summary = mcp.call("get_daily_summary", json!({})).await.unwrap();
    assert_eq!(summary["habits"][0]["completed"], true);
}

#[tokio::test]
async fn errors_are_readable_tool_results() {
    let store = Store::in_memory().await.unwrap();
    let mut mcp = Mcp::new(&store, &[]).await;
    let e = mcp
        .call("create_task", json!({"title":"  "}))
        .await
        .unwrap_err();
    assert!(e.contains("title"), "{e}");
    let e = mcp
        .call("complete_task", json!({"id":"nope"}))
        .await
        .unwrap_err();
    assert!(e.contains("UUID"), "{e}");
    let e = mcp
        .call("list_tasks", json!({"filter":"someday"}))
        .await
        .unwrap_err();
    assert!(e.contains("someday"), "{e}");
}

#[tokio::test]
async fn read_only_keys_cannot_write() {
    let store = Store::in_memory().await.unwrap();
    let mut mcp = Mcp::new(&store, &["read".to_owned()]).await;
    let e = mcp
        .call("create_task", json!({"title":"x"}))
        .await
        .unwrap_err();
    assert!(e.contains("read-only"), "{e}");
    assert!(mcp.call("list_tasks", json!({})).await.is_ok());
}

#[tokio::test]
async fn goal_progress_and_archive() {
    let store = Store::in_memory().await.unwrap();
    let mut mcp = Mcp::new(&store, &[]).await;
    let g = mcp
        .call("create_goal", json!({"title":"Read 12 books","progress_type":"custom","progress_target":12,"progress_label":"books"}))
        .await
        .unwrap();
    let gid = g["id"].as_str().unwrap();
    mcp.call("log_goal_progress", json!({"goal_id": gid, "value": 3}))
        .await
        .unwrap();
    let goals = mcp.call("list_goals", json!({})).await.unwrap();
    assert_eq!(goals[0]["current_value"], 3.0);
    assert_eq!(goals[0]["progress"], 0.25);

    mcp.call("archive_item", json!({"id": gid})).await.unwrap();
    let goals = mcp.call("list_goals", json!({})).await.unwrap();
    assert!(goals.as_array().unwrap().is_empty());
}

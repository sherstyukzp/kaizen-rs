use kaizen_api::{ApiConfig, AppState};
use kaizen_client::{Client, Error, normalize_server_url};
use kaizen_store::Store;
use serde_json::json;

async fn serve() -> (String, Store) {
    let store = Store::in_memory().await.unwrap();
    let state = AppState::new(store.clone(), ApiConfig::default());
    let app = kaizen_api::router(state.clone()).merge(kaizen_mcp::router(state));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://{addr}"), store)
}

#[tokio::test]
async fn register_pair_and_crud() {
    let (url, store) = serve().await;
    let anon = Client::new(&url).unwrap();
    assert_eq!(anon.info().await.unwrap()["api"], "v1");

    let s = anon
        .register("a@b.c", "longpassword", None, "laptop")
        .await
        .unwrap();
    let c = Client::new(&url).unwrap().with_token(&s.token);

    let t = c.post("/v1/tasks", json!({"title": "Milk"})).await.unwrap();
    let id = t["id"].as_str().unwrap().to_owned();
    let t = c
        .patch(&format!("/v1/tasks/{id}"), json!({"title": "Oat milk"}))
        .await
        .unwrap();
    assert_eq!(t["title"], "Oat milk");

    // Validation errors keep the field.
    match c.post("/v1/tasks", json!({"title": ""})).await {
        Err(Error::Api {
            status: 422, field, ..
        }) => assert_eq!(field.as_deref(), Some("title")),
        other => panic!("{other:?}"),
    }

    // A pairing code signs a second device in as the same user.
    let user_id: uuid::Uuid = s.user["id"].as_str().unwrap().parse().unwrap();
    let code = kaizen_api::issue_pair_code(&store, user_id)
        .await
        .unwrap()
        .code;
    let phone = anon.pair(&code.to_lowercase(), "phone").await.unwrap();
    let p = Client::new(&url).unwrap().with_token(&phone.token);
    assert_eq!(
        p.get("/v1/tasks").await.unwrap().as_array().unwrap().len(),
        1
    );
    // Codes are single use.
    assert!(
        anon.pair(&code, "again")
            .await
            .unwrap_err()
            .is_unauthorized()
    );

    c.delete(&format!("/v1/tasks/{id}")).await.unwrap();
    assert!(
        p.get("/v1/tasks")
            .await
            .unwrap()
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        Client::new(&url)
            .unwrap()
            .with_token("kz_bad")
            .get("/v1/me")
            .await
            .unwrap_err()
            .is_unauthorized()
    );
}

#[tokio::test]
async fn mcp_round_trip() {
    let (url, _) = serve().await;
    let s = Client::new(&url)
        .unwrap()
        .register("a@b.c", "longpassword", None, "cli")
        .await
        .unwrap();
    let c = Client::new(&url).unwrap().with_token(&s.token);
    let init = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}});
    let (msgs, session) = c.mcp_post(&init.to_string(), None).await.unwrap();
    assert_eq!(msgs[0]["result"]["serverInfo"]["name"], "kaizen");
    let session = session.expect("session id");
    let note = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
    c.mcp_post(&note.to_string(), Some(&session)).await.unwrap();
    let call = json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"create_task","arguments":{"title":"From MCP"}}});
    let (msgs, _) = c.mcp_post(&call.to_string(), Some(&session)).await.unwrap();
    assert_eq!(msgs[0]["result"]["isError"], false);
    assert_eq!(c.get("/v1/tasks").await.unwrap()[0]["title"], "From MCP");
}

#[test]
fn server_urls() {
    assert_eq!(normalize_server_url("pi.local"), "http://pi.local:8420");
    assert_eq!(
        normalize_server_url("https://k.example.com/"),
        "https://k.example.com"
    );
}

#[tokio::test]
async fn pinned_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let cert = rcgen::generate_simple_self_signed(vec!["kaizen.test".into()]).unwrap();
    let fp = kaizen_client::pin::fingerprint(cert.cert.der());
    let config = axum_server::tls_rustls::RustlsConfig::from_pem(
        cert.cert.pem().into_bytes(),
        cert.signing_key.serialize_pem().into_bytes(),
    )
    .await
    .unwrap();
    let store = Store::in_memory().await.unwrap();
    let app = kaizen_api::router(AppState::new(store, ApiConfig::default()));
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let url = format!("https://{}", listener.local_addr().unwrap());
    let server = axum_server::from_tcp_rustls(listener, config).unwrap();
    tokio::spawn(async move { server.serve(app.into_make_service()).await.unwrap() });

    // The name and issuer do not matter; only the fingerprint does.
    let ok = Client::pinned(&url, &fp).unwrap();
    assert_eq!(ok.info().await.unwrap()["api"], "v1");
    let wrong = Client::pinned(&url, &"0".repeat(64)).unwrap();
    assert!(matches!(wrong.info().await, Err(Error::Network(m)) if m.contains("pinned")));
    assert!(matches!(
        Client::new(&url).unwrap().info().await,
        Err(Error::Network(_))
    ));
    assert!(Client::pinned(&url, "nope").is_err());
}

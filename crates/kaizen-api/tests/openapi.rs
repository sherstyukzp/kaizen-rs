//! `docs/api/openapi.json` is the copy mobile clients generate code from.
//! It must match what the server serves. Regenerate with
//! `UPDATE_OPENAPI=1 cargo test -p kaizen-api --test openapi`.

#[test]
fn committed_spec_is_current() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/api/openapi.json");
    let current = serde_json::to_string_pretty(&kaizen_api::openapi_spec()).unwrap() + "\n";
    if std::env::var_os("UPDATE_OPENAPI").is_some() {
        std::fs::write(path, &current).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(path).unwrap_or_default();
    assert!(
        committed == current,
        "docs/api/openapi.json is stale; run UPDATE_OPENAPI=1 cargo test -p kaizen-api --test openapi"
    );
}

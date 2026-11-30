//! A small client for the Kaizen `/v1` API, used by the CLI (and later the
//! desktop app). Responses are JSON values; the shapes are documented in
//! `docs/api/openapi.json`.

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

pub use discover::{Found, discover};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The server answered with an error.
    #[error("{message} ({status})")]
    Api {
        status: u16,
        code: String,
        message: String,
        field: Option<String>,
    },
    #[error("cannot reach the server: {0}")]
    Network(String),
    #[error("unexpected response: {0}")]
    Decode(String),
}

impl Error {
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Error::Api { status: 401, .. })
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// A signed-in session from login, register or pairing.
#[derive(Debug, Clone, Deserialize)]
pub struct Session {
    pub token: String,
    pub token_id: String,
    pub user: Value,
}

#[derive(Debug, Clone)]
pub struct Client {
    base: String,
    token: Option<String>,
    http: reqwest::Client,
}

pub mod pin;
pub mod session;

/// reqwest's top-level message ("error sending request") hides the cause,
/// such as a refused connection or a certificate that fails the pin.
fn network(e: &dyn std::error::Error) -> Error {
    let mut msg = e.to_string();
    let mut source = e.source();
    while let Some(s) = source {
        let text = s.to_string();
        if !msg.contains(&text) {
            msg.push_str(": ");
            msg.push_str(&text);
        }
        source = s.source();
    }
    Error::Network(msg)
}

fn install_crypto() {
    // Ring keeps cross builds (Raspberry Pi, musl) free of C toolchains.
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// `192.168.1.5` → `http://192.168.1.5:8420`; keeps explicit schemes/ports.
pub fn normalize_server_url(input: &str) -> String {
    let s = input.trim().trim_end_matches('/');
    let with_scheme = if s.contains("://") {
        s.to_owned()
    } else {
        format!("http://{s}")
    };
    let after_scheme = with_scheme.split_once("://").map_or("", |(_, r)| r);
    let host_part = after_scheme.split('/').next().unwrap_or("");
    let has_port = if host_part.starts_with('[') {
        host_part.contains("]:")
    } else {
        host_part.contains(':')
    };
    if has_port || with_scheme.starts_with("https://") {
        with_scheme
    } else {
        format!("{with_scheme}:8420")
    }
}

/// What a `kaizen://pair?...` link (the pairing QR code) carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairLink {
    pub server: String,
    pub code: String,
    pub fingerprint: Option<String>,
}

/// Parses `kaizen://pair?server=...&code=...[&fp=...]`.
pub fn parse_pair_link(link: &str) -> Option<PairLink> {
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

impl Client {
    pub fn new(server: &str) -> Result<Self> {
        Self::build(server, None)
    }

    /// A client that trusts only the certificate with this SHA-256
    /// fingerprint (from the pairing QR code), for self-signed servers.
    pub fn pinned(server: &str, fingerprint: &str) -> Result<Self> {
        let fp = pin::normalize_fingerprint(fingerprint)
            .ok_or_else(|| Error::Network(format!("not a SHA-256 fingerprint: {fingerprint}")))?;
        Self::build(server, Some(&fp))
    }

    fn build(server: &str, fingerprint: Option<&str>) -> Result<Self> {
        install_crypto();
        let mut builder = reqwest::Client::builder()
            .user_agent(concat!("kaizen-client/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(60));
        if let Some(fp) = fingerprint {
            builder = builder.tls_backend_preconfigured(pin::pinned_config(fp));
        }
        let http = builder.build().map_err(|e| network(&e))?;
        Ok(Self {
            base: normalize_server_url(server),
            token: None,
            http,
        })
    }

    pub fn with_token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    pub fn base_url(&self) -> &str {
        &self.base
    }

    pub async fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let mut req = self.http.request(method, format!("{}{path}", self.base));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        if let Some(b) = body {
            req = req.json(&b);
        }
        let res = req.send().await.map_err(|e| network(&e))?;
        let status = res.status();
        let text = res.text().await.map_err(|e| network(&e))?;
        let value: Value = if text.is_empty() {
            Value::Null
        } else {
            serde_json::from_str(&text)
                .map_err(|_| Error::Decode(text.chars().take(200).collect()))?
        };
        if status.is_success() {
            return Ok(value);
        }
        let err = &value["error"];
        Err(Error::Api {
            status: status.as_u16(),
            code: err["code"].as_str().unwrap_or("error").to_owned(),
            message: err["message"].as_str().map_or_else(
                || status.canonical_reason().unwrap_or("error").to_owned(),
                str::to_owned,
            ),
            field: err["field"].as_str().map(str::to_owned),
        })
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.request(Method::GET, path, None).await
    }

    pub async fn post(&self, path: &str, body: Value) -> Result<Value> {
        self.request(Method::POST, path, Some(body)).await
    }

    pub async fn patch(&self, path: &str, body: Value) -> Result<Value> {
        self.request(Method::PATCH, path, Some(body)).await
    }

    pub async fn delete(&self, path: &str) -> Result<Value> {
        self.request(Method::DELETE, path, None).await
    }

    /// Server name, version and whether it needs setup. No auth needed.
    pub async fn info(&self) -> Result<Value> {
        let info = self.get("/v1/info").await?;
        if info["product"] != "kaizen" {
            return Err(Error::Decode("this is not a Kaizen server".into()));
        }
        Ok(info)
    }

    fn session(v: Value) -> Result<Session> {
        serde_json::from_value(v).map_err(|e| Error::Decode(e.to_string()))
    }

    pub async fn login(&self, email: &str, password: &str, device_name: &str) -> Result<Session> {
        Self::session(
            self.post(
                "/v1/auth/login",
                json!({"email": email, "password": password, "device_name": device_name}),
            )
            .await?,
        )
    }

    pub async fn register(
        &self,
        email: &str,
        password: &str,
        invite_code: Option<&str>,
        device_name: &str,
    ) -> Result<Session> {
        Self::session(
            self.post(
                "/v1/auth/register",
                json!({"email": email, "password": password, "invite_code": invite_code, "device_name": device_name}),
            )
            .await?,
        )
    }

    pub async fn pair(&self, code: &str, device_name: &str) -> Result<Session> {
        Self::session(
            self.post(
                "/v1/auth/pair",
                json!({"code": code, "device_name": device_name}),
            )
            .await?,
        )
    }

    /// Posts one MCP JSON-RPC message to `/mcp` and returns the JSON-RPC
    /// messages from the reply (JSON or SSE), plus the session id if set.
    pub async fn mcp_post(
        &self,
        message: &str,
        session: Option<&str>,
    ) -> Result<(Vec<Value>, Option<String>)> {
        let mut req = self
            .http
            .post(format!("{}/mcp", self.base))
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(message.to_owned());
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        if let Some(s) = session {
            req = req.header("mcp-session-id", s);
        }
        let res = req.send().await.map_err(|e| network(&e))?;
        let status = res.status();
        let new_session = res
            .headers()
            .get("mcp-session-id")
            .and_then(|v| v.to_str().ok())
            .map(str::to_owned);
        let text = res.text().await.map_err(|e| network(&e))?;
        if status == StatusCode::ACCEPTED || text.trim().is_empty() {
            return Ok((Vec::new(), new_session));
        }
        if !status.is_success() {
            return Err(Error::Api {
                status: status.as_u16(),
                code: "mcp".into(),
                message: text.chars().take(200).collect(),
                field: None,
            });
        }
        let messages = if text.trim_start().starts_with('{') {
            vec![serde_json::from_str(&text).map_err(|e| Error::Decode(e.to_string()))?]
        } else {
            text.lines()
                .filter_map(|l| l.strip_prefix("data:"))
                .filter_map(|d| serde_json::from_str(d.trim()).ok())
                .collect()
        };
        Ok((messages, new_session))
    }
}

mod discover {
    use std::time::{Duration, Instant};

    use mdns_sd::{ServiceDaemon, ServiceEvent};

    /// A server found on the local network.
    #[derive(Debug, Clone)]
    pub struct Found {
        pub name: String,
        pub url: String,
        pub server_id: Option<String>,
        pub version: Option<String>,
    }

    /// Browses `_kaizen._tcp` for `wait` and returns what answered.
    pub fn discover(wait: Duration) -> Vec<Found> {
        let Ok(daemon) = ServiceDaemon::new() else {
            return Vec::new();
        };
        let Ok(rx) = daemon.browse("_kaizen._tcp.local.") else {
            return Vec::new();
        };
        let deadline = Instant::now() + wait;
        let mut found: Vec<Found> = Vec::new();
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match rx.recv_timeout(left) {
                Ok(ServiceEvent::ServiceResolved(info)) => {
                    let Some(ip) = info.get_addresses_v4().into_iter().next() else {
                        continue;
                    };
                    let name = info
                        .get_fullname()
                        .trim_end_matches("._kaizen._tcp.local.")
                        .to_owned();
                    let entry = Found {
                        name,
                        url: format!(
                            "{}://{ip}:{}",
                            if info.get_property_val_str("tls") == Some("1") {
                                "https"
                            } else {
                                "http"
                            },
                            info.get_port()
                        ),
                        server_id: info.get_property_val_str("id").map(str::to_owned),
                        version: info.get_property_val_str("version").map(str::to_owned),
                    };
                    if !found.iter().any(|f| f.url == entry.url) {
                        found.push(entry);
                    }
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let _ = daemon.shutdown();
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_urls() {
        assert_eq!(
            normalize_server_url("192.168.1.5"),
            "http://192.168.1.5:8420"
        );
        assert_eq!(
            normalize_server_url("kaizen.local:9000/"),
            "http://kaizen.local:9000"
        );
        assert_eq!(
            normalize_server_url("https://pi.tail1234.ts.net"),
            "https://pi.tail1234.ts.net"
        );
        assert_eq!(
            normalize_server_url("http://[fd00::5]"),
            "http://[fd00::5]:8420"
        );
    }
}

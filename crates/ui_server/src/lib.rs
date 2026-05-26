//! Local HTTP UI boundary.
//!
//! The server binds only to 127.0.0.1 and protects mutating endpoints with
//! origin/host validation plus an unguessable per-run session token.

use anyhow::{Context, Result};
use axum::extract::State;
use axum::http::header::{CONTENT_TYPE, HOST, ORIGIN};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use harness_domain::{AgeBand, AppSettings, HistoryMode};
use harness_local_store::SettingsStore;
use rand::rngs::OsRng;
use rand::RngCore;
use serde::Deserialize;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

const SESSION_HEADER: &str = "x-harness-session";
const DATASTAR_JS: &str = include_str!("../../../apps/desktop/ui/static/datastar.js");

#[derive(Clone, Debug)]
pub struct UiServerConfig {
    pub settings_db_path: PathBuf,
}

pub struct UiServerHandle {
    local_addr: SocketAddr,
    base_url: String,
    session_token: String,
    shutdown: Option<oneshot::Sender<()>>,
    task: JoinHandle<std::io::Result<()>>,
}

impl UiServerHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn session_token(&self) -> &str {
        &self.session_token
    }
}

impl Drop for UiServerHandle {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        self.task.abort();
    }
}

#[derive(Clone)]
struct ServerState {
    store: SettingsStore,
    security: RequestSecurity,
}

#[derive(Clone)]
struct RequestSecurity {
    local_addr: SocketAddr,
    base_url: String,
    session_token: String,
}

impl RequestSecurity {
    fn require_read(&self, headers: &HeaderMap) -> Result<(), UiError> {
        self.validate_host(headers)
    }

    fn require_mutation(&self, headers: &HeaderMap) -> Result<(), UiError> {
        self.validate_host(headers)?;
        self.validate_origin(headers)?;
        self.validate_session_token(headers)
    }

    fn validate_host(&self, headers: &HeaderMap) -> Result<(), UiError> {
        let Some(host) = headers.get(HOST).and_then(|value| value.to_str().ok()) else {
            return Err(UiError::forbidden("missing Host header"));
        };

        let allowed_hosts = [
            format!("127.0.0.1:{}", self.local_addr.port()),
            format!("localhost:{}", self.local_addr.port()),
        ];

        if allowed_hosts.iter().any(|allowed| host == allowed) {
            Ok(())
        } else {
            Err(UiError::forbidden("request host is not allowed"))
        }
    }

    fn validate_origin(&self, headers: &HeaderMap) -> Result<(), UiError> {
        let Some(origin) = headers.get(ORIGIN).and_then(|value| value.to_str().ok()) else {
            return Err(UiError::forbidden("missing Origin header"));
        };

        if origin == self.base_url {
            Ok(())
        } else {
            Err(UiError::forbidden("request origin is not allowed"))
        }
    }

    fn validate_session_token(&self, headers: &HeaderMap) -> Result<(), UiError> {
        let Some(token) = headers
            .get(SESSION_HEADER)
            .and_then(|value| value.to_str().ok())
        else {
            return Err(UiError::forbidden("missing local session token"));
        };

        if constant_time_eq(token.as_bytes(), self.session_token.as_bytes()) {
            Ok(())
        } else {
            Err(UiError::forbidden("invalid local session token"))
        }
    }
}

pub async fn spawn(config: UiServerConfig) -> Result<UiServerHandle> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .context("failed to bind local UI server to 127.0.0.1")?;
    let local_addr = listener
        .local_addr()
        .context("failed to read local UI server address")?;

    ensure_loopback(local_addr)?;

    let store = SettingsStore::open(config.settings_db_path)?;
    let session_token = generate_session_token();
    let base_url = format!("http://127.0.0.1:{}", local_addr.port());
    let state = Arc::new(ServerState {
        store,
        security: RequestSecurity {
            local_addr,
            base_url: base_url.clone(),
            session_token: session_token.clone(),
        },
    });

    let app = router(state);
    let (shutdown_tx, shutdown_rx) = oneshot::channel();
    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await
    });

    Ok(UiServerHandle {
        local_addr,
        base_url,
        session_token,
        shutdown: Some(shutdown_tx),
        task,
    })
}

fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/", get(chat_page))
        .route("/settings", get(settings_page))
        .route("/api/settings", get(read_settings).post(write_settings))
        .route("/static/datastar.js", get(datastar_script))
        .with_state(state)
}

async fn chat_page(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Result<Html<String>, UiError> {
    state.security.require_read(&headers)?;
    let settings = state.store.load_settings()?;
    Ok(Html(render_chat_page(&settings, &state.security)))
}

async fn settings_page(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Result<Html<String>, UiError> {
    state.security.require_read(&headers)?;
    let settings = state.store.load_settings()?;
    Ok(Html(render_settings_page(&settings, &state.security)))
}

async fn datastar_script(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Result<impl IntoResponse, UiError> {
    state.security.require_read(&headers)?;
    Ok((
        [(CONTENT_TYPE, "application/javascript; charset=utf-8")],
        DATASTAR_JS,
    ))
}

async fn read_settings(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Result<Json<AppSettings>, UiError> {
    state.security.require_read(&headers)?;
    Ok(Json(state.store.load_settings()?))
}

async fn write_settings(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(patch): Json<SettingsPatch>,
) -> Result<Json<AppSettings>, UiError> {
    state.security.require_mutation(&headers)?;

    let mut settings = state.store.load_settings()?;
    settings.theme = patch.theme;
    settings.profile.display_name = patch.display_name;
    settings.profile.child_mode_enabled = patch.child_mode_enabled;
    settings.profile.cloud_mode_allowed = patch.cloud_mode_allowed;
    settings.profile.age_band = patch.age_band;
    settings.profile.history_mode = patch.history_mode;

    state.store.save_settings(&settings)?;
    Ok(Json(settings))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsPatch {
    display_name: String,
    theme: String,
    child_mode_enabled: bool,
    cloud_mode_allowed: bool,
    age_band: AgeBand,
    history_mode: HistoryMode,
}

#[derive(Debug)]
struct UiError {
    status: StatusCode,
    message: String,
}

impl UiError {
    fn forbidden(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            message: message.into(),
        }
    }

    fn internal(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: message.into(),
        }
    }
}

impl IntoResponse for UiError {
    fn into_response(self) -> Response {
        (self.status, self.message).into_response()
    }
}

impl From<anyhow::Error> for UiError {
    fn from(error: anyhow::Error) -> Self {
        Self::internal(error.to_string())
    }
}

fn ensure_loopback(addr: SocketAddr) -> Result<()> {
    if addr.ip().is_loopback() && addr.port() != 0 {
        Ok(())
    } else {
        anyhow::bail!("local UI server attempted to bind to non-loopback address {addr}")
    }
}

fn generate_session_token() -> String {
    let mut bytes = [0_u8; 32];
    OsRng.fill_bytes(&mut bytes);
    to_hex(&bytes)
}

fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }

    let mut diff = 0_u8;
    for (left, right) in left.iter().zip(right.iter()) {
        diff |= left ^ right;
    }
    diff == 0
}

fn render_chat_page(settings: &AppSettings, security: &RequestSecurity) -> String {
    let active_packs = settings.profile.active_pack_ids.join(", ");
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="harness-session" content="{session_token}">
  <title>Community AI Harness</title>
  <script type="module" src="/static/datastar.js"></script>
  <style>{css}</style>
</head>
<body>
  <main class="shell">
    <nav class="topnav">
      <strong>Community AI Harness</strong>
      <a href="/settings">Settings</a>
    </nav>

    <section class="notice">
      <strong>LOCAL MODE</strong>: no prompt leaves this computer in the Phase 1 skeleton.
    </section>

    <section class="panel">
      <p class="eyebrow">Active guardrails</p>
      <h1>Child/privacy safety and transparent values lens</h1>
      <p>Active packs: {active_packs}</p>
      <p>This assistant will use a child-safe, cooperative, inclusive, community-oriented lens once the mediation engine and model runtime are connected.</p>
    </section>

    <section class="panel">
      <form>
        <label for="prompt">Message</label>
        <textarea id="prompt" rows="6" placeholder="Mediation workflow arrives in Phase 5" disabled></textarea>
        <button type="button" disabled>Send after model runtime is configured</button>
      </form>
    </section>
  </main>
</body>
</html>"#,
        session_token = escape_html(&security.session_token),
        css = base_css(),
        active_packs = escape_html(&active_packs),
    )
}

fn render_settings_page(settings: &AppSettings, security: &RequestSecurity) -> String {
    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="harness-session" content="{session_token}">
  <title>Settings — Community AI Harness</title>
  <script type="module" src="/static/datastar.js"></script>
  <style>{css}</style>
</head>
<body>
  <main class="shell">
    <nav class="topnav">
      <a href="/">← Chat</a>
      <strong>Settings</strong>
    </nav>

    <section class="notice">
      Settings are stored locally in SQLite. No accounts or hosted backend are used.
    </section>

    <section class="panel">
      <h1>Local profile</h1>
      <form id="settings-form">
        <label for="display-name">Display name</label>
        <input id="display-name" name="displayName" value="{display_name}">

        <label for="age-band">Age band</label>
        <select id="age-band" name="ageBand">
          {age_options}
        </select>

        <label for="history-mode">History mode</label>
        <select id="history-mode" name="historyMode">
          {history_options}
        </select>

        <label for="theme">Theme</label>
        <select id="theme" name="theme">
          {theme_options}
        </select>

        <label class="checkbox">
          <input id="child-mode" name="childModeEnabled" type="checkbox" {child_checked}>
          Child mode enabled — Safety Floor stays active
        </label>

        <label class="checkbox">
          <input id="cloud-mode" name="cloudModeAllowed" type="checkbox" {cloud_checked}>
          Allow cloud providers later. The UI must make CLOUD MODE explicit before use.
        </label>

        <button type="submit">Save settings</button>
        <output id="save-result" role="status"></output>
      </form>
    </section>
  </main>

  <script type="module">
    const token = document.querySelector('meta[name="harness-session"]').content;
    const form = document.getElementById('settings-form');
    const result = document.getElementById('save-result');

    form.addEventListener('submit', async (event) => {{
      event.preventDefault();
      result.textContent = 'Saving…';

      const payload = {{
        displayName: form.displayName.value,
        theme: form.theme.value,
        childModeEnabled: form.childModeEnabled.checked,
        cloudModeAllowed: form.cloudModeAllowed.checked,
        ageBand: form.ageBand.value,
        historyMode: form.historyMode.value,
      }};

      const response = await fetch('/api/settings', {{
        method: 'POST',
        headers: {{
          'content-type': 'application/json',
          'x-harness-session': token,
        }},
        body: JSON.stringify(payload),
      }});

      if (!response.ok) {{
        result.textContent = await response.text();
        return;
      }}

      result.textContent = 'Saved locally.';
    }});
  </script>
</body>
</html>"#,
        session_token = escape_html(&security.session_token),
        css = base_css(),
        display_name = escape_html(&settings.profile.display_name),
        age_options = age_options(&settings.profile.age_band),
        history_options = history_options(&settings.profile.history_mode),
        theme_options = theme_options(&settings.theme),
        child_checked = checked(settings.profile.child_mode_enabled),
        cloud_checked = checked(settings.profile.cloud_mode_allowed),
    )
}

fn age_options(selected: &AgeBand) -> String {
    [
        (AgeBand::Under8, "under_8", "Under 8"),
        (AgeBand::Age8To10, "8_10", "8–10"),
        (AgeBand::Age11To13, "11_13", "11–13"),
        (AgeBand::Age14To16, "14_16", "14–16"),
        (AgeBand::Adult, "adult", "Adult"),
    ]
    .into_iter()
    .map(|(value, wire, label)| option_html(&value, selected, wire, label))
    .collect::<Vec<_>>()
    .join("\n")
}

fn history_options(selected: &HistoryMode) -> String {
    [
        (HistoryMode::Ephemeral, "ephemeral", "Ephemeral"),
        (HistoryMode::MetadataOnly, "metadata_only", "Metadata only"),
        (HistoryMode::LocalHistory, "local_history", "Local history"),
    ]
    .into_iter()
    .map(|(value, wire, label)| option_html(&value, selected, wire, label))
    .collect::<Vec<_>>()
    .join("\n")
}

fn theme_options(selected: &str) -> String {
    ["system", "light", "dark"]
        .into_iter()
        .map(|theme| {
            let selected_attr = if theme == selected { " selected" } else { "" };
            format!(
                r#"<option value="{theme}"{selected_attr}>{theme}</option>"#,
                theme = escape_html(theme),
                selected_attr = selected_attr
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn option_html<T: PartialEq>(value: &T, selected: &T, wire: &str, label: &str) -> String {
    let selected_attr = if value == selected { " selected" } else { "" };
    format!(
        r#"<option value="{wire}"{selected_attr}>{label}</option>"#,
        wire = escape_html(wire),
        selected_attr = selected_attr,
        label = escape_html(label),
    )
}

fn checked(value: bool) -> &'static str {
    if value {
        "checked"
    } else {
        ""
    }
}

fn base_css() -> &'static str {
    r#"
:root { color-scheme: light dark; font-family: Inter, system-ui, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }
body { margin: 0; background: #f7f4ef; color: #222; }
.shell { width: min(920px, calc(100vw - 32px)); margin: 0 auto; padding: 24px 0 48px; }
.topnav { display: flex; justify-content: space-between; align-items: center; margin-bottom: 24px; }
a { color: #335c81; }
.notice { border: 1px solid #c8ddca; background: #edf8ef; border-radius: 14px; padding: 14px 16px; margin-bottom: 16px; }
.panel { background: #fffaf2; border: 1px solid #e0d6c8; border-radius: 18px; padding: 20px; margin-bottom: 16px; box-shadow: 0 12px 30px rgba(31, 21, 10, 0.05); }
.eyebrow { text-transform: uppercase; letter-spacing: 0.08em; font-size: 0.76rem; color: #6f6257; }
form { display: grid; gap: 12px; }
label { font-weight: 650; }
.checkbox { display: flex; align-items: flex-start; gap: 10px; font-weight: 500; }
input, select, textarea, button { font: inherit; }
input, select, textarea { border: 1px solid #cfc3b4; border-radius: 10px; padding: 10px 12px; background: white; color: #222; }
textarea { resize: vertical; }
button { border: 0; border-radius: 999px; padding: 10px 16px; background: #365f45; color: white; cursor: pointer; }
button:disabled { background: #a8a29a; cursor: not-allowed; }
output { min-height: 1.5em; color: #365f45; }
@media (prefers-color-scheme: dark) {
  body { background: #151515; color: #f2efe8; }
  .panel { background: #20201e; border-color: #3f3a33; }
  .notice { background: #1f2a20; border-color: #38513b; }
  input, select, textarea { background: #161616; color: #f2efe8; border-color: #4c463d; }
  a { color: #9cc9ff; }
}
"#
}

fn escape_html(input: &str) -> String {
    let mut escaped = String::with_capacity(input.len());
    for char in input.chars() {
        match char {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(char),
        }
    }
    escaped
}

pub fn ui_server_ready() -> bool {
    harness_local_store::local_store_ready()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::io::{ErrorKind, Read, Write};
    use std::net::TcpStream;
    use std::path::PathBuf;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    fn generated_session_tokens_are_hex_and_long_enough() {
        let token = generate_session_token();

        assert_eq!(token.len(), 64);
        assert!(token.chars().all(|c| c.is_ascii_hexdigit()));
    }

    #[test]
    fn constant_time_equality_checks_value_and_length() {
        assert!(constant_time_eq(b"same", b"same"));
        assert!(!constant_time_eq(b"same", b"different"));
        assert!(!constant_time_eq(b"same", b"same-but-longer"));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn spawned_server_binds_to_loopback_and_reads_settings() {
        let db_path = unique_temp_db_path();
        let server = spawn(UiServerConfig {
            settings_db_path: db_path.clone(),
        })
        .await
        .expect("server starts");

        assert!(server.local_addr().ip().is_loopback());

        let response = raw_http_request(
            server.local_addr(),
            &format!(
                "GET /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
                server.local_addr().port()
            ),
        );

        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {response}"
        );
        assert!(response.contains("Default profile"));

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mutating_settings_requires_origin_and_session_token() {
        let db_path = unique_temp_db_path();
        let server = spawn(UiServerConfig {
            settings_db_path: db_path.clone(),
        })
        .await
        .expect("server starts");
        let body = r#"{"displayName":"Phase tester","theme":"dark","childModeEnabled":false,"cloudModeAllowed":false,"ageBand":"adult","historyMode":"metadata_only"}"#;

        let rejected = raw_http_request(
            server.local_addr(),
            &format!(
                "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}",
                port = server.local_addr().port(),
                origin = server.base_url(),
                length = body.len(),
            ),
        );
        assert!(
            rejected.starts_with("HTTP/1.1 403 Forbidden"),
            "unexpected response: {rejected}"
        );

        let accepted = raw_http_request(
            server.local_addr(),
            &format!(
                "POST /api/settings HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\n{session_header}: {token}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}",
                port = server.local_addr().port(),
                origin = server.base_url(),
                session_header = SESSION_HEADER,
                token = server.session_token(),
                length = body.len(),
            ),
        );
        assert!(
            accepted.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {accepted}"
        );
        assert!(accepted.contains("Phase tester"));

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    fn raw_http_request(addr: SocketAddr, request: &str) -> String {
        let mut stream = TcpStream::connect(addr).expect("connects to local server");
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .expect("sets read timeout");
        stream
            .write_all(request.as_bytes())
            .expect("writes request");
        let mut response = Vec::new();
        let mut chunk = [0_u8; 4096];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(count) => response.extend_from_slice(&chunk[..count]),
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
                        && !response.is_empty() =>
                {
                    break;
                }
                Err(error) => panic!("reads response: {error}"),
            }
        }

        String::from_utf8(response).expect("response is utf8")
    }

    fn unique_temp_db_path() -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock is after unix epoch")
            .as_nanos();
        std::env::temp_dir().join(format!("community-ai-harness-ui-test-{nanos}.sqlite3"))
    }
}

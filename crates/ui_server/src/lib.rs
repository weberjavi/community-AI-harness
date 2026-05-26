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
use harness_domain::{AgeBand, AppSettings, CloudProviderConfig, HistoryMode, RawUserInput};
use harness_guardrails::{evaluate_input, InputDecision, LocalDetectors};
use harness_local_store::{InstalledGuardrailPack, SettingsStore};
use harness_model_runtime::ApiKeyStore;
use harness_packs::{
    compose_policy_stack, import_pack_yaml, load_official_packs, ActivePolicyStack, GuardrailPack,
    PackSource, PackTrustLevel,
};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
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
    api_key_store: Arc<dyn ApiKeyStore>,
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
    let api_key_store = default_api_key_store()?;
    let session_token = generate_session_token();
    let base_url = format!("http://127.0.0.1:{}", local_addr.port());
    let state = Arc::new(ServerState {
        store,
        security: RequestSecurity {
            local_addr,
            base_url: base_url.clone(),
            session_token: session_token.clone(),
        },
        api_key_store,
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

fn default_api_key_store() -> Result<Arc<dyn ApiKeyStore>> {
    #[cfg(test)]
    {
        Ok(Arc::new(harness_model_runtime::InMemoryApiKeyStore::new()))
    }

    #[cfg(not(test))]
    {
        Ok(Arc::new(harness_model_runtime::KeychainApiKeyStore::new()?))
    }
}

fn router(state: Arc<ServerState>) -> Router {
    Router::new()
        .route("/", get(chat_page))
        .route("/settings", get(settings_page))
        .route("/packs", get(packs_page))
        .route("/api/settings", get(read_settings).post(write_settings))
        .route(
            "/api/cloud-provider",
            get(read_cloud_provider).post(save_cloud_provider),
        )
        .route("/api/scan", get(method_not_allowed).post(scan_user_input))
        .route("/api/packs", get(read_packs))
        .route(
            "/api/packs/import",
            get(method_not_allowed).post(import_pack),
        )
        .route(
            "/api/packs/activation",
            get(method_not_allowed).post(set_pack_activation),
        )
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
    let provider = build_cloud_provider_response(&state)?;
    Ok(Html(render_settings_page(
        &settings,
        &provider,
        &state.security,
    )))
}

async fn packs_page(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Result<Html<String>, UiError> {
    state.security.require_read(&headers)?;
    let response = build_pack_list_response(&state.store)?;
    Ok(Html(render_packs_page(&response, &state.security)))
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

async fn read_cloud_provider(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Result<Json<CloudProviderResponse>, UiError> {
    state.security.require_read(&headers)?;
    Ok(Json(build_cloud_provider_response(&state)?))
}

async fn save_cloud_provider(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(request): Json<CloudProviderRequest>,
) -> Result<Json<CloudProviderResponse>, UiError> {
    state.security.require_mutation(&headers)?;

    let config = CloudProviderConfig {
        provider_id: request.provider_id,
        display_name: request.display_name,
        kind: request.kind,
        base_url: request.base_url,
        model: request.model,
        enabled: request.enabled,
    };
    config
        .validate()
        .map_err(|error| UiError::bad_request(error.to_string()))?;
    state.store.save_cloud_provider_config(&config)?;

    if let Some(api_key) = request
        .api_key
        .as_ref()
        .map(|key| key.trim())
        .filter(|key| !key.is_empty())
    {
        state
            .api_key_store
            .save_api_key(&config.provider_id, api_key)
            .map_err(|error| UiError::internal(error.to_string()))?;
    }

    let mut settings = state.store.load_settings()?;
    settings.profile.cloud_mode_allowed = config.enabled;
    settings.profile.selected_provider_id = if config.enabled {
        Some(config.provider_id.clone())
    } else {
        None
    };
    state.store.save_settings(&settings)?;

    Ok(Json(build_cloud_provider_response(&state)?))
}

async fn scan_user_input(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(request): Json<ScanRequest>,
) -> Result<Json<InputDecision>, UiError> {
    state.security.require_mutation(&headers)?;
    let policy = build_active_policy_stack(&state.store)?;
    let input = RawUserInput::new(request.message);
    let findings = LocalDetectors.scan_input(&input);

    Ok(Json(evaluate_input(input, findings, &policy)))
}

async fn read_packs(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Result<Json<PackListResponse>, UiError> {
    state.security.require_read(&headers)?;
    Ok(Json(build_pack_list_response(&state.store)?))
}

async fn import_pack(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(request): Json<ImportPackRequest>,
) -> Result<Json<PackListResponse>, UiError> {
    state.security.require_mutation(&headers)?;

    let validated = import_pack_yaml(
        &request.yaml,
        PackTrustLevel::Community,
        PackSource::PastedYaml,
    )
    .map_err(|error| UiError::bad_request(error.to_string()))?;
    state
        .store
        .install_guardrail_pack(&request.yaml, &validated)?;

    Ok(Json(build_pack_list_response(&state.store)?))
}

async fn set_pack_activation(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(request): Json<PackActivationRequest>,
) -> Result<Json<PackListResponse>, UiError> {
    state.security.require_mutation(&headers)?;
    state
        .store
        .set_guardrail_pack_active(&request.id, &request.version, request.active)?;

    Ok(Json(build_pack_list_response(&state.store)?))
}

async fn method_not_allowed() -> StatusCode {
    StatusCode::METHOD_NOT_ALLOWED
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

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CloudProviderRequest {
    provider_id: String,
    display_name: String,
    kind: harness_domain::ProviderKind,
    base_url: String,
    model: String,
    enabled: bool,
    api_key: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct CloudProviderResponse {
    config: CloudProviderConfig,
    has_api_key: bool,
}

#[derive(Debug, Deserialize)]
struct ScanRequest {
    message: String,
}

#[derive(Debug, Deserialize)]
struct ImportPackRequest {
    yaml: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PackActivationRequest {
    id: String,
    version: String,
    active: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PackListResponse {
    official: Vec<PackSummary>,
    imported: Vec<PackSummary>,
    policy_hash: String,
    input_rule_count: usize,
    output_rule_count: usize,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct PackSummary {
    id: String,
    version: String,
    name: String,
    language: String,
    trust_level: PackTrustLevel,
    active: bool,
    safety_floor: bool,
    priority: u16,
    source_sha256: Option<String>,
}

#[derive(Debug)]
struct UiError {
    status: StatusCode,
    message: String,
}

impl UiError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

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

fn build_cloud_provider_response(state: &ServerState) -> Result<CloudProviderResponse> {
    let config = state
        .store
        .load_cloud_provider_config()?
        .unwrap_or_else(CloudProviderConfig::openai_compatible_default);
    let has_api_key = state
        .api_key_store
        .get_api_key(&config.provider_id)
        .map_err(|error| anyhow::anyhow!(error.to_string()))?
        .is_some();

    Ok(CloudProviderResponse {
        config,
        has_api_key,
    })
}

fn build_active_policy_stack(store: &SettingsStore) -> Result<ActivePolicyStack> {
    let settings = store.load_settings()?;
    let official = load_official_packs().context("failed to load official guardrail packs")?;
    let imported = store.list_guardrail_packs()?;

    let cooperative_active = settings
        .profile
        .active_pack_ids
        .iter()
        .any(|pack_id| pack_id == "cooperative_community_lens_es");
    let selected_official = if cooperative_active {
        vec![(
            official.cooperative_community_lens_es.clone(),
            PackTrustLevel::Official,
        )]
    } else {
        Vec::new()
    };
    let selected_imported = imported
        .iter()
        .filter(|pack| pack.active)
        .map(|pack| (pack.pack.clone(), pack.trust_level));

    Ok(compose_policy_stack(
        official.safety_floor_es,
        selected_official
            .into_iter()
            .chain(selected_imported)
            .collect(),
    ))
}

fn build_pack_list_response(store: &SettingsStore) -> Result<PackListResponse> {
    let settings = store.load_settings()?;
    let official = load_official_packs().context("failed to load official guardrail packs")?;
    let imported = store.list_guardrail_packs()?;
    let stack = build_active_policy_stack(store)?;
    let cooperative_active = settings
        .profile
        .active_pack_ids
        .iter()
        .any(|pack_id| pack_id == "cooperative_community_lens_es");

    Ok(PackListResponse {
        official: vec![
            summarize_official_pack(&official.safety_floor_es, true, true),
            summarize_official_pack(
                &official.cooperative_community_lens_es,
                cooperative_active,
                false,
            ),
        ],
        imported: imported.iter().map(summarize_installed_pack).collect(),
        policy_hash: stack.policy_hash,
        input_rule_count: stack.input_rules.len(),
        output_rule_count: stack.output_rules.len(),
    })
}

fn summarize_official_pack(pack: &GuardrailPack, active: bool, safety_floor: bool) -> PackSummary {
    PackSummary {
        id: pack.metadata.id.clone(),
        version: pack.metadata.version.clone(),
        name: pack.metadata.name.clone(),
        language: pack.metadata.language.clone(),
        trust_level: PackTrustLevel::Official,
        active,
        safety_floor,
        priority: pack.spec.priority,
        source_sha256: None,
    }
}

fn summarize_installed_pack(pack: &InstalledGuardrailPack) -> PackSummary {
    PackSummary {
        id: pack.pack.metadata.id.clone(),
        version: pack.pack.metadata.version.clone(),
        name: pack.pack.metadata.name.clone(),
        language: pack.pack.metadata.language.clone(),
        trust_level: pack.trust_level,
        active: pack.active,
        safety_floor: false,
        priority: pack.pack.spec.priority,
        source_sha256: Some(pack.source_sha256.clone()),
    }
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
      <span><a href="/packs">Packs</a> · <a href="/settings">Settings</a></span>
    </nav>

    <section class="notice">
      <strong>LOCAL MODE</strong>: Phase 3 scans prompts locally before any model runtime is connected. No model call is made here.
    </section>

    <section class="panel">
      <p class="eyebrow">Active guardrails</p>
      <h1>Child/privacy safety and transparent values lens</h1>
      <p>Active packs: {active_packs}</p>
      <p>Input is scanned offline for privacy, child-safety, and sensitive-data findings before any future model call.</p>
    </section>

    <section class="panel">
      <h2>Local scanner preview</h2>
      <form id="scan-form">
        <label for="prompt">Message</label>
        <textarea id="prompt" name="message" rows="6" placeholder="Try an email, phone number, school name, or API key"></textarea>
        <button type="submit">Scan locally</button>
        <output id="scan-result" role="status"></output>
      </form>
      <pre id="scan-details" class="scan-details"></pre>
    </section>
  </main>

  <script type="module">
    const token = document.querySelector('meta[name="harness-session"]').content;
    const form = document.getElementById('scan-form');
    const result = document.getElementById('scan-result');
    const details = document.getElementById('scan-details');

    form.addEventListener('submit', async (event) => {{
      event.preventDefault();
      result.textContent = 'Scanning locally…';
      details.textContent = '';

      const response = await fetch('/api/scan', {{
        method: 'POST',
        headers: {{
          'content-type': 'application/json',
          'x-harness-session': token,
        }},
        body: JSON.stringify({{ message: form.message.value }}),
      }});

      if (!response.ok) {{
        result.textContent = await response.text();
        return;
      }}

      const decision = await response.json();
      const categories = decision.findings.map((finding) => finding.category).join(', ') || 'none';
      result.textContent = `Decision: ${{decision.action}} · findings: ${{categories}}`;
      details.textContent = JSON.stringify({{
        action: decision.action,
        message: decision.message,
        safeInput: decision.safeInput,
        findings: decision.findings.map((finding) => ({{
          category: finding.category,
          detectorId: finding.detectorId,
          signalKind: finding.signalKind,
          severity: finding.severity,
          span: finding.span,
        }})),
        matchedRules: decision.matchedRules,
      }}, null, 2);
    }});
  </script>
</body>
</html>"#,
        session_token = escape_html(&security.session_token),
        css = base_css(),
        active_packs = escape_html(&active_packs),
    )
}

fn render_packs_page(response: &PackListResponse, security: &RequestSecurity) -> String {
    let official_rows = response
        .official
        .iter()
        .map(render_pack_row)
        .collect::<Vec<_>>()
        .join("\n");
    let imported_rows = if response.imported.is_empty() {
        "<p>No community packs imported yet.</p>".to_owned()
    } else {
        response
            .imported
            .iter()
            .map(render_imported_pack_card)
            .collect::<Vec<_>>()
            .join("\n")
    };

    format!(
        r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="harness-session" content="{session_token}">
  <title>Guardrail Packs — Community AI Harness</title>
  <script type="module" src="/static/datastar.js"></script>
  <style>{css}</style>
</head>
<body>
  <main class="shell">
    <nav class="topnav">
      <a href="/">← Chat</a>
      <span><strong>Packs</strong> · <a href="/settings">Settings</a></span>
    </nav>

    <section class="notice">
      Safety Floor rules are always active and outrank community packs. Imported YAML packs install inactive until you activate them.
    </section>

    <section class="panel">
      <p class="eyebrow">Active Policy Stack</p>
      <h1>Deterministic pack composition</h1>
      <p><strong>Hash:</strong> <code>{policy_hash}</code></p>
      <p><strong>Rules:</strong> {input_rules} input / {output_rules} output</p>
    </section>

    <section class="panel">
      <h2>Official packs</h2>
      <div class="pack-list">{official_rows}</div>
    </section>

    <section class="panel">
      <h2>Import community YAML pack</h2>
      <form id="pack-import-form">
        <label for="pack-yaml">YAML</label>
        <textarea id="pack-yaml" name="yaml" rows="12" placeholder="apiVersion: safeharness.dev/v1alpha1…"></textarea>
        <button type="submit">Validate and install inactive</button>
        <output id="pack-import-result" role="status"></output>
      </form>
    </section>

    <section class="panel">
      <h2>Imported packs</h2>
      <div class="pack-list">{imported_rows}</div>
    </section>
  </main>

  <script type="module">
    const token = document.querySelector('meta[name="harness-session"]').content;
    const importForm = document.getElementById('pack-import-form');
    const importResult = document.getElementById('pack-import-result');

    importForm.addEventListener('submit', async (event) => {{
      event.preventDefault();
      importResult.textContent = 'Validating…';
      const response = await fetch('/api/packs/import', {{
        method: 'POST',
        headers: {{
          'content-type': 'application/json',
          'x-harness-session': token,
        }},
        body: JSON.stringify({{ yaml: importForm.yaml.value }}),
      }});

      if (!response.ok) {{
        importResult.textContent = await response.text();
        return;
      }}

      importResult.textContent = 'Pack installed inactive. Reloading…';
      location.reload();
    }});

    for (const button of document.querySelectorAll('[data-pack-activation]')) {{
      button.addEventListener('click', async () => {{
        button.disabled = true;
        const response = await fetch('/api/packs/activation', {{
          method: 'POST',
          headers: {{
            'content-type': 'application/json',
            'x-harness-session': token,
          }},
          body: JSON.stringify({{
            id: button.dataset.packId,
            version: button.dataset.packVersion,
            active: button.dataset.packActivation === 'activate',
          }}),
        }});

        if (!response.ok) {{
          alert(await response.text());
          button.disabled = false;
          return;
        }}

        location.reload();
      }});
    }}
  </script>
</body>
</html>"#,
        session_token = escape_html(&security.session_token),
        css = base_css(),
        policy_hash = escape_html(&response.policy_hash),
        input_rules = response.input_rule_count,
        output_rules = response.output_rule_count,
        official_rows = official_rows,
        imported_rows = imported_rows,
    )
}

fn render_pack_row(pack: &PackSummary) -> String {
    let active_label = if pack.active { "active" } else { "inactive" };
    let floor_label = if pack.safety_floor {
        " · Safety Floor"
    } else {
        ""
    };
    format!(
        r#"<article class="pack-card">
  <h3>{name}</h3>
  <p><code>{id}@{version}</code> · {language} · {trust:?}{floor_label}</p>
  <p><strong>Status:</strong> {active_label} · priority {priority}</p>
</article>"#,
        name = escape_html(&pack.name),
        id = escape_html(&pack.id),
        version = escape_html(&pack.version),
        language = escape_html(&pack.language),
        trust = pack.trust_level,
        floor_label = floor_label,
        active_label = active_label,
        priority = pack.priority,
    )
}

fn render_imported_pack_card(pack: &PackSummary) -> String {
    let action = if pack.active {
        "deactivate"
    } else {
        "activate"
    };
    let button_label = if pack.active {
        "Deactivate"
    } else {
        "Activate"
    };
    format!(
        r#"<article class="pack-card">
  <h3>{name}</h3>
  <p><code>{id}@{version}</code> · {language} · {trust:?}</p>
  <p><strong>Status:</strong> {status} · priority {priority}</p>
  <p><strong>SHA-256:</strong> <code>{sha}</code></p>
  <button type="button" data-pack-activation="{action}" data-pack-id="{id}" data-pack-version="{version}">{button_label}</button>
</article>"#,
        name = escape_html(&pack.name),
        id = escape_html(&pack.id),
        version = escape_html(&pack.version),
        language = escape_html(&pack.language),
        trust = pack.trust_level,
        status = if pack.active { "active" } else { "inactive" },
        priority = pack.priority,
        sha = escape_html(pack.source_sha256.as_deref().unwrap_or("unknown")),
        action = action,
        button_label = button_label,
    )
}

fn render_settings_page(
    settings: &AppSettings,
    provider: &CloudProviderResponse,
    security: &RequestSecurity,
) -> String {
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
      <span><a href="/packs">Packs</a> · <strong>Settings</strong></span>
    </nav>

    <section class="notice">
      Settings are stored locally in SQLite. API keys are stored in the OS keychain and never in SQLite.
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
          Allow cloud providers. CLOUD MODE is shown explicitly before model use.
        </label>

        <button type="submit">Save settings</button>
        <output id="save-result" role="status"></output>
      </form>
    </section>

    <section class="panel">
      <p class="eyebrow">Cloud BYOK</p>
      <h2>OpenAI-compatible provider</h2>
      <p><strong>CLOUD MODE:</strong> prompts may be sent to this provider only after local guardrail checks.</p>
      <p>{provider_key_status}</p>
      <form id="cloud-provider-form">
        <input type="hidden" name="providerId" value="{provider_id}">
        <input type="hidden" name="kind" value="open_ai_compatible">

        <label for="provider-name">Display name</label>
        <input id="provider-name" name="displayName" value="{provider_name}">

        <label for="provider-base-url">Base URL</label>
        <input id="provider-base-url" name="baseUrl" value="{provider_base_url}" placeholder="https://api.openai.com/v1">

        <label for="provider-model">Model</label>
        <input id="provider-model" name="model" value="{provider_model}" placeholder="gpt-4o-mini">

        <label for="provider-api-key">API key</label>
        <input id="provider-api-key" name="apiKey" type="password" autocomplete="off" placeholder="Leave blank to keep saved key">

        <label class="checkbox">
          <input id="provider-enabled" name="enabled" type="checkbox" {provider_enabled_checked}>
          Enable this cloud provider
        </label>

        <button type="submit">Save provider</button>
        <output id="cloud-provider-result" role="status"></output>
      </form>
    </section>
  </main>

  <script type="module">
    const token = document.querySelector('meta[name="harness-session"]').content;
    const form = document.getElementById('settings-form');
    const result = document.getElementById('save-result');
    const cloudForm = document.getElementById('cloud-provider-form');
    const cloudResult = document.getElementById('cloud-provider-result');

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

    cloudForm.addEventListener('submit', async (event) => {{
      event.preventDefault();
      cloudResult.textContent = 'Saving provider…';

      const payload = {{
        providerId: cloudForm.providerId.value,
        displayName: cloudForm.displayName.value,
        kind: cloudForm.kind.value,
        baseUrl: cloudForm.baseUrl.value,
        model: cloudForm.model.value,
        enabled: cloudForm.enabled.checked,
        apiKey: cloudForm.apiKey.value || null,
      }};

      const response = await fetch('/api/cloud-provider', {{
        method: 'POST',
        headers: {{
          'content-type': 'application/json',
          'x-harness-session': token,
        }},
        body: JSON.stringify(payload),
      }});

      if (!response.ok) {{
        cloudResult.textContent = await response.text();
        return;
      }}

      const saved = await response.json();
      cloudResult.textContent = saved.hasApiKey
        ? 'Provider saved. API key is in OS keychain.'
        : 'Provider saved without an API key.';
      cloudForm.apiKey.value = '';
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
        provider_id = escape_html(&provider.config.provider_id),
        provider_name = escape_html(&provider.config.display_name),
        provider_base_url = escape_html(&provider.config.base_url),
        provider_model = escape_html(&provider.config.model),
        provider_enabled_checked = checked(provider.config.enabled),
        provider_key_status = if provider.has_api_key {
            "API key saved in OS keychain. Leave blank to keep it."
        } else {
            "No API key saved yet."
        },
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
.pack-list { display: grid; gap: 12px; }
.pack-card { border: 1px solid #e0d6c8; border-radius: 14px; padding: 14px; background: rgba(255,255,255,0.45); }
.pack-card h3 { margin-top: 0; }
.scan-details { overflow: auto; max-height: 420px; border-radius: 12px; padding: 12px; background: rgba(0,0,0,0.05); }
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

    const MINIMAL_PACK: &str = r#"
apiVersion: safeharness.dev/v1alpha1
kind: GuardrailPack
metadata:
  id: local_pack
  name: Local Pack
  version: "0.1.0"
  language: es
  license: CC0
spec:
  priority: 10
  inputRules:
    - id: block_email
      when:
        detectorsAny: [email]
      action: block
"#;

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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cloud_provider_api_saves_key_outside_sqlite() {
        let db_path = unique_temp_db_path();
        let server = spawn(UiServerConfig {
            settings_db_path: db_path.clone(),
        })
        .await
        .expect("server starts");
        let secret = "sk-test-cloud-secret";
        let body = serde_json::json!({
            "providerId": "openai_compatible_default",
            "displayName": "OpenAI-compatible",
            "kind": "open_ai_compatible",
            "baseUrl": "https://api.openai.com/v1",
            "model": "gpt-4o-mini",
            "enabled": true,
            "apiKey": secret,
        })
        .to_string();

        let response = raw_http_request(
            server.local_addr(),
            &format!(
                "POST /api/cloud-provider HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\n{session_header}: {token}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}",
                port = server.local_addr().port(),
                origin = server.base_url(),
                session_header = SESSION_HEADER,
                token = server.session_token(),
                length = body.len(),
            ),
        );

        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {response}"
        );
        assert!(response.contains(r#""hasApiKey":true"#));
        assert!(!response.contains(secret));

        let db_bytes = fs::read(&db_path).expect("database can be read for test assertion");
        let db_text = String::from_utf8_lossy(&db_bytes);
        assert!(!db_text.contains(secret));

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn scan_api_blocks_private_data_without_echoing_raw_value() {
        let db_path = unique_temp_db_path();
        let server = spawn(UiServerConfig {
            settings_db_path: db_path.clone(),
        })
        .await
        .expect("server starts");
        let body = serde_json::json!({ "message": "Mi email es learner@example.com" }).to_string();

        let response = raw_http_request(
            server.local_addr(),
            &format!(
                "POST /api/scan HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\n{session_header}: {token}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}",
                port = server.local_addr().port(),
                origin = server.base_url(),
                session_header = SESSION_HEADER,
                token = server.session_token(),
                length = body.len(),
            ),
        );

        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {response}"
        );
        assert!(response.contains(r#""action":"block""#));
        assert!(response.contains(r#""detectorId":"email""#));
        assert!(!response.contains("learner@example.com"));

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn pack_import_api_installs_inactive_then_activates() {
        let db_path = unique_temp_db_path();
        let server = spawn(UiServerConfig {
            settings_db_path: db_path.clone(),
        })
        .await
        .expect("server starts");
        let import_body = serde_json::json!({ "yaml": MINIMAL_PACK }).to_string();

        let imported = raw_http_request(
            server.local_addr(),
            &format!(
                "POST /api/packs/import HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\n{session_header}: {token}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{import_body}",
                port = server.local_addr().port(),
                origin = server.base_url(),
                session_header = SESSION_HEADER,
                token = server.session_token(),
                length = import_body.len(),
            ),
        );
        assert!(
            imported.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {imported}"
        );
        assert!(imported.contains("local_pack"));
        assert!(imported.contains(r#""active":false"#));

        let activation_body = r#"{"id":"local_pack","version":"0.1.0","active":true}"#;
        let activated = raw_http_request(
            server.local_addr(),
            &format!(
                "POST /api/packs/activation HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\n{session_header}: {token}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{activation_body}",
                port = server.local_addr().port(),
                origin = server.base_url(),
                session_header = SESSION_HEADER,
                token = server.session_token(),
                length = activation_body.len(),
            ),
        );
        assert!(
            activated.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {activated}"
        );
        assert!(activated.contains(r#""active":true"#));
        assert!(activated.contains("policyHash"));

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

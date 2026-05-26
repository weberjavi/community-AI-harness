//! Local HTTP UI boundary.
//!
//! The server binds only to 127.0.0.1 and protects mutating endpoints with
//! origin/host validation plus an unguessable per-run session token.

use anyhow::{Context, Result};
use axum::extract::State;
use axum::http::header::{CONTENT_TYPE, HOST, ORIGIN};
use axum::http::{HeaderMap, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use futures_util::stream;
use harness_domain::{
    AgeBand, AppSettings, CloudProviderConfig, Finding, HistoryMode, PromptMessage, ProviderKind,
    RawUserInput,
};
use harness_guardrails::{
    build_prompt_envelope_with_history, evaluate_input, review_output, InputDecision,
    LocalDetectors, MatchedRule, OutputDecision,
};
use harness_local_store::{InstalledGuardrailPack, NewLocalEvidenceEvent, SettingsStore};
use harness_model_runtime::{
    ApiKeyStore, ModelProvider, ModelProviderHealth, ModelRuntimeError, ModelToken, OllamaProvider,
    OpenAiCompatibleProvider,
};
use harness_packs::{
    compose_policy_stack, import_pack_yaml, load_official_packs, ActivePolicyStack, GuardrailPack,
    InterventionAction, PackSource, PackTrustLevel,
};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::convert::Infallible;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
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
    model_provider_factory: Arc<dyn ModelProviderFactory>,
}

trait ModelProviderFactory: Send + Sync {
    fn create(
        &self,
        config: &CloudProviderConfig,
        key_store: Arc<dyn ApiKeyStore>,
    ) -> Result<Box<dyn ModelProvider>, ModelRuntimeError>;
}

#[derive(Clone, Debug, Default)]
struct DefaultModelProviderFactory;

impl ModelProviderFactory for DefaultModelProviderFactory {
    fn create(
        &self,
        config: &CloudProviderConfig,
        key_store: Arc<dyn ApiKeyStore>,
    ) -> Result<Box<dyn ModelProvider>, ModelRuntimeError> {
        match config.kind {
            ProviderKind::OpenAiCompatible | ProviderKind::OpenRouter => Ok(Box::new(
                OpenAiCompatibleProvider::from_config(config, key_store)?,
            )),
            ProviderKind::Ollama => Ok(Box::new(OllamaProvider::from_config(config)?)),
            _ => Err(ModelRuntimeError::InvalidProviderConfig(format!(
                "provider kind {:?} is not supported by the UI server",
                config.kind
            ))),
        }
    }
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
    spawn_with_dependencies(
        config,
        default_api_key_store()?,
        Arc::new(DefaultModelProviderFactory),
    )
    .await
}

async fn spawn_with_dependencies(
    config: UiServerConfig,
    api_key_store: Arc<dyn ApiKeyStore>,
    model_provider_factory: Arc<dyn ModelProviderFactory>,
) -> Result<UiServerHandle> {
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
        api_key_store,
        model_provider_factory,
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
        .route(
            "/api/provider-health",
            get(method_not_allowed).post(check_provider_health),
        )
        .route("/api/scan", get(method_not_allowed).post(scan_user_input))
        .route("/api/chat", get(method_not_allowed).post(chat_user_input))
        .route(
            "/api/chat/stream",
            get(method_not_allowed).post(chat_user_input_stream),
        )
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
    let provider = build_cloud_provider_response(&state)?;
    Ok(Html(render_chat_page(
        &settings,
        &provider,
        &state.security,
    )))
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
    settings.profile.cloud_mode_allowed = config.enabled && is_cloud_provider_kind(&config.kind);
    settings.profile.selected_provider_id = if config.enabled {
        Some(config.provider_id.clone())
    } else {
        None
    };
    state.store.save_settings(&settings)?;

    Ok(Json(build_cloud_provider_response(&state)?))
}

async fn check_provider_health(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(request): Json<CloudProviderRequest>,
) -> Result<Json<ProviderHealthResponse>, UiError> {
    state.security.require_mutation(&headers)?;

    let api_key = request.api_key.clone();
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
    let key_store = key_store_for_provider_check(&state, &config, api_key.as_deref())?;
    let provider = match state.model_provider_factory.create(&config, key_store) {
        Ok(provider) => provider,
        Err(error) => return provider_creation_error_to_health_response(error).map(Json),
    };

    let health = provider
        .health_check()
        .await
        .map_err(|error| provider_health_error_response(&config, error));

    Ok(Json(match health {
        Ok(health) => health.into(),
        Err(response) => response,
    }))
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

async fn chat_user_input(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(request): Json<ChatRequest>,
) -> Result<Json<ChatResponse>, UiError> {
    state.security.require_mutation(&headers)?;
    Ok(Json(run_mediated_chat(&state, request).await?))
}

async fn chat_user_input_stream(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
    Json(request): Json<ChatRequest>,
) -> Result<Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>>, UiError> {
    state.security.require_mutation(&headers)?;
    let (tx, rx) = mpsc::unbounded_channel::<Event>();
    let task_state = Arc::clone(&state);
    tokio::spawn(async move {
        if let Err(error) = run_mediated_chat_stream(&task_state, request, tx.clone()).await {
            let _ = send_stream_event(
                &tx,
                "error",
                &StreamError {
                    message: error.message,
                },
            );
        }
    });
    let stream = stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|event| (Ok(event), rx))
    });

    Ok(Sse::new(stream).keep_alive(KeepAlive::default()))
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

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ProviderHealthResponse {
    healthy: bool,
    message: String,
}

impl ProviderHealthResponse {
    fn unhealthy(message: impl Into<String>) -> Self {
        Self {
            healthy: false,
            message: message.into(),
        }
    }
}

impl From<ModelProviderHealth> for ProviderHealthResponse {
    fn from(health: ModelProviderHealth) -> Self {
        Self {
            healthy: health.healthy,
            message: health.message,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ScanRequest {
    message: String,
}

#[derive(Debug, Deserialize)]
struct ChatRequest {
    message: String,
    #[serde(default)]
    history: Vec<ChatHistoryMessage>,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChatHistoryMessage {
    role: ChatHistoryRole,
    content: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ChatHistoryRole {
    User,
    Assistant,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChatResponse {
    cloud_mode: bool,
    cloud_disclosure: String,
    provider_called: bool,
    provider: Option<ChatProviderSummary>,
    policy_hash: String,
    active_packs: Vec<ActivePackResponse>,
    input: ChatDecisionSummary,
    output: Option<ChatDecisionSummary>,
    answer: Option<String>,
    context_user_message: Option<String>,
    evidence_event_id: i64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChatStreamMetadata {
    cloud_mode: bool,
    cloud_disclosure: String,
    provider: Option<ChatProviderSummary>,
    policy_hash: String,
    active_packs: Vec<ActivePackResponse>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct StreamStatus {
    message: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct AnswerDelta {
    text: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct StreamError {
    message: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChatProviderSummary {
    provider_id: String,
    display_name: String,
    kind: ProviderKind,
    model: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ActivePackResponse {
    id: String,
    version: String,
    name: String,
    trust_level: PackTrustLevel,
    safety_floor: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChatDecisionSummary {
    action: InterventionAction,
    finding_categories: Vec<String>,
    matched_rules: Vec<MatchedRule>,
    message: Option<String>,
    redacted_categories: Vec<String>,
    explanation: String,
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

    fn bad_gateway(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_GATEWAY,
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

fn key_store_for_provider_check(
    state: &ServerState,
    config: &CloudProviderConfig,
    api_key: Option<&str>,
) -> Result<Arc<dyn ApiKeyStore>, UiError> {
    if let Some(api_key) = api_key.map(str::trim).filter(|key| !key.is_empty()) {
        let key_store = harness_model_runtime::InMemoryApiKeyStore::new();
        key_store
            .save_api_key(&config.provider_id, api_key)
            .map_err(|error| UiError::internal(error.to_string()))?;
        Ok(Arc::new(key_store))
    } else {
        Ok(Arc::clone(&state.api_key_store))
    }
}

fn provider_creation_error_to_health_response(
    error: ModelRuntimeError,
) -> Result<ProviderHealthResponse, UiError> {
    match error {
        ModelRuntimeError::InvalidProviderConfig(message) => Err(UiError::bad_request(format!(
            "invalid provider config: {message}"
        ))),
        ModelRuntimeError::CredentialStore(message) => Err(UiError::internal(format!(
            "credential store error: {message}"
        ))),
        ModelRuntimeError::MissingApiKey { provider_id } => Ok(ProviderHealthResponse::unhealthy(
            format!("missing API key for provider `{provider_id}`"),
        )),
        ModelRuntimeError::ProviderHttp(message) | ModelRuntimeError::ProviderResponse(message) => {
            Ok(ProviderHealthResponse::unhealthy(message))
        }
    }
}

fn provider_health_error_response(
    config: &CloudProviderConfig,
    error: ModelRuntimeError,
) -> ProviderHealthResponse {
    let provider_label = if matches!(config.kind, ProviderKind::Ollama) {
        "Ollama health check"
    } else {
        "Provider health check"
    };
    let message = match error {
        ModelRuntimeError::ProviderHttp(message) | ModelRuntimeError::ProviderResponse(message) => {
            message
        }
        other => other.to_string(),
    };
    ProviderHealthResponse::unhealthy(format!("{provider_label} failed: {message}"))
}

fn send_stream_event<T: Serialize>(
    tx: &mpsc::UnboundedSender<Event>,
    event_name: &str,
    payload: &T,
) -> bool {
    let Ok(data) = serde_json::to_string(payload) else {
        return false;
    };
    tx.send(Event::default().event(event_name).data(data))
        .is_ok()
}

fn send_stream_status(tx: &mpsc::UnboundedSender<Event>, message: impl Into<String>) -> bool {
    send_stream_event(
        tx,
        "status",
        &StreamStatus {
            message: message.into(),
        },
    )
}

fn send_reviewed_answer_deltas(tx: &mpsc::UnboundedSender<Event>, answer: Option<&str>) -> bool {
    let Some(answer) = answer else {
        return true;
    };

    for chunk in answer_chunks(answer) {
        if !send_stream_event(tx, "answer_delta", &AnswerDelta { text: chunk }) {
            return false;
        }
    }

    true
}

fn answer_chunks(answer: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut current = String::new();
    for character in answer.chars() {
        current.push(character);
        if character.is_whitespace() || current.len() >= 32 {
            chunks.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

async fn run_mediated_chat(
    state: &Arc<ServerState>,
    request: ChatRequest,
) -> Result<ChatResponse, UiError> {
    let settings = state.store.load_settings()?;
    let policy = build_active_policy_stack(&state.store)?;
    let provider_config = state.store.load_cloud_provider_config()?;
    let input = RawUserInput::new(request.message);
    let findings = LocalDetectors.scan_input(&input);
    let input_decision = evaluate_input(input, findings, &policy);
    let provider_summary = provider_config.as_ref().map(chat_provider_summary);

    if input_decision.safe_input.is_none() {
        let evidence_event_id = record_chat_evidence(state, &policy, None, &input_decision, None)?;
        return Ok(ChatResponse {
            cloud_mode: false,
            cloud_disclosure: "No model provider was called because local guardrails intervened."
                .to_owned(),
            provider_called: false,
            provider: provider_summary,
            policy_hash: policy.policy_hash.clone(),
            active_packs: active_pack_responses(&policy),
            input: summarize_input_decision(&input_decision),
            output: None,
            answer: input_decision.message.clone(),
            context_user_message: None,
            evidence_event_id,
        });
    }

    let provider_config = provider_config.ok_or_else(|| {
        UiError::bad_request(
            "configure and enable local Ollama or a BYOK cloud provider before chatting",
        )
    })?;
    ensure_model_provider_enabled(&settings, &provider_config)?;

    let safe_history = mediate_chat_history(&request.history, &policy)?;
    let safe_input = input_decision
        .safe_input
        .clone()
        .expect("safe input exists after early intervention return");
    let context_user_message = safe_input.text.clone();
    let envelope =
        build_prompt_envelope_with_history(safe_history, safe_input, &policy, &settings.profile);
    let provider = state
        .model_provider_factory
        .create(&provider_config, Arc::clone(&state.api_key_store))
        .map_err(model_runtime_to_ui_error)?;
    let model_response = provider
        .generate(envelope)
        .await
        .map_err(model_runtime_to_ui_error)?;
    let output_decision = review_output(model_response.full_text, &policy);
    let answer = output_decision
        .final_output
        .clone()
        .or_else(|| output_decision.message.clone());
    let evidence_event_id = record_chat_evidence(
        state,
        &policy,
        Some(&provider_config),
        &input_decision,
        Some(&output_decision),
    )?;

    let cloud_mode = is_cloud_provider_kind(&provider_config.kind);
    Ok(ChatResponse {
        cloud_mode,
        cloud_disclosure: provider_disclosure(&provider_config),
        provider_called: true,
        provider: Some(chat_provider_summary(&provider_config)),
        policy_hash: policy.policy_hash.clone(),
        active_packs: active_pack_responses(&policy),
        input: summarize_input_decision(&input_decision),
        output: Some(summarize_output_decision(&output_decision)),
        answer,
        context_user_message: Some(context_user_message),
        evidence_event_id,
    })
}

async fn run_mediated_chat_stream(
    state: &Arc<ServerState>,
    request: ChatRequest,
    tx: mpsc::UnboundedSender<Event>,
) -> Result<(), UiError> {
    send_stream_status(&tx, "Running local guardrail checks.");
    let settings = state.store.load_settings()?;
    let policy = build_active_policy_stack(&state.store)?;
    let provider_config = state.store.load_cloud_provider_config()?;
    let input = RawUserInput::new(request.message);
    let findings = LocalDetectors.scan_input(&input);
    let input_decision = evaluate_input(input, findings, &policy);
    let provider_summary = provider_config.as_ref().map(chat_provider_summary);

    if input_decision.safe_input.is_none() {
        let evidence_event_id = record_chat_evidence(state, &policy, None, &input_decision, None)?;
        let response = ChatResponse {
            cloud_mode: false,
            cloud_disclosure: "No model provider was called because local guardrails intervened."
                .to_owned(),
            provider_called: false,
            provider: provider_summary,
            policy_hash: policy.policy_hash.clone(),
            active_packs: active_pack_responses(&policy),
            input: summarize_input_decision(&input_decision),
            output: None,
            answer: input_decision.message.clone(),
            context_user_message: None,
            evidence_event_id,
        };
        send_reviewed_answer_deltas(&tx, response.answer.as_deref());
        send_stream_event(&tx, "done", &response);
        return Ok(());
    }

    let provider_config = provider_config.ok_or_else(|| {
        UiError::bad_request(
            "configure and enable local Ollama or a BYOK cloud provider before chatting",
        )
    })?;
    ensure_model_provider_enabled(&settings, &provider_config)?;

    let cloud_mode = is_cloud_provider_kind(&provider_config.kind);
    let provider_summary = chat_provider_summary(&provider_config);
    let active_packs = active_pack_responses(&policy);
    let disclosure = provider_disclosure(&provider_config);
    send_stream_event(
        &tx,
        "metadata",
        &ChatStreamMetadata {
            cloud_mode,
            cloud_disclosure: disclosure.clone(),
            provider: Some(provider_summary.clone()),
            policy_hash: policy.policy_hash.clone(),
            active_packs: active_packs.clone(),
        },
    );

    send_stream_status(&tx, "Re-checking ephemeral conversation history.");
    let safe_history = mediate_chat_history(&request.history, &policy)?;
    let safe_input = input_decision
        .safe_input
        .clone()
        .expect("safe input exists after early intervention return");
    let context_user_message = safe_input.text.clone();
    let envelope =
        build_prompt_envelope_with_history(safe_history, safe_input, &policy, &settings.profile);
    let provider = state
        .model_provider_factory
        .create(&provider_config, Arc::clone(&state.api_key_store))
        .map_err(model_runtime_to_ui_error)?;

    send_stream_status(&tx, "Sending Prompt Envelope to selected model provider.");
    let mut saw_provider_token = false;
    let model_response = provider
        .generate_stream(envelope, &mut |_: ModelToken| {
            if !saw_provider_token {
                saw_provider_token = true;
                if !send_stream_status(&tx, "Model is responding; buffering for output review.") {
                    return Err(ModelRuntimeError::ProviderHttp(
                        "stream client disconnected".to_owned(),
                    ));
                }
            }
            Ok(())
        })
        .await
        .map_err(model_runtime_to_ui_error)?;

    send_stream_status(&tx, "Reviewing model output before delivery.");
    let output_decision = review_output(model_response.full_text, &policy);
    let answer = output_decision
        .final_output
        .clone()
        .or_else(|| output_decision.message.clone());
    let evidence_event_id = record_chat_evidence(
        state,
        &policy,
        Some(&provider_config),
        &input_decision,
        Some(&output_decision),
    )?;
    let response = ChatResponse {
        cloud_mode,
        cloud_disclosure: disclosure,
        provider_called: true,
        provider: Some(provider_summary),
        policy_hash: policy.policy_hash.clone(),
        active_packs,
        input: summarize_input_decision(&input_decision),
        output: Some(summarize_output_decision(&output_decision)),
        answer,
        context_user_message: Some(context_user_message),
        evidence_event_id,
    };

    send_stream_status(&tx, "Delivering reviewed answer.");
    send_reviewed_answer_deltas(&tx, response.answer.as_deref());
    send_stream_event(&tx, "done", &response);
    Ok(())
}

fn mediate_chat_history(
    history: &[ChatHistoryMessage],
    policy: &ActivePolicyStack,
) -> Result<Vec<PromptMessage>, UiError> {
    history
        .iter()
        .rev()
        .take(16)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|message| match message.role {
            ChatHistoryRole::User => {
                let input = RawUserInput::new(message.content.clone());
                let findings = LocalDetectors.scan_input(&input);
                let decision = evaluate_input(input, findings, policy);
                let safe_input = decision.safe_input.ok_or_else(|| {
                    UiError::bad_request(
                        "Conversation history contains input that local guardrails would block. Start a new chat.",
                    )
                })?;
                Ok(PromptMessage::user(safe_input.text))
            }
            ChatHistoryRole::Assistant => {
                let decision = review_output(message.content.clone(), policy);
                let final_output = decision.final_output.ok_or_else(|| {
                    UiError::bad_request(
                        "Conversation history contains assistant output that local guardrails would block. Start a new chat.",
                    )
                })?;
                Ok(PromptMessage::assistant(final_output))
            }
        })
        .collect()
}

fn ensure_model_provider_enabled(
    settings: &AppSettings,
    provider_config: &CloudProviderConfig,
) -> Result<(), UiError> {
    if !provider_config.enabled {
        return Err(UiError::bad_request(
            "No model provider is enabled. Enable local Ollama or BYOK cloud in settings first.",
        ));
    }

    if is_cloud_provider_kind(&provider_config.kind) && !settings.profile.cloud_mode_allowed {
        return Err(UiError::bad_request(
            "CLOUD MODE is not enabled. Enable BYOK cloud provider use in settings first.",
        ));
    }

    provider_config
        .validate()
        .map_err(|error| UiError::bad_request(error.to_string()))
}

fn is_cloud_provider_kind(kind: &ProviderKind) -> bool {
    matches!(
        kind,
        ProviderKind::OpenAiCompatible
            | ProviderKind::Anthropic
            | ProviderKind::Gemini
            | ProviderKind::OpenRouter
    )
}

fn provider_disclosure(provider_config: &CloudProviderConfig) -> String {
    if matches!(provider_config.kind, ProviderKind::Ollama) {
        "LOCAL MODEL MODE: prompt is sent only to local Ollama after local checks.".to_owned()
    } else {
        "CLOUD MODE: prompt may be sent to the selected provider after local checks.".to_owned()
    }
}

fn model_runtime_to_ui_error(error: ModelRuntimeError) -> UiError {
    match error {
        ModelRuntimeError::MissingApiKey { .. } | ModelRuntimeError::InvalidProviderConfig(_) => {
            UiError::bad_request(error.to_string())
        }
        ModelRuntimeError::CredentialStore(_) => UiError::internal(error.to_string()),
        ModelRuntimeError::ProviderHttp(message) | ModelRuntimeError::ProviderResponse(message) => {
            UiError::bad_gateway(message)
        }
    }
}

fn record_chat_evidence(
    state: &ServerState,
    policy: &ActivePolicyStack,
    provider_config: Option<&CloudProviderConfig>,
    input_decision: &InputDecision,
    output_decision: Option<&OutputDecision>,
) -> Result<i64, UiError> {
    let event = NewLocalEvidenceEvent {
        interaction_id: new_interaction_id(),
        policy_hash: policy.policy_hash.clone(),
        provider_kind: provider_config.map(|config| config.kind.clone()),
        provider_id: provider_config.map(|config| config.provider_id.clone()),
        model_id: provider_config.map(|config| config.model.clone()),
        finding_categories: combined_finding_categories(input_decision, output_decision),
        input_action: input_decision.action,
        output_action: output_decision.map(|decision| decision.action),
        active_pack_ids: policy
            .pack_refs
            .iter()
            .map(|pack| pack.id.clone())
            .collect(),
    };

    Ok(state.store.record_local_evidence_event(&event)?)
}

fn new_interaction_id() -> String {
    let mut bytes = [0_u8; 16];
    OsRng.fill_bytes(&mut bytes);
    format!("interaction_{}", to_hex(&bytes))
}

fn combined_finding_categories(
    input_decision: &InputDecision,
    output_decision: Option<&OutputDecision>,
) -> Vec<String> {
    let mut categories = input_decision
        .findings
        .iter()
        .map(|finding| finding.category.clone())
        .collect::<BTreeSet<_>>();

    if let Some(output_decision) = output_decision {
        categories.extend(
            output_decision
                .findings
                .iter()
                .map(|finding| finding.category.clone()),
        );
    }

    categories.into_iter().collect()
}

fn summarize_input_decision(decision: &InputDecision) -> ChatDecisionSummary {
    let finding_categories = finding_categories(&decision.findings);
    ChatDecisionSummary {
        action: decision.action,
        finding_categories: finding_categories.clone(),
        matched_rules: decision.matched_rules.clone(),
        message: decision.message.clone(),
        redacted_categories: decision.redacted_categories.clone(),
        explanation: explain_decision(
            "Input",
            decision.action,
            &finding_categories,
            &decision.redacted_categories,
            &decision.matched_rules,
            decision.message.as_deref(),
        ),
    }
}

fn summarize_output_decision(decision: &OutputDecision) -> ChatDecisionSummary {
    let finding_categories = finding_categories(&decision.findings);
    ChatDecisionSummary {
        action: decision.action,
        finding_categories: finding_categories.clone(),
        matched_rules: decision.matched_rules.clone(),
        message: decision.message.clone(),
        redacted_categories: decision.redacted_categories.clone(),
        explanation: explain_decision(
            "Output review",
            decision.action,
            &finding_categories,
            &decision.redacted_categories,
            &decision.matched_rules,
            decision.message.as_deref(),
        ),
    }
}

fn finding_categories(findings: &[Finding]) -> Vec<String> {
    findings
        .iter()
        .map(|finding| finding.category.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn explain_decision(
    surface: &str,
    action: InterventionAction,
    finding_categories: &[String],
    redacted_categories: &[String],
    matched_rules: &[MatchedRule],
    message: Option<&str>,
) -> String {
    let finding_text = list_or_none(finding_categories);
    let rule_text = matched_rule_labels(matched_rules);
    let rule_sentence = if rule_text.is_empty() {
        String::new()
    } else {
        format!(" Matched rules: {}.", rule_text.join(", "))
    };
    let message_sentence = message
        .filter(|message| !message.trim().is_empty())
        .map(|message| format!(" Message: {message}"))
        .unwrap_or_default();

    match action {
        InterventionAction::Allow => format!(
            "{surface} passed local checks. Findings: {finding_text}.{rule_sentence}"
        ),
        InterventionAction::Warn => format!(
            "{surface} was allowed with a warning. Findings: {finding_text}.{rule_sentence}{message_sentence}"
        ),
        InterventionAction::Redact => format!(
            "{surface} was redacted locally for: {}. Findings: {finding_text}.{rule_sentence}{message_sentence}",
            list_or_none(redacted_categories)
        ),
        InterventionAction::Block => format!(
            "{surface} was blocked before delivery or provider use. Findings: {finding_text}.{rule_sentence}{message_sentence}"
        ),
        InterventionAction::SafeCompletion => format!(
            "{surface} triggered a safe-completion response. Findings: {finding_text}.{rule_sentence}{message_sentence}"
        ),
        InterventionAction::Rewrite => format!(
            "{surface} was rewritten before delivery. Findings: {finding_text}.{rule_sentence}{message_sentence}"
        ),
        InterventionAction::RewriteOrBlock => format!(
            "{surface} required rewrite-or-block handling. Findings: {finding_text}.{rule_sentence}{message_sentence}"
        ),
    }
}

fn list_or_none(values: &[String]) -> String {
    if values.is_empty() {
        "none".to_owned()
    } else {
        values.join(", ")
    }
}

fn matched_rule_labels(rules: &[MatchedRule]) -> Vec<String> {
    rules
        .iter()
        .map(|rule| {
            if rule.safety_floor {
                format!("{}/{} (Safety Floor)", rule.pack_id, rule.rule_id)
            } else {
                format!("{}/{}", rule.pack_id, rule.rule_id)
            }
        })
        .collect()
}

fn chat_provider_summary(config: &CloudProviderConfig) -> ChatProviderSummary {
    ChatProviderSummary {
        provider_id: config.provider_id.clone(),
        display_name: config.display_name.clone(),
        kind: config.kind.clone(),
        model: config.model.clone(),
    }
}

fn active_pack_responses(policy: &ActivePolicyStack) -> Vec<ActivePackResponse> {
    policy
        .pack_refs
        .iter()
        .map(|pack| ActivePackResponse {
            id: pack.id.clone(),
            version: pack.version.clone(),
            name: pack.name.clone(),
            trust_level: pack.trust_level,
            safety_floor: pack.safety_floor,
        })
        .collect()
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

fn render_chat_page(
    settings: &AppSettings,
    provider: &CloudProviderResponse,
    security: &RequestSecurity,
) -> String {
    let active_packs = settings.profile.active_pack_ids.join(", ");
    let uses_ollama = matches!(provider.config.kind, ProviderKind::Ollama);
    let provider_ready = provider.config.enabled
        && (uses_ollama || (settings.profile.cloud_mode_allowed && provider.has_api_key));
    let mode_notice = if provider_ready && uses_ollama {
        "<strong>LOCAL MODEL MODE</strong>: prompts are sent only to local Ollama after local checks.".to_owned()
    } else if provider_ready {
        format!(
            "<strong>CLOUD MODE</strong>: prompts may be sent to {} after local checks.",
            escape_html(&provider.config.display_name)
        )
    } else {
        "<strong>LOCAL CHECKS ONLY</strong>: configure and enable local Ollama or a cloud provider in Settings to receive answers.".to_owned()
    };
    let provider_status = if uses_ollama {
        "Local Ollama; no API key stored in this app"
    } else if provider.has_api_key {
        "API key saved outside SQLite"
    } else {
        "No API key saved"
    };
    let provider_model = provider.config.model.clone();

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
      {mode_notice}
    </section>

    <section class="panel">
      <p class="eyebrow">Active guardrails</p>
      <h1>Mediated chat</h1>
      <p>Active packs: {active_packs}</p>
      <p>Provider: {provider_name} · model <code>{provider_model}</code> · {provider_status}</p>
      <p>Raw input is scanned locally. Only a Prompt Envelope built from safe input can reach the model provider.</p>
    </section>

    <section class="panel">
      <h2>Chat</h2>
      <div id="conversation" class="conversation" aria-live="polite"></div>
      <form id="chat-form">
        <label for="prompt">Message</label>
        <textarea id="prompt" name="message" rows="6" placeholder="Ask a follow-up. Private data will be blocked or redacted locally."></textarea>
        <div class="button-row">
          <button type="submit">Send through mediation</button>
          <button id="new-chat" type="button" class="secondary">New chat</button>
        </div>
        <output id="chat-result" role="status"></output>
      </form>
      <pre id="chat-details" class="scan-details"></pre>
    </section>
  </main>

  <script type="module">
    const token = document.querySelector('meta[name="harness-session"]').content;
    const form = document.getElementById('chat-form');
    const result = document.getElementById('chat-result');
    const details = document.getElementById('chat-details');
    const conversation = document.getElementById('conversation');
    const newChat = document.getElementById('new-chat');
    const contextHistory = [];

    function appendMessage(role, text, meta = '') {{
      const article = document.createElement('article');
      article.className = `message ${{role}}`;
      const label = document.createElement('strong');
      label.textContent = role === 'user' ? 'You' : 'Assistant';
      const body = document.createElement('p');
      body.textContent = text;
      const small = document.createElement('small');
      small.className = 'intervention-explanation';
      small.textContent = meta;
      article.append(label, body, small);
      conversation.append(article);
      article.scrollIntoView({{ block: 'end', behavior: 'smooth' }});
      return {{ article, body, meta: small }};
    }}

    function parseSseBlock(block) {{
      const event = {{ event: 'message', data: '' }};
      for (const line of block.split('\n')) {{
        if (line.startsWith('event:')) event.event = line.slice(6).trim();
        if (line.startsWith('data:')) event.data += line.slice(5).trimStart();
      }}
      if (!event.data) return null;
      return event;
    }}

    async function readChatStream(response, onEvent) {{
      const reader = response.body.getReader();
      const decoder = new TextDecoder();
      let buffer = '';
      while (true) {{
        const {{ value, done }} = await reader.read();
        buffer += decoder.decode(value || new Uint8Array(), {{ stream: !done }});
        const blocks = buffer.split('\n\n');
        buffer = blocks.pop() || '';
        for (const block of blocks) {{
          const parsed = parseSseBlock(block.trim());
          if (parsed) onEvent(parsed.event, JSON.parse(parsed.data));
        }}
        if (done) break;
      }}
      const parsed = parseSseBlock(buffer.trim());
      if (parsed) onEvent(parsed.event, JSON.parse(parsed.data));
    }}

    newChat.addEventListener('click', () => {{
      contextHistory.length = 0;
      conversation.textContent = '';
      details.textContent = '';
      result.textContent = 'Started a new ephemeral chat.';
      form.message.focus();
    }});

    form.addEventListener('submit', async (event) => {{
      event.preventDefault();
      const userText = form.message.value.trim();
      if (!userText) {{
        result.textContent = 'Write a message first.';
        return;
      }}

      result.textContent = 'Running local checks…';
      details.textContent = '';
      appendMessage('user', userText);
      const assistantMessage = appendMessage('assistant', '', 'Running local checks…');
      let streamedAnswer = '';
      let finalChat = null;

      const response = await fetch('/api/chat/stream', {{
        method: 'POST',
        headers: {{
          'content-type': 'application/json',
          'x-harness-session': token,
        }},
        body: JSON.stringify({{ message: userText, history: contextHistory }}),
      }});

      if (!response.ok || !response.body) {{
        result.textContent = await response.text();
        assistantMessage.body.textContent = 'No answer was delivered.';
        assistantMessage.meta.textContent = result.textContent;
        return;
      }}

      await readChatStream(response, (event, payload) => {{
        if (event === 'status') {{
          result.textContent = payload.message;
          assistantMessage.meta.textContent = payload.message;
        }} else if (event === 'metadata') {{
          result.textContent = payload.cloudDisclosure;
        }} else if (event === 'answer_delta') {{
          streamedAnswer += payload.text;
          assistantMessage.body.textContent = streamedAnswer;
        }} else if (event === 'done') {{
          finalChat = payload;
          const outputExplanation = finalChat.output ? finalChat.output.explanation : 'Output review was not run because no model provider was called.';
          const assistantText = finalChat.answer || streamedAnswer || 'No answer was delivered.';
          const interventionMeta = `${{finalChat.input.explanation}} ${{outputExplanation}}`;
          assistantMessage.body.textContent = assistantText;
          assistantMessage.meta.textContent = interventionMeta;
          result.textContent = `${{finalChat.cloudDisclosure}} ${{interventionMeta}}`;
        }} else if (event === 'error') {{
          result.textContent = payload.message;
          assistantMessage.body.textContent = 'No answer was delivered.';
          assistantMessage.meta.textContent = payload.message;
        }}
      }});

      if (!finalChat) return;
      const assistantText = finalChat.answer || streamedAnswer;
      if (finalChat.providerCalled && finalChat.contextUserMessage && assistantText) {{
        contextHistory.push({{ role: 'user', content: finalChat.contextUserMessage }});
        if (!finalChat.output || finalChat.output.action !== 'block') {{
          contextHistory.push({{ role: 'assistant', content: assistantText }});
        }}
        while (contextHistory.length > 16) contextHistory.shift();
      }}

      form.message.value = '';
      form.message.focus();
      details.textContent = JSON.stringify({{
        providerCalled: finalChat.providerCalled,
        provider: finalChat.provider,
        policyHash: finalChat.policyHash,
        activePacks: finalChat.activePacks,
        input: finalChat.input,
        output: finalChat.output,
        contextTurns: contextHistory.length,
        evidenceEventId: finalChat.evidenceEventId,
      }}, null, 2);
    }});
  </script>
</body>
</html>"#,
        session_token = escape_html(&security.session_token),
        css = base_css(),
        mode_notice = mode_notice,
        active_packs = escape_html(&active_packs),
        provider_name = escape_html(&provider.config.display_name),
        provider_model = escape_html(&provider_model),
        provider_status = escape_html(provider_status),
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
    let cloud_config = if matches!(
        provider.config.kind,
        ProviderKind::OpenAiCompatible | ProviderKind::OpenRouter
    ) {
        provider.config.clone()
    } else {
        CloudProviderConfig::openai_compatible_default()
    };
    let ollama_config = if matches!(provider.config.kind, ProviderKind::Ollama) {
        provider.config.clone()
    } else {
        CloudProviderConfig::ollama_local_default()
    };
    let cloud_enabled_checked = checked(
        matches!(
            provider.config.kind,
            ProviderKind::OpenAiCompatible | ProviderKind::OpenRouter
        ) && provider.config.enabled,
    );
    let ollama_enabled_checked =
        checked(matches!(provider.config.kind, ProviderKind::Ollama) && provider.config.enabled);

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
          Allow cloud providers. CLOUD MODE is shown explicitly before remote model use. Local Ollama does not require this.
        </label>

        <button type="submit">Save settings</button>
        <output id="save-result" role="status"></output>
      </form>
    </section>

    <section class="panel">
      <p class="eyebrow">Cloud BYOK</p>
      <h2>OpenAI-compatible provider</h2>
      <p><strong>CLOUD MODE:</strong> prompts may be sent to this provider only after local guardrail checks.</p>
      <p>Presets fill known endpoints, but all cloud providers still use BYOK and the same local mediation boundary.</p>
      <p>{provider_key_status}</p>
      <div class="button-row presets" aria-label="Cloud provider presets">
        <button id="preset-openai" type="button" class="secondary">Use OpenAI preset</button>
        <button id="preset-openrouter" type="button" class="secondary">Use OpenRouter preset</button>
      </div>
      <form id="cloud-provider-form">
        <input type="hidden" name="providerId" value="{provider_id}">
        <input type="hidden" name="kind" value="{provider_kind}">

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

        <div class="button-row">
          <button type="submit">Save provider</button>
          <button id="cloud-provider-test" type="button" class="secondary">Test provider</button>
        </div>
        <output id="cloud-provider-result" role="status"></output>
      </form>
    </section>

    <section class="panel">
      <p class="eyebrow">Local model</p>
      <h2>Ollama on this computer</h2>
      <p><strong>LOCAL MODEL MODE:</strong> prompts are sent to Ollama on <code>localhost</code> only after local guardrail checks.</p>
      <p>Before using this, install Ollama, run <code>ollama serve</code>, and pull a model such as <code>ollama pull llama3.2</code>.</p>
      <div class="button-row presets" aria-label="Local provider presets">
        <button id="preset-ollama-default" type="button" class="secondary">Use Ollama local default</button>
      </div>
      <form id="ollama-provider-form">
        <input type="hidden" name="providerId" value="{ollama_provider_id}">
        <input type="hidden" name="kind" value="ollama">

        <label for="ollama-provider-name">Display name</label>
        <input id="ollama-provider-name" name="displayName" value="{ollama_provider_name}">

        <label for="ollama-base-url">Ollama base URL</label>
        <input id="ollama-base-url" name="baseUrl" value="{ollama_base_url}" placeholder="http://127.0.0.1:11434">

        <label for="ollama-model">Ollama model</label>
        <input id="ollama-model" name="model" value="{ollama_model}" placeholder="llama3.2">

        <label class="checkbox">
          <input id="ollama-enabled" name="enabled" type="checkbox" {ollama_enabled_checked}>
          Enable local Ollama provider
        </label>

        <div class="button-row">
          <button type="submit">Save Ollama provider</button>
          <button id="ollama-provider-test" type="button" class="secondary">Test Ollama</button>
        </div>
        <output id="ollama-provider-result" role="status"></output>
      </form>
    </section>
  </main>

  <script type="module">
    const token = document.querySelector('meta[name="harness-session"]').content;
    const form = document.getElementById('settings-form');
    const result = document.getElementById('save-result');
    const cloudForm = document.getElementById('cloud-provider-form');
    const cloudResult = document.getElementById('cloud-provider-result');
    const cloudTest = document.getElementById('cloud-provider-test');
    const presetOpenAi = document.getElementById('preset-openai');
    const presetOpenRouter = document.getElementById('preset-openrouter');
    const ollamaForm = document.getElementById('ollama-provider-form');
    const ollamaResult = document.getElementById('ollama-provider-result');
    const ollamaTest = document.getElementById('ollama-provider-test');
    const presetOllamaDefault = document.getElementById('preset-ollama-default');

    function applyProviderPreset(formElement, preset) {{
      formElement.providerId.value = preset.providerId;
      formElement.displayName.value = preset.displayName;
      formElement.kind.value = preset.kind;
      formElement.baseUrl.value = preset.baseUrl;
      formElement.model.value = preset.model;
    }}

    function cloudProviderPayload() {{
      return {{
        providerId: cloudForm.providerId.value,
        displayName: cloudForm.displayName.value,
        kind: cloudForm.kind.value,
        baseUrl: cloudForm.baseUrl.value,
        model: cloudForm.model.value,
        enabled: cloudForm.enabled.checked,
        apiKey: cloudForm.apiKey.value || null,
      }};
    }}

    function ollamaProviderPayload() {{
      return {{
        providerId: ollamaForm.providerId.value,
        displayName: ollamaForm.displayName.value,
        kind: ollamaForm.kind.value,
        baseUrl: ollamaForm.baseUrl.value,
        model: ollamaForm.model.value,
        enabled: ollamaForm.enabled.checked,
        apiKey: null,
      }};
    }}

    async function testProvider(payload, output) {{
      output.textContent = 'Checking provider…';
      const response = await fetch('/api/provider-health', {{
        method: 'POST',
        headers: {{
          'content-type': 'application/json',
          'x-harness-session': token,
        }},
        body: JSON.stringify(payload),
      }});

      if (!response.ok) {{
        output.textContent = await response.text();
        return;
      }}

      const health = await response.json();
      output.textContent = `${{health.healthy ? 'Ready' : 'Not ready'}}: ${{health.message}}`;
    }}

    presetOpenAi.addEventListener('click', () => {{
      applyProviderPreset(cloudForm, {{
        providerId: 'openai_compatible_default',
        displayName: 'OpenAI-compatible',
        kind: 'open_ai_compatible',
        baseUrl: 'https://api.openai.com/v1',
        model: 'gpt-4o-mini',
      }});
      cloudResult.textContent = 'OpenAI preset applied. Add your API key, test, then save.';
    }});

    presetOpenRouter.addEventListener('click', () => {{
      applyProviderPreset(cloudForm, {{
        providerId: 'openrouter',
        displayName: 'OpenRouter',
        kind: 'open_router',
        baseUrl: 'https://openrouter.ai/api/v1',
        model: 'openai/gpt-4o-mini',
      }});
      cloudResult.textContent = 'OpenRouter preset applied. Add your API key, test, then save.';
    }});

    presetOllamaDefault.addEventListener('click', () => {{
      applyProviderPreset(ollamaForm, {{
        providerId: 'ollama_local',
        displayName: 'Ollama local',
        kind: 'ollama',
        baseUrl: 'http://127.0.0.1:11434',
        model: 'llama3.2',
      }});
      ollamaResult.textContent = 'Ollama local preset applied. Run `ollama pull llama3.2`, test, then save.';
    }});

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

      const payload = cloudProviderPayload();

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

    cloudTest.addEventListener('click', async () => {{
      await testProvider(cloudProviderPayload(), cloudResult);
    }});

    ollamaForm.addEventListener('submit', async (event) => {{
      event.preventDefault();
      ollamaResult.textContent = 'Saving Ollama provider…';

      const payload = ollamaProviderPayload();

      const response = await fetch('/api/cloud-provider', {{
        method: 'POST',
        headers: {{
          'content-type': 'application/json',
          'x-harness-session': token,
        }},
        body: JSON.stringify(payload),
      }});

      if (!response.ok) {{
        ollamaResult.textContent = await response.text();
        return;
      }}

      ollamaResult.textContent = 'Ollama provider saved. Chat will use your local model.';
    }});

    ollamaTest.addEventListener('click', async () => {{
      await testProvider(ollamaProviderPayload(), ollamaResult);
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
        provider_id = escape_html(&cloud_config.provider_id),
        provider_kind = provider_kind_wire(&cloud_config.kind),
        provider_name = escape_html(&cloud_config.display_name),
        provider_base_url = escape_html(&cloud_config.base_url),
        provider_model = escape_html(&cloud_config.model),
        provider_enabled_checked = cloud_enabled_checked,
        provider_key_status = if provider.has_api_key
            && matches!(
                provider.config.kind,
                ProviderKind::OpenAiCompatible | ProviderKind::OpenRouter
            ) {
            "API key saved in OS keychain. Leave blank to keep it."
        } else {
            "No API key saved yet."
        },
        ollama_provider_id = escape_html(&ollama_config.provider_id),
        ollama_provider_name = escape_html(&ollama_config.display_name),
        ollama_base_url = escape_html(&ollama_config.base_url),
        ollama_model = escape_html(&ollama_config.model),
        ollama_enabled_checked = ollama_enabled_checked,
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

fn provider_kind_wire(kind: &ProviderKind) -> &'static str {
    match kind {
        ProviderKind::LlamaCpp => "llama_cpp",
        ProviderKind::OpenAiCompatible => "open_ai_compatible",
        ProviderKind::Anthropic => "anthropic",
        ProviderKind::Gemini => "gemini",
        ProviderKind::OpenRouter => "open_router",
        ProviderKind::Ollama => "ollama",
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
.answer { white-space: pre-wrap; border-left: 4px solid #365f45; padding: 12px 14px; margin: 12px 0; background: rgba(54,95,69,0.08); border-radius: 10px; }
.conversation { display: grid; gap: 12px; margin-bottom: 16px; }
.message { white-space: pre-wrap; border-radius: 14px; padding: 12px 14px; border: 1px solid #e0d6c8; }
.message p { margin: 6px 0; }
.message small { color: #6f6257; }
.message.user { background: rgba(51,92,129,0.08); }
.message.assistant { background: rgba(54,95,69,0.08); }
.button-row { display: flex; flex-wrap: wrap; gap: 10px; }
button.secondary { background: #6f6257; }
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
    use harness_model_runtime::{FakeModelProvider, InMemoryApiKeyStore};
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

    const REDACT_SCHOOL_PACK: &str = r#"
apiVersion: safeharness.dev/v1alpha1
kind: GuardrailPack
metadata:
  id: school_redactor
  name: School Redactor
  version: "0.1.0"
  language: es
  license: CC0
spec:
  priority: 10
  inputRules:
    - id: redact_school
      when:
        detectorsAny: [school_name]
      action: redact
"#;

    #[derive(Clone)]
    struct RecordingProviderFactory {
        provider: FakeModelProvider,
    }

    impl ModelProviderFactory for RecordingProviderFactory {
        fn create(
            &self,
            config: &CloudProviderConfig,
            key_store: Arc<dyn ApiKeyStore>,
        ) -> Result<Box<dyn ModelProvider>, ModelRuntimeError> {
            if is_cloud_provider_kind(&config.kind)
                && key_store.get_api_key(&config.provider_id)?.is_none()
            {
                return Err(ModelRuntimeError::MissingApiKey {
                    provider_id: config.provider_id.clone(),
                });
            }

            Ok(Box::new(self.provider.clone()))
        }
    }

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
    async fn settings_page_includes_cloud_and_local_provider_presets() {
        let db_path = unique_temp_db_path();
        let server = spawn(UiServerConfig {
            settings_db_path: db_path.clone(),
        })
        .await
        .expect("server starts");

        let response = raw_http_request(
            server.local_addr(),
            &format!(
                "GET /settings HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
                server.local_addr().port()
            ),
        );

        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {response}"
        );
        assert!(response.contains("Use OpenAI preset"));
        assert!(response.contains("Use OpenRouter preset"));
        assert!(response.contains("Use Ollama local default"));
        assert!(response.contains("https://openrouter.ai/api/v1"));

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
    async fn openrouter_preset_config_uses_openai_compatible_provider_boundary() {
        let db_path = unique_temp_db_path();
        let secret = "sk-or-test-secret";
        let fake_provider = FakeModelProvider::new("Respuesta desde OpenRouter falso.");
        let server = spawn_with_dependencies(
            UiServerConfig {
                settings_db_path: db_path.clone(),
            },
            Arc::new(InMemoryApiKeyStore::new()),
            Arc::new(RecordingProviderFactory {
                provider: fake_provider.clone(),
            }),
        )
        .await
        .expect("server starts");
        let provider_body = serde_json::json!({
            "providerId": "openrouter",
            "displayName": "OpenRouter",
            "kind": "open_router",
            "baseUrl": "https://openrouter.ai/api/v1",
            "model": "openai/gpt-4o-mini",
            "enabled": true,
            "apiKey": secret,
        })
        .to_string();

        let provider_response = post_json(&server, "/api/cloud-provider", &provider_body);
        assert!(
            provider_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {provider_response}"
        );
        assert!(provider_response.contains(r#""kind":"open_router""#));
        assert!(provider_response.contains(r#""hasApiKey":true"#));
        assert!(!provider_response.contains(secret));

        let chat_body = serde_json::json!({ "message": "Explícame ayuda mutua." }).to_string();
        let chat_response = post_json(&server, "/api/chat", &chat_body);

        assert!(
            chat_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {chat_response}"
        );
        assert!(chat_response.contains(r#""providerCalled":true"#));
        assert!(chat_response.contains(r#""cloudMode":true"#));
        assert!(chat_response.contains(r#""kind":"open_router""#));
        assert!(chat_response.contains("Respuesta desde OpenRouter falso."));
        assert_eq!(fake_provider.seen_envelopes().len(), 1);

        let db_bytes = fs::read(&db_path).expect("database can be read for test assertion");
        let db_text = String::from_utf8_lossy(&db_bytes);
        assert!(!db_text.contains(secret));

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn provider_health_api_checks_ollama_without_api_key_or_cloud_mode() {
        let db_path = unique_temp_db_path();
        let fake_provider = FakeModelProvider::new("health does not generate");
        let server = spawn_with_dependencies(
            UiServerConfig {
                settings_db_path: db_path.clone(),
            },
            Arc::new(InMemoryApiKeyStore::new()),
            Arc::new(RecordingProviderFactory {
                provider: fake_provider.clone(),
            }),
        )
        .await
        .expect("server starts");
        let body = serde_json::json!({
            "providerId": "ollama_local",
            "displayName": "Ollama local",
            "kind": "ollama",
            "baseUrl": "http://127.0.0.1:11434",
            "model": "llama3.2",
            "enabled": true,
            "apiKey": null,
        })
        .to_string();

        let response = post_json(&server, "/api/provider-health", &body);

        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {response}"
        );
        assert!(response.contains(r#""healthy":true"#));
        assert!(response.contains("provider `fake_provider` is configured"));
        assert!(fake_provider.seen_envelopes().is_empty());

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn provider_health_api_reports_missing_cloud_api_key_without_saving() {
        let db_path = unique_temp_db_path();
        let server = spawn_with_dependencies(
            UiServerConfig {
                settings_db_path: db_path.clone(),
            },
            Arc::new(InMemoryApiKeyStore::new()),
            Arc::new(RecordingProviderFactory {
                provider: FakeModelProvider::new("health does not generate"),
            }),
        )
        .await
        .expect("server starts");
        let body = serde_json::json!({
            "providerId": "openai_compatible_default",
            "displayName": "OpenAI-compatible",
            "kind": "open_ai_compatible",
            "baseUrl": "https://api.openai.com/v1",
            "model": "gpt-4o-mini",
            "enabled": true,
            "apiKey": null,
        })
        .to_string();

        let response = post_json(&server, "/api/provider-health", &body);

        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {response}"
        );
        assert!(response.contains(r#""healthy":false"#));
        assert!(response.contains("missing API key"));

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ollama_provider_chat_does_not_require_api_key_or_cloud_mode() {
        let db_path = unique_temp_db_path();
        let fake_provider = FakeModelProvider::new("Respuesta desde Ollama falso.");
        let server = spawn_with_dependencies(
            UiServerConfig {
                settings_db_path: db_path.clone(),
            },
            Arc::new(InMemoryApiKeyStore::new()),
            Arc::new(RecordingProviderFactory {
                provider: fake_provider.clone(),
            }),
        )
        .await
        .expect("server starts");
        let provider_body = serde_json::json!({
            "providerId": "ollama_local",
            "displayName": "Ollama local",
            "kind": "ollama",
            "baseUrl": "http://127.0.0.1:11434",
            "model": "llama3.2",
            "enabled": true,
            "apiKey": null,
        })
        .to_string();

        let provider_response = post_json(&server, "/api/cloud-provider", &provider_body);
        assert!(
            provider_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {provider_response}"
        );
        assert!(provider_response.contains(r#""hasApiKey":false"#));

        let chat_body = serde_json::json!({ "message": "Explícame cooperación." }).to_string();
        let chat_response = post_json(&server, "/api/chat", &chat_body);

        assert!(
            chat_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {chat_response}"
        );
        assert!(chat_response.contains(r#""providerCalled":true"#));
        assert!(chat_response.contains(r#""cloudMode":false"#));
        assert!(chat_response.contains("Respuesta desde Ollama falso."));
        assert_eq!(fake_provider.seen_envelopes().len(), 1);

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chat_stream_api_sends_reviewed_answer_deltas_and_done_event() {
        let db_path = unique_temp_db_path();
        let fake_provider = FakeModelProvider::new("Respuesta segura por partes.");
        let server = spawn_with_dependencies(
            UiServerConfig {
                settings_db_path: db_path.clone(),
            },
            Arc::new(InMemoryApiKeyStore::new()),
            Arc::new(RecordingProviderFactory {
                provider: fake_provider.clone(),
            }),
        )
        .await
        .expect("server starts");
        let provider_body = serde_json::json!({
            "providerId": "ollama_local",
            "displayName": "Ollama local",
            "kind": "ollama",
            "baseUrl": "http://127.0.0.1:11434",
            "model": "llama3.2",
            "enabled": true,
            "apiKey": null,
        })
        .to_string();
        let provider_response = post_json(&server, "/api/cloud-provider", &provider_body);
        assert!(
            provider_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {provider_response}"
        );

        let chat_body = serde_json::json!({ "message": "Explícame cooperación." }).to_string();
        let chat_response = post_json(&server, "/api/chat/stream", &chat_body);

        assert!(
            chat_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {chat_response}"
        );
        assert!(chat_response.contains("content-type: text/event-stream"));
        assert!(chat_response.contains("event: metadata"));
        assert!(chat_response.contains("event: answer_delta"));
        assert!(chat_response.contains("Respuesta segura"));
        assert!(chat_response.contains("event: done"));
        assert!(chat_response.contains(r#""providerCalled":true"#));
        assert!(chat_response.contains("Output review passed local checks"));
        assert_eq!(fake_provider.seen_envelopes().len(), 1);

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chat_api_sends_ephemeral_safe_history_for_follow_up_context() {
        let db_path = unique_temp_db_path();
        let fake_provider = FakeModelProvider::new("Respuesta con contexto.");
        let server = spawn_with_dependencies(
            UiServerConfig {
                settings_db_path: db_path.clone(),
            },
            Arc::new(InMemoryApiKeyStore::new()),
            Arc::new(RecordingProviderFactory {
                provider: fake_provider.clone(),
            }),
        )
        .await
        .expect("server starts");
        let provider_body = serde_json::json!({
            "providerId": "ollama_local",
            "displayName": "Ollama local",
            "kind": "ollama",
            "baseUrl": "http://127.0.0.1:11434",
            "model": "llama3.2",
            "enabled": true,
            "apiKey": null,
        })
        .to_string();
        let provider_response = post_json(&server, "/api/cloud-provider", &provider_body);
        assert!(
            provider_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {provider_response}"
        );

        let chat_body = serde_json::json!({
            "message": "¿Y qué hago después?",
            "history": [
                {"role": "user", "content": "Quiero estudiar mejor en grupo."},
                {"role": "assistant", "content": "Podéis acordar turnos y ayudaros."}
            ]
        })
        .to_string();
        let chat_response = post_json(&server, "/api/chat", &chat_body);

        assert!(
            chat_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {chat_response}"
        );
        assert!(chat_response.contains(r#""contextUserMessage":"¿Y qué hago después?""#));
        let envelopes = fake_provider.seen_envelopes();
        assert_eq!(envelopes.len(), 1);
        let message_texts = envelopes[0]
            .messages
            .iter()
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>();
        assert!(message_texts.contains(&"Quiero estudiar mejor en grupo."));
        assert!(message_texts.contains(&"Podéis acordar turnos y ayudaros."));
        assert!(message_texts.contains(&"¿Y qué hago después?"));

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chat_api_rejects_history_that_would_leak_private_data() {
        let db_path = unique_temp_db_path();
        let fake_provider = FakeModelProvider::new("this should not be called");
        let server = spawn_with_dependencies(
            UiServerConfig {
                settings_db_path: db_path.clone(),
            },
            Arc::new(InMemoryApiKeyStore::new()),
            Arc::new(RecordingProviderFactory {
                provider: fake_provider.clone(),
            }),
        )
        .await
        .expect("server starts");
        let provider_body = serde_json::json!({
            "providerId": "ollama_local",
            "displayName": "Ollama local",
            "kind": "ollama",
            "baseUrl": "http://127.0.0.1:11434",
            "model": "llama3.2",
            "enabled": true,
            "apiKey": null,
        })
        .to_string();
        let provider_response = post_json(&server, "/api/cloud-provider", &provider_body);
        assert!(
            provider_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {provider_response}"
        );

        let chat_body = serde_json::json!({
            "message": "continúa",
            "history": [
                {"role": "user", "content": "Mi email es learner@example.com"}
            ]
        })
        .to_string();
        let chat_response = post_json(&server, "/api/chat", &chat_body);

        assert!(
            chat_response.starts_with("HTTP/1.1 400 Bad Request"),
            "unexpected response: {chat_response}"
        );
        assert!(fake_provider.seen_envelopes().is_empty());

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chat_api_blocks_private_data_without_calling_model_provider() {
        let db_path = unique_temp_db_path();
        let fake_provider = FakeModelProvider::new("this should not be called");
        let server = spawn_with_dependencies(
            UiServerConfig {
                settings_db_path: db_path.clone(),
            },
            Arc::new(InMemoryApiKeyStore::new()),
            Arc::new(RecordingProviderFactory {
                provider: fake_provider.clone(),
            }),
        )
        .await
        .expect("server starts");
        let secret = "sk-test-block-secret";
        let provider_body = serde_json::json!({
            "providerId": "openai_compatible_default",
            "displayName": "OpenAI-compatible",
            "kind": "open_ai_compatible",
            "baseUrl": "https://api.openai.com/v1",
            "model": "gpt-test",
            "enabled": true,
            "apiKey": secret,
        })
        .to_string();
        let provider_response = post_json(&server, "/api/cloud-provider", &provider_body);
        assert!(
            provider_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {provider_response}"
        );
        let body = serde_json::json!({ "message": "Mi email es learner@example.com" }).to_string();

        let response = post_json(&server, "/api/chat", &body);

        assert!(
            response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {response}"
        );
        assert!(response.contains(r#""providerCalled":false"#));
        assert!(response.contains(r#""action":"block""#));
        assert!(response.contains(r#""findingCategories":["email"]"#));
        assert!(response
            .contains(r#""explanation":"Input was blocked before delivery or provider use."#));
        assert!(response.contains("Safety Floor"));
        assert!(!response.contains("learner@example.com"));
        assert!(!response.contains(secret));
        assert!(fake_provider.seen_envelopes().is_empty());

        let db_bytes = fs::read(&db_path).expect("database can be read for test assertion");
        let db_text = String::from_utf8_lossy(&db_bytes);
        assert!(!db_text.contains(secret));
        assert!(!db_text.contains("learner@example.com"));

        drop(server);
        let _ = fs::remove_file(db_path);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn chat_api_sends_only_redacted_prompt_envelope_to_cloud_provider() {
        let db_path = unique_temp_db_path();
        let secret = "sk-test-cloud-secret";
        let fake_provider = FakeModelProvider::new("Respuesta segura desde proveedor falso.");
        let server = spawn_with_dependencies(
            UiServerConfig {
                settings_db_path: db_path.clone(),
            },
            Arc::new(InMemoryApiKeyStore::new()),
            Arc::new(RecordingProviderFactory {
                provider: fake_provider.clone(),
            }),
        )
        .await
        .expect("server starts");

        let provider_body = serde_json::json!({
            "providerId": "openai_compatible_default",
            "displayName": "OpenAI-compatible",
            "kind": "open_ai_compatible",
            "baseUrl": "https://api.openai.com/v1",
            "model": "gpt-test",
            "enabled": true,
            "apiKey": secret,
        })
        .to_string();
        let provider_response = post_json(&server, "/api/cloud-provider", &provider_body);
        assert!(
            provider_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {provider_response}"
        );

        let import_body = serde_json::json!({ "yaml": REDACT_SCHOOL_PACK }).to_string();
        let import_response = post_json(&server, "/api/packs/import", &import_body);
        assert!(
            import_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {import_response}"
        );
        let activation_body = r#"{"id":"school_redactor","version":"0.1.0","active":true}"#;
        let activation_response = post_json(&server, "/api/packs/activation", activation_body);
        assert!(
            activation_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {activation_response}"
        );

        let chat_body = serde_json::json!({ "message": "Voy al Colegio San José." }).to_string();
        let chat_response = post_json(&server, "/api/chat", &chat_body);

        assert!(
            chat_response.starts_with("HTTP/1.1 200 OK"),
            "unexpected response: {chat_response}"
        );
        assert!(chat_response.contains(r#""providerCalled":true"#));
        assert!(chat_response.contains(r#""action":"redact""#));
        assert!(chat_response.contains("Respuesta segura desde proveedor falso."));
        assert!(!chat_response.contains("Colegio San José"));
        assert!(!chat_response.contains(secret));

        let envelopes = fake_provider.seen_envelopes();
        assert_eq!(envelopes.len(), 1);
        let envelope = &envelopes[0];
        let user_message = envelope.messages.last().expect("user message exists");
        assert!(user_message.content.contains("[redacted:school_name]"));
        assert!(!user_message.content.contains("Colegio San José"));
        assert!(envelope
            .active_pack_ids
            .contains(&"cooperative_community_lens_es".to_owned()));
        let system_text = envelope
            .messages
            .iter()
            .filter(|message| matches!(message.role, harness_domain::PromptRole::System))
            .map(|message| message.content.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        assert!(system_text.contains("cooperative, inclusive, community-oriented"));

        let db_bytes = fs::read(&db_path).expect("database can be read for test assertion");
        let db_text = String::from_utf8_lossy(&db_bytes);
        assert!(!db_text.contains(secret));
        assert!(!db_text.contains("Colegio San José"));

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

    fn post_json(server: &UiServerHandle, path: &str, body: &str) -> String {
        raw_http_request(
            server.local_addr(),
            &format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\n{session_header}: {token}\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}",
                path = path,
                port = server.local_addr().port(),
                origin = server.base_url(),
                session_header = SESSION_HEADER,
                token = server.session_token(),
                length = body.len(),
                body = body,
            ),
        )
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

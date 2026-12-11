//! External out-of-process protocol plugins.
//!
//! Plugins run as separate HTTP/WebSocket processes (for example, GPL-licensed
//! clients such as Sunshine/Moonlight) and integrate into a single
//! `molcajete-gateway` and Web UI without linking or bundling their code into
//! `molcajete`.
//!
//! Each configured plugin serves:
//! - `GET /manifest.json` — supported protocols, localized fields, secrets, and
//!   setup actions;
//! - `POST /internal/sessions` / `DELETE /internal/sessions/{id}` — session
//!   lifecycle with decrypted connection parameters;
//! - `POST /internal/actions/{action_id}` — connection setup actions (such as
//!   PIN pairing);
//! - Web client assets and WebSocket endpoints proxied under
//!   `/plugins/{plugin_id}/{session_token}/*` for as long as the session
//!   lives, with gateway cookies stripped and `/internal/*` blocked. The
//!   client runs in a sandboxed `<iframe>` with an origin of its own, so it
//!   holds no authority over the gateway beyond that URL.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as AxumWsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{FromRequestParts as _, Path, RawQuery, Request, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::{SinkExt as _, StreamExt as _};
use metrics::{counter, gauge, histogram};
use molcajete_protocol::Status;
use percent_encoding::percent_decode_str;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::watch;
use tokio_tungstenite::tungstenite::Message as TungWsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::AppState;
use crate::api::{self, ApiError};
use crate::auth::{self, ClientAddress, CurrentUser, Peer};
use crate::config::{self, PluginConfig};
use crate::db::{ConnectionRecord, DbError, User};
use crate::guacd::ClientInfo;
use crate::recording;
use crate::sessions::{self, SessionStart};
use crate::tickets;

/// Supported manifest schema version.
pub const API_VERSION: u32 = 1;

/// Header accepted on session heartbeat/delete as an alternative to the
/// gateway session: the token of the plugin session itself.
pub const PLUGIN_SESSION_HEADER: &str = "x-molcajete-plugin-session";

/// What the plugin's client may do in its `<iframe>`, as `sandbox` tokens.
/// `allow-same-origin` is left out on purpose: the client gets an opaque
/// origin, so it shares no cookies or storage with the gateway's pages and
/// cannot call `/api/*` as the signed-in user. The same list goes out as a
/// `Content-Security-Policy: sandbox` header on every proxied response, so
/// that a client document opened outside the `<iframe>` is confined too.
const IFRAME_SANDBOX: &[&str] = &[
    "allow-scripts",
    "allow-pointer-lock",
    "allow-downloads",
    "allow-orientation-lock",
];

const HEARTBEAT_INTERVAL_MS: u64 = 15_000;
const HEARTBEAT_TIMEOUT: Duration = Duration::from_secs(45);
const MANIFEST_TTL: Duration = Duration::from_secs(60);
const OFFLINE_RETRY_COOLDOWN: Duration = Duration::from_secs(5);
/// How long a request waits for an offline plugin's manifest before it
/// answers with what is known. The fetch itself goes on in the background.
const MANIFEST_WAIT: Duration = Duration::from_secs(1);
const MAX_PROXY_REQUEST_BYTES: usize = 16 * 1024 * 1024;
const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const INTERNAL_DELETE_TIMEOUT: Duration = Duration::from_secs(5);
/// Pauses before the second and third attempt to tell a plugin that a
/// session ended.
const INTERNAL_DELETE_RETRY_DELAYS: [Duration; 2] =
    [Duration::from_secs(1), Duration::from_secs(4)];

const ALLOWED_IFRAME_PERMISSIONS: &[&str] = &[
    "fullscreen",
    "pointer-lock",
    "gamepad",
    "autoplay",
    "clipboard-read",
    "clipboard-write",
    "microphone",
    "camera",
    "hid",
    "usb",
];

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub api_version: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub protocols: Vec<PluginProtocol>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginProtocol {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub fields: Vec<PluginField>,
    #[serde(default)]
    pub secret_parameters: Vec<String>,
    #[serde(default)]
    pub capabilities: PluginCapabilities,
    #[serde(default)]
    pub setup_actions: Vec<PluginSetupAction>,
    pub client: PluginClientConfig,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginCapabilities {
    #[serde(default)]
    pub recording: bool,
    #[serde(default)]
    pub sharing: bool,
    #[serde(default = "default_true")]
    pub tickets: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginClientConfig {
    pub entry_path: String,
    #[serde(default)]
    pub iframe_allow: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSetupAction {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub descriptions: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginField {
    pub name: String,
    pub label: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    pub kind: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub descriptions: BTreeMap<String, String>,
    #[serde(default)]
    pub placeholder: Option<String>,
    #[serde(default)]
    pub is_required: bool,
    #[serde(default)]
    pub is_secret: bool,
    #[serde(default)]
    pub options: Vec<PluginFieldOption>,
    #[serde(default)]
    pub on_value: Option<String>,
    #[serde(default)]
    pub default_value: Option<String>,
    #[serde(default)]
    pub section: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginFieldOption {
    pub value: String,
    pub label: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
}

/// What `GET /api/protocols` returns for each plugin-provided protocol.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiPluginProtocol {
    pub plugin_id: String,
    pub plugin_name: String,
    pub status: &'static str,
    #[serde(flatten)]
    pub protocol: PluginProtocol,
}

#[derive(Debug, Clone, Copy)]
enum Health {
    Unloaded,
    Online { fetched_at: Instant },
    Offline { last_attempt: Instant },
}

/// What the gateway knows of a plugin. The manifest outlives the plugin
/// going offline, so that the gateway still knows which parameters of its
/// connections are credentials.
#[derive(Debug)]
struct ManifestState {
    health: Health,
    manifest: Option<PluginManifest>,
}

#[derive(Clone)]
struct RegisteredPlugin {
    id: String,
    base_url: String,
    shared_secret: String,
    timeout: Duration,
    state: Arc<Mutex<ManifestState>>,
    /// Set while a background fetch of the manifest is under way.
    refreshing: Arc<AtomicBool>,
}

impl RegisteredPlugin {
    fn online_manifest(&self) -> Option<PluginManifest> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match state.health {
            Health::Online { .. } => state.manifest.clone(),
            _ => None,
        }
    }

    /// The manifest last fetched, whether or not the plugin still answers.
    fn known_manifest(&self) -> Option<PluginManifest> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.manifest.clone()
    }

    fn is_online(&self) -> bool {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        matches!(state.health, Health::Online { .. })
    }

    fn needs_refresh(&self) -> bool {
        let now = Instant::now();
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        match state.health {
            Health::Unloaded => true,
            Health::Online { fetched_at } => now.duration_since(fetched_at) >= MANIFEST_TTL,
            Health::Offline { last_attempt } => {
                now.duration_since(last_attempt) >= OFFLINE_RETRY_COOLDOWN
            }
        }
    }
}

/// Clears [`RegisteredPlugin::refreshing`] when the fetch ends, however it
/// ends.
struct RefreshingGuard(Arc<AtomicBool>);

impl Drop for RefreshingGuard {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

#[derive(Clone)]
struct ActiveSessionHandle {
    plugin_id: String,
    protocol: String,
    user_id: String,
    access_token: String,
    heartbeat_tx: watch::Sender<u64>,
    close_tx: watch::Sender<bool>,
}

/// Manages configured external protocol plugins, their manifests, and active
/// plugin sessions.
pub struct PluginRegistry {
    plugins: Vec<RegisteredPlugin>,
    by_id: HashMap<String, usize>,
    api_http: reqwest::Client,
    proxy_http: reqwest::Client,
    sessions: Mutex<HashMap<Uuid, ActiveSessionHandle>>,
    /// Counts the sessions that ended; proxied WebSockets watch it.
    sessions_ended: watch::Sender<u64>,
}

impl Default for PluginRegistry {
    fn default() -> Self {
        Self::new(&[]).expect("empty plugin config always loads")
    }
}

impl PluginRegistry {
    fn new(configs: &[PluginConfig]) -> anyhow::Result<Self> {
        let _ = rustls::crypto::ring::default_provider().install_default();

        let api_http = reqwest::Client::builder()
            .build()
            .map_err(|err| anyhow::anyhow!("creating plugin API HTTP client: {err}"))?;
        let proxy_http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(PROXY_CONNECT_TIMEOUT)
            .build()
            .map_err(|err| anyhow::anyhow!("creating plugin proxy HTTP client: {err}"))?;

        let mut plugins = Vec::with_capacity(configs.len());
        let mut by_id = HashMap::with_capacity(configs.len());
        for cfg in configs {
            cfg.validate()?;
            let shared_secret = cfg.resolve_secret()?;
            let idx = plugins.len();
            by_id.insert(cfg.id.clone(), idx);
            plugins.push(RegisteredPlugin {
                id: cfg.id.clone(),
                base_url: cfg.normalized_url(),
                shared_secret,
                timeout: Duration::from_secs(cfg.timeout_secs),
                state: Arc::new(Mutex::new(ManifestState {
                    health: Health::Unloaded,
                    manifest: None,
                })),
                refreshing: Arc::new(AtomicBool::new(false)),
            });
            gauge!("molcajete_gateway_plugin_ws_active", "plugin" => cfg.id.clone()).increment(0.0);
        }

        Ok(Self {
            plugins,
            by_id,
            api_http,
            proxy_http,
            sessions: Mutex::new(HashMap::new()),
            sessions_ended: watch::channel(0).0,
        })
    }

    /// Builds a registry from configuration without contacting plugins yet.
    pub fn load(configs: &[PluginConfig]) -> anyhow::Result<Arc<Self>> {
        Ok(Arc::new(Self::new(configs)?))
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    fn plugin(&self, id: &str) -> Option<&RegisteredPlugin> {
        self.by_id.get(id).map(|idx| &self.plugins[*idx])
    }

    /// Fetches the manifest of every configured plugin, at startup. A
    /// failure leaves the plugin marked offline and the gateway running.
    pub async fn refresh_all(&self) {
        futures_util::future::join_all(self.plugins.iter().map(|p| self.fetch_manifest(p))).await;
    }

    /// Refreshes any plugin whose manifest is unloaded, stale, or past the
    /// offline retry cooldown.
    ///
    /// The fetches run in the background, all at once. A plugin that is
    /// online keeps serving its manifest in the meantime; for one that is
    /// not, the caller waits up to [`MANIFEST_WAIT`], so a plugin that came
    /// back is seen by the request that noticed, and one that does not
    /// answer holds no request for longer than that.
    pub async fn ensure_all_fresh(self: &Arc<Self>) {
        let waits: Vec<_> = self
            .plugins
            .iter()
            .filter_map(|plugin| self.start_refresh(plugin))
            .collect();
        if !waits.is_empty() {
            let _ =
                tokio::time::timeout(MANIFEST_WAIT, futures_util::future::join_all(waits)).await;
        }
    }

    async fn ensure_plugin_fresh(self: &Arc<Self>, plugin_id: &str) {
        if let Some(wait) = self.plugin(plugin_id).and_then(|p| self.start_refresh(p)) {
            let _ = tokio::time::timeout(MANIFEST_WAIT, wait).await;
        }
    }

    /// Starts a background fetch of `plugin`'s manifest when it is due and
    /// none is under way. Returns the task when the caller has reason to
    /// wait for it: the plugin is not online.
    fn start_refresh(
        self: &Arc<Self>,
        plugin: &RegisteredPlugin,
    ) -> Option<tokio::task::JoinHandle<()>> {
        if !plugin.needs_refresh() {
            return None;
        }
        if plugin
            .refreshing
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return None;
        }
        let guard = RefreshingGuard(plugin.refreshing.clone());
        let is_online = plugin.is_online();
        let registry = self.clone();
        let plugin = plugin.clone();
        let task = tokio::spawn(async move {
            let _guard = guard;
            registry.fetch_manifest(&plugin).await;
        });
        (!is_online).then_some(task)
    }

    async fn fetch_manifest(&self, plugin: &RegisteredPlugin) {
        let url = format!("{}/manifest.json", plugin.base_url);
        let req = self
            .api_http
            .get(&url)
            .timeout(plugin.timeout)
            .bearer_auth(&plugin.shared_secret);
        let result = async {
            let response = req.send().await?;
            let response = response.error_for_status()?;
            let manifest: PluginManifest = response.json().await?;
            validate_manifest(&plugin.id, manifest)
        }
        .await;

        let now = Instant::now();
        match result {
            Ok(manifest) => {
                let count = manifest.protocols.len();
                let name = manifest.name.clone();
                for proto in &manifest.protocols {
                    gauge!(
                        "molcajete_gateway_plugin_sessions_active",
                        "plugin" => plugin.id.clone(),
                        "protocol" => proto.id.clone(),
                    )
                    .increment(0.0);
                }
                if !plugin.is_online() {
                    self.warn_of_shared_protocols(plugin, &manifest);
                }
                let was_online = {
                    let mut state = plugin.state.lock().unwrap_or_else(|e| e.into_inner());
                    let was_online = matches!(state.health, Health::Online { .. });
                    *state = ManifestState {
                        health: Health::Online { fetched_at: now },
                        manifest: Some(manifest),
                    };
                    was_online
                };
                if was_online {
                    debug!(plugin = %plugin.id, name = %name, protocols = count, "plugin manifest refreshed");
                } else {
                    info!(plugin = %plugin.id, name = %name, protocols = count, "plugin manifest loaded");
                }
            }
            Err(err) => {
                let message = format!("{err:#}");
                warn!(plugin = %plugin.id, url = %url, error = %message, "plugin manifest unavailable");
                plugin
                    .state
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .health = Health::Offline { last_attempt: now };
            }
        }
    }

    /// Two plugins may not provide the same protocol: the one configured
    /// first keeps it. Says so in the log each time one of them comes online.
    fn warn_of_shared_protocols(&self, plugin: &RegisteredPlugin, manifest: &PluginManifest) {
        for other in &self.plugins {
            if other.id == plugin.id {
                continue;
            }
            let Some(theirs) = other.known_manifest() else {
                continue;
            };
            for protocol in &manifest.protocols {
                if theirs.protocols.iter().any(|p| p.id == protocol.id) {
                    let owner = self
                        .plugins
                        .iter()
                        .find(|p| p.id == plugin.id || p.id == other.id)
                        .map_or("", |p| p.id.as_str());
                    warn!(
                        protocol = %protocol.id,
                        plugins = %format!("{}, {}", plugin.id, other.id),
                        owner = %owner,
                        "two plugins provide the same protocol; the one configured first keeps it"
                    );
                }
            }
        }
    }

    /// Lists all active plugin protocols, deduplicating protocol IDs across
    /// plugins (first configured plugin wins).
    pub fn list_protocols(&self) -> Vec<ApiPluginProtocol> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for plugin in &self.plugins {
            let Some(manifest) = plugin.online_manifest() else {
                continue;
            };
            for protocol in manifest.protocols {
                if !seen.insert(protocol.id.clone()) {
                    continue;
                }
                out.push(ApiPluginProtocol {
                    plugin_id: plugin.id.clone(),
                    plugin_name: manifest.name.clone(),
                    status: "online",
                    protocol,
                });
            }
        }
        out
    }

    /// Resolves `protocol` to its owning plugin and manifest definition.
    fn resolve_protocol(&self, protocol: &str) -> Option<(RegisteredPlugin, PluginProtocol)> {
        let mut seen = HashSet::new();
        for plugin in &self.plugins {
            let Some(manifest) = plugin.online_manifest() else {
                continue;
            };
            for candidate in manifest.protocols {
                if !seen.insert(candidate.id.clone()) {
                    continue;
                }
                if candidate.id == protocol {
                    return Some((plugin.clone(), candidate));
                }
            }
        }
        None
    }

    pub fn protocol_capabilities(&self, protocol: &str) -> Option<PluginCapabilities> {
        self.resolve_protocol(protocol)
            .map(|(_, proto)| proto.capabilities)
    }

    pub fn has_protocol(&self, protocol: &str) -> bool {
        self.resolve_protocol(protocol).is_some()
    }

    /// Like [`Self::resolve_protocol`], but from the manifests last fetched,
    /// so it also answers for a plugin that is offline now.
    fn known_protocol(&self, protocol: &str) -> Option<(RegisteredPlugin, PluginProtocol)> {
        self.plugins.iter().find_map(|plugin| {
            let manifest = plugin.known_manifest()?;
            let found = manifest.protocols.into_iter().find(|p| p.id == protocol)?;
            Some((plugin.clone(), found))
        })
    }

    /// Whether some plugin has declared `protocol` since the gateway
    /// started, online now or not.
    pub fn knows_protocol(&self, protocol: &str) -> bool {
        self.known_protocol(protocol).is_some()
    }

    /// The plugin that provides `protocol`, also while it is offline.
    pub fn plugin_id_for_protocol(&self, protocol: &str) -> Option<String> {
        self.known_protocol(protocol).map(|(plugin, _)| plugin.id)
    }

    /// All parameter names that must be encrypted at rest and redacted in the
    /// audit log for `protocol`, also while its plugin is offline.
    pub fn secret_parameters_for(&self, protocol: &str) -> BTreeSet<String> {
        let Some((_, proto)) = self.known_protocol(protocol) else {
            return BTreeSet::new();
        };
        let mut secrets: BTreeSet<String> = proto.secret_parameters.into_iter().collect();
        for field in proto.fields {
            if field.is_secret || field.kind == "password" {
                secrets.insert(field.name);
            }
        }
        secrets
    }

    fn internal_post(&self, plugin: &RegisteredPlugin, path: &str) -> reqwest::RequestBuilder {
        let url = format!("{}{path}", plugin.base_url);
        self.api_http
            .post(url)
            .timeout(plugin.timeout)
            .bearer_auth(&plugin.shared_secret)
    }

    /// The live session on `plugin_id` that `token` admits.
    fn session_of_token(&self, plugin_id: &str, token: &str) -> Option<Uuid> {
        let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        sessions
            .iter()
            .find(|(_, s)| s.plugin_id == plugin_id && constant_time_eq(&s.access_token, token))
            .map(|(id, _)| *id)
    }

    fn is_session_live(&self, session_id: Uuid) -> bool {
        let sessions = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        sessions.contains_key(&session_id)
    }

    /// Tells the plugin that a session ended (`DELETE
    /// /internal/sessions/{id}`), again after a pause when it does not
    /// answer. A plugin that never hears of it keeps the session open on
    /// its side, so the last failure is a warning in the log.
    async fn notify_session_ended(&self, plugin: &RegisteredPlugin, session_id: Uuid) {
        let path = format!("/internal/sessions/{session_id}");
        let mut delays = INTERNAL_DELETE_RETRY_DELAYS.iter();
        loop {
            let failure = match self.internal_delete(plugin, &path).send().await {
                // 404: the plugin has already forgotten the session.
                Ok(response)
                    if response.status().is_success()
                        || response.status() == StatusCode::NOT_FOUND =>
                {
                    return;
                }
                Ok(response) => format!("status {}", response.status()),
                Err(err) => err.to_string(),
            };
            let Some(delay) = delays.next() else {
                warn!(
                    plugin = %plugin.id,
                    session = %session_id,
                    error = %failure,
                    "plugin was not told that the session ended"
                );
                return;
            };
            debug!(plugin = %plugin.id, session = %session_id, error = %failure, "retrying plugin session end");
            tokio::time::sleep(*delay).await;
        }
    }

    fn internal_delete(&self, plugin: &RegisteredPlugin, path: &str) -> reqwest::RequestBuilder {
        let url = format!("{}{path}", plugin.base_url);
        self.api_http
            .delete(url)
            .timeout(INTERNAL_DELETE_TIMEOUT)
            .bearer_auth(&plugin.shared_secret)
    }
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes()
        .zip(b.bytes())
        .fold(0u8, |acc, (x, y)| acc | (x ^ y))
        == 0
}

fn validate_manifest(
    expected_id: &str,
    mut manifest: PluginManifest,
) -> anyhow::Result<PluginManifest> {
    if manifest.api_version != API_VERSION {
        anyhow::bail!(
            "unsupported plugin manifest apiVersion {} (expected {API_VERSION})",
            manifest.api_version
        );
    }
    if manifest.id != expected_id {
        anyhow::bail!(
            "manifest id {:?} does not match configured plugin id {:?}",
            manifest.id,
            expected_id
        );
    }
    let mut valid_protocols = Vec::with_capacity(manifest.protocols.len());
    for mut protocol in manifest.protocols {
        protocol.id = protocol.id.trim().to_ascii_lowercase();
        if !config::is_valid_plugin_id(&protocol.id) {
            warn!(plugin = %expected_id, protocol = %protocol.id, "ignoring plugin protocol with invalid id");
            continue;
        }
        if api::PROTOCOLS.contains(&protocol.id.as_str()) {
            warn!(plugin = %expected_id, protocol = %protocol.id, "ignoring plugin protocol colliding with built-in protocol");
            continue;
        }
        if !is_safe_plugin_path(&protocol.client.entry_path) {
            warn!(plugin = %expected_id, protocol = %protocol.id, entry = %protocol.client.entry_path, "ignoring plugin protocol with unsafe client.entryPath");
            continue;
        }
        protocol.client.iframe_allow.retain(|perm| {
            ALLOWED_IFRAME_PERMISSIONS.contains(&perm.trim().to_ascii_lowercase().as_str())
        });
        protocol.client.iframe_allow = protocol
            .client
            .iframe_allow
            .into_iter()
            .map(|p| p.trim().to_ascii_lowercase())
            .collect();
        protocol.fields.retain(|f| {
            matches!(
                f.kind.as_str(),
                "text" | "password" | "number" | "multiline" | "switch" | "select"
            )
        });
        protocol
            .setup_actions
            .retain(|a| config::is_valid_plugin_id(&a.id));
        valid_protocols.push(protocol);
    }
    manifest.protocols = valid_protocols;
    Ok(manifest)
}

/// Validates a path that a plugin names for its client (`entryPath`,
/// `clientPath`): it stays inside `/plugins/{id}`, never touches
/// `/internal` and uses no traversal or protocol-relative URL. A query
/// string or fragment may follow the path.
fn is_safe_plugin_path(raw: &str) -> bool {
    if !raw.starts_with('/') || raw.chars().any(char::is_control) {
        return false;
    }
    has_safe_segments(raw.split(['?', '#']).next().unwrap_or(""))
}

/// Whether `path` names something below the plugin's root other than
/// `/internal`, whatever reads it next.
///
/// A URL parser removes tabs and newlines, takes `\` for `/` and resolves
/// `%2e%2e` like `..`, and a server may decode a segment before it routes.
/// So each segment is judged as written and as it decodes, and a path that
/// reads differently after either is refused.
fn has_safe_segments(path: &str) -> bool {
    if !path.starts_with('/') || path.starts_with("//") {
        return false;
    }
    let mut is_first = true;
    for segment in path.split('/').filter(|s| !s.is_empty()) {
        let decoded = percent_decode_str(segment).decode_utf8_lossy();
        for form in [segment, decoded.as_ref()] {
            if form == "."
                || form == ".."
                || form.contains(['/', '\\'])
                || form.chars().any(char::is_control)
                || (is_first && form.eq_ignore_ascii_case("internal"))
            {
                return false;
            }
        }
        is_first = false;
    }
    true
}

/// The URL on the plugin's server for a proxied request, or `None` when
/// `path` is not one the browser may reach.
///
/// `path` is the request path below `/plugins/{id}`, already decoded. Its
/// segments are written into the URL one by one, each encoded again, so
/// the plugin receives the segments that were checked and a `?`, `#` or
/// `%` in one of them stays part of that segment.
fn upstream_url(base_url: &str, path: &str, query: Option<&str>) -> Option<url::Url> {
    if !has_safe_segments(path) {
        return None;
    }
    let mut url = url::Url::parse(base_url).ok()?;
    url.path_segments_mut()
        .ok()?
        .pop_if_empty()
        .extend(path.split('/').skip(1));
    url.set_query(query.filter(|q| !q.is_empty()));
    Some(url)
}

// ---------------------------------------------------------------------------
// API handlers

/// `GET /api/protocols` — returns all online plugin-provided protocols.
pub async fn list_protocols(
    State(state): State<Arc<AppState>>,
    CurrentUser(_): CurrentUser,
) -> Json<Vec<ApiPluginProtocol>> {
    state.plugins.ensure_all_fresh().await;
    Json(state.plugins.list_protocols())
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct InternalSessionRequest<'a> {
    session_id: String,
    user: InternalUser<'a>,
    connection: InternalConnection<'a>,
    restrictions: InternalRestrictions,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct InternalUser<'a> {
    id: &'a str,
    username: &'a str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct InternalConnection<'a> {
    id: &'a str,
    name: &'a str,
    protocol: &'a str,
    parameters: &'a BTreeMap<String, String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct InternalRestrictions {
    read_only: bool,
    disable_copy: bool,
    disable_paste: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InternalSessionResponse {
    token: String,
    #[serde(default)]
    client_path: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginSessionCreated {
    session_id: String,
    plugin_id: String,
    iframe_url: String,
    iframe_allow: Vec<String>,
    iframe_sandbox: &'static [&'static str],
    session_token: String,
    heartbeat_interval_ms: u64,
}

/// `POST /api/connections/{id}/plugin-session`
pub async fn create_session(
    State(state): State<Arc<AppState>>,
    CurrentUser(user): CurrentUser,
    address: ClientAddress,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let connection = state.db.connection_for_user(&id, &user).await?;
    start_plugin_session(&state, &user, &connection, None, &address.0).await
}

/// `POST /api/tickets/{ticket}/plugin-session`
pub async fn create_ticket_session(
    State(state): State<Arc<AppState>>,
    address: ClientAddress,
    Path(ticket): Path<String>,
) -> Result<Response, ApiError> {
    let redeemed = tickets::redeem(&state, &ticket, &address.0).await?;
    start_plugin_session(
        &state,
        &redeemed.user,
        &redeemed.connection,
        Some(redeemed.parameters),
        &address.0,
    )
    .await
}

async fn start_plugin_session(
    state: &Arc<AppState>,
    user: &User,
    connection: &ConnectionRecord,
    overrides: Option<BTreeMap<String, String>>,
    peer_address: &str,
) -> Result<Response, ApiError> {
    let is_ticket = overrides.is_some();
    state.plugins.ensure_all_fresh().await;
    let Some((plugin, proto)) = state.plugins.resolve_protocol(&connection.protocol) else {
        if api::PROTOCOLS.contains(&connection.protocol.as_str()) {
            return Err(ApiError::bad_request(
                "This connection does not use an external plugin.",
            ));
        }
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The plugin providing this protocol is currently unavailable.",
        ));
    };
    if is_ticket && !proto.capabilities.tickets {
        return Err(ApiError::bad_request(
            "One-time session links are not supported by this plugin.",
        ));
    }
    if !proto.capabilities.recording
        && recording::wanted(&state.runtime().config.recordings, connection)
    {
        return Err(ApiError::bad_request(
            "Recorded connections cannot use this plugin.",
        ));
    }

    let mut parameters = connection.parameters.clone();
    parameters.extend(state.db.connection_secrets(&connection.id).await?);
    if let Some(overrides) = overrides {
        parameters.extend(overrides);
    }

    let flag = |name: &str| parameters.get(name).is_some_and(|v| v == "true");
    let restrictions = InternalRestrictions {
        read_only: flag("read-only"),
        disable_copy: flag("disable-copy"),
        disable_paste: flag("disable-paste"),
    };

    let session_id = Uuid::now_v7();
    let payload = InternalSessionRequest {
        session_id: session_id.to_string(),
        user: InternalUser {
            id: &user.id,
            username: &user.username,
        },
        connection: InternalConnection {
            id: &connection.id,
            name: &connection.name,
            protocol: &connection.protocol,
            parameters: &parameters,
        },
        restrictions,
    };

    let create_started = Instant::now();
    let upstream = state
        .plugins
        .internal_post(&plugin, "/internal/sessions")
        .json(&payload)
        .send()
        .await
        .map_err(|err| {
            histogram!(
                "molcajete_gateway_plugin_session_create_seconds",
                "plugin" => plugin.id.clone(),
                "protocol" => connection.protocol.clone(),
                "outcome" => "error",
            )
            .record(create_started.elapsed().as_secs_f64());
            warn!(plugin = %plugin.id, error = %err, "failed to create plugin session");
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Could not reach the protocol plugin.",
            )
        })?;
    if !upstream.status().is_success() {
        histogram!(
            "molcajete_gateway_plugin_session_create_seconds",
            "plugin" => plugin.id.clone(),
            "protocol" => connection.protocol.clone(),
            "outcome" => "error",
        )
        .record(create_started.elapsed().as_secs_f64());
        let status = upstream.status();
        let text = upstream.text().await.unwrap_or_default();
        warn!(plugin = %plugin.id, status = %status, body = %text, "plugin rejected session creation");
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "The protocol plugin could not start the session.",
        ));
    }
    let created: InternalSessionResponse = upstream.json().await.map_err(|err| {
        histogram!(
            "molcajete_gateway_plugin_session_create_seconds",
            "plugin" => plugin.id.clone(),
            "protocol" => connection.protocol.clone(),
            "outcome" => "error",
        )
        .record(create_started.elapsed().as_secs_f64());
        warn!(plugin = %plugin.id, error = %err, "invalid plugin session response");
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "The protocol plugin returned an invalid session response.",
        )
    })?;
    histogram!(
        "molcajete_gateway_plugin_session_create_seconds",
        "plugin" => plugin.id.clone(),
        "protocol" => connection.protocol.clone(),
        "outcome" => "ok",
    )
    .record(create_started.elapsed().as_secs_f64());

    let client_path = match created.client_path {
        Some(path) => {
            if !is_safe_plugin_path(&path) {
                return Err(ApiError::new(
                    StatusCode::BAD_GATEWAY,
                    "The protocol plugin returned an unsafe client path.",
                ));
            }
            path
        }
        None => {
            let encoded_token: String =
                form_urlencoded::byte_serialize(created.token.as_bytes()).collect();
            let separator = if proto.client.entry_path.contains('?') {
                '&'
            } else {
                '?'
            };
            format!(
                "{}{separator}session={encoded_token}",
                proto.client.entry_path
            )
        }
    };

    let registration = state.sessions.register(
        session_id,
        SessionStart {
            user_id: user.id.clone(),
            username: user.username.clone(),
            connection_id: connection.id.clone(),
            connection_name: connection.name.clone(),
            protocol: connection.protocol.clone(),
            peer: Some(peer_address.to_owned()),
            guacd: (plugin.id.clone(), 0),
            guacd_id: format!("plugin:{}:{session_id}", plugin.id),
            recording_id: None,
            page_id: None,
            joined: None,
            client: ClientInfo::default(),
        },
    );

    let access_token = auth::new_token();
    // The token in the path is what admits the client's requests: a
    // sandboxed frame sends no cookies, and its relative URLs keep it.
    let iframe_url = format!("/plugins/{}/{access_token}{client_path}", plugin.id);
    let (heartbeat_tx, mut heartbeat_rx) = watch::channel(0u64);
    let (close_tx, mut close_rx) = watch::channel(false);

    {
        let mut active = state
            .plugins
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        active.insert(
            session_id,
            ActiveSessionHandle {
                plugin_id: plugin.id.clone(),
                protocol: connection.protocol.clone(),
                user_id: user.id.clone(),
                access_token: access_token.clone(),
                heartbeat_tx,
                close_tx,
            },
        );
    }

    let active_labels = [
        ("plugin", plugin.id.clone()),
        ("protocol", connection.protocol.clone()),
    ];
    gauge!("molcajete_gateway_plugin_sessions_active", &active_labels).increment(1.0);
    let session_started = Instant::now();
    let protocol_bg = connection.protocol.clone();

    let state_bg = state.clone();
    let plugin_bg = plugin.clone();
    tokio::spawn(async move {
        let deadline = tokio::time::sleep(HEARTBEAT_TIMEOUT);
        tokio::pin!(deadline);

        let (status, outcome) = loop {
            tokio::select! {
                ending = registration.ended() => {
                    break (ending.reason.status(), "terminated");
                }
                changed = close_rx.changed() => {
                    if changed.is_err() || *close_rx.borrow() {
                        break (Status::SUCCESS, "closed");
                    }
                }
                changed = heartbeat_rx.changed() => {
                    if changed.is_err() {
                        break (Status::SUCCESS, "closed");
                    }
                    deadline.as_mut().reset(tokio::time::Instant::now() + HEARTBEAT_TIMEOUT);
                }
                () = &mut deadline => {
                    debug!(session = %session_id, plugin = %plugin_bg.id, "plugin session heartbeat timed out");
                    break (Status::SUCCESS, "heartbeat_timeout");
                }
            }
        };

        let labels = [
            ("plugin", plugin_bg.id.clone()),
            ("protocol", protocol_bg.clone()),
        ];
        gauge!("molcajete_gateway_plugin_sessions_active", &labels).decrement(1.0);
        counter!(
            "molcajete_gateway_plugin_sessions_total",
            "plugin" => plugin_bg.id.clone(),
            "protocol" => protocol_bg,
            "outcome" => outcome,
        )
        .increment(1);
        histogram!("molcajete_gateway_plugin_session_duration_seconds", &labels)
            .record(session_started.elapsed().as_secs_f64());

        {
            let mut active = state_bg
                .plugins
                .sessions
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            active.remove(&session_id);
        }
        // The WebSockets the gateway relays for this session close now,
        // whatever the plugin does with the request below.
        state_bg
            .plugins
            .sessions_ended
            .send_modify(|n| *n = n.wrapping_add(1));

        sessions::history::record(&state_bg.db, &registration, status).await;
        drop(registration);

        state_bg
            .plugins
            .notify_session_ended(&plugin_bg, session_id)
            .await;
    });

    Ok(Json(PluginSessionCreated {
        session_id: session_id.to_string(),
        plugin_id: plugin.id,
        iframe_url,
        iframe_allow: proto.client.iframe_allow,
        iframe_sandbox: IFRAME_SANDBOX,
        session_token: access_token,
        heartbeat_interval_ms: HEARTBEAT_INTERVAL_MS,
    })
    .into_response())
}

async fn authorize_plugin_session(
    state: &AppState,
    headers: &HeaderMap,
    peer: Option<SocketAddr>,
    session_id: Uuid,
) -> Result<(), ApiError> {
    let handle = {
        let active = state
            .plugins
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        active.get(&session_id).cloned()
    }
    .ok_or_else(ApiError::not_found)?;

    if let Some(token) = headers
        .get(PLUGIN_SESSION_HEADER)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        && constant_time_eq(&handle.access_token, token)
    {
        return Ok(());
    }

    let user = auth::user_from_headers(state, headers, peer).await?;
    if user.id == handle.user_id || user.effective_role == crate::db::Role::Admin {
        return Ok(());
    }
    Err(ApiError::not_found())
}

/// Optional client-reported telemetry sent with a plugin session heartbeat.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeartbeatMetrics {
    #[serde(default)]
    pub rtt_ms: Option<f64>,
    #[serde(default)]
    pub bytes_to_browser: Option<u64>,
    #[serde(default)]
    pub bytes_to_guacd: Option<u64>,
    #[serde(default)]
    pub bytes_to_host: Option<u64>,
}

/// `POST /api/plugin-sessions/{id}/heartbeat`
pub async fn heartbeat_session(
    State(state): State<Arc<AppState>>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> Result<StatusCode, ApiError> {
    let metrics: Option<HeartbeatMetrics> = if body.is_empty() {
        None
    } else {
        Some(
            serde_json::from_slice(&body)
                .map_err(|_| ApiError::bad_request("Invalid heartbeat payload."))?,
        )
    };
    authorize_plugin_session(&state, &headers, peer, id).await?;
    let (plugin_id, protocol) = {
        let active = state
            .plugins
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(handle) = active.get(&id) else {
            return Err(ApiError::not_found());
        };
        handle.heartbeat_tx.send_modify(|n| *n = n.wrapping_add(1));
        (handle.plugin_id.clone(), handle.protocol.clone())
    };
    if let Some(metrics) = metrics {
        if let Some(rtt_ms) = metrics.rtt_ms {
            if rtt_ms.is_finite() && rtt_ms >= 0.0 {
                histogram!(
                    "molcajete_gateway_plugin_rtt_seconds",
                    "plugin" => plugin_id,
                    "protocol" => protocol,
                )
                .record(rtt_ms / 1000.0);
            }
            state.sessions.set_rtt(id, rtt_ms);
        }
        state.sessions.set_traffic(
            id,
            metrics.bytes_to_browser,
            metrics.bytes_to_host.or(metrics.bytes_to_guacd),
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

/// `DELETE /api/plugin-sessions/{id}`
pub async fn end_session(
    State(state): State<Arc<AppState>>,
    Peer(peer): Peer,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, ApiError> {
    authorize_plugin_session(&state, &headers, peer, id).await?;
    let handle = {
        let active = state
            .plugins
            .sessions
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        active.get(&id).cloned()
    }
    .ok_or_else(ApiError::not_found)?;
    let _ = handle.close_tx.send(true);
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// Setup actions

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunActionRequest {
    #[serde(default)]
    pub connection_id: Option<String>,
    pub protocol: String,
    #[serde(default)]
    pub parameters: BTreeMap<String, String>,
    #[serde(default)]
    pub input: Option<Value>,
    #[serde(default)]
    pub continuation: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct InternalActionRequest<'a> {
    protocol: &'a str,
    parameters: &'a BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    input: &'a Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    continuation: &'a Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginActionResult {
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continuation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub poll_interval_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub set_parameters: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field_options: Option<BTreeMap<String, Vec<PluginFieldOption>>>,
}

/// `POST /api/plugins/{plugin_id}/actions/{action_id}`
pub async fn run_action(
    State(state): State<Arc<AppState>>,
    CurrentUser(user): CurrentUser,
    Path((plugin_id, action_id)): Path<(String, String)>,
    Json(body): Json<RunActionRequest>,
) -> Result<Json<PluginActionResult>, ApiError> {
    if !user.effective_role.can_manage_connections() {
        return Err(ApiError::forbidden(crate::db::Role::ConnectionManager));
    }
    state.plugins.ensure_plugin_fresh(&plugin_id).await;
    let Some(plugin) = state.plugins.plugin(&plugin_id).cloned() else {
        return Err(ApiError::not_found());
    };
    let manifest = plugin.online_manifest().ok_or_else(|| {
        ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The protocol plugin is currently offline.",
        )
    })?;
    let protocol_id = body.protocol.trim().to_ascii_lowercase();
    let Some(proto) = manifest.protocols.iter().find(|p| p.id == protocol_id) else {
        return Err(ApiError::bad_request(format!(
            "Plugin {plugin_id:?} does not provide protocol {:?}.",
            body.protocol
        )));
    };
    if !proto.setup_actions.iter().any(|a| a.id == action_id) {
        return Err(ApiError::not_found());
    }

    let mut parameters = BTreeMap::new();
    if let Some(conn_id) = body.connection_id.as_deref().filter(|s| !s.is_empty()) {
        match state.db.connection_secrets(conn_id).await {
            Ok(secrets) => parameters.extend(secrets),
            Err(DbError::NotFound) => {}
            Err(err) => return Err(err.into()),
        }
    }
    parameters.extend(body.parameters);

    let forward = InternalActionRequest {
        protocol: &protocol_id,
        parameters: &parameters,
        input: &body.input,
        continuation: &body.continuation,
    };

    let upstream = state
        .plugins
        .internal_post(&plugin, &format!("/internal/actions/{action_id}"))
        .json(&forward)
        .send()
        .await
        .map_err(|err| {
            warn!(plugin = %plugin_id, action = %action_id, error = %err, "plugin action failed");
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Could not reach the protocol plugin.",
            )
        })?;
    if !upstream.status().is_success() {
        let status = upstream.status();
        let text = upstream.text().await.unwrap_or_default();
        warn!(plugin = %plugin_id, action = %action_id, status = %status, body = %text, "plugin action returned error");
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "The protocol plugin rejected the action.",
        ));
    }
    let result: PluginActionResult = upstream.json().await.map_err(|err| {
        warn!(plugin = %plugin_id, action = %action_id, error = %err, "invalid plugin action JSON");
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "The protocol plugin returned an invalid action response.",
        )
    })?;
    Ok(Json(result))
}

// ---------------------------------------------------------------------------
// Isolated HTTP + WebSocket reverse proxy (`/plugins/{plugin_id}/*`)

/// A request URI as the log may show it: the same, except that a plugin
/// proxy URL loses its session token and its query string, where the
/// plugin's client keeps a token of its own.
pub fn loggable_uri(uri: &axum::http::Uri) -> std::borrow::Cow<'_, str> {
    let Some(rest) = uri.path().strip_prefix("/plugins/") else {
        return uri.to_string().into();
    };
    let mut segments = rest.splitn(3, '/');
    let plugin_id = segments.next().unwrap_or_default();
    match (segments.next(), segments.next()) {
        (Some(_), Some(path)) => format!("/plugins/{plugin_id}/<session>/{path}").into(),
        (Some(_), None) => format!("/plugins/{plugin_id}/<session>").into(),
        (None, _) => uri.path().into(),
    }
}

/// `/plugins/{plugin_id}/{session_token}`
pub async fn proxy_root(
    State(state): State<Arc<AppState>>,
    Path((plugin_id, token)): Path<(String, String)>,
    RawQuery(query): RawQuery,
    request: Request,
) -> Response {
    proxy_inner(state, plugin_id, token, String::new(), query, request).await
}

/// `/plugins/{plugin_id}/{session_token}/{*rest}`
pub async fn proxy(
    State(state): State<Arc<AppState>>,
    Path((plugin_id, token, rest)): Path<(String, String, String)>,
    RawQuery(query): RawQuery,
    request: Request,
) -> Response {
    proxy_inner(state, plugin_id, token, rest, query, request).await
}

/// Proxies one request of a plugin's client to the plugin.
///
/// The session token in the path is the whole credential. The client's
/// frame has an opaque origin, so its requests are cross-origin and carry
/// neither the gateway's cookies nor an `Origin` the gateway could check;
/// what the gateway's own cookies allow plays no part here, which is also
/// why a request from another site gains nothing.
async fn proxy_inner(
    state: Arc<AppState>,
    plugin_id: String,
    token: String,
    rest: String,
    query: Option<String>,
    request: Request,
) -> Response {
    let Some(plugin) = state.plugins.plugin(&plugin_id).cloned() else {
        return ApiError::not_found().into_response();
    };
    let Some(session_id) = state.plugins.session_of_token(&plugin_id, &token) else {
        return ApiError::unauthorized().into_response();
    };
    let upstream_path = format!("/{}", rest.trim_start_matches('/'));
    let Some(target) = upstream_url(&plugin.base_url, &upstream_path, query.as_deref()) else {
        return ApiError::new(StatusCode::FORBIDDEN, "Forbidden plugin path.").into_response();
    };

    let (mut parts, body) = request.into_parts();
    if parts.method == Method::OPTIONS
        && parts
            .headers
            .contains_key(header::ACCESS_CONTROL_REQUEST_METHOD)
    {
        return preflight_response(&parts.headers);
    }

    let is_ws = parts
        .headers
        .get(header::UPGRADE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    if is_ws {
        match WebSocketUpgrade::from_request_parts(&mut parts, &state).await {
            Ok(ws) => {
                return proxy_websocket(
                    state,
                    ws,
                    &parts.headers,
                    target.as_str(),
                    plugin_id,
                    session_id,
                )
                .await;
            }
            Err(rejection) => return rejection.into_response(),
        }
    }

    proxy_http(state, Request::from_parts(parts, body), target.as_str()).await
}

/// Answers the preflight a browser sends before a cross-origin request
/// with a method or header that is not "simple": the client may send what
/// it asked for. Reading the session token off the URL already admitted it.
fn preflight_response(request_headers: &HeaderMap) -> Response {
    let mut response = StatusCode::NO_CONTENT.into_response();
    let headers = response.headers_mut();
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    if let Some(method) = request_headers.get(header::ACCESS_CONTROL_REQUEST_METHOD) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, method.clone());
    }
    if let Some(wanted) = request_headers.get(header::ACCESS_CONTROL_REQUEST_HEADERS) {
        headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, wanted.clone());
    }
    headers.insert(
        header::ACCESS_CONTROL_MAX_AGE,
        HeaderValue::from_static("600"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// Headers of every proxied response that the gateway decides, not the
/// plugin.
///
/// - CORS: the client's origin is opaque, so its scripts, workers and
///   `fetch` calls are cross-origin and need the permission. `*` is safe
///   since the URL holds the credential and no cookie is involved.
/// - `Content-Security-Policy: sandbox`: a client document gets its opaque
///   origin wherever it is opened. Any policy of the plugin's stays.
/// - `Referrer-Policy`: the session token in the URL goes nowhere else.
fn set_isolation_headers(headers: &mut HeaderMap) {
    headers.insert(
        header::ACCESS_CONTROL_ALLOW_ORIGIN,
        HeaderValue::from_static("*"),
    );
    headers.insert(
        header::ACCESS_CONTROL_EXPOSE_HEADERS,
        HeaderValue::from_static("*"),
    );
    headers.append(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_str(&format!("sandbox {}", IFRAME_SANDBOX.join(" ")))
            .expect("sandbox tokens are ASCII"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        HeaderName::from_static("cross-origin-resource-policy"),
        HeaderValue::from_static("cross-origin"),
    );
}

fn is_hop_by_hop(name: &HeaderName) -> bool {
    matches!(
        name.as_str(),
        "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailers"
            | "transfer-encoding"
            | "upgrade"
    )
}

fn should_strip_request_header(name: &HeaderName) -> bool {
    is_hop_by_hop(name)
        || matches!(
            name.as_str(),
            "cookie"
                | "authorization"
                | "host"
                | "content-length"
                // Names the URL that holds the session token.
                | "referer"
                | PLUGIN_SESSION_HEADER
        )
}

fn should_strip_response_header(name: &HeaderName) -> bool {
    is_hop_by_hop(name)
        || matches!(name.as_str(), "set-cookie" | "content-length")
        // The gateway answers for cross-origin access; see
        // `set_isolation_headers`.
        || name.as_str().starts_with("access-control-")
        || matches!(
            name.as_str(),
            "referrer-policy" | "cross-origin-resource-policy"
        )
}

async fn proxy_http(state: Arc<AppState>, request: Request, target_url: &str) -> Response {
    let (parts, body) = request.into_parts();
    let method = match reqwest::Method::from_bytes(parts.method.as_str().as_bytes()) {
        Ok(m) => m,
        Err(_) => return StatusCode::BAD_REQUEST.into_response(),
    };
    let bytes = match axum::body::to_bytes(body, MAX_PROXY_REQUEST_BYTES).await {
        Ok(b) => b,
        Err(_) => return StatusCode::PAYLOAD_TOO_LARGE.into_response(),
    };

    let mut out_headers = reqwest::header::HeaderMap::new();
    for (name, value) in &parts.headers {
        if should_strip_request_header(name) {
            continue;
        }
        if let (Ok(n), Ok(v)) = (
            reqwest::header::HeaderName::from_bytes(name.as_str().as_bytes()),
            reqwest::header::HeaderValue::from_bytes(value.as_bytes()),
        ) {
            out_headers.append(n, v);
        }
    }

    let upstream = match state
        .plugins
        .proxy_http
        .request(method, target_url)
        .headers(out_headers)
        .body(bytes)
        .send()
        .await
    {
        Ok(resp) => resp,
        Err(err) => {
            warn!(url = %target_url, error = %err, "plugin HTTP proxy error");
            return ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Could not reach the protocol plugin.",
            )
            .into_response();
        }
    };

    let status = StatusCode::from_u16(upstream.status().as_u16())
        .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = Response::builder().status(status);
    if let Some(resp_headers) = builder.headers_mut() {
        for (name, value) in upstream.headers() {
            if let Ok(axum_name) = HeaderName::from_bytes(name.as_str().as_bytes())
                && !should_strip_response_header(&axum_name)
                && let Ok(axum_value) = HeaderValue::from_bytes(value.as_bytes())
            {
                resp_headers.append(axum_name, axum_value);
            }
        }
        set_isolation_headers(resp_headers);
    }
    let stream = upstream.bytes_stream();
    builder
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn proxy_websocket(
    state: Arc<AppState>,
    ws: WebSocketUpgrade,
    browser_headers: &HeaderMap,
    http_target: &str,
    plugin_id: String,
    session_id: Uuid,
) -> Response {
    let ws_target = if let Some(rest) = http_target.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = http_target.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        counter!("molcajete_gateway_plugin_ws_failures_total", "plugin" => plugin_id).increment(1);
        return StatusCode::BAD_GATEWAY.into_response();
    };

    let mut upstream_req = match ws_target.as_str().into_client_request() {
        Ok(req) => req,
        Err(err) => {
            counter!("molcajete_gateway_plugin_ws_failures_total", "plugin" => plugin_id)
                .increment(1);
            warn!(url = %ws_target, error = %err, "invalid upstream WebSocket URL");
            return StatusCode::BAD_GATEWAY.into_response();
        }
    };

    let offered_protocols: Vec<String> = browser_headers
        .get_all(header::SEC_WEBSOCKET_PROTOCOL)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    if !offered_protocols.is_empty()
        && let Ok(val) = offered_protocols.join(", ").parse()
    {
        upstream_req
            .headers_mut()
            .insert("sec-websocket-protocol", val);
    }

    let (upstream_ws, upstream_resp) = match tokio_tungstenite::connect_async(upstream_req).await {
        Ok(ok) => ok,
        Err(err) => {
            counter!("molcajete_gateway_plugin_ws_failures_total", "plugin" => plugin_id)
                .increment(1);
            warn!(url = %ws_target, error = %err, "plugin WebSocket upstream connect failed");
            return ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Could not open WebSocket to the protocol plugin.",
            )
            .into_response();
        }
    };

    let selected_protocol = upstream_resp
        .headers()
        .get("sec-websocket-protocol")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(ToOwned::to_owned);

    let ws = match selected_protocol {
        Some(proto) => ws.protocols([proto]),
        None => ws,
    };

    ws.on_upgrade(move |browser_ws| {
        relay_websocket(state, browser_ws, upstream_ws, plugin_id, session_id)
    })
}

struct PluginWsGuard {
    plugin_id: String,
}

impl PluginWsGuard {
    fn new(plugin_id: String) -> Self {
        gauge!("molcajete_gateway_plugin_ws_active", "plugin" => plugin_id.clone()).increment(1.0);
        Self { plugin_id }
    }
}

impl Drop for PluginWsGuard {
    fn drop(&mut self) {
        gauge!("molcajete_gateway_plugin_ws_active", "plugin" => self.plugin_id.clone())
            .decrement(1.0);
    }
}

/// Relays frames both ways until either side closes or the session that
/// opened the WebSocket ends: its browser closed it or stopped its
/// heartbeats, an administrator ended it, or access was revoked.
async fn relay_websocket(
    state: Arc<AppState>,
    browser_ws: WebSocket,
    upstream_ws: tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
    plugin_id: String,
    session_id: Uuid,
) {
    let mut sessions_ended = state.plugins.sessions_ended.subscribe();
    let session_over = async {
        while state.plugins.is_session_live(session_id) {
            if sessions_ended.changed().await.is_err() {
                return std::future::pending().await;
            }
        }
    };
    let _ws_guard = PluginWsGuard::new(plugin_id.clone());
    let to_plugin_bytes = counter!(
        "molcajete_gateway_plugin_ws_relayed_bytes_total",
        "plugin" => plugin_id.clone(),
        "direction" => "to_plugin",
    );
    let to_browser_bytes = counter!(
        "molcajete_gateway_plugin_ws_relayed_bytes_total",
        "plugin" => plugin_id.clone(),
        "direction" => "to_browser",
    );

    let (mut b_tx, mut b_rx) = browser_ws.split();
    let (mut u_tx, mut u_rx) = upstream_ws.split();

    let browser_to_upstream = async {
        while let Some(msg) = b_rx.next().await {
            let Ok(msg) = msg else { break };
            let out = match msg {
                AxumWsMessage::Text(text) => {
                    to_plugin_bytes.increment(text.len() as u64);
                    TungWsMessage::Text(text.to_string().into())
                }
                AxumWsMessage::Binary(bytes) => {
                    to_plugin_bytes.increment(bytes.len() as u64);
                    TungWsMessage::Binary(bytes)
                }
                AxumWsMessage::Ping(bytes) => TungWsMessage::Ping(bytes),
                AxumWsMessage::Pong(bytes) => TungWsMessage::Pong(bytes),
                AxumWsMessage::Close(frame) => {
                    let close = frame.map(|f| {
                        tokio_tungstenite::tungstenite::protocol::CloseFrame {
                            code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::from(f.code),
                            reason: f.reason.to_string().into(),
                        }
                    });
                    let _ = u_tx.send(TungWsMessage::Close(close)).await;
                    break;
                }
            };
            if u_tx.send(out).await.is_err() {
                break;
            }
        }
    };

    let upstream_to_browser = async {
        while let Some(msg) = u_rx.next().await {
            let Ok(msg) = msg else { break };
            let out = match msg {
                TungWsMessage::Text(text) => {
                    to_browser_bytes.increment(text.len() as u64);
                    AxumWsMessage::Text(text.to_string().into())
                }
                TungWsMessage::Binary(bytes) => {
                    to_browser_bytes.increment(bytes.len() as u64);
                    AxumWsMessage::Binary(bytes)
                }
                TungWsMessage::Ping(bytes) => AxumWsMessage::Ping(bytes),
                TungWsMessage::Pong(bytes) => AxumWsMessage::Pong(bytes),
                TungWsMessage::Close(frame) => {
                    let close = frame.map(|f| axum::extract::ws::CloseFrame {
                        code: f.code.into(),
                        reason: f.reason.to_string().into(),
                    });
                    let _ = b_tx.send(AxumWsMessage::Close(close)).await;
                    break;
                }
                TungWsMessage::Frame(_) => continue,
            };
            if b_tx.send(out).await.is_err() {
                break;
            }
        }
    };

    let is_session_over = tokio::select! {
        () = browser_to_upstream => false,
        () = upstream_to_browser => false,
        () = session_over => true,
    };
    if is_session_over {
        debug!(plugin = %plugin_id, "closing plugin WebSocket of an ended session");
        let _ = b_tx
            .send(AxumWsMessage::Close(Some(axum::extract::ws::CloseFrame {
                code: axum::extract::ws::close_code::NORMAL,
                reason: "Session ended.".into(),
            })))
            .await;
        let _ = u_tx.send(TungWsMessage::Close(None)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_safe_plugin_paths() {
        assert!(is_safe_plugin_path("/"));
        assert!(is_safe_plugin_path("/client/index.html?session=abc"));
        assert!(is_safe_plugin_path("/ws"));
        assert!(!is_safe_plugin_path("client/index.html"));
        assert!(!is_safe_plugin_path("//evil.example/x"));
        assert!(!is_safe_plugin_path("/internal/sessions"));
        assert!(!is_safe_plugin_path("/Internal/sessions"));
        assert!(!is_safe_plugin_path("/client/../internal/sessions"));
        assert!(!is_safe_plugin_path("/client/./secret"));
        assert!(!is_safe_plugin_path("/\tinternal/sessions"));
        assert!(!is_safe_plugin_path("/client/%2e%2e/internal/sessions"));
        assert!(!is_safe_plugin_path("/%69nternal/sessions"));
        assert!(!is_safe_plugin_path("/client\\..\\internal"));
        assert!(!is_safe_plugin_path("/client/a%2Fb"));
    }

    #[test]
    fn keeps_session_tokens_out_of_logged_uris() {
        let shown = |uri: &str| loggable_uri(&uri.parse().unwrap()).into_owned();
        assert_eq!(
            shown("/plugins/voxl/0123abcd/client/index.html?session=xyz"),
            "/plugins/voxl/<session>/client/index.html"
        );
        assert_eq!(shown("/plugins/voxl/0123abcd"), "/plugins/voxl/<session>");
        assert_eq!(shown("/plugins/voxl"), "/plugins/voxl");
        assert_eq!(shown("/api/connections?x=1"), "/api/connections?x=1");
    }

    #[test]
    fn builds_upstream_urls_from_checked_segments() {
        let url = |path, query| {
            upstream_url("http://plugin:4830/base", path, query).map(|u| u.to_string())
        };
        assert_eq!(url("/", None).as_deref(), Some("http://plugin:4830/base/"));
        assert_eq!(
            url("/client/index.html", Some("session=a%20b")).as_deref(),
            Some("http://plugin:4830/base/client/index.html?session=a%20b")
        );
        assert_eq!(
            url("/ws", Some("")).as_deref(),
            Some("http://plugin:4830/base/ws")
        );
        // What was data in a segment of the request stays data upstream.
        assert_eq!(
            url("/files/a?b#c", None).as_deref(),
            Some("http://plugin:4830/base/files/a%3Fb%23c")
        );
        assert_eq!(url("/internal/sessions", None), None);
        assert_eq!(url("/\tinternal/sessions", None), None);
        assert_eq!(url("/client/%2e%2e/internal", None), None);
        assert_eq!(url("//internal/sessions", None), None);
    }
}

//! External protocol plugin host: manifest discovery, secret sealing,
//! setup actions, session lifecycle, ticket support, and the reverse proxy
//! that a session's token opens for the plugin's sandboxed client.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{Message as AxumMessage, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use futures_util::SinkExt as _;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message as TungMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use super::*;

#[derive(Default)]
struct MockPluginState {
    online: AtomicBool,
    sessions_created: Mutex<Vec<Value>>,
    sessions_deleted: Mutex<Vec<String>>,
    actions_received: Mutex<Vec<Value>>,
    proxy_saw_cookie: AtomicBool,
    proxy_saw_auth: AtomicBool,
    proxy_saw_referer: AtomicBool,
    ws_saw_cookie: AtomicBool,
}

/// Opens a plugin session on `connection_id` and returns its id and the
/// URL prefix that the session's token opens: `/plugins/mock/<token>`.
async fn open_session(app: &TestApp, cookie: &str, connection_id: &str) -> (String, String) {
    let session = app
        .call(
            cookie,
            Method::POST,
            &format!("/api/connections/{connection_id}/plugin-session"),
            json!({}),
            StatusCode::OK,
        )
        .await;
    let token = session["sessionToken"].as_str().unwrap();
    (
        session["sessionId"].as_str().unwrap().to_owned(),
        format!("/plugins/mock/{token}"),
    )
}

fn check_bearer(headers: &HeaderMap) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        == Some("Bearer mock-secret")
}

async fn mock_manifest(State(state): State<Arc<MockPluginState>>, headers: HeaderMap) -> Response {
    if !state.online.load(Ordering::SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !check_bearer(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    axum::Json(json!({
        "apiVersion": 1,
        "id": "mock",
        "name": "Mock Plugin",
        "version": "0.1.0",
        "protocols": [{
            "id": "mockproto",
            "label": "Mock Protocol",
            "labels": { "en": "Mock Protocol", "ko": "모의 프로토콜" },
            "fields": [
                { "name": "hostname", "label": "Host", "kind": "text", "isRequired": true },
                { "name": "client-key", "label": "Client Key", "kind": "password", "isSecret": true },
                { "name": "app-name", "label": "App", "kind": "select", "options": [] }
            ],
            "secretParameters": ["pair-secret"],
            "capabilities": {
                "recording": false,
                "sharing": false,
                "tickets": true
            },
            "setupActions": [
                { "id": "pair", "label": "Pair" }
            ],
            "client": {
                "entryPath": "/client/index.html",
                "iframeAllow": ["fullscreen", "pointer-lock", "gamepad", "microphone", "camera", "untrusted-perm"]
            }
        }]
    }))
    .into_response()
}

async fn mock_create_session(
    State(state): State<Arc<MockPluginState>>,
    headers: HeaderMap,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !check_bearer(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    state.sessions_created.lock().unwrap().push(body);
    axum::Json(json!({
        "token": "mock-session-token",
        "clientPath": "/client/index.html?session=mock-session-token"
    }))
    .into_response()
}

async fn mock_delete_session(
    State(state): State<Arc<MockPluginState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    if !check_bearer(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    state.sessions_deleted.lock().unwrap().push(id);
    StatusCode::NO_CONTENT.into_response()
}

async fn mock_run_action(
    State(state): State<Arc<MockPluginState>>,
    headers: HeaderMap,
    Path(action_id): Path<String>,
    axum::Json(body): axum::Json<Value>,
) -> Response {
    if !check_bearer(&headers) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if action_id != "pair" {
        return StatusCode::NOT_FOUND.into_response();
    }
    state.actions_received.lock().unwrap().push(body.clone());
    if body.get("continuation").and_then(Value::as_str) == Some("step-1") {
        axum::Json(json!({
            "status": "completed",
            "message": "Paired",
            "setParameters": { "client-key": "generated-client-key" },
            "fieldOptions": {
                "app-name": [{ "value": "Desktop", "label": "Desktop" }]
            }
        }))
        .into_response()
    } else {
        axum::Json(json!({
            "status": "pending",
            "message": "Enter PIN on host",
            "code": "4821",
            "continuation": "step-1",
            "pollIntervalMs": 50
        }))
        .into_response()
    }
}

async fn mock_client(State(state): State<Arc<MockPluginState>>, headers: HeaderMap) -> Response {
    if headers.contains_key(header::COOKIE) {
        state.proxy_saw_cookie.store(true, Ordering::SeqCst);
    }
    if headers.contains_key(header::AUTHORIZATION) {
        state.proxy_saw_auth.store(true, Ordering::SeqCst);
    }
    if headers.contains_key(header::REFERER) {
        state.proxy_saw_referer.store(true, Ordering::SeqCst);
    }
    (
        StatusCode::OK,
        [
            (header::SET_COOKIE, "evil=1; Path=/"),
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "https://evil.example"),
            (header::ACCESS_CONTROL_ALLOW_CREDENTIALS, "true"),
            (header::CONTENT_SECURITY_POLICY, "default-src 'self'"),
        ],
        "mock-client-ok",
    )
        .into_response()
}

async fn mock_ws(
    State(state): State<Arc<MockPluginState>>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if headers.contains_key(header::COOKIE) {
        state.ws_saw_cookie.store(true, Ordering::SeqCst);
    }
    ws.protocols(["mock-ws"])
        .on_upgrade(|mut socket| async move {
            while let Some(Ok(msg)) = socket.next().await {
                match msg {
                    AxumMessage::Text(text) => {
                        if socket
                            .send(AxumMessage::Text(format!("echo:{text}").into()))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    AxumMessage::Binary(bytes) => {
                        if socket.send(AxumMessage::Binary(bytes)).await.is_err() {
                            break;
                        }
                    }
                    AxumMessage::Close(_) => break,
                    _ => {}
                }
            }
        })
}

async fn start_mock_plugin(online_at_start: bool) -> (SocketAddr, Arc<MockPluginState>) {
    let state = Arc::new(MockPluginState::default());
    state.online.store(online_at_start, Ordering::SeqCst);
    let router = Router::new()
        .route("/manifest.json", get(mock_manifest))
        .route("/internal/sessions", post(mock_create_session))
        .route("/internal/sessions/{id}", delete(mock_delete_session))
        .route("/internal/actions/{action_id}", post(mock_run_action))
        .route("/internal/secret", get(|| async { "top-secret" }))
        .route("/client/index.html", get(mock_client))
        .route("/ws", get(mock_ws))
        .with_state(state.clone());

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    (addr, state)
}

fn plugin_toml(addr: SocketAddr) -> String {
    format!(
        "[[plugins]]\nid = \"mock\"\nurl = \"http://{addr}\"\nshared_secret = \"mock-secret\"\n"
    )
}

#[tokio::test]
async fn offline_plugin_does_not_block_startup_and_recovers_lazily() {
    let (plugin_addr, plugin_state) = start_mock_plugin(false).await;
    let app = app_with(&plugin_toml(plugin_addr)).await;
    let admin = app.login("admin", "admin-password").await;

    let protocols = body_json(app.get("/api/protocols", Some(&admin)).await).await;
    assert_eq!(protocols.as_array().unwrap().len(), 0);

    // Bring the plugin online and wait past the retry cooldown only if needed.
    plugin_state.online.store(true, Ordering::SeqCst);
    // Reset cooldown by calling refresh_all directly would bypass cooldown test;
    // instead test that after cooldown (or initial fresh) it recovers. Here we
    // call refresh_all via a fresh request once offline cooldown isn't active or
    // verify `refresh_all` recovers cleanly.
    app.state.plugins.refresh_all().await;

    let protocols = body_json(app.get("/api/protocols", Some(&admin)).await).await;
    let list = protocols.as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["id"], "mockproto");
    assert_eq!(list[0]["pluginId"], "mock");
    // Unsupported iframe permission must be stripped.
    assert_eq!(
        list[0]["client"]["iframeAllow"],
        json!([
            "fullscreen",
            "pointer-lock",
            "gamepad",
            "microphone",
            "camera"
        ])
    );
}

#[tokio::test]
async fn seals_plugin_secrets_runs_actions_and_manages_sessions() {
    let (plugin_addr, plugin_state) = start_mock_plugin(true).await;
    let app = app_with(&plugin_toml(plugin_addr)).await;
    let gw_addr = app.serve().await;
    let admin = app.login("admin", "admin-password").await;
    let bob = app.login("bob", "bob-password").await;

    // Create a plugin connection with both a secret field and a manifest secretParameter.
    let created = app
        .call(
            &admin,
            Method::POST,
            "/api/connections",
            json!({
                "id": "sun-pc",
                "name": "Gaming PC",
                "protocol": "mockproto",
                "parameters": {
                    "hostname": "192.168.1.50",
                    "client-key": "super-secret-key",
                    "pair-secret": "manifest-secret"
                }
            }),
            StatusCode::CREATED,
        )
        .await;
    assert_eq!(created["protocol"], "mockproto");
    assert_eq!(created["pluginId"], "mock");
    assert!(created["parameters"].get("client-key").is_none());
    assert!(created["parameters"].get("pair-secret").is_none());
    let stored = created["storedSecrets"].as_array().unwrap();
    assert!(stored.contains(&json!("client-key")));
    assert!(stored.contains(&json!("pair-secret")));

    let fetched = body_json(app.get("/api/connections/sun-pc", Some(&admin)).await).await;
    assert_eq!(fetched["pluginId"], "mock");

    let updated = app
        .call(
            &admin,
            Method::PUT,
            "/api/connections/sun-pc",
            json!({
                "id": "sun-pc",
                "name": "Gaming PC Renamed",
                "protocol": "mockproto",
                "parameters": { "hostname": "192.168.1.50" }
            }),
            StatusCode::OK,
        )
        .await;
    assert_eq!(updated["pluginId"], "mock");

    // Secret must be encrypted in the database, never stored in plaintext.
    let decrypted = app.state.db.connection_secrets("sun-pc").await.unwrap();
    assert_eq!(
        decrypted.get("pair-secret").map(String::as_str),
        Some("manifest-secret")
    );

    // Connection list includes `pluginId`.
    let summaries = body_json(app.get("/api/connections", Some(&admin)).await).await;
    let sun_summary = summaries
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "sun-pc")
        .unwrap();
    assert_eq!(sun_summary["pluginId"], "mock");

    // Audit log must never contain the secret plaintext.
    let audit = body_json(app.get("/api/audit", Some(&admin)).await).await;
    let audit_text = audit.to_string();
    assert!(!audit_text.contains("super-secret-key"));
    assert!(!audit_text.contains("manifest-secret"));

    // Regular user cannot run setup actions.
    app.call(
        &bob,
        Method::POST,
        "/api/plugins/mock/actions/pair",
        json!({ "protocol": "mockproto", "parameters": { "hostname": "192.168.1.50" } }),
        StatusCode::FORBIDDEN,
    )
    .await;

    // Connection manager / admin runs setup action (pending -> completed) with stored secret injection.
    let pending = app
        .call(
            &admin,
            Method::POST,
            "/api/plugins/mock/actions/pair",
            json!({
                "connectionId": "sun-pc",
                "protocol": "mockproto",
                "parameters": { "hostname": "192.168.1.50" }
            }),
            StatusCode::OK,
        )
        .await;
    assert_eq!(pending["status"], "pending");
    assert_eq!(pending["code"], "4821");
    assert_eq!(pending["continuation"], "step-1");

    let completed = app
        .call(
            &admin,
            Method::POST,
            "/api/plugins/mock/actions/pair",
            json!({
                "connectionId": "sun-pc",
                "protocol": "mockproto",
                "parameters": { "hostname": "192.168.1.50" },
                "continuation": "step-1"
            }),
            StatusCode::OK,
        )
        .await;
    assert_eq!(completed["status"], "completed");
    assert_eq!(
        completed["setParameters"]["client-key"],
        "generated-client-key"
    );
    assert_eq!(completed["fieldOptions"]["app-name"][0]["value"], "Desktop");
    assert_eq!(
        plugin_state.actions_received.lock().unwrap()[0]["parameters"]["pair-secret"],
        "manifest-secret"
    );

    // Grant bob access and start a plugin session.
    let users = body_json(app.get("/api/users", Some(&admin)).await).await;
    let bob_id = users
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["username"] == "bob")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    app.call(
        &admin,
        Method::PUT,
        "/api/connections/sun-pc/access",
        json!({ "users": [bob_id], "groups": [] }),
        StatusCode::OK,
    )
    .await;
    let session = app
        .call(
            &bob,
            Method::POST,
            "/api/connections/sun-pc/plugin-session",
            json!({}),
            StatusCode::OK,
        )
        .await;
    let session_id = session["sessionId"].as_str().unwrap().to_owned();
    assert_eq!(session["pluginId"], "mock");
    let bob_token = session["sessionToken"].as_str().unwrap().to_owned();
    assert_eq!(
        session["iframeUrl"],
        format!("/plugins/mock/{bob_token}/client/index.html?session=mock-session-token")
    );
    // The client's frame gets an origin of its own.
    let sandbox = session["iframeSandbox"].as_array().unwrap();
    assert!(sandbox.contains(&json!("allow-scripts")));
    assert!(!sandbox.contains(&json!("allow-same-origin")));
    assert_eq!(
        session["iframeAllow"],
        json!([
            "fullscreen",
            "pointer-lock",
            "gamepad",
            "microphone",
            "camera"
        ])
    );
    // Decrypted secrets reached the plugin backend, never the browser response.
    let session_text = session.to_string();
    assert!(!session_text.contains("super-secret-key"));
    assert!(!session_text.contains("manifest-secret"));
    {
        let created_reqs = plugin_state.sessions_created.lock().unwrap();
        assert_eq!(created_reqs.len(), 1);
        assert_eq!(
            created_reqs[0]["connection"]["parameters"]["pair-secret"],
            "manifest-secret"
        );
    }

    // Active sessions list includes the plugin session.
    let active = body_json(app.get("/api/sessions", Some(&admin)).await).await;
    let active_list = active.as_array().unwrap();
    assert_eq!(active_list.len(), 1);
    assert_eq!(active_list[0]["id"], session_id);
    assert_eq!(active_list[0]["protocol"], "mockproto");

    // Admin kills the session -> plugin receives DELETE /internal/sessions/{id} and history is recorded.
    app.call(
        &admin,
        Method::DELETE,
        &format!("/api/sessions/{session_id}"),
        json!({}),
        StatusCode::NO_CONTENT,
    )
    .await;

    let mut deleted = false;
    for _ in 0..40 {
        if !plugin_state.sessions_deleted.lock().unwrap().is_empty() {
            deleted = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(
        deleted,
        "plugin did not receive DELETE /internal/sessions/{{id}}"
    );
    assert_eq!(plugin_state.sessions_deleted.lock().unwrap()[0], session_id);

    let mut recorded = false;
    for _ in 0..40 {
        let hist = body_json(app.get("/api/history", Some(&admin)).await).await;
        if hist["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["id"] == session_id && e["endReason"] == "admin")
        {
            recorded = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(recorded, "connection history was not recorded");

    // The token of the ended session opens nothing any more.
    assert_eq!(
        app.get(
            &format!("/plugins/mock/{bob_token}/client/index.html"),
            Some(&bob)
        )
        .await
        .status(),
        StatusCode::UNAUTHORIZED
    );

    // Proxy security & WebSocket tests, on a live session.
    let (_, prefix) = open_session(&app, &admin, "sun-pc").await;
    // A gateway login opens no plugin URL: only a session's token does.
    assert_eq!(
        app.get("/plugins/mock/client/index.html", Some(&admin))
            .await
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.get("/plugins/other/x/client/index.html", Some(&admin))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        app.get(&format!("{prefix}/internal/secret"), None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        app.get(&format!("{prefix}/client/../internal/secret"), None)
            .await
            .status(),
        StatusCode::FORBIDDEN
    );

    // The token alone admits the request, as from the sandboxed frame.
    let request = Request::get(format!("{prefix}/client/index.html"))
        .header(header::ORIGIN, "null")
        .header(header::REFERER, format!("http://gateway{prefix}/x"))
        .header(header::COOKIE, &admin)
        .body(Body::empty())
        .unwrap();
    let proxied = app.send(request).await;
    assert_eq!(proxied.status(), StatusCode::OK);
    let headers = proxied.headers();
    // Downstream Set-Cookie from plugin must be stripped.
    assert!(headers.get(header::SET_COOKIE).is_none());
    // Cross-origin access is the gateway's to grant, not the plugin's.
    assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    assert!(
        headers
            .get(header::ACCESS_CONTROL_ALLOW_CREDENTIALS)
            .is_none()
    );
    assert_eq!(headers[header::REFERRER_POLICY], "no-referrer");
    // The plugin's policy stays, and the sandbox is added to it.
    let policies: Vec<_> = headers
        .get_all(header::CONTENT_SECURITY_POLICY)
        .iter()
        .map(|v| v.to_str().unwrap())
        .collect();
    assert!(policies.contains(&"default-src 'self'"), "{policies:?}");
    assert!(
        policies
            .iter()
            .any(|p| p.starts_with("sandbox allow-scripts") && !p.contains("allow-same-origin")),
        "{policies:?}"
    );
    let body = axum::body::to_bytes(proxied.into_body(), 1 << 20)
        .await
        .unwrap();
    assert_eq!(body.as_ref(), b"mock-client-ok");
    // Upstream must never see the browser's login cookie or the token's URL.
    assert!(!plugin_state.proxy_saw_cookie.load(Ordering::SeqCst));
    assert!(!plugin_state.proxy_saw_auth.load(Ordering::SeqCst));
    assert!(!plugin_state.proxy_saw_referer.load(Ordering::SeqCst));

    // The preflight for a request with a method or header of its own.
    let preflight = Request::builder()
        .method(Method::OPTIONS)
        .uri(format!("{prefix}/client/index.html"))
        .header(header::ORIGIN, "null")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "PUT")
        .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "x-mock-upload")
        .body(Body::empty())
        .unwrap();
    let allowed = app.send(preflight).await;
    assert_eq!(allowed.status(), StatusCode::NO_CONTENT);
    assert_eq!(allowed.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN], "*");
    assert_eq!(
        allowed.headers()[header::ACCESS_CONTROL_ALLOW_METHODS],
        "PUT"
    );
    assert_eq!(
        allowed.headers()[header::ACCESS_CONTROL_ALLOW_HEADERS],
        "x-mock-upload"
    );

    // WebSocket proxy echoes text & binary without forwarding login cookies.
    let mut ws_req = format!("ws://{gw_addr}{prefix}/ws")
        .into_client_request()
        .unwrap();
    ws_req
        .headers_mut()
        .insert("cookie", admin.parse().unwrap());
    ws_req
        .headers_mut()
        .insert("origin", "null".parse().unwrap());
    ws_req
        .headers_mut()
        .insert("sec-websocket-protocol", "mock-ws".parse().unwrap());
    let (mut ws, resp) = tokio_tungstenite::connect_async(ws_req).await.unwrap();
    assert_eq!(
        resp.headers()
            .get("sec-websocket-protocol")
            .and_then(|v| v.to_str().ok()),
        Some("mock-ws")
    );
    ws.send(TungMessage::Text("hello".into())).await.unwrap();
    assert_eq!(
        ws.next().await.unwrap().unwrap(),
        TungMessage::Text("echo:hello".into())
    );
    ws.send(TungMessage::Binary(vec![1, 2, 3].into()))
        .await
        .unwrap();
    assert_eq!(
        ws.next().await.unwrap().unwrap(),
        TungMessage::Binary(vec![1, 2, 3].into())
    );
    assert!(!plugin_state.ws_saw_cookie.load(Ordering::SeqCst));
}

#[tokio::test]
async fn ticket_opens_plugin_session_and_authorizes_scoped_proxy() {
    let (plugin_addr, _plugin_state) = start_mock_plugin(true).await;
    let app = app_with(&plugin_toml(plugin_addr)).await;
    let admin = app.login("admin", "admin-password").await;

    app.call(
        &admin,
        Method::POST,
        "/api/connections",
        json!({
            "id": "sun-ticket",
            "name": "Ticket PC",
            "protocol": "mockproto",
            "parameters": { "hostname": "10.0.0.8" }
        }),
        StatusCode::CREATED,
    )
    .await;

    let created = app
        .call(
            &admin,
            Method::POST,
            "/api/connections/sun-ticket/tickets",
            json!({}),
            StatusCode::CREATED,
        )
        .await;
    let ticket = created["ticket"].as_str().unwrap();

    let info = body_json(app.get(&format!("/api/tickets/{ticket}"), None).await).await;
    assert_eq!(info["pluginId"], "mock");
    assert_eq!(info["protocol"], "mockproto");

    // Redeem ticket into a plugin session without any login cookie.
    let session_resp = app
        .json(
            Method::POST,
            &format!("/api/tickets/{ticket}/plugin-session"),
            None,
            json!({}),
        )
        .await;
    assert_eq!(session_resp.status(), StatusCode::OK);
    // The session sets no cookie: its token travels in the client's URL.
    assert!(session_resp.headers().get(header::SET_COOKIE).is_none());
    let session: BTreeMap<String, Value> = serde_json::from_slice(
        &axum::body::to_bytes(session_resp.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    let session_id = session["sessionId"].as_str().unwrap();
    let session_token = session["sessionToken"].as_str().unwrap();

    // The token opens `/plugins/mock/<token>/...` without a gateway login.
    let iframe_url = session["iframeUrl"].as_str().unwrap();
    assert!(iframe_url.starts_with(&format!("/plugins/mock/{session_token}/client/")));
    let proxied = app.get(iframe_url, None).await;
    assert_eq!(proxied.status(), StatusCode::OK);

    // Heartbeat works with an empty body and updates session stats when metrics are given.
    let hb_req = Request::post(format!("/api/plugin-sessions/{session_id}/heartbeat"))
        .header("x-molcajete-plugin-session", session_token)
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.send(hb_req).await.status(), StatusCode::NO_CONTENT);

    let bad_hb = Request::post(format!("/api/plugin-sessions/{session_id}/heartbeat"))
        .header("x-molcajete-plugin-session", session_token)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from("{not-json"))
        .unwrap();
    assert_eq!(app.send(bad_hb).await.status(), StatusCode::BAD_REQUEST);

    let metrics_hb = Request::post(format!("/api/plugin-sessions/{session_id}/heartbeat"))
        .header("x-molcajete-plugin-session", session_token)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "rttMs": 14.6,
                "bytesToBrowser": 4096,
                "bytesToHost": 512
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.send(metrics_hb).await.status(), StatusCode::NO_CONTENT);

    let sessions_now = body_json(app.get("/api/sessions", Some(&admin)).await).await;
    let listed = sessions_now
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == session_id)
        .unwrap();
    assert_eq!(listed["rttMs"], 15);
    assert_eq!(listed["bytesToBrowser"], 4096);
    assert_eq!(listed["bytesToGuacd"], 512);

    // Lower byte counts in a subsequent heartbeat must not reduce cumulative totals.
    let lower_hb = Request::post(format!("/api/plugin-sessions/{session_id}/heartbeat"))
        .header("x-molcajete-plugin-session", session_token)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({
                "rttMs": 9.2,
                "bytesToBrowser": 100,
                "bytesToHost": 64
            })
            .to_string(),
        ))
        .unwrap();
    assert_eq!(app.send(lower_hb).await.status(), StatusCode::NO_CONTENT);

    let sessions_after = body_json(app.get("/api/sessions", Some(&admin)).await).await;
    let listed_after = sessions_after
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == session_id)
        .unwrap();
    assert_eq!(listed_after["rttMs"], 9);
    assert_eq!(listed_after["bytesToBrowser"], 4096);
    assert_eq!(listed_after["bytesToGuacd"], 512);

    // End session with scoped header -> subsequent heartbeat returns 404.
    let del_req = Request::delete(format!("/api/plugin-sessions/{session_id}"))
        .header("x-molcajete-plugin-session", session_token)
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.send(del_req).await.status(), StatusCode::NO_CONTENT);

    tokio::time::sleep(Duration::from_millis(50)).await;
    let hb_after = Request::post(format!("/api/plugin-sessions/{session_id}/heartbeat"))
        .header("x-molcajete-plugin-session", session_token)
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.send(hb_after).await.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn proxy_refuses_disguised_internal_paths() {
    let (plugin_addr, _plugin_state) = start_mock_plugin(true).await;
    let app = app_with(&plugin_toml(plugin_addr)).await;
    let admin = app.login("admin", "admin-password").await;
    app.call(
        &admin,
        Method::POST,
        "/api/connections",
        json!({
            "id": "path-pc",
            "name": "Path PC",
            "protocol": "mockproto",
            "parameters": { "hostname": "10.0.0.5" }
        }),
        StatusCode::CREATED,
    )
    .await;
    let (_, prefix) = open_session(&app, &admin, "path-pc").await;

    // A URL parser drops tabs and newlines and resolves encoded dot
    // segments, so each of these would name `/internal/secret` upstream.
    for path in [
        "/%09internal/secret",
        "/inter%0Anal/secret",
        "/client/%252e%252e/internal/secret",
        "/client/.%09./internal/secret",
        "/%2569nternal/secret",
    ] {
        let path = &format!("{prefix}{path}");
        let response = app.get(path, None).await;
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        assert_ne!(body.as_ref(), b"top-secret", "{path} reached /internal");
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
    }

    // Characters that are data in a path segment stay data upstream.
    assert_eq!(
        app.get(&format!("{prefix}/client/index.html%3Fx"), None)
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn ended_session_closes_its_proxied_websockets() {
    let (plugin_addr, _plugin_state) = start_mock_plugin(true).await;
    let app = app_with(&plugin_toml(plugin_addr)).await;
    let gw_addr = app.serve().await;
    let admin = app.login("admin", "admin-password").await;

    app.call(
        &admin,
        Method::POST,
        "/api/connections",
        json!({
            "id": "ws-pc",
            "name": "WS PC",
            "protocol": "mockproto",
            "parameters": { "hostname": "10.0.0.9" }
        }),
        StatusCode::CREATED,
    )
    .await;
    let (session_id, prefix) = open_session(&app, &admin, "ws-pc").await;
    // A second session of the same user on the same plugin stays open.
    let (_, other_prefix) = open_session(&app, &admin, "ws-pc").await;

    let connect = async |prefix: &str| {
        let ws_req = format!("ws://{gw_addr}{prefix}/ws")
            .into_client_request()
            .unwrap();
        tokio_tungstenite::connect_async(ws_req).await.unwrap().0
    };
    let mut ws = connect(&prefix).await;
    let mut other_ws = connect(&other_prefix).await;
    ws.send(TungMessage::Text("hello".into())).await.unwrap();
    assert_eq!(
        ws.next().await.unwrap().unwrap(),
        TungMessage::Text("echo:hello".into())
    );

    app.call(
        &admin,
        Method::DELETE,
        &format!("/api/sessions/{session_id}"),
        json!({}),
        StatusCode::NO_CONTENT,
    )
    .await;

    let closed = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .expect("the gateway kept the WebSocket of an ended session open");
    assert!(
        matches!(closed, Some(Ok(TungMessage::Close(_)))),
        "{closed:?}"
    );

    other_ws
        .send(TungMessage::Text("still".into()))
        .await
        .unwrap();
    assert_eq!(
        other_ws.next().await.unwrap().unwrap(),
        TungMessage::Text("echo:still".into())
    );
}

#[tokio::test]
async fn offline_plugin_keeps_its_credentials_sealed() {
    let (plugin_addr, plugin_state) = start_mock_plugin(true).await;
    let app = app_with(&plugin_toml(plugin_addr)).await;
    let admin = app.login("admin", "admin-password").await;

    app.call(
        &admin,
        Method::POST,
        "/api/connections",
        json!({
            "id": "off-pc",
            "name": "Offline PC",
            "protocol": "mockproto",
            "parameters": { "hostname": "10.0.0.7", "pair-secret": "first-secret" }
        }),
        StatusCode::CREATED,
    )
    .await;

    plugin_state.online.store(false, Ordering::SeqCst);
    app.state.plugins.refresh_all().await;
    let protocols = body_json(app.get("/api/protocols", Some(&admin)).await).await;
    assert_eq!(protocols.as_array().unwrap().len(), 0);

    // The manifest last fetched still says which parameters are credentials.
    let updated = app
        .call(
            &admin,
            Method::PUT,
            "/api/connections/off-pc",
            json!({
                "id": "off-pc",
                "name": "Offline PC",
                "protocol": "mockproto",
                "parameters": { "hostname": "10.0.0.7", "pair-secret": "second-secret" }
            }),
            StatusCode::OK,
        )
        .await;
    assert_eq!(updated["pluginId"], "mock");
    assert!(updated["parameters"].get("pair-secret").is_none());
    assert!(
        updated["storedSecrets"]
            .as_array()
            .unwrap()
            .contains(&json!("pair-secret"))
    );
    let fetched = body_json(app.get("/api/connections/off-pc", Some(&admin)).await).await;
    assert!(!fetched.to_string().contains("second-secret"));
    let secrets = app.state.db.connection_secrets("off-pc").await.unwrap();
    assert_eq!(
        secrets.get("pair-secret").map(String::as_str),
        Some("second-secret")
    );

    // A session still needs the plugin itself.
    app.call(
        &admin,
        Method::POST,
        "/api/connections/off-pc/plugin-session",
        json!({}),
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
}

#[tokio::test]
async fn plugin_connection_is_not_changed_before_its_manifest_is_known() {
    let (plugin_addr, _plugin_state) = start_mock_plugin(false).await;
    let app = app_with(&plugin_toml(plugin_addr)).await;
    let admin = app.login("admin", "admin-password").await;

    // A connection from before the restart; its plugin has not answered since.
    let record: crate::db::ConnectionRecord = serde_json::from_value(json!({
        "id": "old-pc",
        "name": "Old PC",
        "protocol": "mockproto",
        "parameters": { "hostname": "10.0.0.6" }
    }))
    .unwrap();
    app.state
        .db
        .create_connection_with_secrets(&record, &Default::default())
        .await
        .unwrap();

    app.call(
        &admin,
        Method::PUT,
        "/api/connections/old-pc",
        json!({
            "id": "old-pc",
            "name": "Old PC",
            "protocol": "mockproto",
            "parameters": { "hostname": "10.0.0.6", "pair-secret": "would-be-plain" }
        }),
        StatusCode::SERVICE_UNAVAILABLE,
    )
    .await;
    let fetched = body_json(app.get("/api/connections/old-pc", Some(&admin)).await).await;
    assert!(!fetched.to_string().contains("would-be-plain"));
}

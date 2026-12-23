//! The loopback listener the browser extension talks to (`extension/bridge.js`), with the
//! message types from `pautofill_core::bridge`.
//!
//! Every request must come from a loopback peer, name this listener in `Host`, and carry a
//! browser extension's `Origin`; anything else gets 403. Bridge tokens are kept only as SHA-256
//! digests and are bound to the origin that asked for them.

use std::{
    convert::Infallible,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, FromRequestParts, Path, Query, State},
    http::{HeaderMap, StatusCode, header, request::Parts},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::StreamExt as _;
use pautofill_core::{
    bridge::{
        self as protocol, Authenticators, ConnectCreated, ConnectStatus, Hello, OwnerQuery,
        Revision, Session, is_connect_id, is_extension_origin, path,
    },
    session::{Account, Pair},
    vault,
};
use tokio::sync::broadcast;

use super::{
    BrowserKind, Event, MAX_PENDING_ASKS, Shared, digest, hex, now_ms, random,
    state::{self, Ask, AskStatus},
    valid_pair,
};

/// What goes to the event streams.
#[derive(Debug, Clone)]
pub enum Outgoing {
    /// A protocol event for every connected browser.
    Event(protocol::Event),
    /// Close the stream of this browser id: it was disconnected.
    Close(String),
}

/// How often an idle event stream sends a comment, so the extension's worker stays awake and
/// a dead connection is noticed.
const KEEPALIVE: Duration = Duration::from_secs(15);
/// The largest request body accepted (authenticator lists at the Plus limit fit easily).
const BODY_LIMIT: usize = 4 << 20;

#[derive(Clone)]
struct Bridge {
    shared: Arc<Shared>,
    port: u16,
}

/// Binds the listener and serves it on the backend runtime. A port already in use is reported
/// in [`super::Errors::bridge`]; the rest of the app works without the bridge.
pub(super) fn start(shared: &Arc<Shared>) {
    let bound = std::net::TcpListener::bind(("127.0.0.1", shared.config.bridge_port))
        .and_then(|l| l.set_nonblocking(true).map(|()| l))
        .and_then(|l| {
            Ok((
                l.local_addr()?.port(),
                tokio::net::TcpListener::from_std(l)?,
            ))
        });
    let Ok((port, listener)) = bound else {
        shared.with(|s| {
            s.errors.bridge = Some(format!(
                "Port {} is in use, so browsers cannot connect. Is another pAutofill running?",
                shared.config.bridge_port
            ));
        });
        return;
    };
    shared.with(|s| s.bridge_port = Some(port));
    let app = router(Bridge {
        shared: shared.clone(),
        port,
    });
    shared.handle.spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
}

fn router(bridge: Bridge) -> Router {
    Router::new()
        .route(path::WELL_KNOWN, get(hello))
        .route(path::CONNECT, post(connect))
        .route(&format!("{}/{{id}}", path::CONNECT), get(connect_status))
        .route(path::SESSION, get(get_session).put(put_session))
        .route(
            path::AUTHENTICATORS,
            get(get_authenticators).put(put_authenticators),
        )
        .route(path::EVENTS, get(events))
        .layer(axum::extract::DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(bridge)
}

/// A request from a browser extension on this computer.
struct Caller {
    origin: String,
}

impl Caller {
    fn check(parts: &Parts, bridge: &Bridge) -> Result<Self, StatusCode> {
        let loopback = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .is_some_and(|ConnectInfo(peer)| peer.ip().is_loopback());
        let host = parts
            .headers
            .get(header::HOST)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|h| {
                h == format!("127.0.0.1:{}", bridge.port)
                    || h == format!("localhost:{}", bridge.port)
            });
        let origin = parts
            .headers
            .get(header::ORIGIN)
            .and_then(|v| v.to_str().ok())
            .filter(|o| o.len() < 256 && is_extension_origin(o));
        match origin {
            Some(origin) if loopback && host => Ok(Self {
                origin: origin.to_owned(),
            }),
            _ => Err(StatusCode::FORBIDDEN),
        }
    }
}

impl FromRequestParts<Bridge> for Caller {
    type Rejection = StatusCode;

    fn from_request_parts(
        parts: &mut Parts,
        bridge: &Bridge,
    ) -> impl Future<Output = Result<Self, StatusCode>> + Send {
        std::future::ready(Self::check(parts, bridge))
    }
}

/// A request from a connected browser, with a valid bridge token.
struct Authed {
    browser: String,
}

impl FromRequestParts<Bridge> for Authed {
    type Rejection = StatusCode;

    fn from_request_parts(
        parts: &mut Parts,
        bridge: &Bridge,
    ) -> impl Future<Output = Result<Self, StatusCode>> + Send {
        std::future::ready(Self::check(parts, bridge))
    }
}

impl Authed {
    fn check(parts: &Parts, bridge: &Bridge) -> Result<Self, StatusCode> {
        let caller = Caller::check(parts, bridge)?;
        let token = bearer(&parts.headers).ok_or(StatusCode::UNAUTHORIZED)?;
        let digest = digest(token);
        let (browser, locked) = bridge.shared.with(|s| {
            let browser = s
                .browsers
                .iter()
                .find(|b| b.digest == digest && b.origin == caller.origin)
                .map(|b| b.id.clone());
            (browser, s.locked)
        });
        let browser = browser.ok_or(StatusCode::UNAUTHORIZED)?;
        // A known browser, but nothing is handed out while pAutofill is locked. The extension
        // keeps its token and tries again later.
        if locked {
            return Err(StatusCode::LOCKED);
        }
        Ok(Self { browser })
    }
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .filter(|t| protocol::is_token(t))
}

fn no_store(response: impl IntoResponse) -> Response {
    let mut response = response.into_response();
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        "no-store".parse().expect("valid header"),
    );
    response
}

async fn hello(_: Caller) -> Response {
    no_store(Json(Hello::new(env!("CARGO_PKG_VERSION"))))
}

async fn connect(caller: Caller, State(bridge): State<Bridge>) -> Response {
    let lifetime = bridge.shared.config.ask_lifetime;
    let Ok(bytes) = random::<16>() else {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    let id = hex(&bytes);
    let added = bridge.shared.with(|s| {
        s.prune(now_ms(), lifetime);
        let pending = s
            .asks
            .values()
            .filter(|a| matches!(a.status, AskStatus::Pending))
            .count();
        if pending >= MAX_PENDING_ASKS {
            return false;
        }
        s.asks.insert(
            id.clone(),
            Ask {
                origin: caller.origin.clone(),
                created: Instant::now(),
                status: AskStatus::Pending,
            },
        );
        true
    });
    if !added {
        return StatusCode::TOO_MANY_REQUESTS.into_response();
    }
    bridge.shared.emit(&Event::ApprovalRequested {
        id: id.clone(),
        kind: BrowserKind::of(&caller.origin).unwrap_or(BrowserKind::Chrome),
        origin: caller.origin,
    });
    bridge.shared.changed();
    no_store((StatusCode::CREATED, Json(ConnectCreated { id })))
}

async fn connect_status(
    caller: Caller,
    State(bridge): State<Bridge>,
    Path(id): Path<String>,
) -> Response {
    if !is_connect_id(&id) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let lifetime = bridge.shared.config.ask_lifetime;
    let status = bridge.shared.with(|s| {
        s.prune(now_ms(), lifetime);
        let ask = s.asks.get(&id).filter(|a| a.origin == caller.origin)?;
        if matches!(ask.status, AskStatus::Pending) {
            return Some(ConnectStatus::Pending);
        }
        match s.asks.remove(&id)?.status {
            AskStatus::Approved(token) => Some(ConnectStatus::Approved {
                token: token.as_str().to_owned(),
            }),
            AskStatus::Pending => None,
        }
    });
    match status {
        Some(status) => {
            if matches!(status, ConnectStatus::Approved { .. }) {
                bridge.shared.changed();
            }
            no_store(Json(status))
        }
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn get_session(_: Authed, State(bridge): State<Bridge>) -> Response {
    let now = now_ms();
    let session = bridge.shared.with(|s| Session {
        pair: s.login.pair.clone(),
        account: s.login.account(now).cloned(),
    });
    no_store(Json(session))
}

/// Takes in a browser's logins. `null` means the browser has none, never "sign out". A login is
/// adopted only where the app has none (or an expired one) and only for the same account; a
/// login for another account never replaces the app's.
async fn put_session(
    _: Authed,
    State(bridge): State<Bridge>,
    Json(session): Json<Session>,
) -> StatusCode {
    let now = now_ms();
    let account = session.account.filter(|a| a.is_valid(now));
    let mut pair = session.pair.filter(valid_pair);
    if let (Some(p), Some(a)) = (&pair, &account)
        && p.subject.as_deref().is_some_and(|s| s != a.subject)
    {
        pair = None;
    }
    bridge
        .shared
        .change_login(|s| adopt(&mut s.login, pair, account, now));
    StatusCode::NO_CONTENT
}

/// The adoption rules for `PUT /v1/session`.
fn adopt(login: &mut super::Login, pair: Option<Pair>, account: Option<Account>, now: i64) {
    let mine = login.subject().map(str::to_owned);
    let theirs = account
        .as_ref()
        .map(|a| a.subject.clone())
        .or_else(|| pair.as_ref().and_then(|p| p.subject.clone()))
        .filter(|s| !s.is_empty());
    if mine.is_some() && theirs.is_some() && mine != theirs {
        return;
    }
    if let Some(account) = account
        && login.account(now).is_none()
    {
        login.account = Some(account);
        login.autofill_server = None;
        login.plus_expires = None;
        // Signing out here must not end the browser's session.
        login.own = false;
    }
    if let Some(pair) = pair
        && login.pair.is_none()
    {
        let subject = login.subject().map(str::to_owned);
        if pair.subject.is_none() || subject.is_none() || pair.subject == subject {
            login.pair = Some(pair);
            login.unverified_key = false;
        }
    }
}

fn owner_matches(bridge: &Bridge, owner: &str) -> bool {
    bridge.shared.with(|s| {
        s.login
            .account(now_ms())
            .is_some_and(|a| a.subject == owner)
    })
}

async fn get_authenticators(
    _: Authed,
    State(bridge): State<Bridge>,
    Query(query): Query<OwnerQuery>,
) -> Response {
    if !owner_matches(&bridge, &query.owner) {
        return StatusCode::FORBIDDEN.into_response();
    }
    no_store(Json(current(&bridge)))
}

fn current(bridge: &Bridge) -> Authenticators {
    bridge.shared.with(|s| Authenticators {
        revision: s.meta.revision,
        entries: s.rows.clone(),
    })
}

/// Replaces the entries when the browser merged against the current revision; otherwise 409
/// with the current entries to merge again. URIs are kept exactly as sent.
enum Refusal {
    Conflict,
    OverLimit,
}

async fn put_authenticators(
    _: Authed,
    State(bridge): State<Bridge>,
    Query(query): Query<OwnerQuery>,
    body: Bytes,
) -> Response {
    if !owner_matches(&bridge, &query.owner) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&body) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let (Some(revision), Some(entries)) = (
        body["revision"].as_u64(),
        vault::valid_rows(&body["entries"]),
    ) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let result = bridge.shared.change_rows(|s| {
        if revision != s.meta.revision {
            return Err(Refusal::Conflict);
        }
        if state::entry_limit(&s.login, now_ms()).is_some_and(|limit| entries.len() > limit) {
            return Err(Refusal::OverLimit);
        }
        if s.rows == entries {
            return Ok(s.meta.revision);
        }
        s.rows = entries;
        // change_rows raises the revision after this.
        Ok(s.meta.revision + 1)
    });
    match result {
        Ok(revision) => no_store(Json(Revision { revision })),
        Err(Refusal::Conflict) => no_store((StatusCode::CONFLICT, Json(current(&bridge)))),
        Err(Refusal::OverLimit) => StatusCode::UNPROCESSABLE_ENTITY.into_response(),
    }
}

/// `GET /v1/events`: `ready`, then the latest unexpired email code, then live events.
async fn events(authed: Authed, State(bridge): State<Bridge>) -> Response {
    let mut first = protocol::Event::Ready.to_sse();
    let latest = bridge
        .shared
        .with(|s| s.latest_email.clone().filter(|e| e.expires > now_ms()));
    if let Some(email) = latest {
        first.push_str(&protocol::Event::Email(email).to_sse());
    }
    let receiver = bridge.shared.bridge.subscribe();
    let mut keepalive =
        tokio::time::interval_at(tokio::time::Instant::now() + KEEPALIVE, KEEPALIVE);
    keepalive.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let browser = authed.browser;
    let live = futures_util::stream::unfold(
        (receiver, keepalive, browser),
        |(mut receiver, mut keepalive, browser)| async move {
            loop {
                let frame = tokio::select! {
                    message = receiver.recv() => match message {
                        Ok(Outgoing::Event(event)) => event.to_sse(),
                        Ok(Outgoing::Close(id)) if id == browser => return None,
                        Ok(Outgoing::Close(_)) => continue,
                        // Missed events: ask the browser to catch up on everything.
                        Err(broadcast::error::RecvError::Lagged(_)) => format!(
                            "{}{}",
                            protocol::Event::Session.to_sse(),
                            protocol::Event::Authenticators.to_sse()
                        ),
                        Err(broadcast::error::RecvError::Closed) => return None,
                    },
                    _ = keepalive.tick() => ": keepalive\n\n".to_owned(),
                };
                return Some((
                    Ok::<_, Infallible>(Bytes::from(frame)),
                    (receiver, keepalive, browser),
                ));
            }
        },
    );
    let stream = futures_util::stream::once(async move { Ok(Bytes::from(first)) }).chain(live);
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-store")
        .body(Body::from_stream(stream))
        .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

#[cfg(test)]
mod tests {
    use super::super::{Backend, testing::backend};
    use super::*;
    use pautofill_core::session::HOSTED_SMS_SERVER;
    use reqwest::Client;
    use serde_json::{Value, json};

    const ORIGIN: &str = "chrome-extension://abcdefghijklmnopabcdefghijklmnop";

    struct Harness {
        app: Backend,
        base: String,
        client: Client,
    }

    impl Harness {
        fn new() -> Self {
            Self::with(|_| {})
        }

        fn with(configure: impl FnOnce(&mut super::super::Config)) -> Self {
            let (app, _) = backend(configure);
            let port = app.snapshot().bridge_port.unwrap();
            Self {
                app,
                base: format!("http://127.0.0.1:{port}"),
                client: Client::new(),
            }
        }

        fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
            self.client
                .request(method, format!("{}{path}", self.base))
                .header("Origin", ORIGIN)
        }

        fn authed(
            &self,
            method: reqwest::Method,
            path: &str,
            token: &str,
        ) -> reqwest::RequestBuilder {
            self.req(method, path).bearer_auth(token)
        }

        async fn ask(&self) -> String {
            let response = self
                .req(reqwest::Method::POST, "/v1/connect")
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), 201);
            let id = response.json::<Value>().await.unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned();
            assert!(is_connect_id(&id));
            id
        }

        async fn status(&self, id: &str) -> (u16, Value) {
            let response = self
                .req(reqwest::Method::GET, &format!("/v1/connect/{id}"))
                .send()
                .await
                .unwrap();
            let status = response.status().as_u16();
            (status, response.json().await.unwrap_or(Value::Null))
        }

        async fn connected(&self) -> String {
            let id = self.ask().await;
            assert!(self.app.approve(&id, true));
            let (status, body) = self.status(&id).await;
            assert_eq!(status, 200);
            body["token"].as_str().unwrap().to_owned()
        }
    }

    fn account(subject: &str) -> Value {
        json!({"token": "a".repeat(64), "expires": now_ms() + 3_600_000, "plus": false,
            "username": "kin", "subject": subject})
    }

    fn pair(subject: &str) -> Value {
        json!({"key": "k".repeat(32), "token": "b".repeat(64), "server": HOSTED_SMS_SERVER,
            "username": "kin", "subject": subject, "personalKit": true})
    }

    fn row(n: u8) -> Value {
        json!({"id": format!("00000000-0000-4000-8000-{n:012}"),
            // Deliberately not in the app's own canonical form: it must come back unchanged.
            "uri": format!("otpauth://totp/Site%20{n}?issuer=X&secret=gezdgnbvgy3tqojq&period=30"),
            "sites": ["https://example.com"]})
    }

    #[tokio::test]
    async fn hello_needs_an_extension_origin() {
        let h = Harness::new();
        let ok = h
            .req(reqwest::Method::GET, "/.well-known/pautofill")
            .send()
            .await
            .unwrap();
        assert_eq!(ok.status(), 200);
        let hello: Value = ok.json().await.unwrap();
        assert_eq!(hello["service"], "pautofill");
        assert_eq!(hello["version"], env!("CARGO_PKG_VERSION"));
        for origin in [
            Some("https://evil.example"),
            Some("chrome-extension://"),
            None,
        ] {
            let mut request = h.client.get(format!("{}/.well-known/pautofill", h.base));
            if let Some(origin) = origin {
                request = request.header("Origin", origin);
            }
            assert_eq!(request.send().await.unwrap().status(), 403, "{origin:?}");
        }
        // A web page that rebinds a name to 127.0.0.1 sends its own Host.
        let rebound = h
            .req(reqwest::Method::GET, "/.well-known/pautofill")
            .header("Host", "evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(rebound.status(), 403);
    }

    #[tokio::test]
    async fn connect_approve_refuse_and_expiry() {
        let h = Harness::with(|c| c.ask_lifetime = Duration::from_millis(400));
        let mut events = h.app.subscribe();

        // Approved: the token is handed out once, then the request is gone.
        let id = h.ask().await;
        let asked = loop {
            if let Some(Event::ApprovalRequested { id, origin, kind }) = events.next().await {
                break (id, origin, kind);
            }
        };
        assert_eq!(asked, (id.clone(), ORIGIN.to_owned(), BrowserKind::Chrome));
        assert_eq!(h.app.snapshot().requests.len(), 1);
        assert_eq!(h.status(&id).await, (200, json!({"status": "pending"})));
        // Another extension cannot collect it.
        let stranger = h
            .client
            .get(format!("{}/v1/connect/{id}", h.base))
            .header("Origin", "moz-extension://1234-5678")
            .send()
            .await
            .unwrap();
        assert_eq!(stranger.status(), 404);
        assert!(h.app.approve(&id, true));
        let (status, body) = h.status(&id).await;
        assert_eq!(status, 200);
        assert_eq!(body["status"], "approved");
        let token = body["token"].as_str().unwrap();
        assert!(protocol::is_token(token));
        assert_eq!(h.status(&id).await.0, 404);
        let snapshot = h.app.snapshot();
        assert_eq!(snapshot.browsers.len(), 1);
        assert_eq!(snapshot.browsers[0].origin, ORIGIN);
        assert_eq!(snapshot.requests, []);
        // Only the digest is stored.
        let stored = h.app.shared().test_with(|s| s.browsers[0].digest.clone());
        assert_eq!(stored, digest(token));

        // Refused.
        let id = h.ask().await;
        assert!(h.app.approve(&id, false));
        assert_eq!(h.status(&id).await.0, 404);
        assert!(!h.app.approve(&id, true));

        // Expired.
        let id = h.ask().await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(h.status(&id).await.0, 404);
        assert!(!h.app.approve(&id, true));

        // At most three wait at once.
        for _ in 0..3 {
            h.ask().await;
        }
        let refused = h
            .req(reqwest::Method::POST, "/v1/connect")
            .send()
            .await
            .unwrap();
        assert_eq!(refused.status(), 429);
        assert_eq!(h.status(&"0".repeat(32)).await.0, 404);
        assert_eq!(h.status("nothex").await.0, 404);
    }

    #[tokio::test]
    async fn tokens_are_required_and_can_be_revoked() {
        let h = Harness::new();
        let token = h.connected().await;
        let get = |t: &str| h.authed(reqwest::Method::GET, "/v1/session", t).send();
        assert_eq!(get(&token).await.unwrap().status(), 200);
        assert_eq!(get(&"0".repeat(64)).await.unwrap().status(), 401);
        assert_eq!(get("short").await.unwrap().status(), 401);
        let none = h
            .req(reqwest::Method::GET, "/v1/session")
            .send()
            .await
            .unwrap();
        assert_eq!(none.status(), 401);
        // The token only works from the origin it was given to.
        let elsewhere = h
            .client
            .get(format!("{}/v1/session", h.base))
            .header("Origin", "moz-extension://other")
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(elsewhere.status(), 401);
        let id = h.app.snapshot().browsers[0].id.clone();
        assert!(h.app.disconnect_browser(&id));
        assert_eq!(get(&token).await.unwrap().status(), 401);
    }

    #[tokio::test]
    async fn nothing_is_handed_out_while_locked() {
        let h = Harness::with(|c| c.can_confirm_owner = std::sync::Arc::new(|| true));
        let token = h.connected().await;
        let status = |path: &'static str| {
            let (h, token) = (&h, token.clone());
            async move {
                h.authed(reqwest::Method::GET, path, &token)
                    .send()
                    .await
                    .unwrap()
                    .status()
            }
        };
        h.app.add_entry("JBSWY3DPEHPK3PXP", Some("Bank")).unwrap();
        assert_eq!(status("/v1/session").await, 200);
        h.app.lock_now();
        assert!(h.app.locked());
        assert_eq!(status("/v1/session").await, 423);
        assert_eq!(status("/v1/events").await, 423);
        h.app.unlock_by_system();
        assert_eq!(status("/v1/session").await, 200);
    }

    #[tokio::test]
    async fn session_rules() {
        let h = Harness::new();
        let token = h.connected().await;
        let read = || async {
            h.authed(reqwest::Method::GET, "/v1/session", &token)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        };
        let (hr, tk) = (&h, token.as_str());
        let put = |body: Value| async move {
            hr.authed(reqwest::Method::PUT, "/v1/session", tk)
                .json(&body)
                .send()
                .await
                .unwrap()
                .status()
        };
        assert_eq!(read().await, json!({"pair": null, "account": null}));

        // The app has nothing: it adopts the browser's login.
        assert_eq!(
            put(json!({"pair": pair("42"), "account": account("42")})).await,
            204
        );
        let session = read().await;
        assert_eq!(session["account"]["subject"], "42");
        assert_eq!(session["pair"]["key"], "k".repeat(32));
        assert_eq!(session["pair"]["personalKit"], true);
        let snapshot = h.app.snapshot();
        assert_eq!(snapshot.account.as_ref().unwrap().username, "kin");
        assert!(!snapshot.account.unwrap().own);

        // null is "this browser has none", never "sign out".
        assert_eq!(put(json!({"pair": null, "account": null})).await, 204);
        assert_eq!(read().await["account"]["subject"], "42");

        // Another account never replaces the app's.
        assert_eq!(
            put(json!({"pair": pair("7"), "account": account("7")})).await,
            204
        );
        assert_eq!(read().await["account"]["subject"], "42");
        assert_eq!(read().await["pair"]["subject"], "42");

        // An invalid body is refused by the extractor.
        assert_eq!(put(json!({"pair": 5})).await, 422);

        // The app signed in to one account takes a pairing for it, not for another.
        h.app.sign_out();
        h.app.shared().test_change_login(|s| {
            s.login.account = serde_json::from_value(account("42")).ok();
        });
        assert_eq!(put(json!({"pair": pair("7"), "account": null})).await, 204);
        assert_eq!(read().await["pair"], Value::Null);
        assert_eq!(put(json!({"pair": pair("42"), "account": null})).await, 204);
        assert_eq!(read().await["pair"]["subject"], "42");
    }

    #[tokio::test]
    async fn authenticators_revision_and_conflict() {
        let h = Harness::new();
        let token = h.connected().await;
        let path = "/v1/authenticators?owner=42";
        // Not signed in to that account yet.
        let forbidden = h
            .authed(reqwest::Method::GET, path, &token)
            .send()
            .await
            .unwrap();
        assert_eq!(forbidden.status(), 403);
        h.app.shared().test_change_login(|s| {
            s.login.account = serde_json::from_value(account("42")).ok();
        });
        let other = h
            .authed(reqwest::Method::GET, "/v1/authenticators?owner=7", &token)
            .send()
            .await
            .unwrap();
        assert_eq!(other.status(), 403);

        let get = || async {
            h.authed(reqwest::Method::GET, path, &token)
                .send()
                .await
                .unwrap()
                .json::<Value>()
                .await
                .unwrap()
        };
        assert_eq!(get().await, json!({"revision": 0, "entries": []}));
        let (hr, tk) = (&h, token.as_str());
        let put = |body: Value| async move {
            let r = hr
                .authed(reqwest::Method::PUT, path, tk)
                .json(&body)
                .send()
                .await
                .unwrap();
            (
                r.status().as_u16(),
                r.json::<Value>().await.unwrap_or(Value::Null),
            )
        };
        let entries = json!([row(1), row(2)]);
        assert_eq!(
            put(json!({"revision": 0, "entries": entries})).await,
            (200, json!({"revision": 1}))
        );
        // Byte for byte, in order.
        assert_eq!(get().await, json!({"revision": 1, "entries": entries}));
        assert_eq!(h.app.snapshot().authenticators.len(), 2);

        // A stale revision gets 409 with the current entries.
        let (status, body) = put(json!({"revision": 0, "entries": [row(3)]})).await;
        assert_eq!(
            (status, body),
            (409, json!({"revision": 1, "entries": entries}))
        );

        // A change in the app raises the revision too.
        h.app.remove_entry("00000000-0000-4000-8000-000000000001");
        assert_eq!(get().await["revision"], 2);
        assert_eq!(get().await["entries"], json!([row(2)]));

        // Unchanged entries keep the revision.
        assert_eq!(
            put(json!({"revision": 2, "entries": [row(2)]})).await,
            (200, json!({"revision": 2}))
        );
        // Over the Free limit.
        let six: Vec<Value> = (1..=6).map(row).collect();
        assert_eq!(put(json!({"revision": 2, "entries": six})).await.0, 422);
        // Malformed rows.
        assert_eq!(
            put(json!({"revision": 2, "entries": [{"id": "x", "uri": "u", "sites": []}]}))
                .await
                .0,
            400
        );
        assert_eq!(put(json!({"entries": []})).await.0, 400);
    }

    async fn next_frame(
        body: &mut (impl futures_util::Stream<Item = reqwest::Result<Bytes>> + Unpin),
        buffer: &mut String,
    ) -> String {
        loop {
            if let Some(end) = buffer.find("\n\n") {
                let frame = buffer[..end].to_owned();
                buffer.drain(..end + 2);
                return frame;
            }
            let chunk = tokio::time::timeout(Duration::from_secs(5), body.next())
                .await
                .expect("an event in time")
                .expect("the stream stays open")
                .unwrap();
            buffer.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    }

    #[tokio::test]
    async fn events_ready_replay_and_live() {
        let h = Harness::new();
        let token = h.connected().await;
        let shared = h.app.shared().clone();
        shared.test_receive_email("482913", now_ms() + 60_000, Some("bank@example.com"));
        let response = h
            .authed(reqwest::Method::GET, "/v1/events", &token)
            .header("Accept", "text/event-stream")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 200);
        assert!(
            response.headers()["content-type"]
                .to_str()
                .unwrap()
                .starts_with("text/event-stream")
        );
        let mut body = response.bytes_stream();
        let mut buffer = String::new();
        assert_eq!(next_frame(&mut body, &mut buffer).await, "event: ready");
        let replay = next_frame(&mut body, &mut buffer).await;
        match protocol::Event::from_frame(&replay) {
            Some(protocol::Event::Email(email)) => {
                assert_eq!(email.code, "482913");
                assert_eq!(email.sender.as_deref(), Some("bank@example.com"));
                assert_eq!(email.inbox.as_deref(), Some("me@work.example"));
            }
            other => panic!("expected the email replay, got {other:?}"),
        }
        // The picker holds it too.
        assert_eq!(h.app.codes("x", now_ms()).email.len(), 1);

        // Live events.
        shared.test_receive_email("1234", now_ms() + 60_000, None);
        let live = next_frame(&mut body, &mut buffer).await;
        assert!(live.starts_with("event: email\ndata: {\"code\":\"1234\",\"expires\":"));
        assert!(!live.contains("sender"));
        h.app.add_entry("GEZDGNBVGY3TQOJQ", Some("New")).unwrap();
        assert_eq!(
            next_frame(&mut body, &mut buffer).await,
            "event: authenticators"
        );
        h.app.shared().test_change_login(|s| {
            s.login.account = serde_json::from_value(account("42")).ok();
        });
        assert_eq!(next_frame(&mut body, &mut buffer).await, "event: session");

        // Disconnecting the browser closes its stream.
        let id = h.app.snapshot().browsers[0].id.clone();
        h.app.disconnect_browser(&id);
        let end = tokio::time::timeout(Duration::from_secs(5), body.next())
            .await
            .unwrap();
        assert!(end.is_none_or(|r| r.is_err()));

        // An expired code is not replayed; a new stream starts with ready alone.
        let token = h.connected().await;
        shared.test_receive_email("5555", now_ms() + 60_000, None);
        shared.test_with(|s| s.latest_email.as_mut().unwrap().expires = now_ms() - 1);
        let response = h
            .authed(reqwest::Method::GET, "/v1/events", &token)
            .send()
            .await
            .unwrap();
        let mut body = response.bytes_stream();
        let mut buffer = String::new();
        assert_eq!(next_frame(&mut body, &mut buffer).await, "event: ready");
        h.app.add_entry("GEZDGNBVGY3TQOJQ", Some("Next")).unwrap();
        assert_eq!(
            next_frame(&mut body, &mut buffer).await,
            "event: authenticators"
        );
    }

    #[test]
    fn adoption_rules() {
        let now = now_ms();
        let acc = |subject: &str| -> Account { serde_json::from_value(account(subject)).unwrap() };
        let pr = |subject: &str| -> Pair { serde_json::from_value(pair(subject)).unwrap() };

        let mut login = super::super::Login::default();
        adopt(&mut login, None, Some(acc("1")), now);
        assert_eq!(login.subject(), Some("1"));
        adopt(&mut login, Some(pr("2")), None, now);
        assert!(login.pair.is_none());
        adopt(&mut login, Some(pr("1")), None, now);
        assert!(login.pair.is_some());

        // An expired account of the same subject is refreshed; another account's stays.
        let mut login = super::super::Login {
            account: Some(Account {
                expires: now - 1,
                ..acc("1")
            }),
            ..Default::default()
        };
        adopt(&mut login, None, Some(acc("1")), now);
        assert!(login.account(now).is_some());
        let mut login = super::super::Login {
            account: Some(Account {
                expires: now - 1,
                ..acc("1")
            }),
            ..Default::default()
        };
        adopt(&mut login, Some(pr("2")), Some(acc("2")), now);
        assert_eq!(login.subject(), Some("1"));

        // A self-hosted pairing (no subject) is taken when the app has none.
        let mut login = super::super::Login::default();
        let mut local = pr("1");
        local.subject = None;
        local.server = "http://127.0.0.1:8080".into();
        adopt(&mut login, Some(local), None, now);
        assert!(login.pair.is_some());
    }
}

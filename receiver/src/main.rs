mod delivery;
#[cfg(feature = "hosted")]
mod hosted;
mod mail;
mod smtp;

use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use parking_lot::Mutex;
use rand::{RngCore, rngs::OsRng};
use regex::Regex;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    env,
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

type App = Arc<Service>;
type ApiResult = Result<Response, Error>;
struct Error(StatusCode);
impl From<StatusCode> for Error {
    fn from(s: StatusCode) -> Self {
        Self(s)
    }
}
impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self(StatusCode::INTERNAL_SERVER_ERROR)
    }
}
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        self.0.into_response()
    }
}
fn json_response(v: Value) -> Response {
    ([("Cache-Control", "no-store")], Json(v)).into_response()
}
fn random_hex(n: usize) -> String {
    let mut buf = vec![0; n];
    OsRng.fill_bytes(&mut buf);
    hex::encode(buf)
}
fn digest(v: &str) -> String {
    hex::encode(Sha256::digest(v.as_bytes()))
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}
fn setting(k: &str, d: &str) -> String {
    env::var(k).unwrap_or_else(|_| d.into())
}
/// The start of a connected inbox's origin in `aliases`, before its email address.
const INBOX: &str = "inbox:";
struct Service {
    db: Mutex<Connection>,
    domain: String,
    live: Mutex<delivery::Live>,
    #[cfg(feature = "hosted")]
    hosted: hosted::Hosted,
}
struct Owner {
    id: i64,
    expires: Option<i64>,
}
impl Service {
    fn issue(&self, browser: bool) -> Result<String, Error> {
        let token = random_hex(32);
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO owners(token_hash) VALUES (?)",
            [digest(&token)],
        )?;
        if browser {
            tx.execute(
                "INSERT INTO browser_owners VALUES (?)",
                [tx.last_insert_rowid()],
            )?;
        }
        tx.commit()?;
        Ok(token)
    }
    fn owner(&self, h: &HeaderMap) -> Result<Owner, Error> {
        let token = bearer(h)
            .filter(|s| {
                s.len() == 64
                    && s.bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            })
            .ok_or(StatusCode::UNAUTHORIZED)?;
        let hash = digest(token);
        let db = self.db.lock();
        #[cfg(feature = "hosted")]
        if let Some(owner) = db
            .query_row(
                "SELECT owner,expires FROM account_sessions WHERE token_hash=? AND expires>?",
                params![hash, now()],
                |r| {
                    Ok(Owner {
                        id: r.get(0)?,
                        expires: Some(r.get(1)?),
                    })
                },
            )
            .optional()?
        {
            return Ok(owner);
        }
        db.query_row("SELECT id FROM owners WHERE token_hash=?", [hash], |r| {
            Ok(Owner {
                id: r.get(0)?,
                expires: None,
            })
        })
        .optional()?
        .ok_or(Error(StatusCode::UNAUTHORIZED))
    }
    fn address(&self, owner: i64, origin: &str, create: bool) -> Result<String, Error> {
        let mut db = self.db.lock();
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(addr) = tx
            .query_row(
                "SELECT address FROM aliases WHERE owner=? AND origin=?",
                params![owner, origin],
                |r| r.get(0),
            )
            .optional()?
        {
            return Ok(addr);
        }
        if !create {
            return Err(StatusCode::NOT_FOUND.into());
        }
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM browser_owners WHERE owner=?) AND (SELECT count(*) FROM aliases WHERE owner=?) >=64",[owner,owner],|r|r.get::<_,bool>(0))?{return Err(StatusCode::TOO_MANY_REQUESTS.into())}
        let addr = format!("{}@{}", random_hex(18), self.domain);
        tx.execute(
            "INSERT INTO aliases(owner,origin,address) VALUES(?,?,?)",
            params![owner, origin, addr],
        )?;
        tx.commit()?;
        Ok(addr)
    }
}
fn bearer(h: &HeaderMap) -> Option<&str> {
    h.get("authorization")?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
}
fn scope(body: &Value, owner: &Owner) -> Result<String, Error> {
    if owner.expires.is_some() {
        return if body["scope"] == "account" {
            Ok("account".into())
        } else {
            Err(StatusCode::BAD_REQUEST.into())
        };
    }
    let origin = body["origin"].as_str().ok_or(StatusCode::BAD_REQUEST)?;
    let u = url::Url::parse(origin).map_err(|_| StatusCode::BAD_REQUEST)?;
    if u.scheme() != "https" || u.origin().ascii_serialization() != origin {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    Ok(origin.into())
}
async fn aliases(State(app): State<App>, h: HeaderMap, Json(body): Json<Value>) -> ApiResult {
    let owner = app.owner(&h)?;
    let addr = app.address(owner.id, &scope(&body, &owner)?, true)?;
    Ok(json_response(json!({"address":addr})))
}
async fn finish(State(app): State<App>, h: HeaderMap, Json(body): Json<Value>) -> ApiResult {
    let owner = app.owner(&h)?;
    let addr = app.address(owner.id, &scope(&body, &owner)?, false)?;
    app.live.lock().finish(&addr);
    Ok(StatusCode::NO_CONTENT.into_response())
}
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let domain = setting("PAUTOFILL_MAIL_DOMAIN", "").to_ascii_lowercase();
    anyhow::ensure!(
        domain.len() <= 253
            && Regex::new(r"^(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}$")?
                .is_match(&domain),
        "Set PAUTOFILL_MAIL_DOMAIN to your alias domain"
    );
    let db = Connection::open(setting("PAUTOFILL_DB", "pautofill.sqlite"))?;
    db.execute_batch(include_str!("schema.sql"))?;
    #[cfg(feature = "hosted")]
    hosted::migrate(&db)?;
    let app = Arc::new(Service {
        db: Mutex::new(db),
        domain,
        live: Mutex::default(),
        #[cfg(feature = "hosted")]
        hosted: hosted::Hosted::new()?,
    });
    match env::args().nth(1).as_deref() {
        Some("issue-token") => {
            println!(
                "{}",
                app.issue(false)
                    .map_err(|_| anyhow::anyhow!("Cannot issue token"))?
            );
            return Ok(());
        }
        None | Some("serve") => {}
        _ => anyhow::bail!("Use serve or issue-token"),
    }
    let routes = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/aliases", post(aliases))
        .route("/v1/setup/finish", post(finish))
        .route("/v1/listen", post(delivery::listen))
        .layer(DefaultBodyLimit::max(16 * 1024));
    #[cfg(feature = "hosted")]
    let routes = routes.merge(hosted::routes());
    let http =
        tokio::net::TcpListener::bind(("127.0.0.1", setting("PORT", "47833").parse::<u16>()?))
            .await?;
    let janitor = app.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            janitor.live.lock().prune();
            #[cfg(feature = "hosted")]
            janitor.hosted.prune();
        }
    });
    tokio::select! {res=smtp::serve(app.clone())=>res,res=axum::serve(http,routes.with_state(app)).into_future()=>Ok(res?)}
}

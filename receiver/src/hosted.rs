use super::*;
use axum::{extract::Query, routing::get};
use rand::Rng;
use std::{collections::HashMap, sync::LazyLock, time::Duration};
use subtle::ConstantTimeEq;

const SENDER: &str = "autofill-test@papamo.dev";
struct Challenge {
    recipient: String,
    digest: String,
    proof: String,
    expires: i64,
}
#[derive(Default)]
struct Verification {
    pending: HashMap<String, Challenge>,
    cooldown: HashMap<String, i64>,
    sends: Vec<i64>,
}
pub struct Hosted {
    key: String,
    resend: String,
    client: reqwest::Client,
    verify: Mutex<Verification>,
}
impl Hosted {
    pub fn new() -> anyhow::Result<Self> {
        let key = env::var("PAUTOFILL_ACCOUNT_KEY")
            .ok()
            .map(std::fs::read_to_string)
            .transpose()?
            .unwrap_or_default()
            .trim()
            .to_owned();
        Ok(Self {
            key,
            resend: setting("RESEND_API_KEY", ""),
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(10))
                .build()?,
            verify: Mutex::default(),
        })
    }
    pub fn prune(&self) {
        let t = now();
        let mut v = self.verify.lock();
        v.pending.retain(|_, p| p.expires > t);
        v.cooldown.retain(|_, e| *e > t);
        v.sends.retain(|s| *s > t - 60_000);
    }
    pub fn proof(&self, alias: &str, event: &Value) -> Option<String> {
        let v = self.verify.lock();
        let c = v.pending.get(alias)?;
        let sender = event["sender"].as_str()?;
        (c.expires > now()
            && (sender == SENDER || sender == c.recipient)
            && digest(&format!("{}{}", alias, event["value"].as_str()?)) == c.digest)
            .then(|| c.proof.clone())
    }
}
pub fn routes() -> Router<App> {
    Router::new()
        .route("/v1/browser", post(browser))
        .route("/v1/account/exchange", post(exchange))
        .route("/v1/setup/test", post(start))
        .route("/v1/setup/verify", post(verify))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .merge(
            Router::new()
                .route("/v1/authenticator-vault", get(vault_read).put(vault_write))
                .layer(DefaultBodyLimit::max(16 * 1024 * 1024)),
        )
}
async fn browser(State(app): State<App>) -> ApiResult {
    if setting("PAUTOFILL_BROWSER_ENROLLMENT", "") != "1" {
        return Err(StatusCode::NOT_FOUND.into());
    }
    Ok((
        StatusCode::CREATED,
        json_response(json!({"token":app.issue(true)?})),
    )
        .into_response())
}
async fn exchange(State(app): State<App>, h: HeaderMap, Json(body): Json<Value>) -> ApiResult {
    if app.hosted.key.is_empty()
        || !bool::from(
            digest(bearer(&h).unwrap_or(""))
                .as_bytes()
                .ct_eq(digest(&app.hosted.key).as_bytes()),
        )
    {
        return Err(StatusCode::UNAUTHORIZED.into());
    }
    let subject = body["subject"]
        .as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
        })
        .ok_or(StatusCode::BAD_REQUEST)?;
    let mut db = app.db.lock();
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let existing: Option<i64> = tx
        .query_row(
            "SELECT owner FROM accounts WHERE subject=?",
            [subject],
            |r| r.get(0),
        )
        .optional()?;
    let owner = if let Some(id) = existing {
        id
    } else {
        tx.execute(
            "INSERT INTO owners(token_hash) VALUES(?)",
            [digest(&random_hex(32))],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO accounts(subject,owner) VALUES(?,?)",
            params![subject, id],
        )?;
        id
    };
    let token = random_hex(32);
    let hash = digest(&token);
    let expires = now() + 86400000;
    let plus = body["plus"] == true;
    tx.execute("DELETE FROM account_sessions WHERE expires<=?", [now()])?;
    tx.execute(
        "INSERT INTO account_sessions(token_hash,owner,expires) VALUES(?,?,?)",
        params![hash, owner, expires],
    )?;
    if plus {
        tx.execute("INSERT INTO plus_sessions(token_hash) VALUES(?)", [hash])?;
    }
    tx.commit()?;
    Ok(json_response(
        json!({ "token":token,"expires":expires,"plus":plus}),
    ))
}
fn account_alias(app: &Service, h: &HeaderMap) -> Result<String, Error> {
    let owner = app.owner(h)?;
    if owner.expires.is_none() {
        return Err(StatusCode::FORBIDDEN.into());
    }
    app.address(owner.id, "account", false)
}
async fn start(State(app): State<App>, h: HeaderMap, Json(body): Json<Value>) -> ApiResult {
    let alias = account_alias(&app, &h)?;
    if app.hosted.resend.is_empty() {
        return Err(StatusCode::SERVICE_UNAVAILABLE.into());
    }
    static EMAIL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^[a-z0-9._%+~-]+@[a-z0-9-]+(?:\.[a-z0-9-]+)+$").unwrap());
    let recipient = body["email"]
        .as_str()
        .filter(|s| s.len() <= 254 && EMAIL.is_match(s))
        .ok_or(StatusCode::BAD_REQUEST)?
        .to_ascii_lowercase();
    if alias.split_once('@').map(|v| v.1) == recipient.split_once('@').map(|v| v.1) {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    let target = digest(&recipient);
    let code = format!("{:06}", OsRng.gen_range(0..1_000_000));
    let proof = random_hex(24);
    app.hosted.prune();
    {
        let mut v = app.hosted.verify.lock();
        if v.cooldown.contains_key(&alias)
            || v.cooldown.contains_key(&target)
            || v.sends.len() >= 100
        {
            return Err(StatusCode::TOO_MANY_REQUESTS.into());
        }
        v.cooldown.insert(alias.clone(), now() + 60_000);
        v.cooldown.insert(target, now() + 60_000);
        v.sends.push(now());
        v.pending.insert(
            alias.clone(),
            Challenge {
                recipient: recipient.clone(),
                digest: digest(&format!("{alias}{code}")),
                proof: proof.clone(),
                expires: now() + 300_000,
            },
        );
    }
    let data = json!({"from":format!("pAutofill <{SENDER}>"),"to":[recipient],"subject":"Your pAutofill setup code","text":format!("Your pAutofill setup code is {code}. It expires in five minutes.")});
    let sent = app
        .hosted
        .client
        .post("https://api.resend.com/emails")
        .bearer_auth(&app.hosted.resend)
        .json(&data)
        .send()
        .await;
    if sent.is_ok_and(|r| r.status().is_success()) {
        return Ok(StatusCode::ACCEPTED.into_response());
    }
    let mut v = app.hosted.verify.lock();
    if v.pending.get(&alias).is_some_and(|p| p.proof == proof) {
        v.pending.remove(&alias);
    }
    Err(StatusCode::SERVICE_UNAVAILABLE.into())
}
async fn verify(State(app): State<App>, h: HeaderMap, Json(body): Json<Value>) -> ApiResult {
    let alias = account_alias(&app, &h)?;
    let mut v = app.hosted.verify.lock();
    let proof = body["proof"].as_str().unwrap_or("");
    if !v.pending.get(&alias).is_some_and(|p| {
        p.expires > now() && bool::from(p.proof.as_bytes().ct_eq(proof.as_bytes()))
    }) {
        return Err(StatusCode::CONFLICT.into());
    }
    let c = v.pending.remove(&alias).unwrap();
    v.cooldown.remove(&alias);
    app.live.lock().finish(&alias);
    Ok(json_response(json!({"email":c.recipient})))
}

struct Vault {
    id: i64,
    counted: bool,
    limit: usize,
}
impl Vault {
    fn access(app: &Service, h: &HeaderMap, q: &HashMap<String, String>) -> Result<Self, Error> {
        let owner = app.owner(h)?;
        if owner.expires.is_none() {
            return Err(StatusCode::FORBIDDEN.into());
        }
        let plus = app.db.lock().query_row(
            "SELECT EXISTS(SELECT 1 FROM plus_sessions WHERE token_hash=?)",
            [digest(bearer(h).unwrap_or(""))],
            |r| r.get::<_, bool>(0),
        )?;
        let counted = q.get("format").is_some_and(|s| s == "2");
        if !counted && !plus {
            return Err(StatusCode::FORBIDDEN.into());
        }
        Ok(Self {
            id: owner.id,
            counted,
            limit: if plus { 5000 } else { 5 },
        })
    }
    fn current(&self, db: &Connection) -> Result<(i64, Option<String>), Error> {
        let row = db
            .query_row(
                "SELECT revision,ciphertext FROM authenticator_vaults WHERE owner=?",
                [self.id],
                |r| Ok((r.get(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .unwrap_or((0, None));
        if !self.counted && row.1.as_deref().is_some_and(|c| c.starts_with('[')) {
            return Err(StatusCode::UPGRADE_REQUIRED.into());
        }
        Ok(row)
    }
}
async fn vault_read(
    State(app): State<App>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> ApiResult {
    let v = Vault::access(&app, &h, &q)?;
    let (revision, cipher) = v.current(&app.db.lock())?;
    let mut result = json!({"revision":revision});
    if let Some(s) = cipher.as_deref().filter(|s| s.starts_with('[')) {
        result["items"] = serde_json::from_str(s).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    } else {
        result["ciphertext"] = json!(cipher)
    }
    if v.counted {
        result["limit"] = json!(v.limit)
    }
    Ok(json_response(result))
}
async fn vault_write(
    State(app): State<App>,
    h: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    Json(body): Json<Value>,
) -> ApiResult {
    static CIPHER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^[A-Za-z0-9+/]{38,}={0,2}$").unwrap());
    let v = Vault::access(&app, &h, &q)?;
    let revision = body["revision"]
        .as_i64()
        .filter(|i| *i >= 0 && *i <= 9007199254740991)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let payload = if v.counted {
        let items = body["items"].as_array().ok_or(StatusCode::BAD_REQUEST)?;
        if items.len() > v.limit {
            return Err(StatusCode::UNPROCESSABLE_ENTITY.into());
        }
        if !items
            .iter()
            .all(|c| c.as_str().is_some_and(|s| CIPHER.is_match(s)))
        {
            return Err(StatusCode::BAD_REQUEST.into());
        }
        let data = body["items"].to_string();
        if data.len() > if v.limit == 5 { 500_000 } else { 16_000_000 } {
            return Err(StatusCode::PAYLOAD_TOO_LARGE.into());
        }
        data
    } else {
        body["ciphertext"]
            .as_str()
            .filter(|s| s.len() <= 500_000 && CIPHER.is_match(s))
            .ok_or(StatusCode::BAD_REQUEST)?
            .to_owned()
    };
    let mut db = app.db.lock();
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if v.current(&tx)?.0 != revision {
        return Err(StatusCode::CONFLICT.into());
    }
    tx.execute("INSERT INTO authenticator_vaults(owner,revision,ciphertext) VALUES(?,?,?) ON CONFLICT(owner) DO UPDATE SET revision=excluded.revision,ciphertext=excluded.ciphertext",params![v.id,revision+1,payload])?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn setup_proof_requires_matching_sender_code_alias_and_expiry() {
        let hosted = Hosted {
            key: String::new(),
            resend: String::new(),
            client: reqwest::Client::new(),
            verify: Mutex::default(),
        };
        let alias = "alias@codes.example";
        hosted.verify.lock().pending.insert(
            alias.into(),
            Challenge {
                recipient: "alice@example.org".into(),
                digest: digest(&format!("{alias}032105")),
                proof: "receipt".into(),
                expires: now() + 300_000,
            },
        );
        for sender in [SENDER, "alice@example.org"] {
            assert_eq!(
                hosted
                    .proof(alias, &json!({"value":"032105","sender":sender}))
                    .as_deref(),
                Some("receipt")
            );
        }
        assert!(
            hosted
                .proof("other", &json!({"value":"032105","sender":SENDER}))
                .is_none()
        );
        assert!(
            hosted
                .proof(
                    alias,
                    &json!({"value":"032105","sender":"other@example.org"})
                )
                .is_none()
        );
        assert!(
            hosted
                .proof(alias, &json!({"value":"032106","sender":SENDER}))
                .is_none()
        );
        hosted.verify.lock().pending.get_mut(alias).unwrap().expires = now() - 1;
        assert!(
            hosted
                .proof(alias, &json!({"value":"032105","sender":SENDER}))
                .is_none()
        );
    }
}

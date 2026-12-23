use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use rand::RngCore;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use rsa::{Oaep, RsaPublicKey, pkcs8::DecodePublicKey, traits::PublicKeyParts};
use std::{collections::HashMap, convert::Infallible, time::Duration};
use tokio::sync::broadcast;
#[derive(Default)]
pub struct Live {
    listeners: HashMap<String, broadcast::Sender<(Value, i64)>>,
    setup: HashMap<String, (i64, Option<Value>)>,
}
impl Live {
    pub fn finish(&mut self, addr: &str) {
        self.setup.remove(addr);
    }
    pub fn prune(&mut self) {
        self.setup.retain(|_, v| v.0 > now());
        self.listeners.retain(|_, s| s.receiver_count() > 0);
    }
    /// Opens the setup window for an address, or reads the confirmation it has kept.
    pub fn confirmation(&mut self, addr: String) -> Option<(Value, i64)> {
        self.setup.retain(|_, v| v.0 > now());
        let (expiry, last) = self.setup.entry(addr).or_insert((now() + 900_000, None));
        last.clone().map(|event| (event, *expiry))
    }
    pub fn deliver(&mut self, addr: &str, event: Value) {
        if event["kind"] == "gmail-confirmation"
            && let Some((expiry, replay)) = self.setup.get_mut(addr)
            && *expiry > now()
        {
            *replay = Some(event.clone());
        }
        if let Some(sender) = self.listeners.get(addr) {
            let _ = sender.send((event, now() + 300_000));
        }
    }
}
/// Where mail for an address goes. An account listens on one stream for all its addresses, so a
/// connected inbox's mail goes to the account's own address, tagged with the inbox it came from.
pub struct Route {
    pub channel: String,
    pub inbox: Option<String>,
}
impl Route {
    pub fn find(db: &Connection, addr: &str) -> rusqlite::Result<Option<Self>> {
        db.query_row(
            "SELECT a.origin,(SELECT address FROM aliases WHERE owner=a.owner AND origin='account')
             FROM aliases a WHERE a.address=?",
            [addr],
            |r| {
                let origin: String = r.get(0)?;
                let account: Option<String> = r.get(1)?;
                Ok(match (origin.strip_prefix(INBOX), account) {
                    (Some(email), Some(channel)) => Self {
                        channel,
                        inbox: Some(email.to_owned()),
                    },
                    _ => Self {
                        channel: addr.to_owned(),
                        inbox: None,
                    },
                })
            },
        )
        .optional()
    }
}
fn encrypt(public: &RsaPublicKey, mut event: Value, expires: i64) -> Option<String> {
    let mut key = [0; 32];
    OsRng.fill_bytes(&mut key);
    let mut iv = [0; 12];
    OsRng.fill_bytes(&mut iv);
    let wrapped = public
        .encrypt(&mut OsRng, Oaep::new::<Sha256>(), &key)
        .ok()?;
    event["expires"] = json!(expires);
    let mut bytes = serde_json::to_vec(&event).ok()?;
    LessSafeKey::new(UnboundKey::new(&AES_256_GCM, &key).ok()?)
        .seal_in_place_append_tag(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut bytes)
        .ok()?;
    Some(json!({"key":STANDARD.encode(wrapped),"iv":STANDARD.encode(iv),"cipher":STANDARD.encode(bytes)}).to_string()+"\n")
}
fn listener_key(body: &Value) -> Result<RsaPublicKey, Error> {
    let encoded = body["publicKey"]
        .as_str()
        .filter(|v| v.len() <= 512)
        .ok_or(StatusCode::BAD_REQUEST)?;
    let key = RsaPublicKey::from_public_key_der(
        &STANDARD
            .decode(encoded)
            .map_err(|_| StatusCode::BAD_REQUEST)?,
    )
    .map_err(|_| StatusCode::BAD_REQUEST)?;
    if key.n().bits() != 2048 || key.e().bits() > 32 {
        return Err(StatusCode::BAD_REQUEST.into());
    }
    Ok(key)
}
/// The pending Gmail confirmation, encrypted for a page that cannot hold a stream open (pVault).
/// Asking opens the same 15-minute setup window as an onboarding listener. 204 while none waits.
#[cfg(feature = "hosted")]
pub async fn confirmation(
    State(app): State<App>,
    h: HeaderMap,
    Json(body): Json<Value>,
) -> ApiResult {
    let owner = app.owner(&h)?;
    let addr = app.address(owner.id, &scope(&body, &owner)?, false)?;
    let key = listener_key(&body)?;
    let pending = app.live.lock().confirmation(addr);
    let Some((event, expiry)) = pending else {
        return Ok(StatusCode::NO_CONTENT.into_response());
    };
    let line = encrypt(&key, event, expiry.min(now() + 300_000))
        .ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok((
        [
            ("Content-Type", "application/json"),
            ("Cache-Control", "no-store"),
        ],
        line,
    )
        .into_response())
}
pub async fn listen(State(app): State<App>, h: HeaderMap, Json(body): Json<Value>) -> ApiResult {
    let owner = app.owner(&h)?;
    let addr = app.address(owner.id, &scope(&body, &owner)?, false)?;
    let key = listener_key(&body)?;
    let (mut rx, replay) = {
        let mut live = app.live.lock();
        live.prune();
        let sender = live
            .listeners
            .entry(addr.clone())
            .or_insert_with(|| broadcast::channel(16).0);
        if sender.receiver_count() >= 4 {
            return Err(StatusCode::TOO_MANY_REQUESTS.into());
        }
        let rx = sender.subscribe();
        let replay = if body["onboarding"] == true {
            live.confirmation(addr)
        } else {
            None
        };
        (rx, replay)
    };
    let stream = async_stream::stream! {
        yield Ok::<String, Infallible>("\n".into());
        if let Some((event, expiry)) = replay
            && let Some(line) = encrypt(&key, event, expiry.min(now() + 300_000)) {
            yield Ok(line);
        }
        loop {
            let remaining = owner.expires.map_or(12000, |expiry| (expiry - now()).min(12000));
            if remaining <= 0 { break; }
            match tokio::time::timeout(Duration::from_millis(remaining as u64), rx.recv()).await {
                Ok(Ok((event, expiry))) => {
                    if owner.expires.is_some_and(|end| end <= now()) { break; }
                    if expiry > now() && let Some(line) = encrypt(&key, event, expiry) {
                        yield Ok(line);
                    }
                }
                Err(_) => yield Ok("\n".into()),
                Ok(Err(_)) => break,
            }
        }
    };
    Ok((
        [
            ("Content-Type", "application/x-ndjson"),
            ("Cache-Control", "no-store, no-transform"),
            ("X-Accel-Buffering", "no"),
        ],
        Body::from_stream(stream),
    )
        .into_response())
}

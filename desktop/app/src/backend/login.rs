//! "Sign in with Papamo": the loopback hand-off the papamo.dev login page performs for the
//! `pautofill-desktop` action (`papamo/app/login/desktop-return.ts`), in the shape pVault for desktop
//! uses (`psms/desktop-ui/src/hosted_login.rs`).
//!
//! 1. The app listens on `127.0.0.1:{port}` and opens
//!    `https://www.papamo.dev/login#pautofill-desktop={port}&state={state}&key={key}`, where
//!    `state` is 32 lowercase hex characters and `key` an ephemeral P-256 public key, uncompressed
//!    (65 bytes), in base64url without padding.
//! 2. The page sends the browser to `http://127.0.0.1:{port}/papamo/return?state=..&envelope=..`.
//!    The envelope is the server's public key (65) ‖ IV (12) ‖ ciphertext ‖ GCM tag (16), sealed
//!    with AES-256-GCM under SHA-256 of the ECDH shared X coordinate, with `state` as the AAD.
//! 3. The plaintext is the [`Grant`]: a year-long pAutofill receiver session and a year-long
//!    pVault session limited to one-time codes.

use std::{collections::HashMap, fmt, net::TcpListener, time::Duration};

use aes_gcm::{
    Aes256Gcm, KeyInit as _,
    aead::{Aead as _, Payload},
};
use axum::{
    Router,
    extract::Query,
    http::{HeaderMap, StatusCode, header},
    routing::get,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD as B64};
use p256::{PublicKey, SecretKey, ecdh::diffie_hellman, elliptic_curve::sec1::ToEncodedPoint as _};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

/// The papamo.dev login page.
pub const LOGIN_PAGE: &str = "https://www.papamo.dev/login";
/// Where the app signs in with a Papamo username and password, and checks the password to
/// unlock (`papamo/app/api/pautofill/[action]/route.ts`).
pub const PASSWORD_API: &str = "https://www.papamo.dev/api/pautofill";
/// How long the app waits for the browser to come back.
pub const WAIT: Duration = Duration::from_secs(300);
/// The path the login page returns to.
pub const RETURN_PATH: &str = "/papamo/return";

const SERVER_KEY_LEN: usize = 65;
const IV_LEN: usize = 12;
const TAG_LEN: usize = 16;

/// What can go wrong signing in. The messages are shown in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LoginError {
    #[error("Could not open a local port for sign-in.")]
    Port,
    #[error("Could not create the sign-in key.")]
    Key,
    #[error("Could not open your browser. Visit papamo.dev to sign in.")]
    Browser,
    #[error("Sign-in expired. Try again.")]
    Expired,
    #[error("Could not verify the sign-in response. Try again.")]
    Envelope,
    #[error("Papamo sent a sign-in this version of pAutofill cannot use. Update the app.")]
    Grant,
}

/// The pAutofill receiver session in a [`Grant`].
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct AutofillGrant {
    pub server: String,
    pub token: String,
    /// Milliseconds since the Unix epoch.
    pub expires: i64,
    #[serde(default)]
    pub plus: bool,
    /// When Plus ends, in milliseconds since the Unix epoch.
    #[serde(default)]
    pub plus_expires: Option<i64>,
}

/// The pVault session in a [`Grant`].
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct SmsGrant {
    pub server: String,
    pub token: String,
    /// Milliseconds since the Unix epoch; `null` when the session does not expire.
    #[serde(default)]
    pub expires: Option<i64>,
}

/// The decrypted sign-in.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Grant {
    pub version: u32,
    pub username: String,
    /// The Papamo account ID, as the site gives it.
    pub subject: String,
    #[serde(default)]
    pub plus: bool,
    pub autofill: AutofillGrant,
    pub sms: SmsGrant,
}

impl fmt::Debug for Grant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grant")
            .field("version", &self.version)
            .field("username", &self.username)
            .field("subject", &self.subject)
            .field("plus", &self.plus)
            .field("autofill_server", &self.autofill.server)
            .field("sms_server", &self.sms.server)
            .finish_non_exhaustive()
    }
}

fn https_url(value: &str) -> bool {
    url::Url::parse(value).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
    }) && !value.ends_with('/')
}

impl Grant {
    /// Checks the shape the app relies on: version 1, an account ID, a username, two
    /// 64-character lowercase hex tokens on HTTPS servers and an unexpired receiver session.
    pub fn validate(&self, now_ms: i64) -> Result<(), LoginError> {
        self.problem(now_ms)
            .map_or(Ok(()), |_| Err(LoginError::Grant))
    }

    /// Which check a sign-in fails, in words for the browser tab; `None` when it passes. Names
    /// the field only, never its value.
    pub fn problem(&self, now_ms: i64) -> Option<&'static str> {
        let checks = [
            (self.version == 1, "its version"),
            (
                // Any non-empty ID, as the extension and the receiver take it: Papamo account
                // IDs are not all numbers.
                !self.subject.is_empty()
                    && self.subject.len() <= 256
                    && !self.subject.chars().any(char::is_control),
                "the account number",
            ),
            (!self.username.is_empty(), "the account name"),
            (
                super::is_lower_hex(&self.autofill.token, 64),
                "the pAutofill session",
            ),
            (
                super::is_lower_hex(&self.sms.token, 64),
                "the pVault session",
            ),
            (https_url(&self.autofill.server), "the pAutofill server"),
            (https_url(&self.sms.server), "the pVault server"),
            (
                self.autofill.expires > now_ms,
                "the pAutofill session's expiry",
            ),
            (
                self.sms.expires.is_none_or(|t| t > now_ms),
                "the pVault session's expiry",
            ),
        ];
        checks.into_iter().find(|(ok, _)| !ok).map(|(_, what)| what)
    }
}

/// Aborts a task when dropped.
struct Stop(tokio::task::AbortHandle);

impl Drop for Stop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A sign-in in progress: the loopback listener and the key only this attempt holds.
pub struct Attempt {
    listener: TcpListener,
    secret: SecretKey,
    state: String,
    url: String,
}

impl fmt::Debug for Attempt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attempt").finish_non_exhaustive()
    }
}

/// A fresh P-256 private key from the system's random numbers.
fn new_secret() -> Result<SecretKey, LoginError> {
    // A random 32-byte string is a valid scalar unless it is zero or at least the group order,
    // which is vanishingly rare; draw again then.
    for _ in 0..16 {
        let bytes = Zeroizing::new(super::random::<32>().map_err(|_| LoginError::Key)?);
        if let Ok(secret) = SecretKey::from_slice(bytes.as_ref()) {
            return Ok(secret);
        }
    }
    Err(LoginError::Key)
}

/// The uncompressed SEC1 public key of `secret`, in base64url without padding.
pub fn public_key_b64(secret: &SecretKey) -> String {
    B64.encode(secret.public_key().to_encoded_point(false).as_bytes())
}

impl Attempt {
    /// Opens the loopback listener and makes the key and state. `login_page` is
    /// [`LOGIN_PAGE`] outside tests.
    pub fn begin(login_page: &str) -> Result<Self, LoginError> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| LoginError::Port)?;
        listener
            .set_nonblocking(true)
            .map_err(|_| LoginError::Port)?;
        let port = listener.local_addr().map_err(|_| LoginError::Port)?.port();
        let secret = new_secret()?;
        let state = super::hex(&super::random::<16>().map_err(|_| LoginError::Key)?);
        let url = format!(
            "{login_page}#pautofill-desktop={port}&state={state}&key={}",
            public_key_b64(&secret)
        );
        Ok(Self {
            listener,
            secret,
            state,
            url,
        })
    }

    /// The login page address to open in the browser.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Serves the return path until a valid envelope arrives or [`WAIT`] passes. Requests with
    /// another state, another `Host` or an envelope that does not open are refused and the
    /// attempt keeps waiting.
    pub async fn receive(self) -> Result<Grant, LoginError> {
        let addr = self.listener.local_addr().map_err(|_| LoginError::Port)?;
        let host = addr.to_string();
        let listener =
            tokio::net::TcpListener::from_std(self.listener).map_err(|_| LoginError::Port)?;
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Grant>(1);
        let secret = self.secret;
        let state = self.state;
        let route = Router::new().route(
            RETURN_PATH,
            get(
                move |headers: HeaderMap, Query(params): Query<HashMap<String, String>>| {
                    let valid_host =
                        headers.get(header::HOST).and_then(|v| v.to_str().ok()) == Some(&host);
                    let outcome = if !valid_host || params.get("state") != Some(&state) {
                        Err("This sign-in link belongs to an earlier attempt. Finish in the newest \
                             tab pAutofill opened, or start again in pAutofill."
                            .to_owned())
                    } else {
                        params
                            .get("envelope")
                            .filter(|v| v.len() < 8192)
                            .and_then(|v| B64.decode(v).ok())
                            .and_then(|envelope| open_envelope(&secret, &state, &envelope).ok())
                            .ok_or_else(|| {
                                "pAutofill could not open this sign-in. Start again in pAutofill."
                                    .to_owned()
                            })
                            .and_then(|grant| match grant.problem(super::now_ms()) {
                                None => Ok(grant),
                                Some(what) => Err(format!(
                                    "pAutofill could not use this sign-in: {what} is not as \
                                     expected. Start again in pAutofill, and if it happens \
                                     again, tell Papamo support."
                                )),
                            })
                    };
                    let outcome = outcome.and_then(|grant| {
                        tx.try_send(grant).map_err(|_| {
                            "This sign-in was already used. You can close this tab.".to_owned()
                        })
                    });
                    async move {
                        let (status, text) = match outcome {
                            Ok(()) => (
                                StatusCode::OK,
                                "You are signed in to pAutofill. You can close this tab."
                                    .to_owned(),
                            ),
                            Err(why) => (StatusCode::BAD_REQUEST, why),
                        };
                        (
                            status,
                            [
                                (header::CACHE_CONTROL, "no-store"),
                                (header::REFERRER_POLICY, "no-referrer"),
                            ],
                            text,
                        )
                    }
                },
            ),
        );
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            axum::serve(listener, route)
                .with_graceful_shutdown(async {
                    let _ = stopped.await;
                })
                .await
        });
        // Stops the listener however this ends, including when the wait is cancelled, so an
        // abandoned sign-in leaves nothing answering on its port.
        let _guard = Stop(server.abort_handle());
        let grant = tokio::time::timeout(WAIT, rx.recv()).await.ok().flatten();
        let _ = stop.send(());
        let _ = tokio::time::timeout(Duration::from_secs(1), server).await;
        grant.ok_or(LoginError::Expired)
    }
}

/// Opens a sign-in envelope with the attempt's private key and checks it against `state`.
pub fn open_envelope(
    secret: &SecretKey,
    state: &str,
    envelope: &[u8],
) -> Result<Grant, LoginError> {
    if envelope.len() < SERVER_KEY_LEN + IV_LEN + TAG_LEN {
        return Err(LoginError::Envelope);
    }
    let (server, rest) = envelope.split_at(SERVER_KEY_LEN);
    let (iv, sealed) = rest.split_at(IV_LEN);
    let server = PublicKey::from_sec1_bytes(server).map_err(|_| LoginError::Envelope)?;
    let shared = diffie_hellman(secret.to_nonzero_scalar(), server.as_affine());
    let key = Zeroizing::new(<[u8; 32]>::from(Sha256::digest(
        shared.raw_secret_bytes().as_slice(),
    )));
    let iv: [u8; IV_LEN] = iv.try_into().map_err(|_| LoginError::Envelope)?;
    let clear = Zeroizing::new(
        Aes256Gcm::new(&(*key).into())
            .decrypt(
                &iv.into(),
                Payload {
                    msg: sealed,
                    aad: state.as_bytes(),
                },
            )
            .map_err(|_| LoginError::Envelope)?,
    );
    serde_json::from_slice(&clear).map_err(|_| LoginError::Grant)
}

/// What the password routes answer when they refuse: `{ "error": "…" }`.
#[derive(Deserialize)]
struct Refusal {
    error: String,
}

/// Sends a username and password to `{api}/{action}` and returns its JSON. The password goes
/// only to papamo.dev, over HTTPS, and is never kept.
async fn password_call(
    client: &reqwest::Client,
    api: &str,
    action: &str,
    body: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    // Held as text that is wiped when dropped, since it carries the password.
    let body = Zeroizing::new(body.to_string());
    let response = client
        .post(format!("{api}/{action}"))
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .body(body.as_bytes().to_vec())
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(|_| "Could not reach Papamo. Check your connection.".to_owned())?;
    let ok = response.status().is_success();
    let body = response
        .bytes()
        .await
        .map_err(|_| "Could not reach Papamo. Check your connection.".to_owned())?;
    if ok {
        return Ok(body.to_vec());
    }
    Err(serde_json::from_slice::<Refusal>(&body)
        .map(|r| r.error)
        .ok()
        .filter(|e| !e.is_empty() && e.len() < 300 && !e.chars().any(char::is_control))
        .unwrap_or_else(|| "Sign-in failed. Try again.".to_owned()))
}

/// Signs in with a Papamo username and password and returns the checked sign-in.
pub async fn sign_in_with_password(
    client: &reqwest::Client,
    api: &str,
    username: &str,
    password: &str,
    now_ms: i64,
) -> Result<Grant, String> {
    let body = serde_json::json!({ "username": username, "password": password });
    let reply = password_call(client, api, "sign-in", &body).await?;
    let grant: Grant = serde_json::from_slice(&reply).map_err(|_| LoginError::Grant.to_string())?;
    grant.validate(now_ms).map_err(|e| e.to_string())?;
    Ok(grant)
}

/// Checks that the password belongs to the signed-in account, to unlock pAutofill.
pub async fn check_password(
    client: &reqwest::Client,
    api: &str,
    username: &str,
    password: &str,
    subject: &str,
) -> Result<(), String> {
    let body =
        serde_json::json!({ "username": username, "password": password, "subject": subject });
    password_call(client, api, "check", &body).await.map(drop)
}

/// `DELETE {autofill}/v1/account/session` and `DELETE {sms}/auth/session`, both Bearer. Each
/// returns whether the server answered 204 (or 401: already gone).
pub async fn revoke(
    client: &reqwest::Client,
    autofill: Option<(&str, &str)>,
    sms: Option<(&str, &str)>,
) -> (bool, bool) {
    async fn delete(client: &reqwest::Client, url: String, token: &str) -> bool {
        client
            .delete(url)
            .bearer_auth(token)
            .timeout(Duration::from_secs(12))
            .send()
            .await
            .is_ok_and(|r| matches!(r.status().as_u16(), 204 | 401))
    }
    let autofill = async {
        match autofill {
            Some((server, token)) => {
                delete(client, super::join(server, "/v1/account/session"), token).await
            }
            None => true,
        }
    };
    let sms = async {
        match sms {
            Some((server, token)) => {
                delete(client, super::join(server, "/auth/session"), token).await
            }
            None => true,
        }
    };
    tokio::join!(autofill, sms)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Generated with Node's crypto exactly as papamo's desktop-return.ts seals: the app's private
    // key is 0x11 repeated, the server's 0x22 repeated, the IV 0x07 repeated.
    const APP_KEY: &str =
        "BAIX5hfwtkQ5KCePlpmeaaI6TywVK99tbN9m5bgCgtTtGUp968uXcS0t2jyoWqh2Wlb0X8dYWZZS8ol8ZTBuV5Q";
    const STATE: &str = "0123456789abcdef0123456789abcdef";
    const ENVELOPE: &str = "BNZak5d8qj0bCBhS_1ennkZfFmBXcwS66tUF3TpIWJzzUBheiVNy32Ih6joTdVfkc_3bZ1XwW9UHw8Uz_OnJEoUHBwcHBwcHBwcHBweiLCzP-AgJnYLRNV4GoMkMdbH0UDj-KgPVUPb-9VFtzKvwW04XYnt93TMSBQlnrpAwzuRrchoKUDY27VFYuYdQjgV0PZGTTfKZRAnjEUlg-6M8ze7JXtA-x4tQke61-rTI2eF8Gvh4qZbvdBvlGPKe0himeqf9MMkw0eGHG4J-K9CMQ0W3d0e8lnGXKNxMk5a6F_by29fwgoWo011FDZ_YRPactQDdmBr11uaXiz1upi6vEKOqeFAg8iw5MRJ1sNnxZbunvQboV5xGVzHre35HvLX_1q07t04tgv4bZWr24SYE30g2qjfO1rE1pX4q5Cd59QSNQmVDBn0CPNbl7jkpN_UFfyARC1jfp2Bt9SfSlcAMqcnV6_CtPWhZFuqnTjENntCDU7-FDLetv5fMSZ5ZsFcfRfIH-JHX53uUJ8V4R0DCHnYNCQe042Woh7f_6I-EALQmtupV1MqTkI3E4bGYVK_kxT7hRB7pmlunGWIN08sAW30aFmW51C_Q1quDr5ExO6-PZcPW1095aPqG7CrlL9O9OBA19JlnkA";

    fn app_secret() -> SecretKey {
        SecretKey::from_slice(&[0x11; 32]).unwrap()
    }

    #[test]
    fn opens_the_node_vector() {
        let secret = app_secret();
        assert_eq!(public_key_b64(&secret), APP_KEY);
        let envelope = B64.decode(ENVELOPE).unwrap();
        let grant = open_envelope(&secret, STATE, &envelope).unwrap();
        assert_eq!(grant.version, 1);
        assert_eq!(grant.username, "ana");
        assert_eq!(grant.subject, "42");
        assert!(!grant.plus);
        assert_eq!(grant.autofill.server, "https://autofill.papamo.dev");
        assert_eq!(grant.autofill.token, "a".repeat(64));
        assert_eq!(grant.autofill.expires, 4_102_444_800_000);
        assert_eq!(grant.autofill.plus_expires, None);
        assert_eq!(grant.sms.server, "https://na.sms.papamo.dev/free/v1");
        assert_eq!(grant.sms.token, "b".repeat(64));
        assert_eq!(grant.sms.expires, Some(4_102_444_800_000));
        grant.validate(1_700_000_000_000).unwrap();
        assert!(!format!("{grant:?}").contains("aaaa"));

        // The state is the AAD: another state does not open.
        let other = STATE.replace('0', "f");
        assert_eq!(
            open_envelope(&secret, &other, &envelope).unwrap_err(),
            LoginError::Envelope
        );
        // Another key does not open.
        let stranger = SecretKey::from_slice(&[0x33; 32]).unwrap();
        assert_eq!(
            open_envelope(&stranger, STATE, &envelope).unwrap_err(),
            LoginError::Envelope
        );
        // A flipped ciphertext bit does not open.
        let mut flipped = envelope.clone();
        *flipped.last_mut().unwrap() ^= 1;
        assert!(open_envelope(&secret, STATE, &flipped).is_err());
        assert!(open_envelope(&secret, STATE, &envelope[..90]).is_err());
    }

    #[test]
    fn grant_validation() {
        let mut grant =
            open_envelope(&app_secret(), STATE, &B64.decode(ENVELOPE).unwrap()).unwrap();
        grant.sms.expires = None;
        grant.validate(0).unwrap();
        assert!(grant.validate(4_102_444_800_000).is_err());
        // Papamo account IDs need not be numbers.
        for id in ["abc", "google:1234", "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0"] {
            let mut g = grant.clone();
            g.subject = id.into();
            g.validate(0).unwrap();
        }
        for broken in [
            |g: &mut Grant| g.subject.clear(),
            |g: &mut Grant| g.subject = "a\nb".into(),
            |g: &mut Grant| g.version = 2,
            |g: &mut Grant| g.autofill.token = "A".repeat(64),
            |g: &mut Grant| g.sms.server = "http://na.sms.papamo.dev".into(),
            |g: &mut Grant| g.autofill.server = "https://autofill.papamo.dev/".into(),
            |g: &mut Grant| g.username.clear(),
        ] {
            let mut g = grant.clone();
            broken(&mut g);
            assert!(g.validate(0).is_err());
        }
    }

    #[test]
    fn begin_makes_the_documented_link() {
        let attempt = Attempt::begin(LOGIN_PAGE).unwrap();
        let url = url::Url::parse(attempt.url()).unwrap();
        assert_eq!(url.as_str().split('#').next(), Some(LOGIN_PAGE));
        let params: HashMap<_, _> =
            url::form_urlencoded::parse(url.fragment().unwrap().as_bytes()).collect();
        let port: u16 = params["pautofill-desktop"].parse().unwrap();
        assert!(port >= 1024);
        assert!(super::super::is_lower_hex(&params["state"], 32));
        let key = B64.decode(params["key"].as_bytes()).unwrap();
        assert_eq!((key.len(), key[0]), (65, 4));
        assert_eq!(params["key"].len(), 87);
    }

    /// The whole return trip over loopback, sealed the way the server seals.
    #[tokio::test]
    async fn receives_over_loopback() {
        let attempt = Attempt::begin(LOGIN_PAGE).unwrap();
        let url = url::Url::parse(attempt.url()).unwrap();
        let params: HashMap<String, String> =
            url::form_urlencoded::parse(url.fragment().unwrap().as_bytes())
                .into_owned()
                .collect();
        let state = params["state"].clone();
        let app = PublicKey::from_sec1_bytes(&B64.decode(&params["key"]).unwrap()).unwrap();
        let server = SecretKey::from_slice(&[0x22; 32]).unwrap();
        let shared = diffie_hellman(server.to_nonzero_scalar(), app.as_affine());
        let key: [u8; 32] = Sha256::digest(shared.raw_secret_bytes().as_slice()).into();
        let payload = serde_json::json!({
            "version": 1, "username": "ana", "subject": "42", "plus": true,
            "autofill": {"server": "https://autofill.papamo.dev", "token": "c".repeat(64),
                "expires": 4_102_444_800_000_i64, "plus": true, "plus_expires": null},
            "sms": {"server": "https://na.sms.papamo.dev/free/v1", "token": "d".repeat(64),
                "expires": null}
        })
        .to_string();
        let iv = [9u8; 12];
        let mut envelope = server
            .public_key()
            .to_encoded_point(false)
            .as_bytes()
            .to_vec();
        envelope.extend(iv);
        envelope.extend(
            Aes256Gcm::new(&key.into())
                .encrypt(
                    &iv.into(),
                    Payload {
                        msg: payload.as_bytes(),
                        aad: state.as_bytes(),
                    },
                )
                .unwrap(),
        );
        let envelope = B64.encode(envelope);
        let callback = format!(
            "http://127.0.0.1:{}{RETURN_PATH}",
            params["pautofill-desktop"]
        );
        let waiting = tokio::spawn(attempt.receive());
        let client = reqwest::Client::new();
        for (state, status) in [("f".repeat(32), 400), (state.clone(), 200)] {
            let url = url::Url::parse_with_params(
                &callback,
                [("state", state.as_str()), ("envelope", envelope.as_str())],
            )
            .unwrap();
            let response = client.get(url).send().await.unwrap();
            assert_eq!(response.status().as_u16(), status);
        }
        let grant = waiting.await.unwrap().unwrap();
        assert_eq!(grant.autofill.token, "c".repeat(64));
        assert!(grant.plus && grant.autofill.plus);
        assert_eq!(grant.sms.expires, None);
    }
}

//! Email codes from the pAutofill receiver: the account alias, the `/v1/listen` NDJSON stream
//! and its envelopes, as `extension/setup.js` and `extension/envelope.js` use them.
//!
//! Each line is `{"key","iv","cipher"}` in base64: an AES-256 key wrapped with RSA-OAEP/SHA-256
//! for this listener's ephemeral key pair, and the AES-GCM sealed event JSON
//! (`receiver/src/delivery.rs`).

use std::{collections::VecDeque, fmt, sync::LazyLock};

use futures_util::{Stream, StreamExt as _};
use regex::Regex;
use rsa::{
    PrivateKey,
    pkcs8::{DecodePrivateKey as _, EncodePublicKey as _},
    sha2::Sha256,
};
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::{crypto, http, js, sse};

/// The hosted receiver.
pub const DEFAULT_BASE: &str = "https://autofill.papamo.dev";
const LINE_LIMIT: usize = 16384;
/// Codes are offered for at most five minutes.
pub const MAX_TTL_MS: i64 = 300_000;

/// Failures talking to the receiver or opening an envelope.
#[derive(Debug, thiserror::Error)]
pub enum EmailError {
    #[error("The receiver answered with HTTP {0}")]
    Status(u16),
    #[error("The receiver sent an unexpected response")]
    Malformed,
    #[error("The envelope could not be opened with this key")]
    Locked,
    #[error("Could not create the listener key")]
    Key,
    #[error(transparent)]
    Oversized(#[from] sse::Oversized),
    #[error("Could not reach the receiver")]
    Http(#[from] reqwest::Error),
}

/// The listener's ephemeral RSA-2048 key pair. Make a new one for each stream.
#[derive(Clone)]
pub struct Keypair {
    private: PrivateKey,
}

impl fmt::Debug for Keypair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Keypair(<redacted>)")
    }
}

impl Keypair {
    /// A fresh RSA-2048 key pair with exponent 65537, as the extension generates.
    pub fn generate() -> Result<Self, EmailError> {
        let private = PrivateKey::new(&mut getrandom::SysRng, 2048).map_err(|_| EmailError::Key)?;
        Ok(Self { private })
    }

    /// Loads a PKCS#8 DER private key (for tests and fixtures).
    pub fn from_pkcs8_der(der: &[u8]) -> Result<Self, EmailError> {
        let private = PrivateKey::from_pkcs8_der(der).map_err(|_| EmailError::Key)?;
        Ok(Self { private })
    }

    /// The public key as base64 SPKI DER, the `publicKey` that `/v1/listen` expects.
    pub fn public_key_b64(&self) -> Result<String, EmailError> {
        let der = self
            .private
            .to_public_key()
            .to_public_key_der()
            .map_err(|_| EmailError::Key)?;
        Ok(js::btoa(der.as_bytes()))
    }

    /// Opens one NDJSON line from the listen stream.
    pub fn open(&self, line: &str) -> Result<Event, EmailError> {
        #[derive(Deserialize)]
        struct Packet {
            key: String,
            iv: String,
            cipher: String,
        }
        let packet: Packet = serde_json::from_str(line).map_err(|_| EmailError::Malformed)?;
        let unpack = |v: &str| js::atob(v).ok_or(EmailError::Malformed);
        let wrapped = unpack(&packet.key)?;
        let iv: [u8; crypto::NONCE_LEN] = unpack(&packet.iv)?
            .try_into()
            .map_err(|_| EmailError::Locked)?;
        let sealed = unpack(&packet.cipher)?;
        let key = Zeroizing::new(
            self.private
                .oaep_decrypt::<Sha256>(&wrapped)
                .map_err(|_| EmailError::Locked)?,
        );
        let clear = Zeroizing::new(crypto::open(&key, &iv, &sealed).ok_or(EmailError::Locked)?);
        serde_json::from_str(&js::text_decode(&clear)).map_err(|_| EmailError::Malformed)
    }
}

/// What an email delivered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    /// A one-time code.
    Otp,
    /// The receiver's own test code during setup, with a proof.
    SetupCode,
    /// A Gmail forwarding confirmation link.
    GmailConfirmation,
    /// A kind this version does not know; ignore it.
    #[serde(other)]
    Other,
}

/// An opened envelope.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Event {
    pub kind: EventKind,
    pub value: String,
    #[serde(default)]
    pub sender: Option<String>,
    /// The connected inbox it came to, when it came through that inbox's own address.
    #[serde(default)]
    pub inbox: Option<String>,
    #[serde(default)]
    pub proof: Option<String>,
    /// Milliseconds since the Unix epoch.
    pub expires: i64,
}

impl fmt::Debug for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Event")
            .field("kind", &self.kind)
            .field("value", &"<redacted>")
            .field("proof", &self.proof.as_ref().map(|_| "<redacted>"))
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

static GMAIL_LINK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^https://(mail-settings|mail)\.google\.com/mail/vf-(?:[A-Za-z0-9_=-]+|(?:%5B|\[)[A-Za-z0-9_=-]+(?:%5D|\])-[A-Za-z0-9_=-]+)$",
    )
    .expect("valid pattern")
});

/// 4 to 8 letters and digits with at least one digit: an email code such as `482913` or
/// `ab12cd34`, as the receiver and the extension accept it.
fn code_shaped(s: &str) -> bool {
    (4..=8).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_alphanumeric())
        && s.bytes().any(|b| b.is_ascii_digit())
}

fn all_digits(s: &str, len: std::ops::RangeInclusive<usize>) -> bool {
    len.contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

impl Event {
    /// How long the event may still be offered: `min(5 min, expires - now)`, or `None` once it
    /// has expired.
    pub fn ttl_ms(&self, now_ms: i64) -> Option<i64> {
        let ttl = MAX_TTL_MS.min(self.expires - now_ms);
        (ttl > 0).then_some(ttl)
    }

    /// Whether the value has the shape the extension accepts for its kind: 4 to 8 letters and digits
    /// for a code, 6 digits and a 48-hex proof for a setup code, a Google `vf-` link for a Gmail
    /// confirmation.
    pub fn is_well_formed(&self) -> bool {
        match self.kind {
            EventKind::Otp => code_shaped(&self.value),
            EventKind::SetupCode => {
                all_digits(&self.value, 6..=6)
                    && self.proof.as_deref().is_some_and(|p| {
                        p.len() == 48 && p.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
                    })
            }
            EventKind::GmailConfirmation => GMAIL_LINK.is_match(&self.value),
            EventKind::Other => false,
        }
    }
}

/// `POST {base}/v1/aliases` for the account alias. Returns the address.
pub async fn create_alias(
    client: &reqwest::Client,
    base: &str,
    token: &str,
) -> Result<String, EmailError> {
    #[derive(Deserialize)]
    struct Alias {
        address: String,
    }
    let response = client
        .post(http::join(base, "/v1/aliases"))
        .bearer_auth(token)
        .json(&serde_json::json!({ "scope": "account" }))
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(EmailError::Status(response.status().as_u16()));
    }
    let alias: Alias =
        serde_json::from_slice(&response.bytes().await?).map_err(|_| EmailError::Malformed)?;
    Ok(alias.address)
}

/// A connected inbox and the connector address made for it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Inbox {
    pub email: String,
    pub address: String,
    /// Whether a test code has come back through the address.
    pub verified: bool,
}

/// `GET {base}/v1/inboxes`: the account's connected inboxes.
pub async fn inboxes(
    client: &reqwest::Client,
    base: &str,
    token: &str,
) -> Result<Vec<Inbox>, EmailError> {
    #[derive(Deserialize)]
    struct List {
        inboxes: Vec<Inbox>,
    }
    let response = client
        .get(http::join(base, "/v1/inboxes"))
        .bearer_auth(token)
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(EmailError::Status(response.status().as_u16()));
    }
    let list: List =
        serde_json::from_slice(&response.bytes().await?).map_err(|_| EmailError::Malformed)?;
    Ok(list.inboxes)
}

/// Opens `POST {base}/v1/listen` for the account alias and yields its events, opened with
/// `keypair`. Keepalive newlines are skipped. The stream ends when the server closes it, which
/// it does when the session expires; callers reconnect with a new key pair.
pub async fn listen(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    keypair: &Keypair,
    onboarding: bool,
) -> Result<impl Stream<Item = Result<Event, EmailError>> + Send + use<>, EmailError> {
    let body = serde_json::json!({
        "scope": "account",
        "publicKey": keypair.public_key_b64()?,
        "onboarding": onboarding,
    });
    let response = client
        .post(http::join(base, "/v1/listen"))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(EmailError::Status(response.status().as_u16()));
    }
    let keypair = keypair.clone();
    let stream = response.bytes_stream();
    Ok(futures_util::stream::unfold(
        Some((stream, sse::Lines::default(), VecDeque::<String>::new())),
        move |state| {
            let keypair = keypair.clone();
            async move {
                let (mut stream, mut lines, mut pending) = state?;
                loop {
                    if let Some(line) = pending.pop_front() {
                        let event = keypair.open(&line);
                        return Some((event, Some((stream, lines, pending))));
                    }
                    let chunk = match stream.next().await {
                        None => return None,
                        Some(Err(e)) => return Some((Err(e.into()), None)),
                        Some(Ok(chunk)) => chunk,
                    };
                    match lines.push(&chunk, LINE_LIMIT) {
                        Ok(done) => pending.extend(done),
                        Err(e) => return Some((Err(e.into()), None)),
                    }
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventKind, value: &str, proof: Option<&str>) -> Event {
        Event {
            kind,
            value: value.into(),
            sender: None,
            inbox: None,
            proof: proof.map(Into::into),
            expires: 1_000_000,
        }
    }

    #[test]
    fn shapes_match_the_extension() {
        assert!(event(EventKind::Otp, "1234", None).is_well_formed());
        assert!(!event(EventKind::Otp, "123", None).is_well_formed());
        assert!(event(EventKind::Otp, "ab12cd34", None).is_well_formed());
        assert!(!event(EventKind::Otp, "welcome", None).is_well_formed());
        assert!(!event(EventKind::Otp, "ab12-cd3", None).is_well_formed());
        assert!(event(EventKind::SetupCode, "032105", Some(&"ab".repeat(24))).is_well_formed());
        assert!(!event(EventKind::SetupCode, "032105", Some("AB")).is_well_formed());
        assert!(
            event(
                EventKind::GmailConfirmation,
                "https://mail.google.com/mail/vf-abc",
                None
            )
            .is_well_formed()
        );
        assert!(
            event(
                EventKind::GmailConfirmation,
                "https://mail.google.com/mail/vf-%5Ba%5D-b",
                None
            )
            .is_well_formed()
        );
        assert!(
            !event(
                EventKind::GmailConfirmation,
                "https://evil.example/mail/vf-abc",
                None
            )
            .is_well_formed()
        );
        let e = event(EventKind::Otp, "1234", None);
        assert_eq!(e.ttl_ms(900_000), Some(100_000));
        assert_eq!(e.ttl_ms(0), Some(MAX_TTL_MS));
        assert_eq!(e.ttl_ms(1_000_000), None);
        assert!(!format!("{e:?}").contains("1234"));
    }
}

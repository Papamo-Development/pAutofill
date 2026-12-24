//! pVault codes: the recent sealed messages, the arrival event stream and the archive sealing,
//! as `extension/background.js` uses them.
//!
//! A message is sealed with AES-GCM under the archive key (a 12-word kit's as its 32 raw ASCII
//! characters, a 24-word kit's decoded from its 64 hex digits) and sent as `base64(nonce12 || ciphertext || tag)`; the plaintext is JSON with
//! `sender` and `body`.

use std::{fmt, time::Duration};

use futures_util::{Stream, StreamExt as _};
use hmac::{Hmac, KeyInit, Mac as _};
use serde::Deserialize;
use serde_json::Value;
use sha2::Sha256;
use zeroize::Zeroizing;

use crate::{crypto, http, js, sse};

/// How long the extension waits for `/otp/recent`.
pub const RECENT_TIMEOUT: Duration = Duration::from_secs(4);
/// The event stream is dropped after this long without any bytes.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(35);
const FRAME_LIMIT: usize = 4096;

/// Failures talking to pVault or opening a message.
#[derive(Debug, thiserror::Error)]
pub enum SmsError {
    #[error("pVault answered with HTTP {0}")]
    Status(u16),
    #[error("pVault did not answer with an event stream")]
    NotEventStream,
    #[error("pVault sent an unexpected response")]
    Malformed,
    #[error("the event stream went quiet")]
    Idle,
    #[error("the message could not be opened with this key")]
    Locked,
    #[error(transparent)]
    Oversized(#[from] sse::Oversized),
    #[error("could not reach pVault")]
    Http(#[from] reqwest::Error),
}

/// One row of `/otp/recent`: a sealed message and its archive time in seconds.
#[derive(Clone, PartialEq)]
pub struct Sealed {
    pub body_b64: String,
    /// Seconds since the Unix epoch; `None` when the server sent something other than a number.
    pub archived_at: Option<f64>,
}

impl fmt::Debug for Sealed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Sealed")
            .field("body_b64", &"<redacted>")
            .field("archived_at", &self.archived_at)
            .finish()
    }
}

/// An opened message. `sender` is `None` when it was missing or not a string.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Message {
    #[serde(default, deserialize_with = "string_or_none")]
    pub sender: Option<String>,
    pub body: String,
}

fn string_or_none<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => Some(s),
        _ => None,
    })
}

impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Message")
            .field("sender", &"<redacted>")
            .field("body", &"<redacted>")
            .finish()
    }
}

/// What the event stream announces.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmsEvent {
    /// The stream is open.
    Ready,
    /// A message arrived; fetch [`recent`] again.
    Arrival,
}

/// The messages key pVault derives from a 24-word kit's entropy.
pub fn shared_kit_key(entropy: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut mac =
        <Hmac<Sha256> as KeyInit>::new_from_slice(entropy).expect("HMAC takes keys of any length");
    mac.update(b"pSMS archive encryption v2");
    Zeroizing::new(mac.finalize().into_bytes().into())
}

/// The AES key an archive key stands for: a 24-word kit's 64 hex digits are the bytes themselves,
/// an older key is used as its 32 characters.
fn message_key(key: &str) -> Zeroizing<Vec<u8>> {
    let digits = key.as_bytes();
    if digits.len() == 64
        && digits
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        let value = |b: u8| if b <= b'9' { b - b'0' } else { b - b'a' + 10 };
        return Zeroizing::new(
            digits
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| value(p[0]) << 4 | value(p[1]))
                .collect(),
        );
    }
    Zeroizing::new(digits.to_vec())
}

/// Opens a sealed message with the archive key.
pub fn open(key: &str, body_b64: &str) -> Result<Message, SmsError> {
    let bytes = js::atob(body_b64).ok_or(SmsError::Locked)?;
    let (nonce, sealed) = crypto::split(&bytes).ok_or(SmsError::Locked)?;
    let clear = crypto::open(&message_key(key), nonce, sealed).ok_or(SmsError::Locked)?;
    serde_json::from_str(&js::text_decode(&clear)).map_err(|_| SmsError::Locked)
}

/// Seals a message the way pVault clients do. For tests and tools; the app only reads.
pub fn seal(key: &[u8; 32], nonce: &[u8; 12], clear_json: &str) -> String {
    let mut out = nonce.to_vec();
    out.extend(crypto::seal(key, nonce, clear_json.as_bytes()));
    js::btoa(&out)
}

/// `GET {server}/otp/recent` with the pairing token.
pub async fn recent(
    client: &reqwest::Client,
    server: &str,
    token: &str,
) -> Result<Vec<Sealed>, SmsError> {
    let response = client
        .get(http::join(server, "/otp/recent"))
        .bearer_auth(token)
        .timeout(RECENT_TIMEOUT)
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(SmsError::Status(response.status().as_u16()));
    }
    let rows: Value = response.json().await?;
    let rows = rows.as_array().ok_or(SmsError::Malformed)?;
    Ok(rows
        .iter()
        .map(|row| Sealed {
            body_b64: row["body"].as_str().unwrap_or_default().to_owned(),
            archived_at: row["archived_at"].as_f64(),
        })
        .collect())
}

/// The event type of one frame: the first line reading `event: ready` or `event: arrival`.
pub fn frame_event(frame: &str) -> Option<SmsEvent> {
    sse::frame_lines(frame).find_map(|line| {
        match line.strip_prefix("event:")?.trim_start_matches(' ') {
            "ready" => Some(SmsEvent::Ready),
            "arrival" => Some(SmsEvent::Arrival),
            _ => None,
        }
    })
}

/// Opens `GET {server}/otp/events` and yields its events. The stream ends with an error after
/// [`IDLE_TIMEOUT`] of silence or an oversized frame, and ends cleanly when the server closes.
pub async fn events(
    client: &reqwest::Client,
    server: &str,
    token: &str,
) -> Result<impl Stream<Item = Result<SmsEvent, SmsError>> + Send + use<>, SmsError> {
    let response = client
        .get(http::join(server, "/otp/events"))
        .bearer_auth(token)
        .header(reqwest::header::ACCEPT, "text/event-stream")
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(SmsError::Status(response.status().as_u16()));
    }
    let event_stream = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.starts_with("text/event-stream"));
    if !event_stream {
        return Err(SmsError::NotEventStream);
    }
    let body = response.bytes_stream();
    let frames = sse::Frames::default();
    Ok(futures_util::stream::unfold(
        Some((body, frames, std::collections::VecDeque::<SmsEvent>::new())),
        |state| async move {
            let (mut body, mut frames, mut pending) = state?;
            loop {
                if let Some(event) = pending.pop_front() {
                    return Some((Ok(event), Some((body, frames, pending))));
                }
                let chunk = match tokio::time::timeout(IDLE_TIMEOUT, body.next()).await {
                    Err(_) => return Some((Err(SmsError::Idle), None)),
                    Ok(None) => return None,
                    Ok(Some(Err(e))) => return Some((Err(e.into()), None)),
                    Ok(Some(Ok(chunk))) => chunk,
                };
                match frames.push(&chunk, FRAME_LIMIT) {
                    Ok(done) => pending.extend(done.iter().filter_map(|f| frame_event(f))),
                    Err(e) => return Some((Err(e.into()), None)),
                }
            }
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef0123456789abcdef";
    /// The vector shared with pVault (`psms/src/decrypt.rs`) and pVault for Android.
    const VECTOR: &str = "BwcHBwcHBwcHBwcHz6CEYmH2IVFv9g+9h0Z7WI+43QX0vBgrtzCNMfclUQclJZwNHE+7RAkYLsR2nKNvc6lSCd+dSpHAtdwm5w==";

    #[test]
    fn opens_the_shared_vector() {
        let m = open(KEY, VECTOR).unwrap();
        assert_eq!(m.sender.as_deref(), Some("+15550100"));
        assert_eq!(m.body, "pSMS test one");
        let key: [u8; 32] = KEY.as_bytes().try_into().unwrap();
        assert_eq!(
            seal(
                &key,
                &[7; 12],
                r#"{"sender":"+15550100","body":"pSMS test one"}"#
            ),
            VECTOR
        );
        assert!(!format!("{m:?}").contains("pVault test"));
    }

    #[test]
    fn wrong_keys_and_bad_bodies_are_locked() {
        assert!(matches!(
            open("vutsrqponmlkjihgfedcba9876543210", VECTOR),
            Err(SmsError::Locked)
        ));
        assert!(matches!(open(KEY, "AAAA"), Err(SmsError::Locked)));
        assert!(matches!(open(KEY, "%%%"), Err(SmsError::Locked)));
        let key: [u8; 32] = KEY.as_bytes().try_into().unwrap();
        let no_body = seal(&key, &[1; 12], r#"{"sender":"x"}"#);
        assert!(matches!(open(KEY, &no_body), Err(SmsError::Locked)));
        let odd_sender = seal(&key, &[1; 12], r#"{"sender":5,"body":"b"}"#);
        assert_eq!(open(KEY, &odd_sender).unwrap().sender, None);
    }

    #[test]
    fn frame_types() {
        assert_eq!(frame_event("event: ready"), Some(SmsEvent::Ready));
        assert_eq!(
            frame_event("id: 4\nevent:arrival\r"),
            Some(SmsEvent::Arrival)
        );
        assert_eq!(frame_event("event: arrival2"), None);
        assert_eq!(frame_event(": keepalive"), None);
    }
}

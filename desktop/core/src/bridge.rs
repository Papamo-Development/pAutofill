//! Message types for the loopback bridge between the desktop app and the browser extension.
//! The app serves these on `127.0.0.1:47835`; the extension implements the client side from the
//! same description.
//!
//! - `GET /.well-known/pautofill` → [`Hello`]
//! - `POST /v1/connect` → 201 [`ConnectCreated`]; `GET /v1/connect/{id}` → [`ConnectStatus`]
//!   (the token is handed out once), or 404 when unknown, denied or expired.
//! - Everything below needs `Authorization: Bearer <token>`; 401 means the token is unknown.
//! - `GET /v1/session` → [`Session`]; `PUT /v1/session` with a [`Session`] → 204.
//! - `GET /v1/authenticators?owner=<subject>` → [`Authenticators`];
//!   `PUT /v1/authenticators?owner=<subject>` with [`Authenticators`] holding the base revision →
//!   200 [`Revision`], or 409 with the current [`Authenticators`].
//! - `GET /v1/events` → server-sent [`Event`]s.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{
    session::{Account, Pair},
    sse,
    vault::Row,
};

/// The loopback port the app listens on.
pub const DEFAULT_PORT: u16 = 47835;
/// The `service` value in [`Hello`].
pub const SERVICE: &str = "pautofill";

/// Request paths.
pub mod path {
    pub const WELL_KNOWN: &str = "/.well-known/pautofill";
    pub const CONNECT: &str = "/v1/connect";
    pub const SESSION: &str = "/v1/session";
    pub const AUTHENTICATORS: &str = "/v1/authenticators";
    pub const EVENTS: &str = "/v1/events";
}

/// `GET /.well-known/pautofill`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub service: String,
    /// The app's semantic version.
    pub version: String,
}

impl Hello {
    /// The greeting for this build.
    pub fn new(version: &str) -> Self {
        Self {
            service: SERVICE.to_owned(),
            version: version.to_owned(),
        }
    }
}

/// `POST /v1/connect` (201).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectCreated {
    /// 32 lowercase hex characters.
    pub id: String,
}

/// `GET /v1/connect/{id}`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum ConnectStatus {
    /// Waiting for the person to allow this browser.
    Pending,
    /// Allowed. `token` is 64 lowercase hex characters and is only ever sent once.
    Approved { token: String },
}

impl fmt::Debug for ConnectStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pending => f.write_str("Pending"),
            Self::Approved { .. } => f.write_str("Approved { token: <redacted> }"),
        }
    }
}

/// `GET` and `PUT /v1/session`. Absent logins are `null`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    pub pair: Option<Pair>,
    pub account: Option<Account>,
}

/// The `owner` query parameter of `/v1/authenticators`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnerQuery {
    /// The Papamo account subject.
    pub owner: String,
}

/// `GET /v1/authenticators`, the `PUT` body (with the base revision) and the 409 body.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Authenticators {
    pub revision: u64,
    pub entries: Vec<Row>,
}

/// The 200 answer to `PUT /v1/authenticators`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revision {
    pub revision: u64,
}

/// The `data` of an `email` event.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmailCode {
    pub code: String,
    /// Milliseconds since the Unix epoch.
    pub expires: i64,
    /// Omitted when the email had no usable sender.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<String>,
    /// The connected inbox it came to. Omitted when it came to the account's shared alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inbox: Option<String>,
}

impl fmt::Debug for EmailCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EmailCode")
            .field("code", &"<redacted>")
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

/// One event on `GET /v1/events`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The stream is open.
    Ready,
    /// The app received an email code.
    Email(EmailCode),
    /// Authenticator entries changed; fetch them again.
    Authenticators,
    /// The session changed; fetch it again.
    Session,
}

impl Event {
    /// The SSE `event:` name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Email(_) => "email",
            Self::Authenticators => "authenticators",
            Self::Session => "session",
        }
    }

    /// The event as one SSE frame, ending with the blank line.
    pub fn to_sse(&self) -> String {
        match self {
            Self::Email(code) => format!(
                "event: email\ndata: {}\n\n",
                serde_json::to_string(code).expect("email codes serialize")
            ),
            other => format!("event: {}\n\n", other.name()),
        }
    }

    /// Reads one SSE frame (without the blank line). Unknown events and comments give `None`.
    pub fn from_frame(frame: &str) -> Option<Self> {
        match sse::event_name(frame)? {
            "ready" => Some(Self::Ready),
            "authenticators" => Some(Self::Authenticators),
            "session" => Some(Self::Session),
            "email" => serde_json::from_str(&sse::event_data(frame)?)
                .ok()
                .map(Self::Email),
            _ => None,
        }
    }
}

fn lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
}

/// A connect request id: 32 lowercase hex characters.
pub fn is_connect_id(s: &str) -> bool {
    lower_hex(s, 32)
}

/// A bridge token: 64 lowercase hex characters.
pub fn is_token(s: &str) -> bool {
    lower_hex(s, 64)
}

/// Whether an `Origin` header belongs to a browser extension.
pub fn is_extension_origin(origin: &str) -> bool {
    [
        "chrome-extension://",
        "moz-extension://",
        "safari-web-extension://",
    ]
    .iter()
    .any(|scheme| {
        origin.strip_prefix(scheme).is_some_and(|id| {
            !id.is_empty()
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn wire_format() {
        assert_eq!(
            serde_json::to_value(Hello::new("0.1.0")).unwrap(),
            json!({"service":"pautofill","version":"0.1.0"})
        );
        assert_eq!(
            serde_json::to_value(ConnectStatus::Pending).unwrap(),
            json!({"status":"pending"})
        );
        let approved = ConnectStatus::Approved {
            token: "f".repeat(64),
        };
        assert_eq!(
            serde_json::to_value(&approved).unwrap(),
            json!({"status":"approved","token":"f".repeat(64)})
        );
        assert!(!format!("{approved:?}").contains("ffff"));
        assert_eq!(
            serde_json::to_value(Session::default()).unwrap(),
            json!({"pair":null,"account":null})
        );
        let update: Authenticators = serde_json::from_value(json!({
            "revision": 3,
            "entries": [{"id":"x","uri":"otpauth://totp/a?secret=AA","sites":["https://a.com"]}]
        }))
        .unwrap();
        assert_eq!(update.revision, 3);
        assert_eq!(
            serde_json::to_value(Revision { revision: 4 }).unwrap(),
            json!({"revision":4})
        );
    }

    #[test]
    fn events_round_trip() {
        let email = Event::Email(EmailCode {
            code: "123456".into(),
            expires: 1_700_000_300_000,
            sender: Some("bank@example.com".into()),
            inbox: Some("me@work.example".into()),
        });
        for event in [Event::Ready, email, Event::Authenticators, Event::Session] {
            let frame = event.to_sse();
            assert!(frame.ends_with("\n\n"));
            assert_eq!(Event::from_frame(frame.trim_end_matches('\n')), Some(event));
        }
        assert_eq!(
            Event::to_sse(&Event::Email(EmailCode {
                code: "1234".into(),
                expires: 5,
                sender: None,
                inbox: None,
            })),
            "event: email\ndata: {\"code\":\"1234\",\"expires\":5}\n\n"
        );
        assert_eq!(Event::from_frame(": keepalive"), None);
    }

    #[test]
    fn validators() {
        assert!(is_connect_id(&"0a".repeat(16)));
        assert!(!is_connect_id(&"0A".repeat(16)));
        assert!(is_token(&"9f".repeat(32)));
        assert!(!is_token("9f"));
        assert!(is_extension_origin("chrome-extension://abcdefghijklmnop"));
        assert!(is_extension_origin("moz-extension://1b2c-3d"));
        assert!(is_extension_origin("safari-web-extension://ABC-123"));
        assert!(!is_extension_origin("https://example.com"));
        assert!(!is_extension_origin("chrome-extension://"));
        assert!(!is_extension_origin("chrome-extension://a/b"));
    }
}

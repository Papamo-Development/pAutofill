//! The backend's state, and the shapes it is stored in.

use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    time::Instant,
};

use pautofill_core::{
    bridge::EmailCode,
    email::Inbox,
    session::{Account, Pair},
    totp,
    usage::Usage,
    vault::Row,
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use super::{EmailState, Errors, Settings};

/// Keychain item with the [`Login`].
pub const SECRET_LOGIN: &str = "login";
/// Keychain item with the authenticator rows.
pub const SECRET_AUTHENTICATORS: &str = "authenticators";
/// Keychain item with the connected browsers and their token digests.
pub const SECRET_BROWSERS: &str = "browsers";
/// The authenticator revision and the vault baselines.
pub const FILE_META: &str = "state.json";
/// Which entry was used where.
pub const FILE_USAGE: &str = "usage.json";
/// Hotkey and open at login.
pub const FILE_SETTINGS: &str = "settings.json";

/// The pVault session from the app's own sign-in: allowed to read one-time codes only.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SmsSession {
    pub server: String,
    pub token: String,
    /// Milliseconds since the Unix epoch; `None` when it does not expire.
    #[serde(default)]
    pub expires: Option<i64>,
}

impl fmt::Debug for SmsSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SmsSession")
            .field("server", &self.server)
            .field("token", &"<redacted>")
            .field("expires", &self.expires)
            .finish()
    }
}

/// Everything the app is signed in with. Stored as one keychain item.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Login {
    /// The pAutofill receiver session, in the extension's shape.
    #[serde(default)]
    pub account: Option<Account>,
    /// The receiver the account belongs to; `None` means the hosted one.
    #[serde(default)]
    pub autofill_server: Option<String>,
    /// When Plus ends, if it does.
    #[serde(default)]
    pub plus_expires: Option<i64>,
    /// The pVault session from the app's own sign-in, before and after unlocking.
    #[serde(default)]
    pub sms: Option<SmsSession>,
    /// The pVault pairing with the archive key: from unlocking, self-hosting or a browser.
    #[serde(default)]
    pub pair: Option<Pair>,
    /// True when `account` and `sms` came from this app's own sign-in, so signing out revokes
    /// them. Logins taken from a browser are only forgotten.
    #[serde(default)]
    pub own: bool,
    /// True after unlocking until a message or the vault opened with the key.
    #[serde(default)]
    pub unverified_key: bool,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("account", &self.account)
            .field("sms", &self.sms)
            .field("pair", &self.pair)
            .field("own", &self.own)
            .finish_non_exhaustive()
    }
}

impl Login {
    /// The account the app is signed in to, if its session has not expired.
    pub fn account(&self, now_ms: i64) -> Option<&Account> {
        self.account.as_ref().filter(|a| !a.is_expired(now_ms))
    }

    /// The Papamo account this login belongs to, from whichever part names it.
    pub fn subject(&self) -> Option<&str> {
        self.account
            .as_ref()
            .map(|a| a.subject.as_str())
            .or_else(|| self.pair.as_ref().and_then(|p| p.subject.as_deref()))
            .filter(|s| !s.is_empty())
    }

    /// Whether the account has Plus at `now_ms`.
    pub fn plus(&self, now_ms: i64) -> bool {
        self.account(now_ms).is_some_and(|a| a.plus) && self.plus_expires.is_none_or(|t| t > now_ms)
    }

    /// The receiver the account uses.
    pub fn autofill_server(&self) -> &str {
        self.autofill_server
            .as_deref()
            .unwrap_or(pautofill_core::email::DEFAULT_BASE)
    }
}

/// How many authenticators may be kept: the plan's limit while a Papamo account is signed in,
/// since they all sync to it. A self-hosted pVault sets its own limit on its vault.
pub fn entry_limit(login: &Login, now_ms: i64) -> Option<usize> {
    login
        .subject()
        .is_some()
        .then(|| totp::item_limit(login.plus(now_ms)))
}

/// A browser allowed to use the bridge. Only the SHA-256 digest of its token is kept.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Browser {
    pub id: String,
    pub origin: String,
    /// Lowercase hex SHA-256 of the bridge token.
    pub digest: String,
    /// Milliseconds since the Unix epoch.
    pub first_seen: i64,
}

impl fmt::Debug for Browser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Browser")
            .field("id", &self.id)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

/// Plain state kept in [`FILE_META`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Meta {
    /// Goes up by one whenever the authenticator rows change; the bridge's `revision`.
    #[serde(default)]
    pub revision: u64,
    /// The vault baseline per account subject: entry id to hash, as `vault::hashes` makes.
    #[serde(default)]
    pub vault_base: BTreeMap<String, BTreeMap<String, String>>,
}

/// A browser's request to connect.
pub enum AskStatus {
    /// Waiting for the person.
    Pending,
    /// Allowed; the token waits to be collected once.
    Approved(Zeroizing<String>),
}

/// One `POST /v1/connect`.
pub struct Ask {
    pub origin: String,
    pub created: Instant,
    pub status: AskStatus,
}

/// An SMS or email code held in memory until it expires.
#[derive(Clone)]
pub struct HeldCode {
    pub id: String,
    /// The sender as shown, or a generic name.
    pub name: String,
    /// The connected inbox an email code came to.
    pub inbox: Option<String>,
    pub code: String,
    /// Milliseconds since the Unix epoch.
    pub received: i64,
    pub expires: i64,
}

impl fmt::Debug for HeldCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HeldCode")
            .field("id", &self.id)
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

/// Everything the backend holds, behind one lock that is never held across an await.
#[derive(Default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent switches and flags, not the states of one thing"
)]
pub struct State {
    pub login: Login,
    pub rows: Vec<Row>,
    /// `rows` that parse, with the row's id and sites.
    pub entries: Vec<totp::Entry>,
    pub browsers: Vec<Browser>,
    pub meta: Meta,
    pub usage: Usage,
    pub settings: Settings,
    /// False when the keychain could not be read at start, so nothing overwrites it.
    pub secrets_loaded: bool,
    pub asks: HashMap<String, Ask>,
    pub sms_codes: Vec<HeldCode>,
    pub email_codes: Vec<HeldCode>,
    /// The latest email code, replayed to browsers that connect to the event stream.
    pub latest_email: Option<EmailCode>,
    pub sms_live: bool,
    /// What the last phone health report warned of, for the connected inbox.
    pub phone_health: Option<pautofill_core::health::Warning>,
    pub email: EmailState,
    pub email_address: Option<(String, String)>,
    /// The account's connected inboxes, as last read from the receiver.
    pub inboxes: Vec<Inbox>,
    pub vault_synced: Option<i64>,
    pub signing_in: bool,
    pub bridge_port: Option<u16>,
    pub errors: Errors,
    /// True while pAutofill is locked (`lock.rs`).
    pub locked: bool,
    /// True while a password is being checked to unlock.
    pub unlocking: bool,
    /// Whether the system can confirm who is at the computer (`Config::can_confirm_owner`).
    pub can_confirm_owner: bool,
    /// When pAutofill was last used: the picker opened, Settings used or a code chosen.
    pub last_used: Option<Instant>,
}

impl State {
    /// Parses the rows again into entries. Rows that do not parse stay stored (and are passed
    /// on byte for byte) but are not offered.
    pub fn reparse(&mut self) {
        self.entries = self
            .rows
            .iter()
            .filter_map(|row| {
                let mut entry = totp::parse_uri(&row.uri).ok()?;
                entry.id.clone_from(&row.id);
                entry.sites.clone_from(&row.sites);
                Some(entry)
            })
            .collect();
    }

    /// Drops expired codes and connection requests. Returns whether anything went.
    pub fn prune(&mut self, now_ms: i64, ask_lifetime: std::time::Duration) -> bool {
        let before = self.sms_codes.len() + self.email_codes.len() + self.asks.len();
        self.sms_codes.retain(|c| c.expires > now_ms);
        self.email_codes.retain(|c| c.expires > now_ms);
        self.asks.retain(|_, a| a.created.elapsed() < ask_lifetime);
        if self
            .latest_email
            .as_ref()
            .is_some_and(|e| e.expires <= now_ms)
        {
            self.latest_email = None;
        }
        before != self.sms_codes.len() + self.email_codes.len() + self.asks.len()
    }
}

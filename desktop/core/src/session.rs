//! The two logins the extension keeps, with the JSON field names it stores them under:
//! the pVault pairing (`pair` in `storage.session`) and the 24-hour Papamo account grant
//! (`autofillAccount`).

use std::fmt;

use serde::{Deserialize, Serialize};

/// The hosted pVault API the extension pairs with after a Papamo sign-in.
pub const HOSTED_SMS_SERVER: &str = "https://na.sms.papamo.dev/free/v1";

/// A pVault pairing: the browser token, the 32-character archive key and the server.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pair {
    pub key: String,
    pub token: String,
    pub server: String,
    /// Missing for some local pVault grants.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The Papamo account subject; set for hosted pairings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    /// True when the archive key came from the account's personal recovery kit.
    #[serde(
        default,
        rename = "personalKit",
        skip_serializing_if = "Option::is_none"
    )]
    pub personal_kit: Option<bool>,
}

impl fmt::Debug for Pair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pair")
            .field("key", &"<redacted>")
            .field("token", &"<redacted>")
            .field("server", &self.server)
            .field("username", &self.username)
            .field("subject", &self.subject)
            .field("personal_kit", &self.personal_kit)
            .finish()
    }
}

impl Pair {
    /// Whether this pairing can unlock the account's authenticator vault, as the extension's
    /// sync requires: the hosted server, the personal kit, the same subject and a 32-character
    /// key.
    pub fn unlocks_vault_for(&self, account: &Account) -> bool {
        self.personal_kit == Some(true)
            && self.subject.as_deref() == Some(account.subject.as_str())
            && self.server == HOSTED_SMS_SERVER
            && crate::sms::valid_archive_key(&self.key)
    }
}

/// A Papamo account grant for pAutofill.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub token: String,
    /// Milliseconds since the Unix epoch.
    pub expires: i64,
    #[serde(default)]
    pub plus: bool,
    pub username: String,
    pub subject: String,
}

impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Account")
            .field("token", &"<redacted>")
            .field("expires", &self.expires)
            .field("plus", &self.plus)
            .field("username", &self.username)
            .field("subject", &self.subject)
            .finish()
    }
}

impl Account {
    /// Whether the grant has expired at `now_ms`.
    pub fn is_expired(&self, now_ms: i64) -> bool {
        self.expires <= now_ms
    }

    /// The checks the extension applies to a fresh grant: a 64-character lowercase hex token,
    /// a subject and username, and an expiry in the future.
    pub fn is_valid(&self, now_ms: i64) -> bool {
        self.token.len() == 64
            && self
                .token
                .bytes()
                .all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
            && !self.subject.is_empty()
            && !self.username.is_empty()
            && !self.is_expired(now_ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_matches_the_extension_and_debug_redacts() {
        let pair: Pair = serde_json::from_str(
            r#"{"personalKit":true,"key":"0123456789abcdefghijklmnopqrstuv","token":"t0k","server":"https://na.sms.papamo.dev/free/v1","subject":"42","username":"ana"}"#,
        )
        .unwrap();
        let account: Account = serde_json::from_str(&format!(
            r#"{{"token":"{}","expires":2000,"plus":true,"username":"ana","subject":"42"}}"#,
            "a".repeat(64)
        ))
        .unwrap();
        assert!(pair.unlocks_vault_for(&account));
        assert!(account.is_valid(1000));
        assert!(!account.is_valid(2000));
        let json = serde_json::to_value(&pair).unwrap();
        assert_eq!(json["personalKit"], true);
        let local: Pair =
            serde_json::from_str(r#"{"key":"k","token":"t","server":"http://127.0.0.1:1"}"#)
                .unwrap();
        assert_eq!(
            serde_json::to_string(&local).unwrap(),
            r#"{"key":"k","token":"t","server":"http://127.0.0.1:1"}"#
        );
        let shown = format!("{pair:?}{account:?}");
        assert!(!shown.contains("0123456789") && !shown.contains("t0k") && !shown.contains("aaaa"));
    }
}

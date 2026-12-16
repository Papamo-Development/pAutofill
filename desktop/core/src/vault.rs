//! The encrypted authenticator vault, ported from `extension/vault.js`.
//!
//! The vault key is HKDF-SHA256 over the archive key (UTF-8) with the account subject as salt,
//! or [`SELF_HOSTED_SALT`] for a self-hosted pVault, which keeps the vault at
//! `<server>/authenticator-vault`.
//! Each item is `base64(iv12 || AES-256-GCM(JSON {"version":1,"entries":[row]}))`. Rows carry the
//! portable `otpauth://` link from [`crate::totp::to_uri`], so their hashes agree with the
//! extension's.

use std::{collections::BTreeMap, fmt, time::Duration};

use hkdf::Hkdf;
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use zeroize::Zeroizing;

use crate::{crypto, http, js, totp};

/// HKDF `info` for the vault key.
pub const INFO: &str = "papamo/pautofill/authenticator-vault/v1";
/// The hosted vault service.
pub const DEFAULT_BASE: &str = "https://autofill.papamo.dev";
/// The salt in place of an account subject for a self-hosted pVault vault.
pub const SELF_HOSTED_SALT: &str = "psms";
/// How long the extension waits for the vault service.
pub const TIMEOUT: Duration = Duration::from_secs(12);

/// Failures syncing the vault.
#[derive(Debug, thiserror::Error)]
pub enum VaultError {
    /// 401: sign in again.
    #[error("Sign in again to sync.")]
    Unauthorized,
    /// 403: the server has no vault for this session.
    #[error("Sync is unavailable for this account on the connected server.")]
    Forbidden,
    /// 409: another device wrote first; read and merge again.
    #[error("Another device is updating the vault. Try again.")]
    Conflict,
    #[error("Reconnect with the current pVault recovery kit.")]
    StaleKit,
    #[error("Recovery kit migration is in progress. Try again after it finishes.")]
    Migrating,
    /// 413.
    #[error("The encrypted vault exceeds the sync size limit.")]
    TooLarge,
    /// 422: more items than the plan allows.
    #[error("The vault is over the plan's authenticator limit.")]
    OverLimit,
    /// The server sent a limit other than 5 or 5,000.
    #[error("Update the sync server before syncing this version.")]
    UnsupportedServer,
    /// 404 from a self-hosted pVault: it has no vault yet.
    #[error("Update your pVault server to sync authenticators.")]
    OutdatedServer,
    /// 401 from a self-hosted pVault.
    #[error("Your pVault browser token was refused. Reconnect your server.")]
    TokenRefused,
    /// The items do not open with this key, or are not valid vault items.
    #[error("Could not unlock the backup. Reconnect with the current pVault recovery kit.")]
    Locked,
    #[error("The vault service answered with HTTP {0}")]
    Status(u16),
    #[error("The vault service sent an unexpected response")]
    Malformed,
    #[error("Could not reach the vault service")]
    Http(#[from] reqwest::Error),
    #[error("The system random number generator failed")]
    Random,
}

/// The AES-256-GCM key for one account's vault.
#[derive(Clone)]
pub struct VaultKey(Zeroizing<[u8; 32]>);

impl fmt::Debug for VaultKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VaultKey(<redacted>)")
    }
}

impl VaultKey {
    /// Derives the key from the archive key and the account subject, as `vaultKey` does.
    pub fn derive(archive_key: &str, subject: &str) -> Self {
        let mut okm = Zeroizing::new([0; 32]);
        Hkdf::<Sha256>::new(Some(subject.as_bytes()), archive_key.as_bytes())
            .expand(INFO.as_bytes(), okm.as_mut())
            .expect("32 bytes is a valid HKDF-SHA256 length");
        Self(okm)
    }

    /// The raw key bytes, for comparing against other implementations.
    pub fn expose(&self) -> &[u8; 32] {
        &self.0
    }
}

/// One synced authenticator: its id, portable link and linked sites.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub uri: String,
    pub sites: Vec<String>,
}

impl fmt::Debug for Row {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Row")
            .field("id", &self.id)
            .field("uri", &"<redacted>")
            .field("sites", &self.sites)
            .finish()
    }
}

#[derive(Serialize)]
struct Payload<'a> {
    version: u8,
    entries: &'a [Row],
}

/// Seals rows with a fresh random IV.
pub fn seal(key: &VaultKey, rows: &[Row]) -> Result<String, VaultError> {
    let iv = crypto::random::<12>().map_err(|_| VaultError::Random)?;
    Ok(seal_with_iv(key, rows, &iv))
}

/// Seals rows with the given IV. Never reuse an IV with the same key outside tests.
pub fn seal_with_iv(key: &VaultKey, rows: &[Row], iv: &[u8; 12]) -> String {
    let clear = Zeroizing::new(
        serde_json::to_vec(&Payload {
            version: 1,
            entries: rows,
        })
        .expect("rows serialize"),
    );
    let mut out = iv.to_vec();
    out.extend(crypto::seal(&key.0, iv, &clear));
    js::btoa(&out)
}

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id
            .bytes()
            .all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9' | b'-'))
}

/// Opens a sealed payload and validates it as `unseal` does: version 1, unique lowercase ids,
/// string links and sites that are already normalised HTTPS origins.
pub fn unseal(key: &VaultKey, payload: &str) -> Result<Vec<Row>, VaultError> {
    let bytes = js::atob(payload).ok_or(VaultError::Locked)?;
    let (iv, sealed) = crypto::split(&bytes).ok_or(VaultError::Locked)?;
    let clear = Zeroizing::new(crypto::open(key.0.as_ref(), iv, sealed).ok_or(VaultError::Locked)?);
    let text = Zeroizing::new(js::text_decode(&clear));
    let data: Value = serde_json::from_str(&text).map_err(|_| VaultError::Locked)?;
    if data["version"].as_f64() != Some(1.0) {
        return Err(VaultError::Locked);
    }
    valid_rows(&data["entries"]).ok_or(VaultError::Locked)
}

/// Validates rows from the vault or the bridge as the extension's `validRows` does: an array of
/// rows with unique lowercase ids, a string link and sites that are already normalised HTTPS
/// origins. `None` when any row fails.
pub fn valid_rows(rows: &Value) -> Option<Vec<Row>> {
    let entries = rows.as_array()?;
    let mut ids = std::collections::HashSet::new();
    let mut out = Vec::with_capacity(entries.len());
    for row in entries {
        let id = row["id"].as_str().filter(|id| valid_id(id))?;
        if !ids.insert(id) {
            return None;
        }
        let uri = row["uri"].as_str()?;
        let sites = row["sites"]
            .as_array()?
            .iter()
            .map(|site| {
                site.as_str()
                    .filter(|s| totp::origin(s).is_ok_and(|o| o == *s))
                    .map(str::to_owned)
            })
            .collect::<Option<Vec<_>>>()?;
        out.push(Row {
            id: id.to_owned(),
            uri: uri.to_owned(),
            sites,
        });
    }
    Some(out)
}

/// Seals one row as one vault item.
pub fn seal_item(key: &VaultKey, row: &Row) -> Result<String, VaultError> {
    seal(key, std::slice::from_ref(row))
}

/// Opens one vault item, which must hold exactly one row.
pub fn open_item(key: &VaultKey, item: &str) -> Result<Row, VaultError> {
    let mut rows = unseal(key, item)?;
    if rows.len() != 1 {
        return Err(VaultError::Locked);
    }
    Ok(rows.remove(0))
}

/// SHA-256 hex of `JSON.stringify([uri, sites])`.
pub fn entry_hash(uri: &str, sites: &[String]) -> String {
    let json = serde_json::to_string(&(uri, sites)).expect("strings serialize");
    js::hex(&Sha256::digest(json.as_bytes()))
}

/// The hash of every row by id; a later row with the same id wins.
pub fn hashes(rows: &[Row]) -> BTreeMap<String, String> {
    rows.iter()
        .map(|row| (row.id.clone(), entry_hash(&row.uri, &row.sites)))
        .collect()
}

/// Three-way merge of local and remote rows against the hashes of the last synced state,
/// identical to the extension's: independent edits and additions are kept, deletions
/// propagate, and when both sides changed one entry differently the local version is kept as
/// well under a deterministic fork id, so a retried upload does not duplicate it.
pub fn merge(base: &BTreeMap<String, String>, local: &[Row], remote: &[Row]) -> Vec<Row> {
    let ours = hashes(local);
    let theirs = hashes(remote);
    let mut result: IndexMap<String, Row> = IndexMap::new();
    for row in remote {
        result.insert(row.id.clone(), row.clone());
    }
    for row in local {
        let id = &row.id;
        let mine = ours.get(id);
        if mine == base.get(id) || mine == theirs.get(id) {
            continue;
        }
        if let Some(other) = theirs.get(id)
            && Some(other) != base.get(id)
        {
            let hex = entry_hash(
                id,
                std::slice::from_ref(mine.expect("local ids are hashed")),
            );
            let fork = format!(
                "{}-{}-{}-{}-{}",
                &hex[..8],
                &hex[8..12],
                &hex[12..16],
                &hex[16..20],
                &hex[20..32]
            );
            result.insert(
                fork.clone(),
                Row {
                    id: fork,
                    ..row.clone()
                },
            );
        } else {
            result.insert(id.clone(), row.clone());
        }
    }
    for (id, hash) in base {
        if !ours.contains_key(id) && theirs.get(id) == Some(hash) {
            result.shift_remove(id);
        }
    }
    result.into_values().collect()
}

/// What `GET /v1/authenticator-vault?format=2` returns.
#[derive(Clone, PartialEq, Eq, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    pub revision: u64,
    /// One sealed item per row (the current format).
    #[serde(default)]
    pub items: Option<Vec<String>>,
    /// The whole vault in one sealed payload (the earlier format).
    #[serde(default)]
    pub ciphertext: Option<String>,
    /// 5 or 5,000.
    pub limit: usize,
}

impl fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Snapshot")
            .field("revision", &self.revision)
            .field("items", &self.items.as_ref().map(Vec::len))
            .field("limit", &self.limit)
            .finish_non_exhaustive()
    }
}

/// The rows of a snapshot, opened as `synchronize` does.
pub fn remote_rows(key: &VaultKey, snapshot: &Snapshot) -> Result<Vec<Row>, VaultError> {
    if snapshot.revision == 0 && snapshot.ciphertext.as_deref().is_none_or(str::is_empty) {
        return Ok(Vec::new());
    }
    if let Some(items) = &snapshot.items {
        let rows = items
            .iter()
            .map(|item| open_item(key, item))
            .collect::<Result<Vec<_>, _>>()?;
        let unique: std::collections::HashSet<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        if unique.len() != rows.len() {
            return Err(VaultError::Locked);
        }
        return Ok(rows);
    }
    unseal(key, snapshot.ciphertext.as_deref().unwrap_or("null"))
}

fn status_error(status: u16) -> VaultError {
    match status {
        401 => VaultError::Unauthorized,
        403 => VaultError::Forbidden,
        409 => VaultError::Conflict,
        412 => VaultError::StaleKit,
        423 => VaultError::Migrating,
        413 => VaultError::TooLarge,
        422 => VaultError::OverLimit,
        other => VaultError::Status(other),
    }
}

fn endpoint(base: &str) -> String {
    http::join(base, "/v1/authenticator-vault?format=2")
}

/// A self-hosted pVault vault's address, from the server's API address.
pub fn self_hosted_endpoint(server: &str) -> String {
    format!(
        "{}/authenticator-vault?format=2",
        server.trim_end_matches('/')
    )
}

/// What a self-hosted vault over its server's limit says, as the extension does.
pub fn self_hosted_limit_message(limit: usize) -> String {
    let digits = limit.to_string();
    let mut grouped = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(c);
    }
    format!("Your pSMS server holds up to {grouped} authenticators. Remove one before adding more.")
}

/// A self-hosted pVault answers 404 before it has a vault, and 401 to a refused browser token.
fn self_hosted_error(error: VaultError) -> VaultError {
    match error {
        VaultError::Status(404) => VaultError::OutdatedServer,
        VaultError::Unauthorized => VaultError::TokenRefused,
        other => other,
    }
}

/// Reads Papamo's vault.
pub async fn get(
    client: &reqwest::Client,
    base: &str,
    token: &str,
) -> Result<Snapshot, VaultError> {
    let snapshot = get_at(client, &endpoint(base), token).await?;
    if snapshot.limit != 5 && snapshot.limit != 5000 {
        return Err(VaultError::UnsupportedServer);
    }
    Ok(snapshot)
}

/// Reads a self-hosted pVault server's vault, which sets its own limit.
pub async fn get_self_hosted(
    client: &reqwest::Client,
    server: &str,
    token: &str,
) -> Result<Snapshot, VaultError> {
    let snapshot = get_at(client, &self_hosted_endpoint(server), token)
        .await
        .map_err(self_hosted_error)?;
    if snapshot.limit == 0 {
        return Err(VaultError::UnsupportedServer);
    }
    Ok(snapshot)
}

async fn get_at(client: &reqwest::Client, url: &str, token: &str) -> Result<Snapshot, VaultError> {
    let response = client
        .get(url)
        .bearer_auth(token)
        .timeout(TIMEOUT)
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(status_error(response.status().as_u16()));
    }
    serde_json::from_slice(&response.bytes().await?).map_err(|_| VaultError::UnsupportedServer)
}

/// Replaces Papamo's vault at `revision` with `items` (from [`seal_item`]).
pub async fn put(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    revision: u64,
    items: &[String],
) -> Result<(), VaultError> {
    put_at(client, &endpoint(base), token, revision, items, None).await
}

/// Writes with proof of the currently unlocked shared recovery key.
pub async fn put_shared(
    client: &reqwest::Client,
    base: &str,
    token: &str,
    revision: u64,
    items: &[String],
    device_key: &str,
) -> Result<(), VaultError> {
    if device_key.len() != 64 {
        return put(client, base, token, revision, items).await;
    }
    let mut hash = Sha256::new();
    hash.update(b"pVault/authenticator-writer/v2:");
    hash.update(device_key.as_bytes());
    let writer = Zeroizing::new(js::hex(&hash.finalize()));
    put_at(
        client,
        &endpoint(base),
        token,
        revision,
        items,
        Some(writer.as_str()),
    )
    .await
}

/// Replaces a self-hosted pVault server's vault at `revision`.
pub async fn put_self_hosted(
    client: &reqwest::Client,
    server: &str,
    token: &str,
    revision: u64,
    items: &[String],
) -> Result<(), VaultError> {
    put_at(
        client,
        &self_hosted_endpoint(server),
        token,
        revision,
        items,
        None,
    )
    .await
    .map_err(self_hosted_error)
}

async fn put_at(
    client: &reqwest::Client,
    url: &str,
    token: &str,
    revision: u64,
    items: &[String],
    writer: Option<&str>,
) -> Result<(), VaultError> {
    let mut request = client.put(url);
    if let Some(writer) = writer {
        request = request.header("x-pvault-writer", writer);
    }
    let response = request
        .bearer_auth(token)
        .timeout(TIMEOUT)
        .json(&serde_json::json!({ "revision": revision, "items": items }))
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(status_error(response.status().as_u16()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn self_hosted_address_and_limit() {
        assert_eq!(
            self_hosted_endpoint("https://sms.example.com/v1/"),
            "https://sms.example.com/v1/authenticator-vault?format=2"
        );
        assert_eq!(
            self_hosted_limit_message(50_000),
            "Your pSMS server holds up to 50,000 authenticators. Remove one before adding more."
        );
        assert!(self_hosted_limit_message(7).contains(" 7 "));
    }

    fn row(n: u8, uri: &str, sites: &[&str]) -> Row {
        Row {
            id: format!("00000000-0000-4000-8000-{n:012}"),
            uri: uri.into(),
            sites: sites.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn items_round_trip() {
        let key = VaultKey::derive("0123456789abcdefghijklmnopqrstuv", "user-123");
        let a = row(1, "otpauth://totp/a?secret=AA", &["https://example.com"]);
        let item = seal_item(&key, &a).unwrap();
        assert_eq!(open_item(&key, &item).unwrap(), a);
        let other = VaultKey::derive("0123456789abcdefghijklmnopqrstuv", "user-124");
        assert!(matches!(open_item(&other, &item), Err(VaultError::Locked)));
        assert!(!format!("{a:?}{key:?}").contains("secret"));
    }

    #[test]
    fn hash_is_json_of_uri_and_sites() {
        // sha256 of ["u",[]]
        assert_eq!(
            entry_hash("u", &[]),
            js::hex(&Sha256::digest(br#"["u",[]]"#))
        );
    }
}

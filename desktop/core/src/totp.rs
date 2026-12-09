//! Time-based one-time passwords (RFC 6238), ported from `extension/totp.js`.
//!
//! Parsing, validation and error messages match the extension, and [`to_uri`] produces the same
//! link as `portableTotpUri`, so entry hashes agree between the app and the extension.

use std::fmt;

use hmac::{Hmac, KeyInit, Mac};
use url::{Url, form_urlencoded};
use zeroize::Zeroizing;

use crate::js;

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// Messages shown for invalid input, identical to the extension's.
pub mod message {
    pub const NOT_TOTP: &str = "Use a time-based authenticator QR.";
    pub const MISSING_LABEL: &str = "The authenticator link is missing its account label.";
    pub const NEEDS_KEY: &str = "The link needs a Base32 setup key.";
    pub const DIGITS: &str = "Choose 6, 7, or 8 digits.";
    pub const PERIOD: &str = "The code period must be 1 to 3600 seconds.";
    pub const ALGORITHM: &str = "Use SHA1, SHA256 or SHA512.";
    pub const BARE_KEY: &str = "Enter a Base32 setup key using letters A–Z and digits 2–7.";
    pub const SITE_INVALID: &str = "Enter a valid linked site, such as example.com.";
    pub const SITE_HTTPS: &str = "Enter an HTTPS site address.";
    /// The window links "upgrade your plan" in this message to the plans on papamo.dev.
    pub const FREE_LIMIT: &str =
        "Free includes 5 authenticators. Remove one, or upgrade your plan.";
    pub const PLUS_LIMIT: &str =
        "Your plan includes 5,000 authenticators. Remove one before adding more.";
}

/// Why input was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TotpError {
    /// The extension's `AuthenticatorInputError`, with its message.
    #[error("{0}")]
    Input(&'static str),
    /// Where the extension throws a plain `TypeError` or `URIError` (not a URL, bad escapes).
    #[error("The authenticator link could not be read.")]
    Malformed,
}

/// The HMAC hash an entry uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Algorithm {
    Sha1,
    Sha256,
    Sha512,
}

impl Algorithm {
    /// The name used in `otpauth://` links.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sha1 => "SHA1",
            Self::Sha256 => "SHA256",
            Self::Sha512 => "SHA512",
        }
    }
}

/// One authenticator entry. The secret is wiped from memory when dropped.
#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    /// 6, 7 or 8.
    pub digits: u8,
    /// 1 to 3600 seconds.
    pub period: u32,
    pub algorithm: Algorithm,
    pub secret: Zeroizing<Vec<u8>>,
    /// Linked site origins, such as `https://example.com`.
    pub sites: Vec<String>,
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("digits", &self.digits)
            .field("period", &self.period)
            .field("algorithm", &self.algorithm)
            .field("secret", &"<redacted>")
            .field("sites", &self.sites)
            .finish()
    }
}

/// A generated code and when it stops being valid.
#[derive(Clone, PartialEq, Eq)]
pub struct Code {
    pub code: String,
    /// Milliseconds since the Unix epoch.
    pub expires_ms: i64,
}

impl fmt::Debug for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Code")
            .field("code", &"<redacted>")
            .field("expires_ms", &self.expires_ms)
            .finish()
    }
}

fn is_base32(s: &str) -> bool {
    s.bytes().all(|b| BASE32.contains(&b))
}

/// Parses an `otpauth://totp/...` link, like `authenticator.parse` in the extension. The entry
/// gets a fresh random id and no linked sites.
pub fn parse_uri(data: &str) -> Result<Entry, TotpError> {
    let u = Url::parse(data).map_err(|_| TotpError::Malformed)?;
    if u.scheme() != "otpauth"
        || u.host_str() != Some("totp")
        || u.port().is_some()
        || !u.username().is_empty()
        || u.password().is_some_and(|p| !p.is_empty())
    {
        return Err(TotpError::Input(message::NOT_TOTP));
    }
    let name =
        js::decode_uri_component(u.path().get(1..).unwrap_or("")).ok_or(TotpError::Malformed)?;
    let name = js::trim(&name).to_owned();
    let get = |key: &str| {
        u.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    let secret = get("secret").unwrap_or_default().to_uppercase();
    let secret = secret.trim_end_matches('=');
    let digits = get("digits").map_or(6.0, |v| js::number(&v));
    let period = get("period").map_or(30.0, |v| js::number(&v));
    let algorithm = match get("algorithm")
        .unwrap_or_else(|| "SHA1".into())
        .to_uppercase()
        .as_str()
    {
        "SHA1" => Some(Algorithm::Sha1),
        "SHA256" => Some(Algorithm::Sha256),
        "SHA512" => Some(Algorithm::Sha512),
        _ => None,
    };
    if name.is_empty() {
        return Err(TotpError::Input(message::MISSING_LABEL));
    }
    if !(2..=1024).contains(&secret.len()) || !is_base32(secret) {
        return Err(TotpError::Input(message::NEEDS_KEY));
    }
    let digits = match digits {
        6.0 => 6,
        7.0 => 7,
        8.0 => 8,
        _ => return Err(TotpError::Input(message::DIGITS)),
    };
    if !js::is_safe_integer(period) || !(1.0..=3600.0).contains(&period) {
        return Err(TotpError::Input(message::PERIOD));
    }
    let algorithm = algorithm.ok_or(TotpError::Input(message::ALGORITHM))?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let period = period as u32;
    Ok(Entry {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        digits,
        period,
        algorithm,
        secret: decode_base32(secret),
        sites: Vec::new(),
    })
}

/// Decodes Base32 already checked by [`is_base32`], dropping leftover bits as the extension does.
fn decode_base32(secret: &str) -> Zeroizing<Vec<u8>> {
    let mut out = Zeroizing::new(Vec::with_capacity(secret.len() * 5 / 8));
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for b in secret.bytes() {
        let value = BASE32.iter().position(|&c| c == b).unwrap_or(0);
        #[allow(clippy::cast_possible_truncation)]
        let value = value as u32;
        buffer = ((buffer << 5) | value) & 0xfff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            #[allow(clippy::cast_possible_truncation)]
            out.push((buffer >> bits) as u8);
        }
    }
    out
}

fn encode_base32(bytes: &[u8]) -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(bytes.len().div_ceil(5) * 8));
    let mut buffer: u32 = 0;
    let mut bits = 0;
    for &byte in bytes {
        buffer = ((buffer << 8) | u32::from(byte)) & 0xffff;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(BASE32[((buffer >> bits) & 31) as usize]));
        }
    }
    if bits > 0 {
        out.push(char::from(BASE32[((buffer << (5 - bits)) & 31) as usize]));
    }
    out
}

/// Parses what a person pasted: an `otpauth://` link, or a bare Base32 key named `title`.
/// Mirrors `authenticator.parseInput`.
pub fn parse_input(value: &str, title: &str) -> Result<Entry, TotpError> {
    let input = js::trim(value);
    if input
        .get(..10)
        .is_some_and(|head| head.eq_ignore_ascii_case("otpauth://"))
    {
        return parse_uri(input);
    }
    let key: String = input
        .chars()
        .filter(|c| !js::is_space(*c))
        .collect::<String>()
        .to_uppercase();
    let bare = key.trim_end_matches('=');
    if !(2..=1024).contains(&bare.len()) || !is_base32(bare) {
        return Err(TotpError::Input(message::BARE_KEY));
    }
    parse_uri(&format!(
        "otpauth://totp/{}?secret={}",
        js::encode_uri_component(title),
        js::encode_uri_component(&key)
    ))
}

/// The portable link for an entry, byte for byte what the extension's `portableTotpUri` makes.
pub fn to_uri(entry: &Entry) -> String {
    let secret = encode_base32(&entry.secret);
    let query = form_urlencoded::Serializer::new(String::new())
        .append_pair("secret", &secret)
        .append_pair("algorithm", entry.algorithm.as_str())
        .append_pair("digits", &entry.digits.to_string())
        .append_pair("period", &entry.period.to_string())
        .finish();
    format!(
        "otpauth://totp/{}?{query}",
        js::encode_uri_component(&entry.name)
    )
}

fn mac(algorithm: Algorithm, key: &[u8], message: &[u8]) -> Vec<u8> {
    fn run<M: Mac + KeyInit>(key: &[u8], message: &[u8]) -> Vec<u8> {
        let mut mac = <M as KeyInit>::new_from_slice(key).expect("HMAC takes keys of any length");
        mac.update(message);
        mac.finalize().into_bytes().to_vec()
    }
    match algorithm {
        Algorithm::Sha1 => run::<Hmac<sha1::Sha1>>(key, message),
        Algorithm::Sha256 => run::<Hmac<sha2::Sha256>>(key, message),
        Algorithm::Sha512 => run::<Hmac<sha2::Sha512>>(key, message),
    }
}

/// The code at `unix_ms`, computed as `authenticator.generate` does.
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss
)]
pub fn generate(entry: &Entry, unix_ms: i64) -> Code {
    let step = f64::from(entry.period) * 1000.0;
    let counter = (unix_ms as f64 / step).floor();
    // `setBigUint64(BigInt(counter))` wraps negative counters modulo 2^64.
    let message = (counter as i64 as u64).to_be_bytes();
    let mac = mac(entry.algorithm, &entry.secret, &message);
    let offset = usize::from(mac[mac.len() - 1] & 15);
    let word = u32::from_be_bytes([
        mac[offset],
        mac[offset + 1],
        mac[offset + 2],
        mac[offset + 3],
    ]);
    let value = (word & 0x7fff_ffff) % 10u32.pow(u32::from(entry.digits));
    Code {
        code: format!("{value:0width$}", width = usize::from(entry.digits)),
        expires_ms: ((counter + 1.0) * step) as i64,
    }
}

/// Normalises a linked site to its HTTPS origin, as `authenticator.origin` does.
pub fn origin(input: &str) -> Result<String, TotpError> {
    let trimmed = js::trim(input);
    let candidate = if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        format!("https://{trimmed}")
    };
    let url = Url::parse(&candidate).map_err(|_| TotpError::Input(message::SITE_INVALID))?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some_and(|p| !p.is_empty())
        || url.path() != "/"
        || url.query().is_some_and(|q| !q.is_empty())
        || url.fragment().is_some_and(|f| !f.is_empty())
    {
        return Err(TotpError::Input(message::SITE_HTTPS));
    }
    Ok(url.origin().ascii_serialization())
}

/// How many entries an account may keep: 5 on Free, 5,000 on Papamo Plus.
pub fn item_limit(plus: bool) -> usize {
    if plus { 5000 } else { 5 }
}

/// The message shown when an account is at its limit.
pub fn limit_message(limit: usize) -> &'static str {
    if limit == 5 {
        message::FREE_LIMIT
    } else {
        message::PLUS_LIMIT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(seed: &[u8], algorithm: Algorithm, digits: u8) -> Entry {
        Entry {
            id: String::new(),
            name: "t".into(),
            digits,
            period: 30,
            algorithm,
            secret: Zeroizing::new(seed.to_vec()),
            sites: Vec::new(),
        }
    }

    #[test]
    fn rfc_6238_appendix_b() {
        let sha1 = entry(b"12345678901234567890", Algorithm::Sha1, 8);
        let sha256 = entry(b"12345678901234567890123456789012", Algorithm::Sha256, 8);
        let sha512 = entry(
            b"1234567890123456789012345678901234567890123456789012345678901234",
            Algorithm::Sha512,
            8,
        );
        for (seconds, a, b, c) in [
            (59, "94287082", "46119246", "90693936"),
            (1_111_111_109, "07081804", "68084774", "25091201"),
            (1_111_111_111, "14050471", "67062674", "99943326"),
            (1_234_567_890, "89005924", "91819424", "93441116"),
            (2_000_000_000, "69279037", "90698825", "38618901"),
            (20_000_000_000, "65353130", "77737706", "47863826"),
        ] {
            let ms = seconds * 1000;
            assert_eq!(generate(&sha1, ms).code, a, "{seconds}");
            assert_eq!(generate(&sha256, ms).code, b, "{seconds}");
            assert_eq!(generate(&sha512, ms).code, c, "{seconds}");
        }
    }

    #[test]
    fn six_digit_codes_and_expiry() {
        let e = entry(b"12345678901234567890", Algorithm::Sha1, 6);
        assert_eq!(generate(&e, 59_000).code, "287082");
        assert_eq!(generate(&e, 59_000).expires_ms, 60_000);
        assert_eq!(generate(&e, 1_111_111_109_000).code, "081804");
        assert_eq!(generate(&e, 1_234_567_890_000).code, "005924");
    }

    #[test]
    fn bare_keys_and_links() {
        let e = parse_input("GEZD GNBV GY3T QOJQ GEZD GNBV GY3T QOJQ", "Work").unwrap();
        assert_eq!(e.name, "Work");
        assert_eq!(&e.secret[..], b"12345678901234567890");
        assert_eq!(
            to_uri(&e),
            "otpauth://totp/Work?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&algorithm=SHA1&digits=6&period=30"
        );
        assert_eq!(e.id.len(), 36);
        assert!(format!("{e:?}").contains("secret: \"<redacted>\""));
        assert_eq!(
            parse_input("1", "x").unwrap_err(),
            TotpError::Input(message::BARE_KEY)
        );
    }

    #[test]
    fn limits() {
        assert_eq!(item_limit(false), 5);
        assert_eq!(item_limit(true), 5000);
        assert_eq!(limit_message(5), message::FREE_LIMIT);
        assert_eq!(limit_message(5000), message::PLUS_LIMIT);
    }
}

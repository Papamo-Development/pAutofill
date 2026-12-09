//! Finding the one-time code in a text message, ported from `extension/match.js`.
//!
//! The JavaScript regular expressions work on UTF-16 code units with ASCII-only `\b`, `\w` and
//! case folding, and use look-behind. This port reproduces that: it scans UTF-16 code units,
//! checks the look-around by hand, and runs the remaining expressions on an ASCII projection of
//! the text where every non-ASCII code unit becomes a byte that is neither a word character nor
//! whitespace, which is exactly how the JavaScript expressions treat it.

use std::{collections::BTreeSet, fmt, sync::LazyLock};

use regex::bytes::Regex;

use crate::{js, sms::Message};

/// Codes older than this are not offered (five minutes).
pub const DEFAULT_MAX_AGE_MS: f64 = 300_000.0;

static OTP_WORDS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i-u)\b(?:code|otp|passcode|pass code|pin|verification|verify|one[- ]?time|password|2fa|mfa|login|log in|sign[- ]?in|authenticat\w*|security|confirm\w*)\b",
    )
    .expect("valid pattern")
});

static AFTER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i-u)^\W{0,3}(?:is|as)?\s*(?:your|the)?\s*[\w-]*\s*(?:verification |security |login |one-time )?(?:code|otp|pin|passcode|password)\b",
    )
    .expect("valid pattern")
});

/// Characters that may not come right before a code: digits and signs of amounts, dates,
/// times, phone numbers and references.
fn blocks_before(unit: u16) -> bool {
    matches!(
        unit,
        0x30..=0x39 // 0-9
            | 0x2e | 0x2c | 0x3a | 0x2f // . , : /
            | 0x24 | 0x23 | 0x2b // $ # +
            | 0x20ac | 0xa3 | 0xa5 | 0x20b1 | 0x20b9 // € £ ¥ ₱ ₹
    )
}

fn is_digit(units: &[u16], i: usize) -> bool {
    units.get(i).is_some_and(|u| (0x30..=0x39).contains(u))
}

/// The negative look-ahead `(?![\d%]|[.,:/]\d)` at `end`.
fn ends_cleanly(units: &[u16], end: usize) -> bool {
    match units.get(end) {
        Some(&u) if (0x30..=0x39).contains(&u) || u == 0x25 => false,
        Some(0x2e | 0x2c | 0x3a | 0x2f) => !is_digit(units, end + 1),
        _ => true,
    }
}

fn digit_run(units: &[u16], start: usize, len: usize) -> bool {
    (start..start + len).all(|i| is_digit(units, i))
}

/// `(\d{3,4}[ -]\d{3,4}|\d{4,8})` with backtracking order, then the look-ahead. Returns the
/// match length.
fn match_at(units: &[u16], i: usize) -> Option<usize> {
    for first in [4, 3] {
        if digit_run(units, i, first) && matches!(units.get(i + first), Some(0x20 | 0x2d)) {
            for second in [4, 3] {
                let end = i + first + 1 + second;
                if digit_run(units, i + first + 1, second) && ends_cleanly(units, end) {
                    return Some(end - i);
                }
            }
        }
    }
    (4..=8)
        .rev()
        .find(|&n| digit_run(units, i, n) && ends_cleanly(units, i + n))
}

/// Every match of the extension's `CODE_RUN` as `(index, length)` in UTF-16 code units.
fn code_runs(units: &[u16]) -> Vec<(usize, usize)> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < units.len() {
        if (i == 0 || !blocks_before(units[i - 1]))
            && let Some(len) = match_at(units, i)
        {
            found.push((i, len));
            i += len;
        } else {
            i += 1;
        }
    }
    found
}

/// One byte per UTF-16 code unit: ASCII stays, everything else becomes `0x01`.
fn ascii_projection(units: &[u16]) -> Vec<u8> {
    units
        .iter()
        .map(|&u| u8::try_from(u).ok().filter(u8::is_ascii).unwrap_or(1))
        .collect()
}

/// The single code in a message that mentions a code, without a site tag (`unboundCode`).
/// Returns `None` when there is no code or more than one candidate.
pub fn unbound_code(body: &str) -> Option<String> {
    // body.replace(/\s+/g, " ")
    let mut text = String::with_capacity(body.len());
    let mut in_space = false;
    for c in body.chars() {
        if js::is_space(c) {
            if !in_space {
                text.push(' ');
            }
            in_space = true;
        } else {
            text.push(c);
            in_space = false;
        }
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let ascii = ascii_projection(&units);
    if !OTP_WORDS.is_match(&ascii) {
        return None;
    }
    let found: Vec<(String, usize, usize)> = code_runs(&units)
        .into_iter()
        .filter_map(|(index, length)| {
            let digits: String = ascii[index..index + length]
                .iter()
                .filter(|b| b.is_ascii_digit())
                .map(|&b| char::from(b))
                .collect();
            (4..=8)
                .contains(&digits.len())
                .then_some((digits, index, length))
        })
        .collect();
    if found.is_empty() {
        return None;
    }
    // Prefer a number right after an OTP word ("code is 123456") or right before one
    // ("123456 is your code").
    let near: Vec<&(String, usize, usize)> = found
        .iter()
        .filter(|(_, index, length)| {
            let before = &ascii[index.saturating_sub(24)..*index];
            let start = index + length;
            let after = &ascii[start..(start + 32).min(ascii.len())];
            OTP_WORDS.is_match(before) || AFTER.is_match(after)
        })
        .collect();
    let pick: BTreeSet<&str> = if near.is_empty() {
        found.iter().map(|f| f.0.as_str()).collect()
    } else {
        near.iter().map(|f| f.0.as_str()).collect()
    };
    if pick.len() == 1 {
        pick.into_iter().next().map(str::to_owned)
    } else {
        None
    }
}

/// A code offered to the person.
#[derive(Clone, PartialEq)]
pub struct Suggestion {
    /// The sender as shown, or `Messages` when the sender is missing or unusual.
    pub sender: String,
    pub code: String,
    /// Milliseconds since the Unix epoch. Fractional when the archive time was.
    pub expires_ms: f64,
    /// True for a site-tagged (`@host #code`) message.
    pub verified: bool,
}

impl fmt::Debug for Suggestion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Suggestion")
            .field("code", &"<redacted>")
            .field("expires_ms", &self.expires_ms)
            .field("verified", &self.verified)
            .finish_non_exhaustive()
    }
}

/// Parses a final line of the form `@host #123456`.
fn tag(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix('@')?;
    let (host, code) = rest.split_once(" #")?;
    let valid_host = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let valid_code = (4..=8).contains(&code.len()) && code.bytes().all(|b| b.is_ascii_digit());
    (valid_host && valid_code).then_some((host, code))
}

fn display_sender(sender: Option<&str>) -> String {
    match sender {
        Some(s)
            if (1..=32).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b" +()._-".contains(&b)) =>
        {
            s.to_owned()
        }
        _ => "Messages".to_owned(),
    }
}

/// The code a message offers on `hostname` (`extractSuggestion`).
///
/// `received` is the archive time in seconds and `now_ms` the current time in milliseconds. A
/// site-tagged message is offered only on its own host, even when `unbound` is true; untagged
/// codes are offered only when `unbound` is true. Pass [`DEFAULT_MAX_AGE_MS`] for `max_age_ms`
/// to match the extension.
pub fn extract_suggestion(
    message: &Message,
    hostname: &str,
    received: f64,
    now_ms: f64,
    unbound: bool,
    max_age_ms: f64,
) -> Option<Suggestion> {
    if !received.is_finite()
        || received * 1000.0 > now_ms
        || now_ms - received * 1000.0 >= max_age_ms
    {
        return None;
    }
    let sender = display_sender(message.sender.as_deref());
    let expires_ms = (received + 300.0) * 1000.0;
    let last = js::trim_end(&message.body)
        .rsplit('\n')
        .next()
        .unwrap_or("");
    if let Some((host, code)) = tag(last) {
        // A tagged SMS names its site. Never offer it anywhere else, even in unbound mode.
        if host.to_lowercase() != hostname.to_lowercase() {
            return None;
        }
        return Some(Suggestion {
            sender,
            code: code.to_owned(),
            expires_ms,
            verified: true,
        });
    }
    if !unbound {
        return None;
    }
    unbound_code(&message.body).map(|code| Suggestion {
        sender,
        code,
        expires_ms,
        verified: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(sender: &str, body: &str) -> Message {
        Message {
            sender: Some(sender.into()),
            body: body.into(),
        }
    }

    #[test]
    fn finds_codes_and_skips_amounts_times_and_numbers() {
        for (text, want) in [
            (
                "Your GCash verification code is 482913. Do not share it.",
                Some("482913"),
            ),
            ("123456 is your Google verification code", Some("123456")),
            ("Use code 492-118 to sign in", Some("492118")),
            ("Your OTP: 7781", Some("7781")),
            ("Your code expires at 10:45. Code: 30219", Some("30219")),
            ("Your login code is 1234 5678", Some("12345678")),
            ("🔐 Your code: 246810", Some("246810")),
            ("Your balance is $1500 as of today", None),
            ("Call me at +639605659389 later", None),
            ("Meet at 1800 hours", None),
            ("Your verification amount is 1,500.00", None),
            ("Your code is 123456. Ref 654321", None),
            // The extension's word list is English only, unlike pVault for desktop.
            ("您的验证码是 552031", None),
            // ASCII-only case folding: the long s is not an "s".
            ("Kode ſign in 123456", None),
        ] {
            assert_eq!(unbound_code(text).as_deref(), want, "{text}");
        }
    }

    #[test]
    fn tagged_codes_go_only_to_their_site() {
        let now = 1_700_000_000_000.0;
        let m = message("Bank", "Sign in\n@example.com #602913");
        let hit =
            extract_suggestion(&m, "Example.com", 1_700_000_000.0, now, false, 300_000.0).unwrap();
        assert_eq!(hit.code, "602913");
        assert!(hit.verified);
        assert!(
            extract_suggestion(&m, "other.com", 1_700_000_000.0, now, true, 300_000.0).is_none()
        );
        let m = message("Bank", "@example.com #123456789");
        assert!(
            extract_suggestion(&m, "example.com", 1_700_000_000.0, now, false, 300_000.0).is_none()
        );
        assert!(!format!("{hit:?}").contains("602913"));
    }
}

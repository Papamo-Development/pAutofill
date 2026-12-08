//! Small helpers that reproduce JavaScript built-ins exactly, so the ports in this crate behave
//! like the extension's code on every input.

use base64::{
    Engine as _, alphabet,
    engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig, general_purpose::STANDARD},
};

/// `WhiteSpace` and `LineTerminator` from ECMAScript: what `String.prototype.trim` removes and
/// what `\s` matches.
pub(crate) fn is_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{d}'
            | ' '
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
            | '\u{feff}'
    )
}

/// `String.prototype.trim`.
pub(crate) fn trim(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `String.prototype.trimEnd`.
pub(crate) fn trim_end(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// `Number(string)`: the `StringToNumber` conversion.
pub(crate) fn number(s: &str) -> f64 {
    let t = trim(s);
    if t.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        let Some(head) = t.get(..2) else { break };
        if head.eq_ignore_ascii_case(prefix) {
            let rest = &t[2..];
            if rest.is_empty() || !rest.chars().all(|c| c.is_digit(radix)) {
                return f64::NAN;
            }
            return rest.chars().fold(0.0, |value, c| {
                value * f64::from(radix) + f64::from(c.to_digit(radix).unwrap_or(0))
            });
        }
    }
    let (sign, body) = match t.as_bytes()[0] {
        b'+' => (1.0, &t[1..]),
        b'-' => (-1.0, &t[1..]),
        _ => (1.0, t),
    };
    if body == "Infinity" {
        return sign * f64::INFINITY;
    }
    if !is_decimal_literal(body) {
        return f64::NAN;
    }
    body.parse::<f64>().map_or(f64::NAN, |v| sign * v)
}

/// `StrUnsignedDecimalLiteral` without `Infinity`: digits, an optional fraction and exponent.
fn is_decimal_literal(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = 0;
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i - start
    };
    let mut mantissa = digits(&mut i);
    if i < b.len() && b[i] == b'.' {
        i += 1;
        mantissa += digits(&mut i);
    }
    if mantissa == 0 {
        return false;
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if digits(&mut i) == 0 {
            return false;
        }
    }
    i == b.len()
}

/// `Number.isSafeInteger` applied to a number.
pub(crate) fn is_safe_integer(v: f64) -> bool {
    #[allow(clippy::float_cmp)]
    let integral = v.trunc() == v;
    v.is_finite() && integral && v.abs() <= 9_007_199_254_740_991.0
}

/// `decodeURIComponent`; `None` where JavaScript throws `URIError`.
pub(crate) fn decode_uri_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `encodeURIComponent`.
pub(crate) fn encode_uri_component(s: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

const FORGIVING: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_allow_trailing_bits(true)
        .with_decode_padding_mode(DecodePaddingMode::RequireNone),
);

/// `atob`, following the forgiving-base64 decode algorithm.
pub(crate) fn atob(s: &str) -> Option<Vec<u8>> {
    let mut data: String = s
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\u{c}' | '\r' | ' '))
        .collect();
    if data.len().is_multiple_of(4) {
        for _ in 0..2 {
            if data.ends_with('=') {
                data.pop();
            }
        }
    }
    if data.len() % 4 == 1 {
        return None;
    }
    FORGIVING.decode(data).ok()
}

/// `btoa` over bytes.
pub(crate) fn btoa(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}

/// `new TextDecoder().decode(bytes)`: lossy UTF-8 with a leading byte-order mark removed.
pub(crate) fn text_decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// Lowercase hexadecimal.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::float_cmp)]
    fn numbers_convert_like_javascript() {
        for (input, want) in [
            ("", 0.0),
            ("  ", 0.0),
            (" 7 ", 7.0),
            ("0x8", 8.0),
            ("0X1f", 31.0),
            ("0b11110", 30.0),
            ("0o17", 15.0),
            ("8.0", 8.0),
            ("6e0", 6.0),
            (".5e2", 50.0),
            ("5.", 5.0),
            ("+30", 30.0),
            ("-30", -30.0),
            ("1e3", 1000.0),
        ] {
            assert_eq!(number(input), want, "{input:?}");
        }
        assert_eq!(number("Infinity"), f64::INFINITY);
        assert_eq!(number("-Infinity"), f64::NEG_INFINITY);
        for input in [
            "abc", ".", "e5", "1e", "0x", "-0x8", "inf", "nan", "1_000", "1 2", "infinity",
        ] {
            assert!(number(input).is_nan(), "{input:?}");
        }
    }

    #[test]
    fn uri_components_round_trip() {
        assert_eq!(
            encode_uri_component("a b/é?'!()*~"),
            "a%20b%2F%C3%A9%3F'!()*~"
        );
        assert_eq!(
            decode_uri_component("a%20b%2F%C3%A9").as_deref(),
            Some("a b/é")
        );
        assert_eq!(decode_uri_component("%E0%A4%A"), None);
        assert_eq!(decode_uri_component("%FF"), None);
        assert_eq!(decode_uri_component("%zz"), None);
    }

    #[test]
    fn atob_is_forgiving() {
        assert_eq!(atob("aGk=").as_deref(), Some(&b"hi"[..]));
        assert_eq!(atob("aGk").as_deref(), Some(&b"hi"[..]));
        assert_eq!(atob(" aG\nk= ").as_deref(), Some(&b"hi"[..]));
        assert_eq!(atob("aGl"), atob("aGk"));
        assert_eq!(atob("a"), None);
        assert_eq!(atob("aGk=="), None);
        assert_eq!(atob("a=Gk"), None);
    }
}

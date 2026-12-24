//! The pVault archive key from the 12 or 24 recovery words or the recovery kit PDF, ported from
//! `psms/src/recovery.rs` and `psms/src/kit.rs`. Kits from the pVault app draw uncompressed
//! `01    word` lines; kits from the hosted inbox draw each number and word separately in zlib
//! streams. 12 words give a 32-character key, the hex of the phrase's 16-byte entropy; 24 words
//! give 64, the messages key pVault derives from them.

use std::io::Read as _;

use bip39::{Language, Mnemonic};
use flate2::read::ZlibDecoder;
use pautofill_core::sms;
use zeroize::Zeroizing;

/// Shown when the words cannot be read.
pub const WORDS_INVALID: &str =
    "Enter the 12 or 24 recovery words in order or the original 32-character key.";
/// Shown for a phrase of another length.
pub const WORDS_LENGTH: &str = "A recovery phrase has 12 or 24 words.";
/// Shown when a PDF has no recovery words.
pub const NOT_A_KIT: &str = "This file doesn't look like a pVault recovery kit.";
/// Shown when a file cannot be read.
pub const UNREADABLE: &str = "The file could not be opened.";

/// The archive key from the 12 or 24 words, or the key itself (`key_from_backup`).
pub fn key_from_words(value: &str) -> Result<Zeroizing<String>, &'static str> {
    let value = value.trim_end_matches(['\r', '\n']);
    if (value.len() == 32 && value.is_ascii() && !value.contains(char::is_whitespace))
        || super::is_lower_hex(value, 64)
    {
        return Ok(Zeroizing::new(value.to_owned()));
    }
    // Anything but letters separates words, so the numbered list copied from a kit
    // ("01view02rocket…") reads as well as words typed with spaces.
    let phrase = Zeroizing::new(
        value
            .split(|c: char| !c.is_ascii_alphabetic())
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
            .to_ascii_lowercase(),
    );
    let mnemonic =
        Mnemonic::parse_in(Language::English, phrase.as_str()).map_err(|_| WORDS_INVALID)?;
    let entropy = Zeroizing::new(mnemonic.to_entropy());
    match entropy.len() {
        16 => Ok(Zeroizing::new(super::hex(&entropy))),
        32 => Ok(Zeroizing::new(super::hex(&*sms::shared_kit_key(&entropy)))),
        _ => Err(WORDS_LENGTH),
    }
}

/// The archive key from a key file: a recovery kit PDF, or text with the words or the key.
pub fn key_from_file(path: &std::path::Path) -> Result<Zeroizing<String>, &'static str> {
    let bytes = Zeroizing::new(std::fs::read(path).map_err(|_| UNREADABLE)?);
    if bytes.starts_with(b"%PDF") {
        return key_from_kit(&bytes);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| NOT_A_KIT)?;
    key_from_words(text.trim())
}

/// Text drawn with `Tj` in a PDF content stream, in drawing order.
fn drawn_text(content: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < content.len() {
        let (value, end) = match content[i] {
            b'<' if content.get(i + 1) != Some(&b'<') => {
                let Some(end) = content[i..].iter().position(|&b| b == b'>').map(|p| i + p) else {
                    break;
                };
                let digits: Vec<u8> = content[i + 1..end]
                    .iter()
                    .copied()
                    .filter(u8::is_ascii_hexdigit)
                    .collect();
                let bytes = digits
                    .chunks(2)
                    .filter_map(|p| u8::from_str_radix(std::str::from_utf8(p).ok()?, 16).ok())
                    .collect::<Vec<_>>();
                (bytes, end + 1)
            }
            b'(' => {
                let (mut bytes, mut j, mut depth) = (Vec::new(), i + 1, 0);
                while j < content.len() {
                    match content[j] {
                        b'\\' if j + 1 < content.len() => {
                            bytes.push(content[j + 1]);
                            j += 2;
                            continue;
                        }
                        b'(' => depth += 1,
                        b')' if depth == 0 => break,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    bytes.push(content[j]);
                    j += 1;
                }
                (bytes, j + 1)
            }
            _ => {
                i += 1;
                continue;
            }
        };
        let rest = &content[end.min(content.len())..];
        let skip = rest.iter().take_while(|b| b.is_ascii_whitespace()).count();
        if rest[skip..].starts_with(b"Tj") {
            out.push(String::from_utf8_lossy(&value).trim().to_owned());
        }
        i = end;
    }
    out
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// The raw file plus every stream body that inflates as zlib data.
fn contents(pdf: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![pdf.to_vec()];
    let mut at = 0;
    while let Some(p) = find(&pdf[at..], b"stream") {
        let start = at + p;
        at = start + 6;
        if start >= 3 && &pdf[start - 3..start] == b"end" {
            continue;
        }
        let mut body = start + 6;
        if pdf.get(body) == Some(&b'\r') {
            body += 1;
        }
        if pdf.get(body) == Some(&b'\n') {
            body += 1;
        }
        let Some(len) = pdf.get(body..).and_then(|rest| find(rest, b"endstream")) else {
            break;
        };
        let mut data = &pdf[body..body + len];
        // The line break before "endstream" isn't data, but the data itself can end in one too.
        loop {
            let mut inflated = Vec::new();
            // Kits are a few kilobytes; stop a hostile file from inflating without bound.
            if ZlibDecoder::new(data)
                .take(4 << 20)
                .read_to_end(&mut inflated)
                .is_ok()
            {
                out.push(inflated);
                break;
            }
            let Some((b'\n' | b'\r', rest)) = data.split_last() else {
                break;
            };
            data = rest;
        }
    }
    out
}

/// The archive key from a recovery kit PDF.
pub fn key_from_kit(pdf: &[u8]) -> Result<Zeroizing<String>, &'static str> {
    let mut words: [Option<String>; 24] = Default::default();
    let mut texts = Vec::new();
    for content in contents(pdf) {
        texts.extend(drawn_text(&content));
    }
    let number = |s: &str| {
        s.parse::<usize>()
            .ok()
            .filter(|n| (1..=24).contains(n) && s.len() == 2)
    };
    for (i, text) in texts.iter().enumerate() {
        let mut parts = text.split_whitespace();
        match (parts.next(), parts.next(), parts.next()) {
            (Some(n), Some(word), None) => {
                if let Some(n) = number(n) {
                    words[n - 1].get_or_insert_with(|| word.to_lowercase());
                }
            }
            (Some(n), None, None) => {
                if let Some(n) = number(n)
                    && let Some(word) = texts
                        .get(i + 1)
                        .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_ascii_lowercase()))
                {
                    words[n - 1].get_or_insert_with(|| word.clone());
                }
            }
            _ => {}
        }
    }
    let count = if words[12..].iter().any(Option::is_some) {
        24
    } else {
        12
    };
    if words[..count].iter().all(Option::is_some) {
        let phrase = Zeroizing::new(words.into_iter().flatten().collect::<Vec<_>>().join(" "));
        return key_from_words(&phrase);
    }
    texts
        .iter()
        .find(|t| t.len() == 32 && !t.contains(' ') && t.is_ascii())
        .map(|t| Zeroizing::new(t.clone()))
        .ok_or(NOT_A_KIT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{Compression, write::ZlibEncoder};
    use std::io::Write as _;

    // The vectors from psms's own tests (`src/recovery.rs`, `src/kit.rs`).
    const ENTROPY: [u8; 16] = [
        0x0f, 0x1e, 0x2d, 0x3c, 0x4b, 0x5a, 0x69, 0x78, 0x87, 0x96, 0xa5, 0xb4, 0xc3, 0xd2, 0xe1,
        0xf0,
    ];
    const KEY: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";

    #[test]
    fn words_give_the_hex_of_their_entropy() {
        let phrase = format!("{}about", "abandon ".repeat(11));
        assert_eq!(key_from_words(&phrase).unwrap().as_str(), "00".repeat(16));
        assert_eq!(
            key_from_words(&"abandon ".repeat(12)).unwrap_err(),
            WORDS_INVALID
        );
        let words = Mnemonic::from_entropy(&ENTROPY).unwrap().to_string();
        assert_eq!(key_from_words(&words).unwrap().as_str(), KEY);
        // Spacing and case do not matter.
        let messy = format!("  {}\n", words.to_uppercase().replace(' ', "\n  "));
        assert_eq!(key_from_words(&messy).unwrap().as_str(), KEY);
        // So does the numbered list copied from a kit.
        let numbered = words
            .split(' ')
            .enumerate()
            .map(|(i, word)| format!("{:02}{word}", i + 1))
            .collect::<Vec<_>>()
            .concat();
        assert_eq!(key_from_words(&numbered).unwrap().as_str(), KEY);
        // The original 32-character key is accepted as it is.
        assert_eq!(key_from_words(KEY).unwrap().as_str(), KEY);
        // 24 words give pVault's messages key, checked in the extension's tests too.
        let long = format!("{}art", "abandon ".repeat(23));
        let key = "f4055d9254c9477ea1473c7195d099ecaa87978052bc29af095374782abc5300";
        assert_eq!(key_from_words(&long).unwrap().as_str(), key);
        assert_eq!(key_from_words(key).unwrap().as_str(), key);
        let other = Mnemonic::from_entropy(&[7; 20]).unwrap().to_string();
        assert_eq!(key_from_words(&other).unwrap_err(), WORDS_LENGTH);
    }

    #[test]
    fn reads_kits_from_the_app_and_the_hosted_inbox() {
        let words = Mnemonic::from_entropy(&ENTROPY).unwrap();

        // The pVault app (pdf-writer) draws "01    word" as literal strings, uncompressed.
        let mut app = b"%PDF-1.7\n5 0 obj\n<< /Length 0 >>\nstream\n".to_vec();
        app.extend(b"BT /Body 28 Tf 44 783 Td (pVault) Tj ET\n");
        for (i, w) in words.words().enumerate() {
            app.extend(format!("BT /Body 15 Tf 64 461 Td ({:02}    {w}) Tj ET\n", i + 1).bytes());
        }
        app.extend(b"endstream\nendobj\n%%EOF");
        assert_eq!(key_from_kit(&app).unwrap().as_str(), KEY);

        // The hosted inbox draws each number and word as separate hex strings in a zlib stream.
        let mut ops = String::new();
        let hex = |s: &str| super::super::hex(s.as_bytes()).to_uppercase();
        for (i, w) in words.words().enumerate() {
            let line = format!(
                "BT <{}> Tj ET BT <{}> Tj ET\n",
                hex(&format!("{:02}", i + 1)),
                hex(w)
            );
            ops.push_str(&line);
        }
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        z.write_all(ops.as_bytes()).unwrap();
        let body = z.finish().unwrap();
        let mut hosted =
            b"%PDF-1.7\n1 0 obj << /Length 1 /Filter /FlateDecode >>\nstream\n".to_vec();
        hosted.extend(&body);
        hosted.extend(b"\nendstream\nendobj\n%%EOF");
        assert_eq!(key_from_kit(&hosted).unwrap().as_str(), KEY);

        assert_eq!(
            key_from_kit(b"%PDF-1.7 nothing here").unwrap_err(),
            NOT_A_KIT
        );

        let dir = std::env::temp_dir().join(format!("pautofill-kit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("kit.pdf"), &hosted).unwrap();
        std::fs::write(dir.join("words.txt"), format!("{words}\n")).unwrap();
        assert_eq!(key_from_file(&dir.join("kit.pdf")).unwrap().as_str(), KEY);
        assert_eq!(key_from_file(&dir.join("words.txt")).unwrap().as_str(), KEY);
        assert_eq!(
            key_from_file(&dir.join("missing.pdf")).unwrap_err(),
            UNREADABLE
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

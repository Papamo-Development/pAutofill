//! Reads authenticators from what a person imports: a Google Authenticator transfer link, a
//! decrypted backup (2FAS, Aegis, andOTP, Bitwarden or a 1Password `export.data`), a CSV export,
//! `otpauth://` links one per line, or a bare setup key. A port of the extension's
//! `import-totp.js`, with its messages.
use crate::js;
use crate::totp::{self, Algorithm, Entry, TotpError};
use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde_json::Value;
use std::collections::BTreeMap;
use url::Url;
use zeroize::Zeroizing;

pub mod message {
    pub const TRANSFER: &str = "Invalid transfer data.";
    pub const TRANSFER_FIELD: &str = "Invalid transfer field.";
    pub const TRANSFER_INCOMPLETE: &str = "Incomplete transfer.";
    pub const TRANSFER_UNSUPPORTED_FIELD: &str = "Unsupported transfer field.";
    pub const TRANSFER_LINK: &str = "Invalid transfer link.";
    pub const TRANSFER_ACCOUNT: &str = "Unsupported transfer account.";
    pub const ENCRYPTED: &str = "Use a decrypted export.";
    pub const UNRECOGNIZED: &str = "Unrecognized backup.";
    pub const CSV_INCOMPLETE: &str = "Incomplete CSV.";
    pub const CSV_COLUMN: &str = "Missing TOTP column.";
}

/// What an import found.
#[derive(Debug, Default)]
pub struct Imported {
    pub entries: Vec<Entry>,
    /// Records that were not time-based authenticators, or had no secret.
    pub skipped: usize,
    /// For a transfer split over several QR codes: this part and how many there are.
    pub part: Option<(u64, u64)>,
}

/// Reads `text`. A bare key is named `title`, as are backup records without a name.
pub fn import(text: &str, title: &str) -> Result<Imported, TotpError> {
    let input = js::trim(text);
    if starts_with_ignore_case(input, "otpauth-migration://") {
        return google_transfer(input);
    }
    let otpauth = starts_with_ignore_case(input, "otpauth:");
    let json = input.starts_with(['{', '[']);
    let csv = !json && !otpauth && input.split('\n').next().unwrap_or("").contains(',');
    let mut imported = Imported::default();
    if json || csv {
        let records = if csv {
            csv_records(input)?
        } else {
            let backup: Value = serde_json::from_str(input).map_err(|_| TotpError::Malformed)?;
            backup_records(&backup)?
        };
        for record in records {
            let Some(record) = record.filter(|r| truthy(&r.secret)) else {
                imported.skipped += 1;
                continue;
            };
            let secret = js_string(&record.secret);
            let named = truthy(&record.title).then(|| js_string(&record.title));
            let value = if starts_with_ignore_case(&secret, "otpauth://") {
                secret
            } else {
                let mut query = url::form_urlencoded::Serializer::new(String::new());
                query.append_pair("secret", &secret);
                for (key, value) in [
                    ("algorithm", &record.algorithm),
                    ("digits", &record.digits),
                    ("period", &record.period),
                ] {
                    if !value.is_null() {
                        query.append_pair(key, &js_string(value));
                    }
                }
                format!(
                    "otpauth://totp/{}?{}",
                    js::encode_uri_component(named.as_deref().unwrap_or(title)),
                    query.finish()
                )
            };
            let mut entry = totp::parse_uri(&value)?;
            if let Some(name) = named {
                entry.name = name;
            }
            imported.entries.push(entry);
        }
    } else if starts_with_ignore_case(input, "otpauth://") {
        for line in input.split('\n').map(js::trim).filter(|l| !l.is_empty()) {
            imported.entries.push(totp::parse_input(line, title)?);
        }
    } else {
        imported.entries.push(totp::parse_input(input, title)?);
    }
    Ok(imported)
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

/// One record of a backup, with its values as the backup gives them.
struct Record {
    title: Value,
    secret: Value,
    algorithm: Value,
    digits: Value,
    period: Value,
}

impl Record {
    fn new(title: Value, secret: &Value) -> Self {
        Self {
            title,
            secret: secret.clone(),
            algorithm: Value::Null,
            digits: Value::Null,
            period: Value::Null,
        }
    }

    fn with(mut self, otp: &Value, algorithm: &str, digits: &str, period: &str) -> Self {
        self.algorithm = otp[algorithm].clone();
        self.digits = otp[digits].clone();
        self.period = otp[period].clone();
        self
    }
}

/// JavaScript truthiness of a JSON value.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|n| n != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// JavaScript's `String(value)` for the values a backup holds.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

/// Joins the truthy names with ": ", as `[a, b].filter(Boolean).join(": ")` does.
fn joined(parts: [&Value; 2]) -> Value {
    Value::String(
        parts
            .iter()
            .filter(|part| truthy(part))
            .map(|part| js_string(part))
            .collect::<Vec<_>>()
            .join(": "),
    )
}

fn array(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn backup_records(backup: &Value) -> Result<Vec<Option<Record>>, TotpError> {
    // 1Password's export.data.
    if let Some(accounts) = backup["accounts"].as_array() {
        let mut records = Vec::new();
        for account in accounts {
            for vault in array(&account["vaults"]) {
                for item in array(&vault["items"]) {
                    for section in array(&item["details"]["sections"]) {
                        for field in array(&section["fields"]) {
                            if field["value"]["totp"].is_string() {
                                records.push(Some(Record::new(
                                    item["overview"]["title"].clone(),
                                    &field["value"]["totp"],
                                )));
                            }
                        }
                    }
                }
            }
        }
        return Ok(records);
    }
    // andOTP.
    if let Some(entries) = backup.as_array() {
        return Ok(entries
            .iter()
            .map(|e| {
                e["type"]
                    .as_str()
                    .is_some_and(|t| t.eq_ignore_ascii_case("totp"))
                    .then(|| {
                        Record::new(e["label"].clone(), &e["secret"]).with(
                            e,
                            "algorithm",
                            "digits",
                            "period",
                        )
                    })
            })
            .collect());
    }
    // Aegis.
    if let Some(entries) = backup["db"]["entries"].as_array() {
        return entries
            .iter()
            .map(|e| {
                if e["type"] != "totp" {
                    return Ok(None);
                }
                if !e["info"].is_object() {
                    return Err(TotpError::Malformed);
                }
                let info = &e["info"];
                Ok(Some(
                    Record::new(joined([&e["issuer"], &e["name"]]), &info["secret"])
                        .with(info, "algo", "digits", "period"),
                ))
            })
            .collect();
    }
    if truthy(&backup["servicesEncrypted"])
        || truthy(&backup["encrypted"])
        || backup["db"].is_string()
    {
        return Err(TotpError::Input(message::ENCRYPTED));
    }
    // 2FAS.
    if let Some(services) = backup["services"].as_array() {
        return Ok(services
            .iter()
            .map(|e| {
                let otp = &e["otp"];
                (!truthy(&otp["tokenType"]) || otp["tokenType"] == "TOTP").then(|| {
                    Record::new(joined([&e["name"], &otp["account"]]), &e["secret"]).with(
                        otp,
                        "algorithm",
                        "digits",
                        "period",
                    )
                })
            })
            .collect());
    }
    // Bitwarden.
    if let Some(items) = backup["items"].as_array() {
        return Ok(items
            .iter()
            .map(|e| {
                truthy(&e["login"]["totp"])
                    .then(|| Record::new(e["name"].clone(), &e["login"]["totp"]))
            })
            .collect());
    }
    Err(TotpError::Input(message::UNRECOGNIZED))
}

/// CSV exports can contain quoted commas, escaped quotes and multiline login notes.
fn csv_records(text: &str) -> Result<Vec<Option<Record>>, TotpError> {
    let chars: Vec<char> = text.chars().collect();
    let mut rows: Vec<Vec<String>> = Vec::new();
    let (mut row, mut field, mut quoted) = (Vec::new(), String::new(), false);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            if quoted && chars.get(i + 1) == Some(&'"') {
                field.push('"');
                i += 1;
            } else {
                quoted = !quoted;
            }
        } else if !quoted && c == ',' {
            row.push(std::mem::take(&mut field));
        } else if !quoted && (c == '\n' || c == '\r') {
            if c == '\r' && chars.get(i + 1) == Some(&'\n') {
                i += 1;
            }
            row.push(std::mem::take(&mut field));
            rows.push(std::mem::take(&mut row));
        } else {
            field.push(c);
        }
        i += 1;
    }
    if quoted {
        return Err(TotpError::Input(message::CSV_INCOMPLETE));
    }
    row.push(field);
    rows.push(row);
    let headers: Vec<String> = rows
        .remove(0)
        .iter()
        .map(|s| js::trim(s).to_lowercase())
        .collect();
    let otp = headers
        .iter()
        .position(|s| {
            [
                "login_totp",
                "otp",
                "totp",
                "one-time password",
                "otpsecret",
            ]
            .contains(&s.as_str())
        })
        .ok_or(TotpError::Input(message::CSV_COLUMN))?;
    let name = headers.iter().position(|s| s == "name" || s == "title");
    Ok(rows
        .into_iter()
        .filter(|r| r.iter().any(|f| !f.is_empty()))
        .map(|r| {
            let cell = |index: Option<usize>| {
                index
                    .and_then(|i| r.get(i))
                    .map_or(Value::Null, |s| Value::String(s.clone()))
            };
            let secret = cell(Some(otp));
            truthy(&secret).then(|| Record::new(cell(name), &secret))
        })
        .collect())
}

/// A field of Google Authenticator's protobuf payload.
enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

/// Google Authenticator's migration payload uses protobuf varints and length-delimited fields.
fn protobuf_fields(bytes: &[u8]) -> Result<BTreeMap<u64, Vec<Field<'_>>>, TotpError> {
    let mut offset = 0;
    let integer = |offset: &mut usize| -> Result<u128, TotpError> {
        let mut value: u128 = 0;
        let mut shift = 0;
        while *offset < bytes.len() && shift <= 63 {
            let byte = bytes[*offset];
            *offset += 1;
            value |= u128::from(byte & 127) << shift;
            if byte < 128 {
                return Ok(value);
            }
            shift += 7;
        }
        Err(TotpError::Input(message::TRANSFER))
    };
    let mut fields: BTreeMap<u64, Vec<Field<'_>>> = BTreeMap::new();
    while offset < bytes.len() {
        let tag = integer(&mut offset)?;
        // Number.isSafeInteger.
        if tag > (1 << 53) - 1 || tag / 8 == 0 {
            return Err(TotpError::Input(message::TRANSFER_FIELD));
        }
        #[allow(clippy::cast_possible_truncation)]
        let (number, wire) = ((tag / 8) as u64, tag % 8);
        let value = match wire {
            #[allow(clippy::cast_possible_truncation)]
            0 => Field::Number(integer(&mut offset)? as u64),
            2 => {
                let size = integer(&mut offset)?;
                let left = bytes.len() - offset;
                if size > left as u128 {
                    return Err(TotpError::Input(message::TRANSFER_INCOMPLETE));
                }
                #[allow(clippy::cast_possible_truncation)]
                let size = size as usize;
                let value = &bytes[offset..offset + size];
                offset += size;
                Field::Bytes(value)
            }
            _ => return Err(TotpError::Input(message::TRANSFER_UNSUPPORTED_FIELD)),
        };
        fields.entry(number).or_default().push(value);
    }
    Ok(fields)
}

fn first_number(fields: &BTreeMap<u64, Vec<Field<'_>>>, number: u64) -> Option<u64> {
    match fields.get(&number)?.first()? {
        Field::Number(n) => Some(*n),
        Field::Bytes(_) => None,
    }
}

fn first_bytes<'a>(fields: &BTreeMap<u64, Vec<Field<'a>>>, number: u64) -> Option<&'a [u8]> {
    match fields.get(&number)?.first()? {
        Field::Bytes(b) => Some(b),
        Field::Number(_) => None,
    }
}

fn google_transfer(text: &str) -> Result<Imported, TotpError> {
    let url = Url::parse(text).map_err(|_| TotpError::Malformed)?;
    let data = url
        .query_pairs()
        .find(|(k, _)| k == "data")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    if url.host_str() != Some("offline") || data.is_empty() || data.encode_utf16().count() > 200_000
    {
        return Err(TotpError::Input(message::TRANSFER_LINK));
    }
    // `atob` after the extension's replacements: whitespace is ignored and padding optional.
    let data: String = data
        .replace([' ', '-'], "+")
        .replace('_', "/")
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\x0c' | '\r'))
        .collect();
    let lenient = GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        GeneralPurposeConfig::new()
            .with_decode_padding_mode(DecodePaddingMode::Indifferent)
            .with_decode_allow_trailing_bits(true),
    );
    let bytes = Zeroizing::new(lenient.decode(data).map_err(|_| TotpError::Malformed)?);
    let fields = protobuf_fields(&bytes)?;
    let mut imported = Imported::default();
    for record in fields.get(&1).into_iter().flatten() {
        let Field::Bytes(record) = record else {
            // `protobufFields` of a number throws in the extension.
            return Err(TotpError::Malformed);
        };
        let values = protobuf_fields(record)?;
        if first_number(&values, 6) != Some(2) {
            imported.skipped += 1;
            continue;
        }
        let algorithm = match first_number(&values, 4).unwrap_or(0) {
            0 | 1 => Some(Algorithm::Sha1),
            2 => Some(Algorithm::Sha256),
            3 => Some(Algorithm::Sha512),
            _ => None,
        };
        let digits = match first_number(&values, 5).unwrap_or(0) {
            0 | 1 => Some(6),
            2 => Some(8),
            _ => None,
        };
        let secret = first_bytes(&values, 1).filter(|s| !s.is_empty());
        let (Some(algorithm), Some(digits), Some(secret)) = (algorithm, digits, secret) else {
            return Err(TotpError::Input(message::TRANSFER_ACCOUNT));
        };
        let text = |number| -> Result<String, TotpError> {
            std::str::from_utf8(first_bytes(&values, number).unwrap_or_default())
                .map(str::to_owned)
                .map_err(|_| TotpError::Malformed)
        };
        let (account, issuer) = (text(2)?, text(3)?);
        let name = if !issuer.is_empty() && !account.starts_with(&issuer) {
            [issuer.as_str(), account.as_str()]
                .iter()
                .filter(|s| !s.is_empty())
                .copied()
                .collect::<Vec<_>>()
                .join(": ")
        } else {
            account
        };
        imported.entries.push(Entry {
            id: uuid::Uuid::new_v4().to_string(),
            name: if name.is_empty() {
                "Authenticator".into()
            } else {
                name
            },
            digits,
            period: 30,
            algorithm,
            secret: Zeroizing::new(secret.to_vec()),
            sites: Vec::new(),
        });
    }
    let part = first_number(&fields, 4).unwrap_or(0) + 1;
    let total = first_number(&fields, 3).filter(|&n| n != 0).unwrap_or(1);
    imported.part = Some((part, total));
    Ok(imported)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn varint(mut n: u64, out: &mut Vec<u8>) {
        while n >= 128 {
            #[allow(clippy::cast_possible_truncation)]
            out.push((n as u8 & 127) | 128);
            n >>= 7;
        }
        #[allow(clippy::cast_possible_truncation)]
        out.push(n as u8);
    }

    fn bytes(number: u64, value: &[u8], out: &mut Vec<u8>) {
        varint(number * 8 + 2, out);
        varint(value.len() as u64, out);
        out.extend_from_slice(value);
    }

    fn number(number: u64, value: u64, out: &mut Vec<u8>) {
        varint(number * 8, out);
        varint(value, out);
    }

    fn account(issuer: &str, name: &str, kind: u64) -> Vec<u8> {
        let mut out = Vec::new();
        bytes(1, b"12345678901234567890", &mut out);
        bytes(2, name.as_bytes(), &mut out);
        bytes(3, issuer.as_bytes(), &mut out);
        number(4, 1, &mut out);
        number(5, 1, &mut out);
        number(6, kind, &mut out);
        out
    }

    #[test]
    fn reads_a_google_transfer() {
        let mut payload = Vec::new();
        bytes(1, &account("GitHub", "octocat", 2), &mut payload);
        bytes(1, &account("Bank", "Bank:me", 2), &mut payload);
        bytes(1, &account("Counter", "hotp", 1), &mut payload);
        number(3, 2, &mut payload);
        number(4, 1, &mut payload);
        let data = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&payload);
        let imported = import(&format!("otpauth-migration://offline?data={data}"), "").unwrap();
        let names: Vec<_> = imported.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["GitHub: octocat", "Bank:me"]);
        assert_eq!(imported.skipped, 1);
        assert_eq!(imported.part, Some((2, 2)));
        assert_eq!(totp::generate(&imported.entries[0], 59_000).code, "287082");
        assert_eq!(
            import("otpauth-migration://elsewhere?data=AA", "").unwrap_err(),
            TotpError::Input(message::TRANSFER_LINK)
        );
    }

    #[test]
    fn reads_backups_csv_and_links() {
        let aegis = r#"{"db":{"entries":[
            {"type":"totp","issuer":"Shop","name":"me","info":{"secret":"JBSWY3DPEHPK3PXP","algo":"SHA256","digits":8,"period":60}},
            {"type":"hotp","info":{"secret":"JBSWY3DPEHPK3PXP"}}]}}"#;
        let imported = import(aegis, "").unwrap();
        assert_eq!(imported.entries[0].name, "Shop: me");
        assert_eq!(imported.entries[0].digits, 8);
        assert_eq!(imported.entries[0].period, 60);
        assert_eq!(imported.entries[0].algorithm, Algorithm::Sha256);
        assert_eq!(imported.skipped, 1);

        let bitwarden = r#"{"items":[{"name":"Mail","login":{"totp":"JBSWY3DPEHPK3PXP"}},{"name":"None","login":{}}]}"#;
        let imported = import(bitwarden, "").unwrap();
        assert_eq!(imported.entries.len(), 1);
        assert_eq!(imported.skipped, 1);

        let csv = "name,url,totp\n\"Work, Inc\",x,JBSWY3DPEHPK3PXP\n\nEmpty,y,\n";
        let imported = import(csv, "Fallback").unwrap();
        assert_eq!(imported.entries[0].name, "Work, Inc");
        assert_eq!(imported.skipped, 1);
        assert_eq!(
            import("name,url\nA,b", "").unwrap_err(),
            TotpError::Input(message::CSV_COLUMN)
        );

        let links = "otpauth://totp/A:me?secret=JBSWY3DPEHPK3PXP\n otpauth://totp/B:me?secret=JBSWY3DPEHPK3PXP ";
        assert_eq!(import(links, "").unwrap().entries.len(), 2);
        assert_eq!(import("JBSW Y3DP", "Key").unwrap().entries[0].name, "Key");
        assert_eq!(
            import(r#"{"services":[],"servicesEncrypted":"x"}"#, "").unwrap_err(),
            TotpError::Input(message::ENCRYPTED)
        );
        assert_eq!(
            import(r#"{"what":1}"#, "").unwrap_err(),
            TotpError::Input(message::UNRECOGNIZED)
        );
        assert_eq!(import("{oops", "").unwrap_err(), TotpError::Malformed);
    }
}

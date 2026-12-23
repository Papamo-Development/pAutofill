//! Checks the Rust ports against output of the extension's own JavaScript, recorded in
//! `vectors/fixture.json` by `vectors/generate.mjs`.

use std::collections::{BTreeMap, HashSet};

use pautofill_core::{
    email::{EventKind, Keypair},
    health, otp, sms,
    totp::{self, TotpError},
    vault::{self, Row, VaultKey},
};
use serde_json::Value;

fn fixture() -> Value {
    serde_json::from_str(include_str!("vectors/fixture.json")).expect("fixture is JSON")
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn error_text(e: &TotpError) -> String {
    match e {
        TotpError::Input(m) => (*m).to_owned(),
        TotpError::Malformed => "malformed".to_owned(),
    }
}

fn describe(entry: &totp::Entry) -> Value {
    serde_json::json!({
        "name": entry.name,
        "digits": entry.digits,
        "period": entry.period,
        "algorithm": entry.algorithm.as_str(),
        "secret": hex(&entry.secret),
        "uri": totp::to_uri(entry),
    })
}

#[test]
fn totp_parsing_codes_and_links_match() {
    let f = fixture();
    let cases = f["totp"]["parse"].as_array().unwrap();
    assert!(cases.len() > 50);
    for case in cases {
        let input = case["input"].as_str().unwrap();
        match (totp::parse_uri(input), case.get("ok")) {
            (Ok(entry), Some(want)) => {
                let mut want = want.clone();
                let codes = want.as_object_mut().unwrap().remove("codes").unwrap();
                assert_eq!(describe(&entry), want, "{input}");
                for c in codes.as_array().unwrap() {
                    let code = totp::generate(&entry, c["time"].as_i64().unwrap());
                    assert_eq!(
                        code.code,
                        c["code"].as_str().unwrap(),
                        "{input} at {}",
                        c["time"]
                    );
                    assert_eq!(code.expires_ms, c["expires"].as_i64().unwrap(), "{input}");
                }
                // The link round-trips to the same entry.
                let again = totp::parse_uri(&totp::to_uri(&entry)).unwrap();
                assert_eq!(describe(&again), describe(&entry), "{input}");
            }
            (Err(e), None) => assert_eq!(error_text(&e), case["error"], "{input}"),
            (got, _) => panic!("{input}: got {got:?}, want {case}"),
        }
    }
}

#[test]
fn totp_bare_keys_match() {
    let f = fixture();
    for case in f["totp"]["input"].as_array().unwrap() {
        let value = case["value"].as_str().unwrap();
        let title = case["title"].as_str().unwrap();
        match (totp::parse_input(value, title), case.get("ok")) {
            (Ok(entry), Some(want)) => assert_eq!(&describe(&entry), want, "{value:?}"),
            (Err(e), None) => assert_eq!(error_text(&e), case["error"], "{value:?}"),
            (got, _) => panic!("{value:?}: got {got:?}, want {case}"),
        }
    }
}

#[test]
fn site_origins_match() {
    let f = fixture();
    for case in f["totp"]["origin"].as_array().unwrap() {
        let input = case["input"].as_str().unwrap();
        match totp::origin(input) {
            Ok(origin) => assert_eq!(Some(origin.as_str()), case["ok"].as_str(), "{input:?}"),
            Err(e) => assert_eq!(error_text(&e), case["error"], "{input:?}"),
        }
    }
}

#[test]
fn sms_codes_match() {
    let f = fixture();
    for case in f["otp"]["unbound"].as_array().unwrap() {
        let body = case["body"].as_str().unwrap();
        assert_eq!(
            otp::unbound_code(body).as_deref(),
            case["code"].as_str(),
            "{body:?}"
        );
    }
    for case in f["otp"]["suggestion"].as_array().unwrap() {
        let want = &case["result"];
        // A message whose body is not a string never opens, so it offers nothing.
        let Ok(message) = serde_json::from_value::<sms::Message>(case["message"].clone()) else {
            assert!(want.is_null(), "{case}");
            continue;
        };
        let got = otp::extract_suggestion(
            &message,
            case["hostname"].as_str().unwrap(),
            case["received"].as_f64().unwrap(),
            case["now"].as_f64().unwrap(),
            case["unbound"].as_bool().unwrap(),
            otp::DEFAULT_MAX_AGE_MS,
        );
        match got {
            None => assert!(want.is_null(), "{case}"),
            Some(s) => {
                assert_eq!(want["sender"], s.sender.as_str(), "{case}");
                assert_eq!(want["code"], s.code.as_str(), "{case}");
                assert_eq!(want["verified"], s.verified, "{case}");
                #[allow(clippy::float_cmp)]
                let same = want["expires"].as_f64().unwrap() == s.expires_ms;
                assert!(same, "{case}");
            }
        }
    }
}

#[test]
fn sms_vector_opens() {
    let f = fixture();
    let m = sms::open(
        f["sms"]["key"].as_str().unwrap(),
        f["sms"]["body"].as_str().unwrap(),
    )
    .unwrap();
    let clear: Value = serde_json::from_str(f["sms"]["clear"].as_str().unwrap()).unwrap();
    assert_eq!(m.sender.as_deref(), clear["sender"].as_str());
    assert_eq!(m.body, clear["body"].as_str().unwrap());
}

fn rows(v: &Value) -> Vec<Row> {
    serde_json::from_value(v.clone()).unwrap()
}

#[test]
fn vault_items_match() {
    let f = fixture();
    let v = &f["vault"];
    let key = VaultKey::derive(
        v["rawKey"].as_str().unwrap(),
        v["subject"].as_str().unwrap(),
    );
    assert_eq!(hex(key.expose()), v["derived"].as_str().unwrap());
    let iv: [u8; 12] = (1..=12).collect::<Vec<u8>>().try_into().unwrap();
    assert_eq!(hex(&iv), v["iv"].as_str().unwrap());
    let a = &rows(&v["roundTrip"])[0];
    assert_eq!(
        vault::seal_with_iv(&key, std::slice::from_ref(a), &iv),
        v["sealedItem"].as_str().unwrap()
    );
    assert_eq!(
        &vault::open_item(&key, v["sealedItem"].as_str().unwrap()).unwrap(),
        a
    );
    let pair = vault::unseal(&key, v["sealedPair"].as_str().unwrap()).unwrap();
    assert_eq!(pair.len(), 2);
    assert_eq!(
        vault::seal_with_iv(&key, &pair, &iv),
        v["sealedPair"].as_str().unwrap()
    );
    assert!(vault::open_item(&key, v["sealedPair"].as_str().unwrap()).is_err());

    let hashed = rows(&v["hashes"]["rows"]);
    let want: BTreeMap<String, String> =
        serde_json::from_value(v["hashes"]["values"].clone()).unwrap();
    assert_eq!(vault::hashes(&hashed), want);

    for case in v["unseal"].as_array().unwrap() {
        let got = vault::unseal(&key, case["payload"].as_str().unwrap());
        match case.get("ok") {
            Some(ok) => assert_eq!(got.unwrap(), rows(ok), "{case}"),
            None => assert!(got.is_err(), "{case}"),
        }
    }
}

#[test]
fn vault_merge_matches() {
    let f = fixture();
    for case in f["vault"]["merge"].as_array().unwrap() {
        let base: BTreeMap<String, String> = serde_json::from_value(case["base"].clone()).unwrap();
        let merged = vault::merge(&base, &rows(&case["local"]), &rows(&case["remote"]));
        assert_eq!(merged, rows(&case["merged"]), "{}", case["name"]);
    }
}

#[test]
fn email_envelopes_open() {
    use base64::Engine as _;
    let f = fixture();
    let e = &f["email"];
    let der = base64::engine::general_purpose::STANDARD
        .decode(e["pkcs8"].as_str().unwrap())
        .unwrap();
    let keypair = Keypair::from_pkcs8_der(&der).unwrap();
    assert_eq!(
        keypair.public_key_b64().unwrap(),
        e["spki"].as_str().unwrap()
    );
    let mut kinds = HashSet::new();
    for case in e["lines"].as_array().unwrap() {
        let got = keypair.open(case["line"].as_str().unwrap()).unwrap();
        let want = &case["event"];
        assert_eq!(want["value"], got.value.as_str());
        assert_eq!(want["sender"].as_str(), got.sender.as_deref());
        assert_eq!(want["inbox"].as_str(), got.inbox.as_deref());
        assert_eq!(want["proof"].as_str(), got.proof.as_deref());
        assert_eq!(want["expires"].as_i64(), Some(got.expires));
        assert!(got.is_well_formed());
        kinds.insert(format!("{:?}", got.kind));
    }
    assert_eq!(kinds.len(), 3);
    let other = Keypair::generate().unwrap();
    assert!(other.open(e["lines"][0]["line"].as_str().unwrap()).is_err());
    assert_ne!(other.public_key_b64().unwrap(), e["spki"].as_str().unwrap());
    let _ = EventKind::Other;
}

#[test]
fn phone_health_warnings_match() {
    let f = fixture();
    let now = f["health"]["now"].as_f64().unwrap();
    let cases = f["health"]["cases"].as_array().unwrap();
    assert!(cases.iter().any(|case| case["warning"].is_null()));
    for case in cases {
        let found = health::warning(&case["report"], now).map(
            |w| serde_json::json!({"kind": w.kind.as_str(), "title": w.title, "detail": w.detail}),
        );
        assert_eq!(
            found.unwrap_or(Value::Null),
            case["warning"],
            "{}",
            case["report"]
        );
    }
}

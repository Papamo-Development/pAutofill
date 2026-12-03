use super::*;
use mail_parser::MessageParser;
use std::sync::LazyLock;
fn pattern(s: &str) -> Regex {
    Regex::new(s).expect("static mail pattern")
}
static BEFORE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\b(?:verification code|security code|one[- ]time (?:code|password)|login code|sign[- ]in code|passcode|OTP|code)(?:\s+is)?[\s:#-]{1,20}([0-9]{4,8})\b",
    )
});
static AFTER: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)\b([0-9]{4,8})\s+is\s+your\s+(?:verification code|security code|one[- ]time (?:code|password)|login code|sign[- ]in code|passcode|OTP|code)\b",
    )
});
static URLS: LazyLock<Regex> = LazyLock::new(|| pattern(r#"https://[^\s<>"']+"#));
static GOOGLE_PATH: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"^/mail/vf-(?:[a-zA-Z0-9_=-]+|(?:%5B|\[)[a-zA-Z0-9_=-]+(?:%5D|\])-[a-zA-Z0-9_=-]+)$")
});
static FWD: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^(?:(?:fw|fwd):\s*)+"));
static TEST_CODE: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"Your pAutofill setup code is ([0-9]{6})\b"));
pub fn parse(raw: &[u8]) -> Option<Value> {
    let msg = MessageParser::default()
        .max_depth(12)
        .max_parts(80)
        .parse(raw)?;
    let subject = msg.subject().unwrap_or("");
    let sender = msg
        .from()
        .and_then(|a| a.first())
        .and_then(|a| a.address())
        .unwrap_or("")
        .to_ascii_lowercase();
    let text = msg.text_bodies().collect::<Vec<_>>().join(" ");
    let html = msg.html_bodies().collect::<Vec<_>>().join(" ");
    if sender == "forwarding-noreply@google.com" {
        for hit in URLS.find_iter(&format!("{text} {html}")) {
            if let Ok(u) = url::Url::parse(&hit.as_str().replace("&amp;", "&"))
                && matches!(
                    u.host_str(),
                    Some("mail.google.com" | "mail-settings.google.com")
                )
                && u.username().is_empty()
                && u.password().is_none()
                && u.port().is_none()
                && u.query().is_none()
                && u.fragment().is_none()
                && GOOGLE_PATH.is_match(u.path())
            {
                return Some(json!({"kind":"gmail-confirmation","value":u.as_str()}));
            }
        }
        return None;
    }
    static TAG: LazyLock<Regex> = LazyLock::new(|| pattern("<[^>]*>"));
    let content = format!("{subject} {text} {}", TAG.replace_all(&html, " "));
    if FWD.replace(subject, "").trim() == "Your pAutofill setup code" && !sender.is_empty() {
        return TEST_CODE
            .captures(&content)
            .map(|c| json!({"kind":"setup-code","value":&c[1],"sender":sender}));
    }
    let mut code = None;
    for re in [&*BEFORE, &*AFTER] {
        for c in re.captures_iter(&content) {
            let value = c.get(1)?.as_str();
            if code.is_some_and(|x| x != value) {
                return None;
            }
            code = Some(value)
        }
    }
    let mut event = json!({"kind":"otp","value":code?});
    if !sender.is_empty() && sender.len() <= 254 {
        event["sender"] = json!(sender)
    }
    Some(event)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn event(sender: &str, subject: &str, body: &str) -> Option<Value> {
        parse(format!("From: {sender}\r\nSubject: {subject}\r\n\r\n{body}").as_bytes())
    }
    #[test]
    fn rejects_ambiguous_and_unrelated_numbers() {
        assert!(event("s@example.org", "code: 123456", "code: 234567").is_none());
        assert!(event("s@example.org", "Invoice", "123456").is_none());
        assert_eq!(
            event("s@example.org", "", "012345 is your login code").unwrap()["value"],
            "012345"
        );
    }
    #[test]
    fn recognizes_scoped_confirmation_and_forwarded_setup() {
        let google = "forwarding-noreply@google.com";
        let url = "https://mail-settings.google.com/mail/vf-%5Babc%5D-def";
        assert_eq!(event(google, "", url).unwrap()["value"], url);
        assert!(event(google, "", &format!("{url}.other.example")).is_none());
        assert!(event("other@example.org", "", url).is_none());
        assert_eq!(
            event(
                "forwarder@example.org",
                "FW: Your pAutofill setup code",
                "Your pAutofill setup code is 010010"
            )
            .unwrap()["kind"],
            "setup-code"
        );
    }
}

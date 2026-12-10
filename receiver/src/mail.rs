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
// A code alone on its line under a sentence that names it and ends in a colon ("Here is the
// security code needed to log in:", then "ab12cd34"). Only this form may hold letters.
static ON_ITS_LINE: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?im)^([^\n]*\b(?:verification code|security code|one[- ]time (?:code|password)|login code|sign[- ]in code|passcode|OTP|code)\b[^\n]{0,80}):[ \t]*\n(?:[ \t]*\n){0,6}[ \t]*([A-Za-z0-9]{4,8})[ \t]*$",
    )
});
static NOT_A_LOGIN: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)promo|coupon|discount|gift|voucher|referral|invite|postal|zip"));
static BREAKS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)<br\s*/?>|</(?:p|div|td|tr|li|h[1-6])>"));
/// 4 to 8 letters and digits with at least one digit, the shape every surface accepts.
pub fn code_shaped(value: &str) -> bool {
    (4..=8).contains(&value.len())
        && value.bytes().all(|b| b.is_ascii_alphanumeric())
        && value.bytes().any(|b| b.is_ascii_digit())
}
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
    let mut code: Option<&str> = None;
    for re in [&*BEFORE, &*AFTER] {
        for c in re.captures_iter(&content) {
            let value = c.get(1)?.as_str();
            if code.is_some_and(|x| x != value) {
                return None;
            }
            code = Some(value)
        }
    }
    let lines = format!(
        "{text}\n{}",
        TAG.replace_all(&BREAKS.replace_all(&html, "$0\n"), "")
    )
    .replace("\r\n", "\n")
    .replace('\r', "\n");
    for c in ON_ITS_LINE.captures_iter(&lines) {
        let value = c.get(2)?.as_str();
        if NOT_A_LOGIN.is_match(&c[1]) || !code_shaped(value) {
            continue;
        }
        if code.is_some_and(|x| x != value) {
            return None;
        }
        code = Some(value)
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
    fn finds_a_code_alone_on_its_line() {
        let body = "Dear customer,\r\n\r\nHere is the security code needed to log into your account:\r\n\r\nab12cd34\r\n\r\nWe sent you this message because a device logged in.";
        assert_eq!(
            event("s@example.org", "Session Verification", body).unwrap()["value"],
            "ab12cd34"
        );
        let html =
            "Here is the security code needed to log in:\n<br/><br/>\nab12cd34\n<br/><br/>\nThanks";
        let raw = format!(
            "From: s@example.org\r\nSubject: Sign in\r\nContent-Type: text/html\r\n\r\n{html}"
        );
        assert_eq!(parse(raw.as_bytes()).unwrap()["value"], "ab12cd34");
        assert_eq!(
            event("s@example.org", "", "Your verification code:\n\n482913").unwrap()["value"],
            "482913"
        );
    }
    #[test]
    fn leaves_words_promos_and_conflicts_alone() {
        assert!(event("s@example.org", "", "Your security code:\n\nwelcome").is_none());
        assert!(event("s@example.org", "", "Your promo code:\n\nSAVE20").is_none());
        assert!(
            event(
                "s@example.org",
                "",
                "Your login code:\n\nab12cd34\n\ncode: 123456"
            )
            .is_none()
        );
        assert!(event("s@example.org", "", "Security code needed below\nab12cd34").is_none());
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

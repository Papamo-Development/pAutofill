//! The picker's lists: authenticators used here before, SMS codes, email codes, then the other
//! authenticators in the order `pautofill_core::usage` gives them.

use std::{collections::HashSet, fmt};

use pautofill_core::totp;

use super::state::{HeldCode, State};

/// One row in the picker.
#[derive(Clone, PartialEq, Eq)]
pub struct PickerRow {
    /// The authenticator id, or an id for the SMS or email code.
    pub id: String,
    /// The issuer or sender.
    pub name: String,
    /// The account label, or where the code came from: for an email, the inbox when known.
    pub detail: String,
    pub code: String,
    /// When the code stops being valid, in milliseconds since the Unix epoch.
    pub expires_ms: i64,
    /// The authenticator's period in seconds; `None` for SMS and email codes.
    pub period: Option<u32>,
    /// When the code arrived, or when the authenticator was last used in this context, in
    /// milliseconds since the Unix epoch; `None` for an authenticator not used here. The
    /// picker orders its recent rows by this.
    pub at_ms: Option<i64>,
}

impl fmt::Debug for PickerRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PickerRow")
            .field("id", &self.id)
            .field("expires_ms", &self.expires_ms)
            .field("period", &self.period)
            .finish_non_exhaustive()
    }
}

/// The picker's four lists, in the order they are shown.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PickerData {
    /// Authenticators used in this context before, most recent first.
    pub recent: Vec<PickerRow>,
    /// SMS codes, newest first.
    pub sms: Vec<PickerRow>,
    /// Email codes, newest first.
    pub email: Vec<PickerRow>,
    /// The remaining authenticators: linked to this context, then by last use anywhere, then
    /// by name.
    pub totp: Vec<PickerRow>,
}

fn totp_row(entry: &totp::Entry, now_ms: i64, used: Option<u64>) -> PickerRow {
    let code = totp::generate(entry, now_ms);
    let (name, account) = super::split_label(&entry.name);
    let detail = account
        .or_else(|| {
            entry
                .sites
                .first()
                .map(|s| s.trim_start_matches("https://").to_owned())
        })
        .unwrap_or_default();
    PickerRow {
        id: entry.id.clone(),
        name,
        detail,
        code: code.code,
        expires_ms: code.expires_ms,
        period: Some(entry.period),
        at_ms: used.and_then(|at| i64::try_from(at).ok()),
    }
}

fn held_rows(codes: &[HeldCode], detail: &str, now_ms: i64) -> Vec<PickerRow> {
    let mut live: Vec<&HeldCode> = codes.iter().filter(|c| c.expires > now_ms).collect();
    live.sort_by_key(|c| std::cmp::Reverse(c.received));
    live.into_iter()
        .map(|c| PickerRow {
            id: c.id.clone(),
            name: c.name.clone(),
            detail: c.inbox.clone().unwrap_or_else(|| detail.to_owned()),
            code: c.code.clone(),
            expires_ms: c.expires,
            period: None,
            at_ms: Some(c.received),
        })
        .collect()
}

/// Builds the lists for `context` at `now_ms`.
pub fn build(state: &State, context: &str, now_ms: i64) -> PickerData {
    let linked: HashSet<String> = state
        .entries
        .iter()
        .filter(|e| e.sites.iter().any(|s| s == context))
        .map(|e| e.id.clone())
        .collect();
    let ordered = state.usage.order(context, &state.entries, &linked);
    // `order` puts entries used in this context first, most recent first.
    let (recent, rest): (Vec<_>, Vec<_>) = ordered
        .into_iter()
        .partition(|e| state.usage.last_in(context, &e.id).is_some());
    PickerData {
        recent: recent
            .into_iter()
            .map(|e| totp_row(e, now_ms, state.usage.last_in(context, &e.id)))
            .collect(),
        sms: held_rows(&state.sms_codes, "Text message", now_ms),
        email: held_rows(&state.email_codes, "Email", now_ms),
        totp: rest
            .into_iter()
            .map(|e| totp_row(e, now_ms, None))
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pautofill_core::vault::Row;

    fn row(n: u8, name: &str, sites: &[&str]) -> Row {
        Row {
            id: format!("00000000-0000-4000-8000-{n:012}"),
            uri: format!("otpauth://totp/{name}?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ"),
            sites: sites.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    fn held(id: &str, received: i64, expires: i64) -> HeldCode {
        HeldCode {
            id: id.into(),
            name: "Bank".into(),
            inbox: (id == "tagged").then(|| "me@work.example".into()),
            code: "123456".into(),
            received,
            expires,
        }
    }

    fn ids(rows: &[PickerRow]) -> Vec<&str> {
        rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn lists_in_order() {
        let mut state = State {
            rows: vec![
                row(1, "Zeta", &[]),
                row(2, "Alpha:ana", &[]),
                row(3, "beta", &["https://vpn.example.com"]),
                row(4, "Gamma", &[]),
            ],
            ..State::default()
        };
        state.reparse();
        let id = |n: u8| format!("00000000-0000-4000-8000-{n:012}");
        state.usage.record("app", &id(4), 100);
        state.usage.record("app", &id(1), 200);
        state.usage.record("other", &id(3), 999);
        state.sms_codes = vec![
            held("old", 1, 10_000),
            held("new", 2, 10_000),
            held("gone", 3, 5),
        ];
        state.email_codes = vec![held("mail", 2, 10_000), held("tagged", 1, 10_000)];

        let data = build(&state, "app", 1_000);
        let recent_ids = ids(&data.recent);
        assert_eq!(recent_ids, [id(1).as_str(), id(4).as_str()]);
        assert_eq!(ids(&data.sms), ["new", "old"]);
        assert_eq!(ids(&data.email), ["mail", "tagged"]);
        // An email says which connected inbox it came to, when it came through its address.
        assert_eq!(data.email[0].detail, "Email");
        assert_eq!(data.email[1].detail, "me@work.example");
        // Not used here: last use anywhere (3), then by name (Alpha).
        assert_eq!(ids(&data.totp), [id(3).as_str(), id(2).as_str()]);
        let alpha = &data.totp[1];
        assert_eq!(
            (alpha.name.as_str(), alpha.detail.as_str()),
            ("Alpha", "ana")
        );
        assert_eq!(alpha.period, Some(30));
        assert_eq!(alpha.code.len(), 6);
        assert_eq!(alpha.expires_ms, 30_000);
        assert_eq!(data.sms[0].period, None);
        assert_eq!(data.totp[0].detail, "vpn.example.com");

        // A context an entry is linked to puts it first among the rest.
        let linked = build(&state, "https://vpn.example.com", 1_000);
        assert_eq!(linked.recent, []);
        assert_eq!(linked.totp[0].id, id(3));
        assert!(!format!("{linked:?}").contains("123456"));
    }
}

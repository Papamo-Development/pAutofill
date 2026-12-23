//! Is the phone still sending texts to pSMS? iOS sometimes turns the Shortcuts automation off
//! without saying so, and text message codes then quietly stop arriving. pSMS keeps when each
//! phone last sent a text and last checked in; this reads that report and turns it into a
//! warning, as `extension/health.js` does, by the same rules as the pSMS inbox.
//!
//! The report holds times and a count, never a message.

use std::time::Duration;

use serde_json::Value;

use crate::{http, sms::SmsError};

/// Where the warning's "How to fix" leads.
pub const GUIDE: &str = "https://www.papamo.dev/docs/sms/phone-health";
/// How long a report is kept before asking again.
pub const FRESH: Duration = Duration::from_secs(10 * 60);
/// How long a closed warning stays away.
pub const PAUSE: Duration = Duration::from_secs(24 * 60 * 60);
const TIMEOUT: Duration = Duration::from_secs(4);

/// Which sign a warning rests on, from most to least certain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// pSMS for Mac saw a text in Messages that the phone never sent.
    Missed,
    /// The phone's daily check-in is over 26 hours old.
    Checkin,
    /// No texts for 36 hours from a phone that usually sends a couple a day.
    Quiet,
}

impl Kind {
    /// The name the extension uses.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Missed => "missed",
            Self::Checkin => "checkin",
            Self::Quiet => "quiet",
        }
    }
}

/// What to tell the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub kind: Kind,
    pub title: String,
    pub detail: String,
}

fn hours(seconds: f64) -> String {
    format!("{:.0}", (seconds / 3600.0).floor())
}

/// The warning for a report of `/otp/health`, if the phone looks stopped. `now` is in seconds
/// since the Unix epoch, like the report's times.
pub fn warning(report: &Value, now: f64) -> Option<Warning> {
    let phones = report["phones"].as_array().map_or(&[][..], Vec::as_slice);
    let newest = phones
        .iter()
        .filter_map(|p| p["last_message_at"].as_f64())
        .reduce(f64::max);
    if let Some(missed) = report["missed_at"].as_f64()
        && newest.is_none_or(|newest| newest < missed)
    {
        return Some(Warning {
            kind: Kind::Missed,
            title: "Your iPhone stopped sending texts".to_owned(),
            detail: "A text reached your Mac but not pSMS, so its code can't be filled.".to_owned(),
        });
    }
    let late = phones
        .iter()
        .filter_map(|p| p["checked_in_at"].as_f64())
        .filter(|t| now - t > 26.0 * 3600.0)
        .reduce(f64::max);
    if let Some(late) = late {
        return Some(Warning {
            kind: Kind::Checkin,
            title: format!(
                "Your iPhone hasn't checked in for {} hours",
                hours(now - late)
            ),
            detail: "iOS may have turned its automations off, so text message codes won't arrive."
                .to_owned(),
        });
    }
    let usual = report["recent_messages_7d"].as_f64().unwrap_or(0.0) >= 14.0;
    match newest {
        Some(newest) if usual && now - newest > 36.0 * 3600.0 => Some(Warning {
            kind: Kind::Quiet,
            title: format!("No texts from your iPhone in {} hours", hours(now - newest)),
            detail: "That's unusual for you. If you've had texts since, check the automation."
                .to_owned(),
        }),
        _ => None,
    }
}

/// Whether a warning of `kind` shows at `now_ms`, given the one that was last closed and when:
/// a closed warning comes back after [`PAUSE`], or at once when a different one takes its place.
pub fn visible(kind: Kind, dismissed: Option<(Kind, u64)>, now_ms: u64) -> bool {
    !dismissed.is_some_and(|(closed, at)| {
        closed == kind && u128::from(now_ms.saturating_sub(at)) < PAUSE.as_millis()
    })
}

/// `GET {server}/otp/health` with the pairing token. A server older than this answers 404.
pub async fn report(
    client: &reqwest::Client,
    server: &str,
    token: &str,
) -> Result<Value, SmsError> {
    let response = client
        .get(http::join(server, "/otp/health"))
        .bearer_auth(token)
        .timeout(TIMEOUT)
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(SmsError::Status(response.status().as_u16()));
    }
    Ok(response.json().await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_closed_warning_returns_after_a_day_or_when_it_changes() {
        let day = u64::try_from(PAUSE.as_millis()).unwrap();
        assert!(visible(Kind::Checkin, None, 5));
        assert!(!visible(
            Kind::Checkin,
            Some((Kind::Checkin, 5)),
            5 + day - 1
        ));
        assert!(visible(Kind::Checkin, Some((Kind::Checkin, 5)), 5 + day));
        assert!(visible(Kind::Missed, Some((Kind::Checkin, 5)), 6));
        // A clock set back does not bring it back early.
        assert!(!visible(Kind::Quiet, Some((Kind::Quiet, 500)), 5));
    }
}

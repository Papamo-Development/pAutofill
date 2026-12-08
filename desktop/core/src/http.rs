//! The HTTP client every module uses.

use std::time::Duration;

use reqwest::{Client, redirect::Policy};

/// A client that, like the extension's `fetch(..., {redirect: "error"})`, never follows
/// redirects: a redirect arrives as a non-success status and is refused by the caller.
pub fn client() -> Result<Client, reqwest::Error> {
    Client::builder()
        .redirect(Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .user_agent(concat!("pautofill-desktop/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Joins a base URL and a path without doubling the slash.
pub(crate) fn join(base: &str, path: &str) -> String {
    format!("{}{path}", base.trim_end_matches('/'))
}

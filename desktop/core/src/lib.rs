//! Logic shared by the pAutofill desktop app: authenticator codes, pVault and email codes, the
//! encrypted authenticator vault, the logins it shares with the browser extension and the
//! bridge protocol between the two. No user interface and no system-specific calls.
//!
//! Every port here matches the extension's JavaScript on the same input; the tests in
//! `tests/vectors.rs` check that against output of the extension's own code.
//!
//! Nothing in this crate logs. Types that hold codes, keys, tokens or message text redact them
//! in their `Debug` output.

mod crypto;
mod js;

pub mod bridge;
pub mod email;
pub mod health;
pub mod http;
pub mod import;
pub mod otp;
pub mod session;
pub mod sms;
pub mod sse;
pub mod totp;
pub mod update;
pub mod usage;
pub mod vault;

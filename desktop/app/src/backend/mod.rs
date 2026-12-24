//! The desktop app's UI-free backend: logins, SMS and email codes, authenticator entries with
//! vault sync, and the loopback bridge to the browser extension.
//!
//! [`Backend`] owns a Tokio runtime on its own threads and all state. The UI calls its methods
//! from the main thread; none of them waits on the network. Network work runs on the runtime and
//! reports back through [`Event`]s from [`Backend::subscribe`], after which the UI reads a fresh
//! [`Snapshot`] or [`PickerData`].
//!
//! Nothing here logs. Codes, secrets, tokens, senders and message bodies stay out of `Debug`.

mod bridge;
mod lock;
pub use lock::UnlockWith;
mod login;
mod picker;
mod recovery;
mod sources;
mod state;
mod store;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use pautofill_core::{
    bridge as protocol, email, health,
    session::{Account, HOSTED_SMS_SERVER, Pair},
    totp,
    vault::Row,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::{
    runtime::{Handle, Runtime},
    sync::{Notify, broadcast, watch},
    task::JoinHandle,
};

pub use picker::PickerData;
#[allow(unused_imports, reason = "named by the picker UI")]
pub use picker::PickerRow;
use state::{Login, SmsSession, State};
pub use store::{KeyringStore, Store, StoreError};

/// How long a browser's connection request waits for an answer.
pub const ASK_LIFETIME: Duration = Duration::from_secs(120);
/// How often authenticators are synced with the cloud vault without a local change.
pub const VAULT_INTERVAL: Duration = Duration::from_secs(300);
/// SMS and email codes are kept in memory for this long at most.
pub const CODE_LIFETIME_MS: i64 = 300_000;
/// At most this many connection requests wait at once.
const MAX_PENDING_ASKS: usize = 3;

/// Something the UI may want to react to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// Something a [`Snapshot`] or the picker shows has changed; read them again.
    Changed,
    /// A browser asked to connect. Answer with [`Backend::approve`].
    ApprovalRequested {
        /// The request id for [`Backend::approve`].
        id: String,
        /// The extension's origin, such as `chrome-extension://abc…`.
        origin: String,
        /// Which browser family the origin belongs to.
        kind: BrowserKind,
    },
    /// A new SMS or email code arrived. The code itself is in [`Backend::codes`].
    Code {
        /// Where it came from.
        source: CodeSource,
    },
}

/// Where a one-time code came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeSource {
    /// A text message through pVault.
    Sms,
    /// An email through the pAutofill receiver.
    Email,
}

/// The browser family of an extension origin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserKind {
    /// `chrome-extension://`: Chrome, Edge, Brave and other Chromium browsers.
    Chrome,
    /// `moz-extension://`: Firefox.
    Firefox,
    /// `safari-web-extension://`: Safari.
    Safari,
}

impl BrowserKind {
    /// The family of an extension `origin`, or `None` for anything else.
    pub fn of(origin: &str) -> Option<Self> {
        if origin.starts_with("chrome-extension://") {
            Some(Self::Chrome)
        } else if origin.starts_with("moz-extension://") {
            Some(Self::Firefox)
        } else if origin.starts_with("safari-web-extension://") {
            Some(Self::Safari)
        } else {
            None
        }
    }
}

/// The Papamo account the app is signed in to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountInfo {
    pub username: String,
    /// The Papamo account id.
    pub subject: String,
    /// Whether the account has Papamo Plus (5,000 authenticators instead of 5).
    pub plus: bool,
    /// True when the login came from this app's own sign-in, false when taken from a browser.
    pub own: bool,
}

/// Text message codes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SmsState {
    /// No pVault inbox: sign in with Papamo or connect a self-hosted pVault.
    #[default]
    NotConnected,
    /// Signed in, but the archive needs the recovery words or kit to open messages.
    Locked,
    /// Messages can be opened.
    Ready {
        /// The pVault server.
        server: String,
        /// True for a self-hosted pVault rather than papamo.dev.
        self_hosted: bool,
        /// True while the arrival stream is open.
        live: bool,
    },
}

/// Email codes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum EmailState {
    /// Needs a Papamo sign-in.
    #[default]
    NotConnected,
    /// Opening the stream.
    Connecting,
    /// Receiving codes sent to `address`.
    Listening {
        /// The account's forwarding address.
        address: String,
    },
}

/// One authenticator entry, without its secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatorInfo {
    pub id: String,
    /// The issuer, or the whole label when it has no `Issuer:account` form.
    pub name: String,
    /// The account part of an `Issuer:account` label.
    pub account: Option<String>,
    /// Linked HTTPS origins.
    pub sites: Vec<String>,
    /// Always true in the app: every entry here can be shared with the extension and the vault.
    pub exportable: bool,
}

/// A browser connected over the bridge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowserInfo {
    pub id: String,
    pub kind: BrowserKind,
    pub origin: String,
    /// When it was allowed, in milliseconds since the Unix epoch.
    pub first_seen_ms: i64,
}

/// A browser waiting for [`Backend::approve`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestInfo {
    pub id: String,
    pub origin: String,
    pub kind: BrowserKind,
    /// How long it has waited.
    pub age: Duration,
}

/// The phone has stopped sending texts to pSMS, so text message codes are not arriving.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhoneWarning {
    pub title: String,
    /// What it means and how to turn the automation back on.
    pub detail: String,
}

/// The latest problem per area, for Settings. `None` when the area is fine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Errors {
    pub sign_in: Option<String>,
    /// Why the last unlock failed.
    pub unlock: Option<String>,
    pub sms: Option<String>,
    pub email: Option<String>,
    pub vault: Option<String>,
    pub bridge: Option<String>,
    pub storage: Option<String>,
}

/// Counts for Settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// SMS codes held now.
    pub sms_codes: usize,
    /// Email codes held now.
    pub email_codes: usize,
    pub authenticators: usize,
    /// The plan's authenticator limit (5 on Free, 5,000 on Plus) while a Papamo account is
    /// signed in. None for a self-hosted setup, whose entries stay on this computer.
    pub authenticator_limit: Option<usize>,
    pub browsers: usize,
    pub requests: usize,
}

/// What the UI shows, read at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent switches and flags, not the states of one thing"
)]
pub struct Snapshot {
    pub account: Option<AccountInfo>,
    pub sms: SmsState,
    pub email: EmailState,
    /// Connected inboxes, each with its connector address.
    pub inboxes: Vec<email::Inbox>,
    /// True while a sign-in waits for the browser.
    pub signing_in: bool,
    /// The last successful vault sync, in milliseconds since the Unix epoch.
    pub vault_synced_ms: Option<i64>,
    pub authenticators: Vec<AuthenticatorInfo>,
    pub browsers: Vec<BrowserInfo>,
    pub requests: Vec<RequestInfo>,
    /// The bridge port when listening.
    pub bridge_port: Option<u16>,
    pub counts: Counts,
    pub errors: Errors,
    /// Set while the phone looks stopped and the warning has not been closed.
    pub phone_warning: Option<PhoneWarning>,
    /// True while pAutofill is locked. Settings then shows only the lock screen.
    pub locked: bool,
    /// True while a password is being checked.
    pub unlocking: bool,
    /// What unlocks it.
    pub unlock_with: lock::UnlockWith,
    /// Whether there is anything to lock, and something that can unlock it.
    pub can_lock: bool,
}

/// Settings the UI wires to the system.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent switches and flags, not the states of one thing"
)]
pub struct Settings {
    /// The picker hotkey, such as `ctrl+alt+space`.
    pub hotkey: String,
    /// Whether the app starts when you log in. On unless turned off. Stored under a new name:
    /// the old `open_at_login` was never applied, so settings saved with it start with this on.
    #[serde(default = "yes", rename = "start_at_login")]
    pub open_at_login: bool,
    /// Whether `open_at_login` has been given to the system once. After that the system's own
    /// list is what counts, so turning it off there sticks.
    #[serde(default)]
    pub login_applied: bool,
    /// Whether pAutofill's icon shows in the menu bar (the notification area on Windows).
    #[serde(default = "yes")]
    pub menu_bar: bool,
    /// Whether Touch ID or Windows Hello can unlock pAutofill instead of the Papamo password.
    /// Off unless turned on.
    #[serde(default)]
    pub quick_unlock: bool,
    /// The Papamo username last signed in with, to fill in the sign-in page.
    #[serde(default)]
    pub last_username: Option<String>,
    /// The phone warning that was last closed (`health::Kind::as_str`) and when, in
    /// milliseconds since the Unix epoch. It stays away for a day.
    #[serde(default)]
    pub phone_warning_closed: Option<(String, i64)>,
}

const fn yes() -> bool {
    true
}

/// The default picker hotkey.
pub const DEFAULT_HOTKEY: &str = "ctrl+alt+space";

impl Default for Settings {
    fn default() -> Self {
        Self {
            hotkey: DEFAULT_HOTKEY.to_owned(),
            open_at_login: true,
            login_applied: false,
            menu_bar: true,
            quick_unlock: false,
            last_username: None,
            phone_warning_closed: None,
        }
    }
}

/// Knobs tests change; [`Config::default`] is the real app.
#[derive(Clone)]
pub(crate) struct Config {
    /// The bridge port; 0 picks a free one.
    pub bridge_port: u16,
    pub login_page: String,
    /// Opens a URL in the system browser; returns false when it could not.
    pub open_url: Arc<dyn Fn(&str) -> bool + Send + Sync>,
    pub ask_lifetime: Duration,
    pub vault_interval: Duration,
    /// Whether to run the SMS, email and vault network loops.
    pub sources: bool,
    /// Where the app signs in with a password and checks it to unlock.
    pub password_api: String,
    /// How long pAutofill stays unlocked without use.
    pub idle_lock: Duration,
    /// Whether the screen is locked now.
    pub screen_locked: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Whether the system can confirm who is at the computer, asked once at start.
    pub can_confirm_owner: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            bridge_port: protocol::DEFAULT_PORT,
            login_page: login::LOGIN_PAGE.to_owned(),
            open_url: Arc::new(|url| open::that_detached(url).is_ok()),
            ask_lifetime: ASK_LIFETIME,
            vault_interval: VAULT_INTERVAL,
            sources: true,
            password_api: login::PASSWORD_API.to_owned(),
            idle_lock: lock::IDLE,
            screen_locked: Arc::new(crate::platform::screen_locked),
            can_confirm_owner: Arc::new(crate::platform::can_confirm_owner),
        }
    }
}

/// What to write after a change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Login,
    Rows,
    Browsers,
    Meta,
    Usage,
    Settings,
}

/// State and channels shared by the handle, the bridge and the network loops.
pub(crate) struct Shared {
    handle: Handle,
    store: Arc<dyn Store>,
    config: Config,
    client: reqwest::Client,
    state: Mutex<State>,
    /// Serializes writes so the last one written reflects the latest state.
    write: Mutex<()>,
    subscribers: Mutex<Vec<UnboundedSender<Event>>>,
    /// Events for browsers on `/v1/events`.
    bridge: broadcast::Sender<bridge::Outgoing>,
    /// Bumped when the pairing changes, to restart the SMS loop.
    sms_watch: watch::Sender<u64>,
    /// Bumped when the account changes, to restart the email loop.
    email_watch: watch::Sender<u64>,
    /// Wakes the vault loop.
    vault_now: Notify,
    /// The sign-in waiting for the browser, and the login link it opened.
    sign_in: Mutex<Option<(JoinHandle<()>, String)>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Milliseconds since the Unix epoch.
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// Lowercase hex.
pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

pub(crate) fn is_lower_hex(s: &str, len: usize) -> bool {
    s.len() == len && s.bytes().all(|b| matches!(b, b'a'..=b'f' | b'0'..=b'9'))
}

pub(crate) fn random<const N: usize>() -> Result<[u8; N], getrandom::Error> {
    let mut out = [0; N];
    getrandom::fill(&mut out)?;
    Ok(out)
}

/// Lowercase hex SHA-256, used for bridge token digests.
pub(crate) fn digest(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

pub(crate) fn join(base: &str, path: &str) -> String {
    format!("{}{path}", base.trim_end_matches('/'))
}

/// The server forms the extension accepts for a pairing: HTTPS, or HTTP on 127.0.0.1, with no
/// credentials, query, fragment or trailing slash (`validServer` in `extension/bridge.js`).
pub(crate) fn valid_server(value: &str) -> bool {
    if value.ends_with('/') {
        return false;
    }
    url::Url::parse(value).is_ok_and(|u| {
        u.username().is_empty()
            && u.password().is_none()
            && u.query().is_none()
            && u.fragment().is_none()
            && u.as_str().trim_end_matches('/') == value
            && (u.scheme() == "https"
                || (u.scheme() == "http" && u.host_str() == Some("127.0.0.1")))
    })
}

/// A pairing the extension would accept (`validPair` in `extension/bridge.js`).
pub(crate) fn valid_pair(pair: &Pair) -> bool {
    pair.token.len() == 64
        && pair.token.bytes().all(|b| b.is_ascii_hexdigit())
        && (is_lower_hex(&pair.key, 64)
            || pair.key.chars().count() == 32 && !pair.key.chars().any(char::is_whitespace))
        && valid_server(&pair.server)
        && (pair.server != HOSTED_SMS_SERVER
            || pair.subject.as_deref().is_some_and(|s| !s.is_empty()))
}

/// Splits an `Issuer:account` label.
fn split_label(name: &str) -> (String, Option<String>) {
    match name.split_once(':') {
        Some((issuer, account)) if !issuer.trim().is_empty() && !account.trim().is_empty() => {
            (issuer.trim().to_owned(), Some(account.trim().to_owned()))
        }
        _ => (name.to_owned(), None),
    }
}

impl Shared {
    fn with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        f(&mut lock(&self.state))
    }

    fn emit(&self, event: &Event) {
        lock(&self.subscribers).retain(|tx| tx.unbounded_send(event.clone()).is_ok());
    }

    fn changed(&self) {
        self.emit(&Event::Changed);
    }

    fn tell_browsers(&self, event: protocol::Event) {
        let _ = self.bridge.send(bridge::Outgoing::Event(event));
    }

    fn set_error(
        &self,
        pick: impl FnOnce(&mut Errors) -> &mut Option<String>,
        value: Option<String>,
    ) {
        let changed = self.with(|s| {
            let slot = pick(&mut s.errors);
            let changed = *slot != value;
            *slot = value;
            changed
        });
        if changed {
            self.changed();
        }
    }

    fn load(&self) {
        fn parse<T: serde::de::DeserializeOwned + Default>(text: Option<String>) -> T {
            text.and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default()
        }
        let secret = |name| self.store.secret(name);
        let file = |name| self.store.file(name).ok().flatten();
        let login = secret(state::SECRET_LOGIN);
        let rows = secret(state::SECRET_AUTHENTICATORS);
        let browsers = secret(state::SECRET_BROWSERS);
        let mut s = lock(&self.state);
        s.secrets_loaded = login.is_ok() && rows.is_ok() && browsers.is_ok();
        if !s.secrets_loaded {
            s.errors.storage = Some(StoreError::Keychain.to_string());
        }
        s.login = parse(login.ok().flatten());
        s.rows = parse(rows.ok().flatten());
        s.browsers = parse(browsers.ok().flatten());
        s.meta = parse(file(state::FILE_META));
        s.usage = parse(file(state::FILE_USAGE));
        s.settings = parse(file(state::FILE_SETTINGS));
        s.reparse();
        s.can_confirm_owner = (self.config.can_confirm_owner)();
        // Starts locked whenever there is something to protect.
        lock::lock(&mut s);
    }

    fn save(&self, items: &[Item]) {
        let _writing = lock(&self.write);
        let (secrets_loaded, out) = self.with(|s| {
            let json = |v: &dyn erased::Json| zeroize::Zeroizing::new(v.json());
            let out: Vec<(Item, zeroize::Zeroizing<String>)> = items
                .iter()
                .map(|&item| {
                    let text = match item {
                        Item::Login => json(&s.login),
                        Item::Rows => json(&s.rows),
                        Item::Browsers => json(&s.browsers),
                        Item::Meta => json(&s.meta),
                        Item::Usage => json(&s.usage),
                        Item::Settings => json(&s.settings),
                    };
                    (item, text)
                })
                .collect();
            (s.secrets_loaded, out)
        });
        let mut error = None;
        for (item, text) in out {
            let result = match item {
                Item::Login | Item::Rows | Item::Browsers if !secrets_loaded => {
                    Err(StoreError::Keychain)
                }
                Item::Login => self.store.set_secret(state::SECRET_LOGIN, Some(&text)),
                Item::Rows => self
                    .store
                    .set_secret(state::SECRET_AUTHENTICATORS, Some(&text)),
                Item::Browsers => self.store.set_secret(state::SECRET_BROWSERS, Some(&text)),
                Item::Meta => self.store.set_file(state::FILE_META, &text),
                Item::Usage => self.store.set_file(state::FILE_USAGE, &text),
                Item::Settings => self.store.set_file(state::FILE_SETTINGS, &text),
            };
            if let Err(e) = result {
                error = Some(e.to_string());
            }
        }
        if let Some(error) = error {
            self.set_error(|e| &mut e.storage, Some(error));
        }
    }

    /// Changes the login, then saves it, restarts whatever depends on the changed parts and
    /// tells the UI and the browsers.
    fn change_login<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let (result, pair_changed, account_changed, any) = self.with(|s| {
            let before = s.login.clone();
            let result = f(s);
            let pair_changed = before.pair != s.login.pair;
            let account_changed = before.account != s.login.account
                || before.autofill_server != s.login.autofill_server;
            if pair_changed {
                s.sms_codes.clear();
                s.sms_live = false;
                s.errors.sms = None;
                s.phone_health = None;
            }
            if account_changed {
                s.email_codes.clear();
                s.latest_email = None;
                if before.subject() != s.login.subject() {
                    s.email_address = None;
                    s.inboxes.clear();
                }
                s.errors.email = None;
                s.errors.vault = None;
            }
            (result, pair_changed, account_changed, before != s.login)
        });
        if any {
            self.save(&[Item::Login]);
            if pair_changed {
                self.sms_watch.send_modify(|n| *n += 1);
            }
            if account_changed {
                self.email_watch.send_modify(|n| *n += 1);
            }
            if pair_changed || account_changed {
                self.vault_now.notify_one();
                self.tell_browsers(protocol::Event::Session);
            }
            self.changed();
        }
        result
    }

    /// Changes the authenticator rows. When `f` succeeds and the rows differ, the revision goes
    /// up, the rows are saved, and the browsers and the vault loop are told.
    fn change_rows<R, E>(&self, f: impl FnOnce(&mut State) -> Result<R, E>) -> Result<R, E> {
        let (result, changed) = self.with(|s| {
            let before = s.rows.clone();
            let result = f(s);
            let changed = result.is_ok() && before != s.rows;
            if changed {
                s.meta.revision += 1;
                s.reparse();
                let ids: Vec<&str> = s.rows.iter().map(|r| r.id.as_str()).collect();
                let mut usage = std::mem::take(&mut s.usage);
                usage.forget_missing(&ids);
                s.usage = usage;
            }
            (result, changed)
        });
        if changed {
            self.save(&[Item::Rows, Item::Meta, Item::Usage]);
            self.tell_browsers(protocol::Event::Authenticators);
            self.vault_now.notify_one();
            self.changed();
        }
        result
    }

    /// Takes in an email code from the receiver: held for the picker and sent to browsers.
    fn receive_email(&self, event: &email::Event, expires: i64) {
        let code = &event.value;
        let now = now_ms();
        let expires = expires.min(now + CODE_LIFETIME_MS);
        if expires <= now {
            return;
        }
        let told = protocol::EmailCode {
            code: code.clone(),
            expires,
            sender: event.sender.clone(),
            inbox: event.inbox.clone(),
        };
        let fresh = self.with(|s| {
            if s.email_codes
                .iter()
                .any(|c| c.code == *code && c.expires == expires)
            {
                return false;
            }
            let id = random::<8>().map_or_else(|_| now.to_string(), |b| hex(&b));
            s.email_codes.push(picker_email(id, event, now, expires));
            s.latest_email = Some(told.clone());
            true
        });
        if fresh {
            self.tell_browsers(protocol::Event::Email(told));
            self.emit(&Event::Code {
                source: CodeSource::Email,
            });
            self.changed();
        }
    }
}

fn picker_email(id: String, event: &email::Event, now: i64, expires: i64) -> state::HeldCode {
    state::HeldCode {
        id,
        name: event
            .sender
            .as_deref()
            .filter(|s| !s.is_empty())
            .map_or_else(|| "Email".to_owned(), |s| s.chars().take(200).collect()),
        inbox: event.inbox.clone(),
        code: event.value.clone(),
        received: now,
        expires,
    }
}

/// Serializing different stored shapes through one function.
mod erased {
    pub trait Json {
        fn json(&self) -> String;
    }
    impl<T: serde::Serialize> Json for T {
        fn json(&self) -> String {
            serde_json::to_string(self).expect("stored state serializes")
        }
    }
}

/// Shuts the runtime down without waiting when the last handle goes.
struct RuntimeGuard(Option<Runtime>);

impl Drop for RuntimeGuard {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

/// The backend. Cheap to clone; every clone is the same backend.
#[derive(Clone)]
pub struct Backend {
    shared: Arc<Shared>,
    _runtime: Arc<RuntimeGuard>,
}

impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Backend").finish_non_exhaustive()
    }
}

impl Backend {
    /// Starts the backend with secrets in the system keychain and plain files in `data_dir`,
    /// the bridge on `127.0.0.1:47835` and the network loops running.
    pub fn start(data_dir: PathBuf) -> Self {
        Self::start_with(Arc::new(KeyringStore::new(data_dir)), Config::default())
    }

    pub(crate) fn start_with(store: Arc<dyn Store>, config: Config) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("pautofill-backend")
            .enable_all()
            .build()
            .expect("the backend runtime starts");
        let shared = Arc::new(Shared {
            handle: runtime.handle().clone(),
            store,
            config,
            client: pautofill_core::http::client().unwrap_or_default(),
            state: Mutex::new(State::default()),
            write: Mutex::new(()),
            subscribers: Mutex::new(Vec::new()),
            bridge: broadcast::channel(64).0,
            sms_watch: watch::channel(0).0,
            email_watch: watch::channel(0).0,
            vault_now: Notify::new(),
            sign_in: Mutex::new(None),
        });
        shared.load();
        {
            let _entered = runtime.enter();
            bridge::start(&shared);
            sources::start(&shared);
            lock::start(&shared);
        }
        Self {
            shared,
            _runtime: Arc::new(RuntimeGuard(Some(runtime))),
        }
    }

    /// A new stream of [`Event`]s. Each subscriber gets every event from now on.
    pub fn subscribe(&self) -> UnboundedReceiver<Event> {
        let (tx, rx) = unbounded();
        lock(&self.shared.subscribers).push(tx);
        rx
    }

    /// Everything Settings shows, at this moment.
    pub fn snapshot(&self) -> Snapshot {
        let now = now_ms();
        let lifetime = self.shared.config.ask_lifetime;
        self.shared.with(|s| {
            s.prune(now, lifetime);
            let login = &s.login;
            let account = login.account(now).map(|a| AccountInfo {
                username: a.username.clone(),
                subject: a.subject.clone(),
                plus: login.plus(now),
                own: login.own,
            });
            let sms = match (&login.pair, &login.sms) {
                (Some(pair), _) => SmsState::Ready {
                    server: pair.server.clone(),
                    self_hosted: pair.server != HOSTED_SMS_SERVER,
                    live: s.sms_live,
                },
                (None, Some(_)) => SmsState::Locked,
                (None, None) => SmsState::NotConnected,
            };
            let authenticators: Vec<AuthenticatorInfo> = s
                .entries
                .iter()
                .map(|e| {
                    let (name, account) = split_label(&e.name);
                    AuthenticatorInfo {
                        id: e.id.clone(),
                        name,
                        account,
                        sites: e.sites.clone(),
                        exportable: true,
                    }
                })
                .collect();
            let browsers: Vec<BrowserInfo> = s
                .browsers
                .iter()
                .map(|b| BrowserInfo {
                    id: b.id.clone(),
                    kind: BrowserKind::of(&b.origin).unwrap_or(BrowserKind::Chrome),
                    origin: b.origin.clone(),
                    first_seen_ms: b.first_seen,
                })
                .collect();
            let mut requests: Vec<RequestInfo> = s
                .asks
                .iter()
                .filter(|(_, a)| matches!(a.status, state::AskStatus::Pending))
                .map(|(id, a)| RequestInfo {
                    id: id.clone(),
                    origin: a.origin.clone(),
                    kind: BrowserKind::of(&a.origin).unwrap_or(BrowserKind::Chrome),
                    age: a.created.elapsed(),
                })
                .collect();
            requests.sort_by_key(|r| std::cmp::Reverse(r.age));
            Snapshot {
                counts: Counts {
                    sms_codes: s.sms_codes.len(),
                    email_codes: s.email_codes.len(),
                    authenticators: s.rows.len(),
                    authenticator_limit: state::entry_limit(login, now),
                    browsers: browsers.len(),
                    requests: requests.len(),
                },
                account,
                sms,
                email: if login.account(now).is_some() {
                    s.email.clone()
                } else {
                    EmailState::NotConnected
                },
                inboxes: if login.account(now).is_some() {
                    s.inboxes.clone()
                } else {
                    Vec::new()
                },
                signing_in: s.signing_in,
                vault_synced_ms: s.vault_synced,
                authenticators,
                browsers,
                requests,
                bridge_port: s.bridge_port,
                errors: s.errors.clone(),
                phone_warning: phone_warning(s, now),
                locked: s.locked,
                unlocking: s.unlocking,
                unlock_with: lock::unlock_with(s),
                can_lock: lock::worth_locking(s),
            }
        })
    }

    /// The picker's rows for `context` (an app identifier, or a page origin) at `now_ms`.
    /// Nothing while locked.
    pub fn codes(&self, context: &str, now_ms: i64) -> PickerData {
        self.shared.with(|s| {
            if s.locked {
                PickerData::default()
            } else {
                picker::build(s, context, now_ms)
            }
        })
    }

    /// The phone warning to show now, if any. Nothing while locked.
    pub fn phone_warning(&self) -> Option<PhoneWarning> {
        let now = now_ms();
        self.shared.with(|s| phone_warning(s, now))
    }

    /// Closes the phone warning that is showing. It stays away for a day, unless a different
    /// one takes its place.
    pub fn close_phone_warning(&self) {
        let now = now_ms();
        let closed = self.shared.with(|s| {
            let kind = s.phone_health.as_ref()?.kind.as_str().to_owned();
            s.settings.phone_warning_closed = Some((kind, now));
            Some(())
        });
        if closed.is_some() {
            self.shared.save(&[Item::Settings]);
            self.shared.changed();
        }
    }

    /// Whether pAutofill is locked.
    pub fn locked(&self) -> bool {
        self.shared.with(|s| s.locked)
    }

    /// Notes that pAutofill was used, which keeps it unlocked for another 10 minutes.
    pub fn touch(&self) {
        self.shared.with(|s| {
            if !s.locked {
                s.last_used = Some(std::time::Instant::now());
            }
        });
    }

    /// Locks now, if there is anything to lock.
    pub fn lock_now(&self) {
        if self.shared.with(lock::lock) {
            self.shared.changed();
        }
    }

    /// Unlocks after the system confirmed it is the computer's owner (Touch ID, Windows Hello or
    /// the computer's password). The caller has checked that.
    pub fn unlock_by_system(&self) {
        self.shared.with(lock::unlock);
        self.shared.changed();
    }

    /// Unlocks with the Papamo password: papamo.dev checks it belongs to the signed-in account.
    /// Progress shows in [`Snapshot::unlocking`], a refusal in [`Errors::unlock`].
    pub fn unlock_with_password(&self, password: &str) {
        let Some((username, subject)) = self.shared.with(|s| {
            let found = s
                .login
                .account
                .as_ref()
                .map(|a| a.username.clone())
                .zip(s.login.subject().map(str::to_owned));
            if found.is_some() {
                s.unlocking = true;
                s.errors.unlock = None;
            }
            found
        }) else {
            return;
        };
        self.shared.changed();
        let password = zeroize::Zeroizing::new(password.to_owned());
        let shared = self.shared.clone();
        self.shared.handle.spawn(async move {
            let checked = login::check_password(
                &shared.client,
                &shared.config.password_api,
                &username,
                &password,
                &subject,
            )
            .await;
            shared.with(|s| match checked {
                Ok(()) => lock::unlock(s),
                Err(why) => {
                    s.unlocking = false;
                    s.errors.unlock = Some(why);
                }
            });
            shared.changed();
        });
    }

    /// Signs in with a Papamo username and password, then unlocks the archive with the
    /// recovery words when given. The words are checked before anything is sent. Progress shows
    /// in [`Snapshot::signing_in`], a refusal in [`Errors::sign_in`].
    pub fn sign_in_with_password(
        &self,
        username: &str,
        password: &str,
        words: Option<&str>,
    ) -> Result<(), String> {
        let username = username.trim().to_owned();
        if username.is_empty() || password.is_empty() {
            return Err("Enter your username and password.".to_owned());
        }
        let key = words
            .map(|w| recovery::key_from_words(w.trim()))
            .transpose()?
            .map(zeroize::Zeroizing::new);
        let password = zeroize::Zeroizing::new(password.to_owned());
        self.shared.with(|s| {
            s.signing_in = true;
            s.errors.sign_in = None;
        });
        self.shared.changed();
        let backend = self.clone();
        self.shared.handle.spawn(async move {
            let shared = &backend.shared;
            let signed = login::sign_in_with_password(
                &shared.client,
                &shared.config.password_api,
                &username,
                &password,
                now_ms(),
            )
            .await;
            match signed {
                Ok(grant) => {
                    apply_grant(shared, &grant);
                    if let Some(key) = &key {
                        let _ = backend.unlock_with_key(key.as_str());
                    }
                    shared.with(|s| {
                        lock::unlock(s);
                        s.settings.last_username = Some(grant.username.clone());
                    });
                    shared.save(&[Item::Settings]);
                }
                Err(why) => shared.with(|s| s.errors.sign_in = Some(why)),
            }
            shared.with(|s| s.signing_in = false);
            shared.changed();
        });
        Ok(())
    }

    /// Notes that authenticator `entry_id` was used in `context`, so it comes first there.
    pub fn record_use(&self, context: &str, entry_id: &str) {
        let known = self.shared.with(|s| {
            let known = s.rows.iter().any(|r| r.id == entry_id);
            if known {
                let now = u64::try_from(now_ms()).unwrap_or(0);
                s.usage.record(context, entry_id, now);
            }
            known
        });
        if known {
            self.shared.save(&[Item::Usage]);
        }
    }

    /// Adds an authenticator from an `otpauth://` link or a bare Base32 setup key. `title`
    /// names a bare key, and replaces a link's label when given. Returns the new entry's id, or
    /// the message to show.
    pub fn add_entry(&self, input: &str, title: Option<&str>) -> Result<String, String> {
        let title = title.map(str::trim).filter(|t| !t.is_empty());
        let mut entry = totp::parse_input(input, title.unwrap_or("")).map_err(|e| e.to_string())?;
        if let Some(title) = title {
            title.clone_into(&mut entry.name);
        }
        let id = entry.id.clone();
        self.add_entries(std::slice::from_ref(&entry))?;
        Ok(id)
    }

    /// Adds entries together, or none of them when they would go over the plan's limit.
    pub fn add_entries(&self, entries: &[totp::Entry]) -> Result<(), String> {
        let rows: Vec<Row> = entries
            .iter()
            .map(|entry| Row {
                id: entry.id.clone(),
                uri: totp::to_uri(entry),
                sites: entry.sites.clone(),
            })
            .collect();
        self.shared.change_rows(|s| {
            if let Some(limit) = state::entry_limit(&s.login, now_ms())
                && s.rows.len() + rows.len() > limit
            {
                return Err(totp::limit_message(limit).to_owned());
            }
            s.rows.extend(rows);
            Ok(())
        })
    }

    /// Removes an authenticator. Returns false when there was none with this id.
    pub fn remove_entry(&self, id: &str) -> bool {
        self.shared
            .change_rows(|s| {
                let before = s.rows.len();
                s.rows.retain(|r| r.id != id);
                if s.rows.len() == before {
                    Err(())
                } else {
                    Ok(())
                }
            })
            .is_ok()
    }

    /// Renames an authenticator's label.
    pub fn rename_entry(&self, id: &str, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(totp::message::MISSING_LABEL.to_owned());
        }
        self.shared.change_rows(|s| {
            let row = s
                .rows
                .iter_mut()
                .find(|r| r.id == id)
                .ok_or_else(|| "This authenticator no longer exists.".to_owned())?;
            let mut entry = totp::parse_uri(&row.uri).map_err(|e| e.to_string())?;
            name.clone_into(&mut entry.name);
            row.uri = totp::to_uri(&entry);
            Ok(())
        })
    }

    /// Starts "Sign in with Papamo": opens the login page in the browser and waits on loopback
    /// for up to five minutes. Progress shows in [`Snapshot::signing_in`] and
    /// [`Errors::sign_in`]. Starting again cancels the previous attempt.
    pub fn sign_in(&self) -> Result<(), String> {
        // Asked again while one is waiting: show the same login page again rather than start a
        // second one, so whichever tab is finished, the app is listening for it.
        let waiting = lock(&self.shared.sign_in)
            .as_ref()
            .filter(|(task, _)| !task.is_finished())
            .map(|(_, url)| url.clone());
        if let Some(url) = waiting {
            return if (self.shared.config.open_url)(&url) {
                Ok(())
            } else {
                Err(login::LoginError::Browser.to_string())
            };
        }
        let attempt =
            login::Attempt::begin(&self.shared.config.login_page).map_err(|e| e.to_string())?;
        if !(self.shared.config.open_url)(attempt.url()) {
            return Err(login::LoginError::Browser.to_string());
        }
        self.shared.with(|s| {
            s.signing_in = true;
            s.errors.sign_in = None;
        });
        let shared = self.shared.clone();
        let url = attempt.url().to_owned();
        let task = self.shared.handle.spawn(async move {
            let result = attempt.receive().await;
            match result {
                Ok(grant) => apply_grant(&shared, &grant),
                Err(e) => shared.with(|s| s.errors.sign_in = Some(e.to_string())),
            }
            shared.with(|s| s.signing_in = false);
            shared.changed();
        });
        if let Some((previous, _)) = lock(&self.shared.sign_in).replace((task, url)) {
            previous.abort();
        }
        self.shared.changed();
        Ok(())
    }

    /// Stops waiting for a sign-in.
    pub fn cancel_sign_in(&self) {
        if let Some((task, _)) = lock(&self.shared.sign_in).take() {
            task.abort();
        }
        self.shared.with(|s| s.signing_in = false);
        self.shared.changed();
    }

    /// Signs out: revokes the sessions this app's own sign-in created (in the background) and
    /// forgets the login, the archive key and the codes. Logins taken from a browser are only
    /// forgotten here, so the browser stays signed in. Authenticator entries stay.
    pub fn sign_out(&self) {
        let old = self.shared.change_login(|s| std::mem::take(&mut s.login));
        // `sms` only ever comes from this app's own sign-in; `own` says whether the account did.
        if old.own || old.sms.is_some() {
            let shared = self.shared.clone();
            self.shared.handle.spawn(async move {
                let autofill = old
                    .account
                    .as_ref()
                    .filter(|_| old.own)
                    .map(|a| (old.autofill_server(), a.token.as_str()));
                let sms = old
                    .sms
                    .as_ref()
                    .map(|s| (s.server.as_str(), s.token.as_str()));
                let (a, b) = login::revoke(&shared.client, autofill, sms).await;
                let error = (!(a && b)).then(|| {
                    "Signed out here, but Papamo could not be reached to end the session. \
                     Remove it under connected apps on papamo.dev."
                        .to_owned()
                });
                shared.set_error(|e| &mut e.sign_in, error);
            });
        }
    }

    /// Unlocks the pVault archive with the 12 or 24 recovery words (or the original key).
    pub fn unlock_with_words(&self, words: &str) -> Result<(), String> {
        let key = recovery::key_from_words(words)?;
        self.unlock_with_key(&key)
    }

    /// Unlocks the pVault archive with the recovery kit PDF, or a text file with the words.
    pub fn unlock_with_kit(&self, path: &Path) -> Result<(), String> {
        let key = recovery::key_from_file(path)?;
        self.unlock_with_key(&key)
    }

    fn unlock_with_key(&self, key: &str) -> Result<(), String> {
        self.shared.change_login(|s| {
            let login = &mut s.login;
            let sms = login
                .sms
                .clone()
                .ok_or_else(|| "Sign in with Papamo before unlocking the archive.".to_owned())?;
            let account = login.account.clone();
            login.pair = Some(Pair {
                key: key.to_owned(),
                token: sms.token,
                server: sms.server,
                username: account.as_ref().map(|a| a.username.clone()),
                subject: account.map(|a| a.subject),
                personal_kit: Some(true),
            });
            login.unverified_key = true;
            Ok(())
        })
    }

    /// Connects a self-hosted pVault: its server address, the 64-hex browser token, and the
    /// recovery phrase or the original key, as the extension's popup takes
    /// them.
    pub fn connect_self_hosted(&self, server: &str, token: &str, key: &str) -> Result<(), String> {
        let key = recovery::key_from_words(key.trim())
            .map_err(|_| "Enter your recovery words or original key.".to_owned())?;
        let pair = Pair {
            key: key.as_str().to_owned(),
            token: token.trim().to_ascii_lowercase(),
            server: server.trim().trim_end_matches('/').to_owned(),
            username: None,
            subject: None,
            personal_kit: None,
        };
        if !valid_server(&pair.server) {
            return Err("Enter an HTTPS server address, or HTTP on 127.0.0.1.".to_owned());
        }
        if !is_lower_hex(&pair.token, 64) {
            return Err("Enter the 64-character browser token from pSMS.".to_owned());
        }
        if !valid_pair(&pair) {
            return Err("Enter the 32-character archive key.".to_owned());
        }
        self.shared.change_login(|s| {
            s.login.pair = Some(pair);
            s.login.unverified_key = false;
        });
        Ok(())
    }

    /// Answers a browser's connection request. Returns false when the request is gone.
    pub fn approve(&self, id: &str, allow: bool) -> bool {
        let lifetime = self.shared.config.ask_lifetime;
        let browsers_changed = self.shared.with(|s| {
            s.prune(now_ms(), lifetime);
            if !allow {
                return s.asks.remove(id).map(|_| false);
            }
            let ask = s.asks.get_mut(id)?;
            if !matches!(ask.status, state::AskStatus::Pending) {
                return Some(false);
            }
            let token = zeroize::Zeroizing::new(hex(&random::<32>().ok()?));
            s.browsers.push(state::Browser {
                id: hex(&random::<8>().ok()?),
                origin: ask.origin.clone(),
                digest: digest(&token),
                first_seen: now_ms(),
            });
            ask.status = state::AskStatus::Approved(token);
            Some(true)
        });
        match browsers_changed {
            None => false,
            Some(changed) => {
                if changed {
                    self.shared.save(&[Item::Browsers]);
                }
                self.shared.changed();
                true
            }
        }
    }

    /// Forgets a connected browser: its token stops working and its event stream closes.
    pub fn disconnect_browser(&self, id: &str) -> bool {
        let removed = self.shared.with(|s| {
            let before = s.browsers.len();
            s.browsers.retain(|b| b.id != id);
            before != s.browsers.len()
        });
        if removed {
            self.shared.save(&[Item::Browsers]);
            let _ = self
                .shared
                .bridge
                .send(bridge::Outgoing::Close(id.to_owned()));
            self.shared.changed();
        }
        removed
    }

    /// Syncs authenticators with the cloud vault now, if signed in and unlocked.
    pub fn sync_now(&self) {
        self.shared.vault_now.notify_one();
    }

    /// The stored settings.
    pub fn settings(&self) -> Settings {
        self.shared.with(|s| s.settings.clone())
    }

    /// Stores the picker hotkey. The UI registers it with the system.
    pub fn set_hotkey(&self, hotkey: &str) {
        self.shared
            .with(|s| hotkey.trim().clone_into(&mut s.settings.hotkey));
        self.shared.save(&[Item::Settings]);
        self.shared.changed();
    }

    /// Stores whether to open at login. The UI registers it with the system.
    pub fn set_open_at_login(&self, on: bool) {
        self.shared.with(|s| s.settings.open_at_login = on);
        self.shared.save(&[Item::Settings]);
        self.shared.changed();
    }

    /// Records that open at login has been given to the system.
    pub fn set_login_applied(&self) {
        self.shared.with(|s| s.settings.login_applied = true);
        self.shared.save(&[Item::Settings]);
        self.shared.changed();
    }

    /// Stores whether the icon shows in the menu bar. The UI shows or hides it.
    pub fn set_menu_bar(&self, on: bool) {
        self.shared.with(|s| s.settings.menu_bar = on);
        self.shared.save(&[Item::Settings]);
        self.shared.changed();
    }

    pub fn set_quick_unlock(&self, on: bool) {
        self.shared.with(|s| s.settings.quick_unlock = on);
        self.shared.save(&[Item::Settings]);
        self.shared.changed();
    }
}

/// The phone warning to show: the one the last report gave, unless pAutofill is locked, no
/// inbox is connected or the warning was closed within the day.
fn phone_warning(s: &State, now: i64) -> Option<PhoneWarning> {
    let found = s.phone_health.as_ref()?;
    if s.locked || s.login.pair.is_none() {
        return None;
    }
    let ms = |at: i64| u64::try_from(at).unwrap_or(0);
    let closed = s
        .settings
        .phone_warning_closed
        .as_ref()
        .and_then(|(kind, at)| {
            let kind = [
                health::Kind::Missed,
                health::Kind::Checkin,
                health::Kind::Quiet,
            ]
            .into_iter()
            .find(|k| k.as_str() == kind)?;
            Some((kind, ms(*at)))
        });
    health::visible(found.kind, closed, ms(now)).then(|| PhoneWarning {
        title: found.title.clone(),
        detail: found.detail.clone(),
    })
}

/// Takes in a fresh sign-in. A pairing for the same account and server keeps its archive key
/// with the new session; anything else waits for the recovery words.
fn apply_grant(shared: &Arc<Shared>, grant: &login::Grant) {
    let old = shared.change_login(|s| {
        let old = s.login.clone();
        let sms = SmsSession {
            server: grant.sms.server.clone(),
            token: grant.sms.token.clone(),
            expires: grant.sms.expires,
        };
        let pair = old
            .pair
            .as_ref()
            .filter(|p| {
                p.subject.as_deref() == Some(grant.subject.as_str()) && p.server == sms.server
            })
            .map(|p| Pair {
                token: sms.token.clone(),
                username: Some(grant.username.clone()),
                ..p.clone()
            });
        s.login = Login {
            account: Some(Account {
                token: grant.autofill.token.clone(),
                expires: grant.autofill.expires,
                plus: grant.autofill.plus || grant.plus,
                username: grant.username.clone(),
                subject: grant.subject.clone(),
            }),
            autofill_server: Some(grant.autofill.server.clone()),
            plus_expires: grant.autofill.plus_expires,
            unverified_key: pair.is_some() && old.unverified_key,
            pair,
            sms: Some(sms),
            own: true,
        };
        s.errors.sign_in = None;
        old
    });
    // A previous own sign-in is replaced, so end its sessions.
    if old.own || old.sms.is_some() {
        let shared = shared.clone();
        shared.handle.clone().spawn(async move {
            let autofill = old
                .account
                .as_ref()
                .filter(|_| old.own)
                .map(|a| (old.autofill_server(), a.token.as_str()));
            let sms = old
                .sms
                .as_ref()
                .map(|s| (s.server.as_str(), s.token.as_str()));
            login::revoke(&shared.client, autofill, sms).await;
        });
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    /// A backend on an in-memory store with the bridge on a free port and no network loops.
    pub fn backend(configure: impl FnOnce(&mut Config)) -> (Backend, Arc<store::MemoryStore>) {
        let store = Arc::new(store::MemoryStore::default());
        let mut config = Config {
            bridge_port: 0,
            sources: false,
            open_url: Arc::new(|_| true),
            screen_locked: Arc::new(|| false),
            can_confirm_owner: Arc::new(|| false),
            idle_lock: Duration::from_secs(3600),
            ..Config::default()
        };
        configure(&mut config);
        (Backend::start_with(store.clone(), config), store)
    }

    impl Backend {
        pub(super) fn shared(&self) -> &Arc<Shared> {
            &self.shared
        }
    }

    impl Shared {
        pub fn test_with<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
            self.with(f)
        }
        pub fn test_receive_email(&self, code: &str, expires: i64, sender: Option<&str>) {
            let event = email::Event {
                kind: email::EventKind::Otp,
                value: code.to_owned(),
                sender: sender.map(str::to_owned),
                inbox: sender.map(|_| "me@work.example".to_owned()),
                proof: None,
                expires,
            };
            self.receive_email(&event, expires);
        }
        pub fn test_change_login<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
            self.change_login(f)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use testing::backend;

    const KEY: &str = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";

    fn account(subject: &str, plus: bool) -> Account {
        Account {
            token: "a".repeat(64),
            expires: now_ms() + 3_600_000,
            plus,
            username: "ana".into(),
            subject: subject.into(),
        }
    }

    #[test]
    fn settings_saved_before_the_switches_turn_both_on() {
        let old: Settings = serde_json::from_str(
            r#"{"hotkey":"ctrl+alt+space","open_at_login":false,"auto_update":true}"#,
        )
        .unwrap();
        assert!(old.open_at_login && old.menu_bar && !old.login_applied);
        let saved = serde_json::to_string(&Settings::default()).unwrap();
        assert_eq!(
            serde_json::from_str::<Settings>(&saved).unwrap(),
            Settings::default()
        );
    }

    #[test]
    fn the_phone_warning_shows_until_closed_locked_or_disconnected() {
        let (app, _) = backend(|_| {});
        let stopped = |kind| health::Warning {
            kind,
            title: "Your iPhone stopped sending texts".into(),
            detail: "Turn the automation back on.".into(),
        };
        // No inbox is connected, so there is nothing to warn about.
        app.shared()
            .test_with(|s| s.phone_health = Some(stopped(health::Kind::Checkin)));
        assert_eq!(app.phone_warning(), None);
        app.connect_self_hosted("https://sms.example/v1", &"b".repeat(64), &"k".repeat(32))
            .unwrap();
        // Connecting an inbox forgets what was known of the last one.
        assert_eq!(app.phone_warning(), None);
        app.shared()
            .test_with(|s| s.phone_health = Some(stopped(health::Kind::Checkin)));
        let shown = app.snapshot().phone_warning.unwrap();
        assert_eq!(shown.title, "Your iPhone stopped sending texts");
        app.shared().test_with(|s| s.locked = true);
        assert_eq!(app.phone_warning(), None);
        app.shared().test_with(|s| s.locked = false);
        // Closed, it stays away for a day, unless a different warning takes its place.
        app.close_phone_warning();
        assert_eq!(app.snapshot().phone_warning, None);
        app.shared()
            .test_with(|s| s.phone_health = Some(stopped(health::Kind::Missed)));
        assert!(app.phone_warning().is_some());
        app.shared().test_with(|s| {
            s.phone_health = Some(stopped(health::Kind::Checkin));
            let closed = s.settings.phone_warning_closed.as_mut().unwrap();
            closed.1 -= 24 * 3_600_000;
        });
        assert!(app.phone_warning().is_some());
    }

    #[test]
    fn storage_round_trip_through_a_new_backend() {
        let (app, store) = backend(|_| {});
        let id = app.add_entry(KEY, Some("Bank:ana@example.com")).unwrap();
        app.record_use("net.example.app", &id);
        app.set_hotkey("cmd+shift+k");
        app.set_open_at_login(false);
        app.set_menu_bar(false);
        app.set_quick_unlock(true);
        app.set_login_applied();
        app.shared()
            .test_change_login(|s| s.login.account = Some(account("42", false)));
        drop(app);

        let again = Backend::start_with(
            store.clone(),
            Config {
                bridge_port: 0,
                sources: false,
                screen_locked: Arc::new(|| false),
                can_confirm_owner: Arc::new(|| false),
                ..Config::default()
            },
        );
        let snapshot = again.snapshot();
        // A restart with an account starts locked: no codes until it is unlocked.
        assert!(snapshot.locked);
        assert_eq!(
            snapshot.unlock_with,
            lock::UnlockWith::Password {
                username: "ana".into()
            }
        );
        assert_eq!(
            again.codes("net.example.app", now_ms()),
            PickerData::default()
        );
        again.unlock_by_system();
        assert_eq!(snapshot.authenticators.len(), 1);
        let entry = &snapshot.authenticators[0];
        assert_eq!(
            (entry.id.as_str(), entry.name.as_str()),
            (id.as_str(), "Bank")
        );
        assert_eq!(entry.account.as_deref(), Some("ana@example.com"));
        assert_eq!(snapshot.account.unwrap().subject, "42");
        assert_eq!(
            again.settings(),
            Settings {
                hotkey: "cmd+shift+k".into(),
                open_at_login: false,
                login_applied: true,
                menu_bar: false,
                quick_unlock: true,
                last_username: None,
                phone_warning_closed: None,
            }
        );
        assert_eq!(again.codes("net.example.app", now_ms()).recent.len(), 1);
        // Secrets went to the keychain items, the rest to files.
        assert!(
            store
                .secret(state::SECRET_AUTHENTICATORS)
                .unwrap()
                .unwrap()
                .contains("otpauth://")
        );
        assert!(store.secret(state::SECRET_LOGIN).unwrap().is_some());
        assert!(
            !store
                .file(state::FILE_META)
                .unwrap()
                .unwrap()
                .contains("otpauth")
        );
        assert!(
            store
                .file(state::FILE_USAGE)
                .unwrap()
                .unwrap()
                .contains("net.example.app")
        );
    }

    #[test]
    fn entries_follow_the_plan_limits() {
        let (app, _) = backend(|_| {});
        // Self-hosted, or nothing set up: no cloud vault, so no limit.
        for i in 0..6 {
            app.add_entry(KEY, Some(&format!("n{i}"))).unwrap();
        }
        assert_eq!(app.snapshot().counts.authenticator_limit, None);
        let sixth = app.snapshot().authenticators[5].id.clone();
        assert!(app.remove_entry(&sixth));
        app.shared()
            .test_change_login(|s| s.login.account = Some(account("42", false)));
        assert_eq!(
            app.add_entry(KEY, Some("six")).unwrap_err(),
            totp::message::FREE_LIMIT
        );
        let batch = |n: usize| {
            (0..n)
                .map(|i| totp::parse_input(KEY, &format!("b{i}")).unwrap())
                .collect::<Vec<_>>()
        };
        app.shared()
            .test_change_login(|s| s.login.account = Some(account("42", true)));
        app.add_entries(&batch(4994)).unwrap();
        assert_eq!(
            app.add_entries(&batch(2)).unwrap_err(),
            totp::message::PLUS_LIMIT
        );
        app.add_entry(KEY, Some("six")).unwrap();
        assert_eq!(app.snapshot().counts.authenticator_limit, Some(5000));
        app.shared()
            .change_rows(|s| {
                s.rows.retain(|r| !r.uri.starts_with("otpauth://totp/b"));
                Ok::<(), ()>(())
            })
            .unwrap();
        assert_eq!(
            app.add_entry("1", Some("x")).unwrap_err(),
            totp::message::BARE_KEY
        );
        assert_eq!(
            app.add_entry(KEY, None).unwrap_err(),
            totp::message::MISSING_LABEL
        );
        let link = app
            .add_entry("otpauth://totp/Shop:me?secret=JBSWY3DPEHPK3PXP", None)
            .unwrap();
        let id = app.snapshot().authenticators[0].id.clone();
        app.rename_entry(&id, "Renamed").unwrap();
        assert_eq!(app.snapshot().authenticators[0].name, "Renamed");
        assert!(app.remove_entry(&link));
        assert!(!app.remove_entry(&link));
        assert_eq!(app.snapshot().counts.authenticators, 6);
    }

    #[test]
    fn unlocking_needs_a_sign_in_and_makes_a_personal_pairing() {
        let (app, _) = backend(|_| {});
        let words = format!("{}about", "abandon ".repeat(11));
        assert!(app.unlock_with_words(&words).is_err());
        assert_eq!(app.snapshot().sms, SmsState::NotConnected);
        app.shared().test_change_login(|s| {
            s.login.account = Some(account("42", false));
            s.login.sms = Some(SmsSession {
                server: HOSTED_SMS_SERVER.into(),
                token: "b".repeat(64),
                expires: None,
            });
            s.login.own = true;
        });
        assert_eq!(app.snapshot().sms, SmsState::Locked);
        assert!(app.unlock_with_words("not words").is_err());
        app.unlock_with_words(&words).unwrap();
        let pair = app.shared().test_with(|s| s.login.pair.clone()).unwrap();
        assert_eq!(pair.key, "00".repeat(16));
        assert_eq!(pair.token, "b".repeat(64));
        assert!(pair.unlocks_vault_for(&account("42", false)));
        assert!(matches!(
            app.snapshot().sms,
            SmsState::Ready {
                self_hosted: false,
                ..
            }
        ));

        app.sign_out();
        assert_eq!(app.snapshot().sms, SmsState::NotConnected);
        assert_eq!(app.snapshot().account, None);
    }

    #[test]
    fn self_hosted_pairing_is_checked_like_the_popup() {
        let (app, _) = backend(|_| {});
        let token = "c".repeat(64);
        let key = "k".repeat(32);
        assert!(
            app.connect_self_hosted("http://example.com", &token, &key)
                .is_err()
        );
        assert!(
            app.connect_self_hosted("https://sms.example.com", "short", &key)
                .is_err()
        );
        assert!(
            app.connect_self_hosted("https://sms.example.com", &token, "short")
                .is_err()
        );
        // The 12-word phrase stands for its original key, as in the popup.
        let phrase = format!("{}about", "abandon ".repeat(11));
        app.connect_self_hosted("https://sms.example.com/", &token, &phrase)
            .unwrap();
        assert_eq!(
            app.shared()
                .with(|s| s.login.pair.as_ref().map(|p| p.key.clone())),
            Some("0".repeat(32))
        );
        app.connect_self_hosted("https://sms.example.com/", &token, &key)
            .unwrap();
        assert!(matches!(
            app.snapshot().sms,
            SmsState::Ready {
                self_hosted: true,
                ..
            }
        ));
    }

    #[test]
    fn sign_in_opens_the_login_page_and_reports_progress() {
        let opened = Arc::new(Mutex::new(String::new()));
        let seen = opened.clone();
        let (app, _) = backend(move |c| {
            c.open_url = Arc::new(move |url| {
                url.clone_into(&mut lock(&seen));
                true
            });
        });
        app.sign_in().unwrap();
        assert!(lock(&opened).starts_with("https://www.papamo.dev/login#pautofill-desktop="));
        assert!(app.snapshot().signing_in);
        app.cancel_sign_in();
        assert!(!app.snapshot().signing_in);
    }

    #[test]
    fn asking_again_reopens_the_same_sign_in_and_cancel_closes_its_port() {
        let opened = Arc::new(Mutex::new(Vec::new()));
        let seen = opened.clone();
        let (app, _) = backend(move |c| {
            c.open_url = Arc::new(move |url| {
                lock(&seen).push(url.to_owned());
                true
            });
        });
        app.sign_in().unwrap();
        app.sign_in().unwrap();
        let urls = lock(&opened).clone();
        assert_eq!(urls.len(), 2);
        assert_eq!(urls[0], urls[1]);
        let port: u16 = urls[0]
            .split("pautofill-desktop=")
            .nth(1)
            .and_then(|rest| rest.split('&').next())
            .and_then(|port| port.parse().ok())
            .unwrap();
        app.cancel_sign_in();
        // The listener goes with the attempt: nothing answers on its port afterwards.
        let closed = (0..50).any(|_| {
            std::thread::sleep(Duration::from_millis(20));
            std::net::TcpStream::connect(("127.0.0.1", port)).is_err()
        });
        assert!(closed);
    }

    #[test]
    fn grants_keep_a_matching_archive_key() {
        let (app, _) = backend(|_| {});
        app.shared().test_change_login(|s| {
            s.login.pair = Some(Pair {
                key: "k".repeat(32),
                token: "e".repeat(64),
                server: HOSTED_SMS_SERVER.into(),
                username: Some("ana".into()),
                subject: Some("42".into()),
                personal_kit: Some(true),
            });
        });
        let grant: login::Grant = serde_json::from_value(serde_json::json!({
            "version": 1, "username": "ana", "subject": "42", "plus": false,
            "autofill": {"server": "https://autofill.papamo.dev", "token": "c".repeat(64),
                "expires": now_ms() + 1000, "plus": false, "plus_expires": null},
            "sms": {"server": HOSTED_SMS_SERVER, "token": "d".repeat(64), "expires": null}
        }))
        .unwrap();
        apply_grant(app.shared(), &grant);
        let login = app.shared().test_with(|s| s.login.clone());
        let pair = login.pair.unwrap();
        assert_eq!((pair.key, pair.token), ("k".repeat(32), "d".repeat(64)));
        assert!(login.own);
    }

    #[test]
    fn labels_split_into_issuer_and_account() {
        assert_eq!(split_label("Bank:ana"), ("Bank".into(), Some("ana".into())));
        assert_eq!(split_label("Plain"), ("Plain".into(), None));
        assert_eq!(split_label(":x"), (":x".into(), None));
    }
}

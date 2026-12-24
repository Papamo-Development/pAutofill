//! The network loops: SMS codes from pVault, email codes from the receiver, the authenticator
//! vault, and a timer that drops expired codes and requests.

use std::{sync::Arc, time::Duration};

use futures_util::StreamExt as _;
use pautofill_core::{
    email::{self, EmailError, EventKind},
    health, otp,
    session::{Account, Pair},
    sms::{self, SmsError, SmsEvent},
    totp,
    vault::{self, VaultError, VaultKey},
};
use tokio::sync::watch;

use super::{CodeSource, EmailState, Event, Item, Shared, hex, now_ms, state::HeldCode};

const MIN_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(60);

/// Why a loop stopped.
enum Failure {
    /// Retry after a back-off; the message is shown meanwhile.
    Retry(String),
    /// Do not retry until the login changes.
    Stop(String),
}

pub(super) fn start(shared: &Arc<Shared>) {
    shared.handle.spawn(prune_loop(shared.clone()));
    if !shared.config.sources {
        return;
    }
    shared.handle.spawn(sms_loop(shared.clone()));
    shared.handle.spawn(health_loop(shared.clone()));
    shared.handle.spawn(email_loop(shared.clone()));
    shared.handle.spawn(vault_loop(shared.clone()));
}

async fn prune_loop(shared: Arc<Shared>) {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tick.tick().await;
        let lifetime = shared.config.ask_lifetime;
        if shared.with(|s| s.prune(now_ms(), lifetime)) {
            shared.changed();
        }
    }
}

/// Runs `run` whenever `current` gives something, restarting when `changes` fires and backing
/// off after failures.
async fn supervise<T, F, Fut>(
    shared: Arc<Shared>,
    mut changes: watch::Receiver<u64>,
    current: impl Fn(&Shared) -> Option<T>,
    run: F,
    report: impl Fn(&Shared, Option<String>),
) where
    F: Fn(Arc<Shared>, T) -> Fut,
    Fut: Future<Output = Result<(), Failure>>,
{
    let mut backoff = MIN_BACKOFF;
    loop {
        changes.borrow_and_update();
        let Some(value) = current(&shared) else {
            if changes.changed().await.is_err() {
                return;
            }
            backoff = MIN_BACKOFF;
            continue;
        };
        let outcome = tokio::select! {
            outcome = run(shared.clone(), value) => outcome,
            update = changes.changed() => {
                if update.is_err() {
                    return;
                }
                backoff = MIN_BACKOFF;
                continue;
            }
        };
        let wait = match outcome {
            Ok(()) => {
                backoff = MIN_BACKOFF;
                MIN_BACKOFF
            }
            Err(Failure::Stop(message)) => {
                report(&shared, Some(message));
                if changes.changed().await.is_err() {
                    return;
                }
                backoff = MIN_BACKOFF;
                continue;
            }
            Err(Failure::Retry(message)) => {
                report(&shared, Some(message));
                let wait = backoff;
                backoff = (backoff * 2).min(MAX_BACKOFF);
                wait
            }
        };
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            update = changes.changed() => {
                if update.is_err() {
                    return;
                }
                backoff = MIN_BACKOFF;
            }
        }
    }
}

// ---- Phone health ----

/// Asks pSMS whether the phone is still sending texts: when an inbox connects or changes, and
/// every ten minutes after. The warning it gives shows in the picker and in Settings.
async fn health_loop(shared: Arc<Shared>) {
    let mut changes = shared.sms_watch.subscribe();
    loop {
        changes.borrow_and_update();
        let pair = shared.with(|s| s.login.pair.clone());
        let found = match &pair {
            None => Some(None),
            Some(pair) => phone_health(&shared, pair).await,
        };
        // An unreachable server keeps the last answer.
        if let Some(found) = found {
            let same = shared.with(|s| {
                // The inbox changed while asking: the next turn asks about the new one.
                if s.login.pair.as_ref().map(|p| &p.token) != pair.as_ref().map(|p| &p.token) {
                    return true;
                }
                let same = s.phone_health == found;
                s.phone_health = found;
                same
            });
            if !same {
                shared.changed();
            }
        }
        tokio::select! {
            () = tokio::time::sleep(health::FRESH) => {}
            update = changes.changed() => {
                if update.is_err() {
                    return;
                }
            }
        }
    }
}

/// The warning for `pair`'s inbox, `Some(None)` when the phone is fine or the server is too
/// old to say, and `None` when it could not be asked.
async fn phone_health(shared: &Shared, pair: &Pair) -> Option<Option<health::Warning>> {
    match health::report(&shared.client, &pair.server, &pair.token).await {
        Ok(report) => {
            #[allow(clippy::cast_precision_loss)]
            let now = now_ms() as f64 / 1000.0;
            Some(health::warning(&report, now))
        }
        Err(SmsError::Status(status)) if status < 500 => Some(None),
        Err(_) => None,
    }
}

// ---- SMS ----

async fn sms_loop(shared: Arc<Shared>) {
    let changes = shared.sms_watch.subscribe();
    supervise(
        shared,
        changes,
        |s| s.with(|s| s.login.pair.clone()),
        run_sms,
        |s, error| {
            s.with(|s| s.sms_live = false);
            s.set_error(|e| &mut e.sms, error);
        },
    )
    .await;
}

fn sms_failure(error: SmsError) -> Failure {
    match error {
        SmsError::Status(401 | 403) => {
            Failure::Stop("pSMS no longer accepts this sign-in. Sign in again.".to_owned())
        }
        SmsError::Status(402) => {
            Failure::Stop("One-time codes are not included in your pVault plan.".to_owned())
        }
        other => Failure::Retry(format!("{}.", capitalized(&other.to_string()))),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

async fn run_sms(shared: Arc<Shared>, pair: Pair) -> Result<(), Failure> {
    fetch_recent(&shared, &pair).await?;
    let events = sms::events(&shared.client, &pair.server, &pair.token)
        .await
        .map_err(sms_failure)?;
    let mut events = std::pin::pin!(events);
    while let Some(event) = events.next().await {
        match event.map_err(sms_failure)? {
            SmsEvent::Ready => {
                shared.with(|s| s.sms_live = true);
                shared.set_error(|e| &mut e.sms, None);
                fetch_recent(&shared, &pair).await?;
            }
            SmsEvent::Arrival => fetch_recent(&shared, &pair).await?,
        }
    }
    shared.with(|s| s.sms_live = false);
    Ok(())
}

async fn fetch_recent(shared: &Arc<Shared>, pair: &Pair) -> Result<(), Failure> {
    let rows = sms::recent(&shared.client, &pair.server, &pair.token)
        .await
        .map_err(sms_failure)?;
    let now = now_ms();
    #[allow(clippy::cast_precision_loss)]
    let now_f = now as f64;
    let (mut opened, mut locked) = (0usize, 0usize);
    let mut found = Vec::new();
    for row in &rows {
        let Some(received) = row.archived_at else {
            continue;
        };
        let Ok(message) = sms::open(&pair.key, &row.body_b64) else {
            locked += 1;
            continue;
        };
        opened += 1;
        // The desktop has no page host, so only untagged codes are offered: a site-tagged
        // (`@host #code`) message is meant for that site alone, as in the extension.
        if let Some(suggestion) =
            otp::extract_suggestion(&message, "", received, now_f, true, otp::DEFAULT_MAX_AGE_MS)
        {
            #[allow(clippy::cast_possible_truncation)]
            let expires = suggestion.expires_ms as i64;
            #[allow(clippy::cast_possible_truncation)]
            let received_ms = (received * 1000.0) as i64;
            let id = hex(&<[u8; 32]>::from(<sha2::Sha256 as sha2::Digest>::digest(
                row.body_b64.as_bytes(),
            ))[..8]);
            found.push(HeldCode {
                id,
                name: suggestion.sender,
                inbox: None,
                code: suggestion.code,
                received: received_ms,
                expires,
            });
        }
    }
    let (fresh, wrong_key, verified) = shared.with(|s| {
        if s.login.pair.as_ref().map(|p| &p.key) != Some(&pair.key) {
            return (0, false, false);
        }
        let mut fresh = 0;
        for code in found {
            if code.expires > now && !s.sms_codes.iter().any(|c| c.id == code.id) {
                s.sms_codes.push(code);
                fresh += 1;
            }
        }
        let wrong_key = opened == 0 && locked > 0;
        let verified = opened > 0 && s.login.unverified_key;
        if verified {
            s.login.unverified_key = false;
        }
        (fresh, wrong_key && s.login.unverified_key, verified)
    });
    if verified {
        shared.save(&[Item::Login]);
    }
    if wrong_key {
        forget_wrong_key(shared, &pair.key);
        return Err(Failure::Stop(wrong_key_message(&pair.key).to_owned()));
    }
    if fresh > 0 {
        shared.emit(&Event::Code {
            source: CodeSource::Sms,
        });
        shared.changed();
    }
    Ok(())
}

const WRONG_KEY: &str =
    "These recovery words do not open this account's messages. Use the account's own recovery kit.";

/// A 24-word kit made for an account that already had a 12-word one doesn't open its messages here:
/// the older key is kept inside the password vault, which only pVault on the web reads.
const WRONG_LONG_KIT: &str =
    "This kit doesn't open your text messages. Try your older 12-word kit.";

fn wrong_key_message(key: &str) -> &'static str {
    if key.len() == 64 {
        WRONG_LONG_KIT
    } else {
        WRONG_KEY
    }
}

/// Drops a key that was just entered and turned out not to open anything.
fn forget_wrong_key(shared: &Shared, key: &str) {
    shared.change_login(|s| {
        if s.login.unverified_key && s.login.pair.as_ref().is_some_and(|p| p.key == key) {
            s.login.pair = None;
            s.login.unverified_key = false;
        }
    });
    shared.set_error(|e| &mut e.sms, Some(wrong_key_message(key).to_owned()));
}

// ---- Email ----

async fn email_loop(shared: Arc<Shared>) {
    let changes = shared.email_watch.subscribe();
    supervise(
        shared,
        changes,
        |s| {
            s.with(|s| {
                let account = s.login.account(now_ms())?.clone();
                Some((account, s.login.autofill_server().to_owned()))
            })
        },
        |shared, (account, server)| run_email(shared, account, server),
        |s, error| {
            s.with(|s| s.email = EmailState::Connecting);
            s.set_error(|e| &mut e.email, error);
        },
    )
    .await;
}

fn email_failure(error: EmailError) -> Failure {
    match error {
        EmailError::Status(401 | 403) => {
            Failure::Stop("The receiver no longer accepts this sign-in. Sign in again.".to_owned())
        }
        other => Failure::Retry(format!("{other}.")),
    }
}

/// Reads the connected inboxes for Settings. Codes arrive without the list, so a failure keeps
/// the last one.
async fn load_inboxes(shared: &Shared, account: &Account, server: &str) {
    if let Ok(inboxes) = email::inboxes(&shared.client, server, &account.token).await {
        let current = shared.with(|s| {
            let current = s.login.subject() == Some(account.subject.as_str());
            if current {
                s.inboxes = inboxes;
            }
            current
        });
        if current {
            shared.changed();
        }
    }
}

async fn run_email(shared: Arc<Shared>, account: Account, server: String) -> Result<(), Failure> {
    shared.with(|s| s.email = EmailState::Connecting);
    shared.changed();
    let known = shared.with(|s| {
        s.email_address
            .as_ref()
            .filter(|(subject, _)| *subject == account.subject)
            .map(|(_, address)| address.clone())
    });
    let address = if let Some(address) = known {
        address
    } else {
        let address = email::create_alias(&shared.client, &server, &account.token)
            .await
            .map_err(email_failure)?;
        shared.with(|s| s.email_address = Some((account.subject.clone(), address.clone())));
        address
    };
    load_inboxes(&shared, &account, &server).await;
    // RSA key generation takes a moment; keep it off the async workers.
    let keypair = tokio::task::spawn_blocking(email::Keypair::generate)
        .await
        .map_err(|_| Failure::Retry("Could not create the listener key.".to_owned()))?
        .map_err(email_failure)?;
    let stream = email::listen(&shared.client, &server, &account.token, &keypair, false)
        .await
        .map_err(email_failure)?;
    shared.with(|s| s.email = EmailState::Listening { address });
    shared.set_error(|e| &mut e.email, None);
    shared.changed();
    let mut stream = std::pin::pin!(stream);
    while let Some(item) = stream.next().await {
        match item {
            Ok(event) => {
                if event.kind == EventKind::Otp
                    && event.is_well_formed()
                    && let Some(ttl) = event.ttl_ms(now_ms())
                {
                    shared.receive_email(&event, now_ms() + ttl);
                    if let Some(inbox) = &event.inbox
                        && !shared.with(|s| s.inboxes.iter().any(|i| i.email == *inbox))
                    {
                        // Connected in the extension or pVault since this stream opened.
                        load_inboxes(&shared, &account, &server).await;
                    }
                }
            }
            // A line that does not open is skipped, as in the extension.
            Err(EmailError::Locked | EmailError::Malformed) => {}
            Err(other) => return Err(email_failure(other)),
        }
    }
    Ok(())
}

// ---- Vault ----

async fn vault_loop(shared: Arc<Shared>) {
    loop {
        sync_vault(&shared).await;
        tokio::select! {
            () = shared.vault_now.notified() => {}
            () = tokio::time::sleep(shared.config.vault_interval) => {}
        }
    }
}

/// Which vault the authenticators sync with.
struct Target {
    /// The signed-in Papamo account; `None` for a self-hosted pVault.
    account: Option<Account>,
    pair: Pair,
    /// The receiver for an account, or the pVault API address when self-hosted.
    server: String,
}

impl Target {
    /// The baseline's key: the account subject, or "local" as the extension names the device's
    /// own authenticators.
    fn base_key(&self) -> &str {
        self.account
            .as_ref()
            .map_or("local", |a| a.subject.as_str())
    }
}

/// Papamo's vault while an account and a personal-kit pairing for it are both present, or the
/// connected self-hosted pVault server's vault when no account is.
fn target(login: &super::state::Login, now: i64) -> Option<Target> {
    let pair = login.pair.clone()?;
    if let Some(account) = login.account(now) {
        return pair.unlocks_vault_for(account).then(|| Target {
            account: Some(account.clone()),
            server: login.autofill_server().to_owned(),
            pair,
        });
    }
    let self_hosted = login.account.is_none()
        && pair.subject.is_none()
        && !pair.token.is_empty()
        && pair.key.chars().count() == 32;
    self_hosted.then(|| Target {
        account: None,
        server: pair.server.clone(),
        pair,
    })
}

/// Two-way sync with the vault, with the extension's three-way merge and a baseline per
/// account.
pub(super) async fn sync_vault(shared: &Arc<Shared>) {
    let now = now_ms();
    let Some(target) = shared.with(|s| target(&s.login, now)) else {
        return;
    };
    let result = sync_once(shared, &target).await;
    match result {
        Ok(()) => {
            shared.with(|s| s.vault_synced = Some(now_ms()));
            shared.set_error(|e| &mut e.vault, None);
            shared.changed();
        }
        Err(SyncError::Other(VaultError::Locked)) => {
            let unverified = shared.with(|s| s.login.unverified_key);
            if unverified {
                forget_wrong_key(shared, &target.pair.key);
            }
            shared.set_error(|e| &mut e.vault, Some(VaultError::Locked.to_string()));
        }
        Err(SyncError::OverLimit(limit)) => {
            let message = match &target.account {
                Some(account) => totp::limit_message(totp::item_limit(account.plus)).to_owned(),
                None => vault::self_hosted_limit_message(limit),
            };
            shared.set_error(|e| &mut e.vault, Some(message));
        }
        Err(SyncError::Other(other)) => shared.set_error(|e| &mut e.vault, Some(other.to_string())),
    }
}

/// Why one sync stopped; the limit travels with an over-limit refusal.
enum SyncError {
    OverLimit(usize),
    Other(VaultError),
}

impl From<VaultError> for SyncError {
    fn from(error: VaultError) -> Self {
        Self::Other(error)
    }
}

async fn sync_once(shared: &Arc<Shared>, target: &Target) -> Result<(), SyncError> {
    let salt = target
        .account
        .as_ref()
        .map_or(vault::SELF_HOSTED_SALT, |a| a.subject.as_str());
    let key = VaultKey::derive(&target.pair.key, salt);
    for _ in 0..3 {
        let snapshot = match &target.account {
            Some(account) => vault::get(&shared.client, &target.server, &account.token).await,
            None => {
                vault::get_self_hosted(&shared.client, &target.server, &target.pair.token).await
            }
        }?;
        let remote = vault::remote_rows(&key, &snapshot)?;
        let (local, base) = shared.with(|s| {
            (
                s.rows.clone(),
                s.meta
                    .vault_base
                    .get(target.base_key())
                    .cloned()
                    .unwrap_or_default(),
            )
        });
        let merged = vault::merge(&base, &local, &remote);
        if merged.len() > snapshot.limit {
            return Err(SyncError::OverLimit(snapshot.limit));
        }
        if snapshot.revision == 0 || merged != remote {
            let items = merged
                .iter()
                .map(|row| vault::seal_item(&key, row))
                .collect::<Result<Vec<_>, _>>()?;
            let put = match &target.account {
                Some(account) => {
                    vault::put(
                        &shared.client,
                        &target.server,
                        &account.token,
                        snapshot.revision,
                        &items,
                    )
                    .await
                }
                None => {
                    vault::put_self_hosted(
                        &shared.client,
                        &target.server,
                        &target.pair.token,
                        snapshot.revision,
                        &items,
                    )
                    .await
                }
            };
            match put {
                Err(VaultError::Conflict) => continue,
                Err(VaultError::OverLimit) => {
                    return Err(SyncError::OverLimit(snapshot.limit));
                }
                other => other?,
            }
        }
        settle(shared, target, &local, merged);
        return Ok(());
    }
    Err(VaultError::Conflict.into())
}

/// Stores the merged rows and the new baseline, unless the rows or the login changed while the
/// sync ran; then the next sync merges again.
fn settle(shared: &Arc<Shared>, target: &Target, local: &[vault::Row], merged: Vec<vault::Row>) {
    let hashes = vault::hashes(&merged);
    let mut rows_changed = false;
    let applied = shared.change_rows(|s| {
        let same_login = s.login.account == target.account
            && s.login.pair.as_ref().map(|p| (&p.key, &p.token, &p.server))
                == Some((&target.pair.key, &target.pair.token, &target.pair.server));
        if !same_login || s.rows != local {
            return Err(());
        }
        rows_changed = s.rows != merged;
        s.rows = merged;
        s.meta
            .vault_base
            .insert(target.base_key().to_owned(), hashes);
        s.login.unverified_key = false;
        Ok(())
    });
    match applied {
        // change_rows saved everything when the rows changed; save the baseline otherwise.
        Ok(()) if !rows_changed => shared.save(&[Item::Meta, Item::Login]),
        Ok(()) => shared.save(&[Item::Login]),
        Err(()) => shared.vault_now.notify_one(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::backend;
    use super::*;
    use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
    use pautofill_core::session::HOSTED_SMS_SERVER;
    use serde_json::{Value, json};
    use std::sync::Mutex;

    const KEY: &str = "0123456789abcdefghijklmnopqrstuv";

    async fn serve(router: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        url
    }

    fn account() -> Account {
        Account {
            token: "a".repeat(64),
            expires: now_ms() + 3_600_000,
            plus: false,
            username: "ana".into(),
            subject: "42".into(),
        }
    }

    fn pair(server: &str, key: &str) -> Pair {
        Pair {
            key: key.into(),
            token: "b".repeat(64),
            server: server.into(),
            username: Some("ana".into()),
            subject: Some("42".into()),
            personal_kit: Some(true),
        }
    }

    #[tokio::test]
    async fn sms_codes_are_opened_held_and_verify_the_key() {
        let key: [u8; 32] = KEY.as_bytes().try_into().unwrap();
        #[allow(clippy::cast_precision_loss)]
        let now_s = now_ms() as f64 / 1000.0;
        let message = |n: u8, body: &str| {
            let nonce = [n; 12];
            json!({"body": sms::seal(&key, &nonce, &json!({"sender": "Bank", "body": body}).to_string()),
                "archived_at": now_s - 10.0})
        };
        let rows = json!([
            message(1, "Your verification code is 482913."),
            message(2, "Lunch at noon?"),
            message(3, "Your code is 1234\n\n@example.com #1234"),
        ]);
        let server = serve(Router::new().route(
            "/otp/recent",
            get(move || {
                let rows = rows.clone();
                async move { Json(rows) }
            }),
        ))
        .await;

        let (app, _) = backend(|_| {});
        let shared = app.shared().clone();
        let mut events = app.subscribe();
        let good = pair(&server, KEY);
        shared.test_change_login(|s| {
            s.login.pair = Some(good.clone());
            s.login.unverified_key = true;
        });
        fetch_recent(&shared, &good).await.ok().unwrap();
        let codes = app.codes("x", now_ms()).sms;
        // Only the untagged code: a site-tagged one is for its site alone.
        assert_eq!(codes.len(), 1);
        assert_eq!(
            (codes[0].code.as_str(), codes[0].name.as_str()),
            ("482913", "Bank")
        );
        assert!(codes[0].expires_ms > now_ms());
        assert!(!shared.test_with(|s| s.login.unverified_key));
        let mut saw_code = false;
        while let Ok(event) = events.try_recv() {
            saw_code |= event
                == (Event::Code {
                    source: CodeSource::Sms,
                });
        }
        assert!(saw_code);
        // The same messages again add nothing.
        fetch_recent(&shared, &good).await.ok().unwrap();
        assert_eq!(app.codes("x", now_ms()).sms.len(), 1);

        // A key that was just entered and opens nothing is dropped again.
        let wrong = pair(&server, &"z".repeat(32));
        shared.test_change_login(|s| {
            s.login.pair = Some(wrong.clone());
            s.login.unverified_key = true;
        });
        assert!(matches!(
            fetch_recent(&shared, &wrong).await,
            Err(Failure::Stop(_))
        ));
        assert!(shared.test_with(|s| s.login.pair.is_none()));
        assert!(app.snapshot().errors.sms.is_some());
    }

    #[derive(Default)]
    struct Vault {
        revision: u64,
        items: Vec<String>,
    }

    #[tokio::test]
    async fn vault_sync_both_ways() {
        let vault = Arc::new(Mutex::new(Vault::default()));
        let router = Router::new()
            .route(
                "/v1/authenticator-vault",
                get(|State(v): State<Arc<Mutex<Vault>>>| async move {
                    let v = v.lock().unwrap();
                    Json(json!({"revision": v.revision, "items": v.items, "limit": 5}))
                })
                .put(
                    |State(v): State<Arc<Mutex<Vault>>>, Json(body): Json<Value>| async move {
                        let mut v = v.lock().unwrap();
                        if body["revision"].as_u64() != Some(v.revision) {
                            return StatusCode::CONFLICT;
                        }
                        v.revision += 1;
                        v.items = serde_json::from_value(body["items"].clone()).unwrap();
                        StatusCode::NO_CONTENT
                    },
                ),
            )
            .with_state(vault.clone());
        let server = serve(router).await;

        let (app, _) = backend(|_| {});
        let shared = app.shared().clone();
        shared.test_change_login(|s| {
            s.login.account = Some(account());
            s.login.autofill_server = Some(server.clone());
            s.login.pair = Some(pair(HOSTED_SMS_SERVER, KEY));
        });
        let key = VaultKey::derive(KEY, "42");
        let first = app.add_entry("GEZDGNBVGY3TQOJQ", Some("Local")).unwrap();

        // Local to remote.
        sync_vault(&shared).await;
        assert_eq!(app.snapshot().errors.vault, None);
        assert!(app.snapshot().vault_synced_ms.is_some());
        let remote: Vec<String> = vault.lock().unwrap().items.clone();
        assert_eq!(remote.len(), 1);
        assert_eq!(vault::open_item(&key, &remote[0]).unwrap().id, first);

        // Remote to local.
        let added = vault::Row {
            id: "00000000-0000-4000-8000-000000000009".into(),
            uri: "otpauth://totp/Remote?secret=GEZDGNBVGY3TQOJQ".into(),
            sites: vec![],
        };
        {
            let mut v = vault.lock().unwrap();
            v.items.push(vault::seal_item(&key, &added).unwrap());
            v.revision += 1;
        }
        let revision = shared.test_with(|s| s.meta.revision);
        sync_vault(&shared).await;
        let names: Vec<String> = app
            .snapshot()
            .authenticators
            .iter()
            .map(|a| a.name.clone())
            .collect();
        assert_eq!(names, ["Local", "Remote"]);
        assert!(shared.test_with(|s| s.meta.revision) > revision);

        // A local removal reaches the vault.
        assert!(app.remove_entry(&first));
        sync_vault(&shared).await;
        let remote: Vec<String> = vault.lock().unwrap().items.clone();
        assert_eq!(remote.len(), 1);
        assert_eq!(vault::open_item(&key, &remote[0]).unwrap(), added);

        // Another archive key cannot open the vault.
        shared.test_change_login(|s| s.login.pair = Some(pair(HOSTED_SMS_SERVER, &"y".repeat(32))));
        sync_vault(&shared).await;
        assert_eq!(
            app.snapshot().errors.vault.as_deref(),
            Some(VaultError::Locked.to_string().as_str())
        );
    }
    #[tokio::test]
    async fn self_hosted_vault_syncs_without_an_account() {
        let vault = Arc::new(Mutex::new(Vault::default()));
        let token = format!("Bearer {}", "b".repeat(64));
        let allowed = move |h: &axum::http::HeaderMap| {
            h.get("authorization").and_then(|v| v.to_str().ok()) == Some(token.as_str())
        };
        let read = allowed.clone();
        let router = Router::new()
            .route(
                "/v1/authenticator-vault",
                get(
                    move |State(v): State<Arc<Mutex<Vault>>>, h: axum::http::HeaderMap| async move {
                        if !read(&h) {
                            return Err(StatusCode::UNAUTHORIZED);
                        }
                        let v = v.lock().unwrap();
                        Ok(Json(
                            json!({"revision": v.revision, "items": v.items, "limit": 2}),
                        ))
                    },
                )
                .put(
                    move |State(v): State<Arc<Mutex<Vault>>>,
                          h: axum::http::HeaderMap,
                          Json(body): Json<Value>| async move {
                        if !allowed(&h) {
                            return StatusCode::UNAUTHORIZED;
                        }
                        let mut v = v.lock().unwrap();
                        if body["revision"].as_u64() != Some(v.revision) {
                            return StatusCode::CONFLICT;
                        }
                        v.revision += 1;
                        v.items = serde_json::from_value(body["items"].clone()).unwrap();
                        StatusCode::NO_CONTENT
                    },
                ),
            )
            .with_state(vault.clone());
        let server = format!("{}/v1", serve(router).await);

        let (app, _) = backend(|_| {});
        let shared = app.shared().clone();
        let own = Pair {
            subject: None,
            personal_kit: None,
            username: None,
            ..pair(&server, KEY)
        };
        shared.test_change_login(|s| s.login.pair = Some(own.clone()));
        let key = VaultKey::derive(KEY, vault::SELF_HOSTED_SALT);
        let first = app.add_entry("GEZDGNBVGY3TQOJQ", Some("Mine")).unwrap();

        sync_vault(&shared).await;
        assert_eq!(app.snapshot().errors.vault, None);
        let remote: Vec<String> = vault.lock().unwrap().items.clone();
        assert_eq!(remote.len(), 1);
        assert_eq!(vault::open_item(&key, &remote[0]).unwrap().id, first);
        assert!(shared.test_with(|s| s.meta.vault_base.contains_key("local")));

        // The server's own limit, in its own words.
        app.add_entry("GEZDGNBVGY3TQOJR", Some("Two")).unwrap();
        app.add_entry("GEZDGNBVGY3TQOJS", Some("Three")).unwrap();
        sync_vault(&shared).await;
        assert_eq!(
            app.snapshot().errors.vault,
            Some(vault::self_hosted_limit_message(2))
        );

        // A refused token says so.
        shared.test_change_login(|s| {
            s.login.pair = Some(Pair {
                token: "c".repeat(64),
                ..own.clone()
            });
        });
        sync_vault(&shared).await;
        assert_eq!(
            app.snapshot().errors.vault.as_deref(),
            Some(VaultError::TokenRefused.to_string().as_str())
        );
    }

    /// Reads a real pVault vault the extension wrote: set `PAUTOFILL_PSMS_SERVER`, `_TOKEN` and `_KEY`.
    #[tokio::test]
    #[ignore = "needs a running pVault server"]
    async fn opens_a_vault_the_extension_wrote() {
        let var = |name: &str| std::env::var(format!("PAUTOFILL_PSMS_{name}")).unwrap();
        let (server, token, key) = (var("SERVER"), var("TOKEN"), var("KEY"));
        let snapshot = vault::get_self_hosted(&reqwest::Client::new(), &server, &token)
            .await
            .unwrap();
        let rows = vault::remote_rows(&VaultKey::derive(&key, vault::SELF_HOSTED_SALT), &snapshot)
            .unwrap();
        assert_ne!(rows.len(), 0);
        println!("opened {} rows", rows.len());
    }
}

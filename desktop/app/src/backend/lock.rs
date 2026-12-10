//! Locking pAutofill when it is not in use.
//!
//! The app locks 10 minutes after it was last used, when the screen locks and when the computer
//! sleeps, and starts locked. While locked the picker shows no codes and the bridge gives
//! browsers neither the login nor the authenticators. A Papamo account unlocks with its
//! password, checked by papamo.dev; Touch ID or Windows Hello can stand in once switched on. A
//! setup without a Papamo account unlocks with the computer's own sign-in.

use std::{
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use super::{Shared, state::State};

/// How long pAutofill stays unlocked without being used. The same in the extension.
pub const IDLE: Duration = Duration::from_secs(600);
/// How often the lock loop looks at the clock and the screen.
const TICK: Duration = Duration::from_secs(5);
/// A gap this much longer between wall-clock and monotonic time means the computer slept.
const SLEPT: Duration = Duration::from_secs(20);

/// What unlocks pAutofill.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum UnlockWith {
    /// The Papamo account's password (or Touch ID / Windows Hello, if switched on).
    Password { username: String },
    /// The computer's own sign-in: Touch ID, Windows Hello or the account password.
    #[default]
    System,
}

/// Whether anything worth locking is kept (a login or authenticators), and something can unlock
/// it: a Papamo password, or the system's own check. Windows without Windows Hello has no check
/// pAutofill can call, so a setup there with no Papamo account does not lock.
pub(super) fn worth_locking(s: &State) -> bool {
    let kept = s.login.account.is_some() || s.login.pair.is_some() || !s.rows.is_empty();
    kept && (matches!(unlock_with(s), UnlockWith::Password { .. }) || s.can_confirm_owner)
}

/// How the current setup unlocks.
pub(super) fn unlock_with(s: &State) -> UnlockWith {
    match (&s.login.account, s.login.subject()) {
        (Some(account), Some(_)) if !account.username.is_empty() => UnlockWith::Password {
            username: account.username.clone(),
        },
        _ => UnlockWith::System,
    }
}

/// Locks if there is anything to lock. Returns whether that changed anything.
pub(super) fn lock(s: &mut State) -> bool {
    let lock = worth_locking(s) && !s.locked;
    if lock {
        s.locked = true;
        s.errors.unlock = None;
    }
    lock
}

/// Unlocks and counts it as use.
pub(super) fn unlock(s: &mut State) {
    s.locked = false;
    s.unlocking = false;
    s.errors.unlock = None;
    s.last_used = Some(Instant::now());
}

/// Locks after [`IDLE`], when the screen locks, and after the computer has slept.
pub(super) fn start(shared: &Arc<Shared>) {
    let shared = shared.clone();
    let idle = shared.config.idle_lock;
    let screen_locked = shared.config.screen_locked.clone();
    shared.handle.clone().spawn(async move {
        let mut wall = SystemTime::now();
        let mut mono = Instant::now();
        loop {
            tokio::time::sleep(TICK).await;
            let (now_wall, now_mono) = (SystemTime::now(), Instant::now());
            let walled = now_wall.duration_since(wall).unwrap_or_default();
            let slept = walled.saturating_sub(now_mono - mono) > SLEPT;
            (wall, mono) = (now_wall, now_mono);
            let screen = screen_locked();
            let changed = shared.with(|s| {
                // Idle time counts from the first time the loop sees it unlocked.
                let used = *s.last_used.get_or_insert(now_mono);
                let idle = !s.locked && used.elapsed() >= idle;
                (slept || screen || idle) && lock(s)
            });
            if changed {
                shared.changed();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::{sync::Arc, time::Duration};

    use axum::{Json, Router, http::StatusCode, routing::post};
    use pautofill_core::session::Account;
    use serde_json::{Value, json};

    use super::UnlockWith;
    use crate::backend::{PickerData, now_ms, testing::backend};

    const KEY: &str = "JBSWY3DPEHPK3PXP";

    fn account() -> Account {
        Account {
            token: "a".repeat(64),
            expires: now_ms() + 3_600_000,
            plus: false,
            username: "ana".into(),
            subject: "42".into(),
        }
    }

    #[test]
    fn locks_only_what_something_can_unlock() {
        // Nothing kept: nothing to lock.
        let (app, _) = backend(|_| {});
        app.lock_now();
        assert!(!app.locked());

        // Authenticators only, and the system cannot confirm the owner: stays open.
        app.add_entry(KEY, Some("Bank")).unwrap();
        app.lock_now();
        assert!(!app.locked());

        // The system can confirm the owner: locks, shows nothing, and unlocks with it.
        let (app, _) = backend(|c| c.can_confirm_owner = Arc::new(|| true));
        app.add_entry(KEY, Some("Bank")).unwrap();
        app.lock_now();
        let snapshot = app.snapshot();
        assert!(snapshot.locked);
        assert_eq!(snapshot.unlock_with, UnlockWith::System);
        assert_eq!(app.codes("", now_ms()), PickerData::default());
        app.unlock_by_system();
        assert!(!app.locked());
        assert_eq!(app.codes("", now_ms()).totp.len(), 1);

        // A Papamo account always locks: its password unlocks it.
        let (app, _) = backend(|_| {});
        app.shared()
            .test_change_login(|s| s.login.account = Some(account()));
        app.lock_now();
        assert!(app.locked());
        assert_eq!(
            app.snapshot().unlock_with,
            UnlockWith::Password {
                username: "ana".into()
            }
        );
    }

    #[test]
    fn locks_when_the_screen_locks_and_after_the_idle_time() {
        let (app, _) = backend(|c| {
            c.can_confirm_owner = Arc::new(|| true);
            c.screen_locked = Arc::new(|| true);
        });
        app.add_entry(KEY, Some("Bank")).unwrap();
        std::thread::sleep(super::TICK + Duration::from_secs(1));
        assert!(app.locked(), "the screen is locked");

        let (app, _) = backend(|c| {
            c.can_confirm_owner = Arc::new(|| true);
            c.idle_lock = Duration::from_millis(1);
        });
        app.add_entry(KEY, Some("Bank")).unwrap();
        // The first tick starts the count; the next one finds it idle.
        std::thread::sleep(2 * super::TICK + Duration::from_secs(1));
        assert!(app.locked(), "idle");
    }

    /// A stand-in for `papamo.dev/api/pautofill/check`, where "right" is the password.
    async fn papamo() -> String {
        let route = Router::new().route(
            "/check",
            post(|Json(body): Json<Value>| async move {
                let right = body["password"] == "right"
                    && body["subject"] == "42"
                    && body["username"] == "ana";
                if right {
                    (StatusCode::OK, Json(json!({ "ok": true })))
                } else {
                    (
                        StatusCode::UNAUTHORIZED,
                        Json(json!({ "error": "Wrong password." })),
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, route).await });
        format!("http://{address}")
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_papamo_password_unlocks() {
        let api = papamo().await;
        let (app, _) = backend(|c| c.password_api = api);
        app.shared()
            .test_change_login(|s| s.login.account = Some(account()));
        app.lock_now();
        let settle = || async {
            for _ in 0..100 {
                if !app.snapshot().unlocking {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };

        app.unlock_with_password("wrong");
        settle().await;
        let snapshot = app.snapshot();
        assert!(snapshot.locked);
        assert_eq!(snapshot.errors.unlock.as_deref(), Some("Wrong password."));

        app.unlock_with_password("right");
        settle().await;
        let snapshot = app.snapshot();
        assert!(!snapshot.locked);
        assert_eq!(snapshot.errors.unlock, None);
    }
}

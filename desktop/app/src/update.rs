//! Keeps pAutofill up to date. Shortly after it starts and every six hours after, it asks
//! GitHub for a newer desktop release, downloads this system's file, checks it against the
//! release's checksums, and installs it once no pAutofill window is open, so an update never
//! closes the picker or Settings under someone. "Check now" in Settings installs right away.
//!
//! Where pAutofill cannot replace itself (run from a disk image, a folder it may not write to,
//! or the Windows zip), it says a version is ready and links to its release instead.

use std::{path::PathBuf, time::Duration};

use gpui_kit::{App, AsyncApp, Global};
use pautofill_core::update::{self as releases, System, Update, Version};

/// This build's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const FIRST_CHECK: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// How often a waiting update looks again for a moment with no window open, or for "Restart
/// to update".
const WAIT_FOR_IDLE: Duration = Duration::from_secs(2);

const SYSTEM: Option<System> = if cfg!(target_os = "macos") {
    Some(System::Mac)
} else if cfg!(target_os = "windows") {
    Some(System::Windows)
} else {
    None
};

/// Where updating stands, as Settings shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    /// Nothing checked yet this run.
    Idle,
    Checking,
    UpToDate,
    Downloading(Version),
    /// Downloaded and checked, waiting for no window to be open.
    Waiting(Version),
    Installing(Version),
    /// Newer, but this copy cannot replace itself: get it from its release page.
    Manual {
        version: Version,
        page: String,
    },
    /// Something went wrong; the next check tries again.
    Failed(String),
    /// This system has no installable release.
    Unsupported,
}

impl Status {
    /// The line Settings shows under the version.
    pub fn describe(&self) -> String {
        match self {
            Self::Idle => "Checks for updates on its own".into(),
            Self::Checking => "Checking for updates…".into(),
            Self::UpToDate => "Up to date".into(),
            Self::Downloading(v) => format!("Downloading {v}…"),
            Self::Waiting(v) => {
                format!("{v} is ready. It installs once pAutofill's windows are closed.")
            }
            Self::Installing(v) => format!("Installing {v}…"),
            Self::Manual { version, .. } => {
                format!("{version} is available. Download it to replace this copy.")
            }
            Self::Failed(why) => format!("Could not update: {why}"),
            Self::Unsupported => "Updates are not available on this system yet".into(),
        }
    }
}

pub struct Updates {
    pub status: Status,
    /// A check, download or install is under way.
    busy: bool,
    /// "Restart to update" was chosen for a waiting update.
    install_now: bool,
}

impl Global for Updates {}

/// Starts checking: once shortly after launch, then every six hours, while automatic updates
/// are on.
pub fn start(cx: &mut App) {
    let status = if SYSTEM.is_some() {
        Status::Idle
    } else {
        Status::Unsupported
    };
    cx.set_global(Updates {
        status,
        busy: false,
        install_now: false,
    });
    if SYSTEM.is_none() {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FIRST_CHECK).await;
        loop {
            cx.update(|cx| {
                if automatic(cx) {
                    run(false, cx);
                }
            });
            cx.background_executor().timer(EVERY).await;
        }
    })
    .detach();
}

/// The current status.
pub fn status(cx: &App) -> Status {
    cx.try_global::<Updates>()
        .map_or(Status::Unsupported, |u| u.status.clone())
}

/// Checks now and installs whatever it finds without waiting, reopening Settings after. With
/// an update already waiting, installs that one.
pub fn check_now(cx: &mut App) {
    if let Some(updates) = cx
        .has_global::<Updates>()
        .then(|| cx.global_mut::<Updates>())
        && matches!(updates.status, Status::Waiting(_))
    {
        updates.install_now = true;
        return;
    }
    run(true, cx);
}

fn automatic(cx: &App) -> bool {
    cx.try_global::<crate::Service>()
        .is_some_and(|service| service.0.settings().auto_update)
}

fn set(status: Status, cx: &mut App) {
    if cx.has_global::<Updates>() {
        cx.global_mut::<Updates>().status = status;
    }
    crate::ui::settings::refresh(cx);
}

fn current() -> Version {
    Version::parse(CURRENT).unwrap_or(Version(0, 0, 0))
}

/// Runs a reqwest future on a runtime of its own, off the UI thread.
fn blocking<T>(work: impl AsyncFnOnce(&reqwest::Client) -> Result<T, String>) -> Result<T, String> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async {
        let client = releases::client().map_err(|e| e.to_string())?;
        work(&client).await
    })
}

fn run(asked: bool, cx: &mut App) {
    let Some(system) = SYSTEM else { return };
    {
        let Some(updates) = cx.try_global::<Updates>() else {
            return;
        };
        if updates.busy {
            return;
        }
    }
    cx.global_mut::<Updates>().busy = true;
    set(Status::Checking, cx);
    cx.spawn(async move |cx| {
        let found = cx
            .background_executor()
            .spawn(async move {
                blocking(async |client| {
                    releases::check(client, current(), system)
                        .await
                        .map_err(|e| e.to_string())
                })
            })
            .await;
        let update = match found {
            Ok(Some(update)) => update,
            Ok(None) => return finish(Status::UpToDate, cx),
            Err(why) => return finish(Status::Failed(why), cx),
        };
        if !crate::platform::can_replace_self() {
            let status = Status::Manual {
                version: update.version,
                page: update.page.clone(),
            };
            return finish(status, cx);
        }
        cx.update(|cx| set(Status::Downloading(update.version), cx));
        let file = download_path(&update);
        let target = file.clone();
        let fetched = cx
            .background_executor()
            .spawn(async move {
                let job = update.clone();
                blocking(async move |client| {
                    if let Some(folder) = target.parent() {
                        let _ = std::fs::remove_dir_all(folder);
                        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
                    }
                    releases::download(client, &job, &target)
                        .await
                        .map_err(|e| e.to_string())
                })
                .map(|()| update)
            })
            .await;
        let update = match fetched {
            Ok(update) => update,
            Err(why) => return finish(Status::Failed(why), cx),
        };
        // An automatic update waits until no pAutofill window is open, or until "Restart to
        // update" is chosen.
        let mut show = asked;
        if !asked {
            cx.update(|cx| set(Status::Waiting(update.version), cx));
            loop {
                let (idle, now) =
                    cx.update(|cx| (cx.windows().is_empty(), cx.global::<Updates>().install_now));
                if idle || now {
                    show = now;
                    break;
                }
                cx.background_executor().timer(WAIT_FOR_IDLE).await;
            }
        }
        cx.update(|cx| set(Status::Installing(update.version), cx));
        let installed = cx
            .background_executor()
            .spawn(async move { crate::platform::install_update(&file, show) })
            .await;
        match installed {
            // The installer takes over from here and opens the new version.
            Ok(()) => cx.update(|cx| cx.quit()),
            Err(why) => finish(Status::Failed(why), cx),
        }
    })
    .detach();
}

fn finish(status: Status, cx: &mut AsyncApp) {
    cx.update(|cx| {
        if cx.has_global::<Updates>() {
            let updates = cx.global_mut::<Updates>();
            updates.busy = false;
            updates.install_now = false;
        }
        set(status, cx);
    });
}

/// A folder of its own in the temporary folder, emptied before each download.
fn download_path(update: &Update) -> PathBuf {
    std::env::temp_dir()
        .join("pautofill-update")
        .join(&update.name)
}

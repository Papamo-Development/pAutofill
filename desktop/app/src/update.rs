//! Keeps pAutofill up to date. Shortly after it starts, every six hours after, and whenever
//! the version in Settings is clicked, it asks GitHub for a newer desktop release. A newer one
//! is downloaded and checked against the release's checksums, then waits: "Restart now" in
//! Settings installs it at once, and otherwise it is installed the next time pAutofill starts.
//!
//! Where pAutofill cannot replace itself (run from a disk image, a folder it may not write to,
//! or the Windows zip), it says a version is ready and links to its release instead.

use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
    time::Duration,
};

use gpui_kit::{App, AsyncApp, Global};
use pautofill_core::update::{self as releases, System, Update, Version};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// This build's version.
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const FIRST_CHECK: Duration = Duration::from_secs(30);
const EVERY: Duration = Duration::from_secs(6 * 60 * 60);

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
    /// Downloaded and checked: installs on "Restart now" or the next start.
    Ready(Version),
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
            Self::Idle => "Click to check for updates.".into(),
            Self::UpToDate => "Up to date. Click to check again.".into(),
            Self::Checking => "Checking for updates…".into(),
            Self::Downloading(v) => format!("Downloading {v}…"),
            Self::Ready(v) => format!("{v} is ready. It installs when pAutofill restarts."),
            Self::Installing(v) => format!("Installing {v}…"),
            Self::Manual { version, .. } => {
                format!("{version} is available. Download it to replace this copy.")
            }
            Self::Failed(why) => format!("Could not update: {why}. Click to try again."),
            Self::Unsupported => "Updates are not available on this system yet".into(),
        }
    }

    /// A check, download or install is under way.
    pub fn busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading(_) | Self::Installing(_)
        )
    }
}

struct Updates {
    status: Status,
    /// The downloaded update, once it is ready.
    pending: Option<Pending>,
}

impl Global for Updates {}

/// A downloaded, checked update waiting to be installed, as kept beside it on disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Pending {
    version: String,
    /// The file's name in the updates folder.
    file: String,
    /// Its SHA-256, checked again before it is installed.
    sha256: String,
}

/// The folder downloaded updates wait in, inside pAutofill's own data folder.
fn folder() -> PathBuf {
    crate::data_dir().join("updates")
}

fn record() -> PathBuf {
    folder().join("pending.json")
}

fn hash(file: &Path) -> Option<String> {
    let bytes = std::fs::read(file).ok()?;
    let digest = Sha256::digest(&bytes);
    Some(digest.iter().fold(String::new(), |mut out, byte| {
        let _ = write!(out, "{byte:02x}");
        out
    }))
}

/// The update waiting on disk, if it is newer than this copy and still matches its checksum.
/// Anything else in the folder is cleared away.
fn waiting() -> Option<(Pending, PathBuf)> {
    let found = std::fs::read(record())
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Pending>(&bytes).ok())
        .filter(|pending| {
            Version::parse(&pending.version).is_some_and(|version| version > current())
        })
        .map(|pending| {
            let file = folder().join(&pending.file);
            (pending, file)
        })
        .filter(|(pending, file)| {
            !pending.file.contains(['/', '\\']) && hash(file).as_deref() == Some(&pending.sha256)
        });
    if found.is_none() {
        let _ = std::fs::remove_dir_all(folder());
    }
    found
}

/// Called first thing at launch: installs an update downloaded earlier and returns true, in
/// which case this copy should quit at once and let the installer open the new one.
pub fn install_waiting(show: bool) -> bool {
    if SYSTEM.is_none() || !crate::platform::can_replace_self() {
        return false;
    }
    let Some((_, file)) = waiting() else {
        return false;
    };
    if crate::platform::install_update(&file, show).is_err() {
        // Never try the same file at every start.
        let _ = std::fs::remove_dir_all(folder());
        return false;
    }
    true
}

/// Starts checking: once shortly after launch, then every six hours.
pub fn start(cx: &mut App) {
    let status = if SYSTEM.is_some() {
        Status::Idle
    } else {
        Status::Unsupported
    };
    cx.set_global(Updates {
        status,
        pending: None,
    });
    if SYSTEM.is_none() {
        return;
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(FIRST_CHECK).await;
        loop {
            cx.update(check_now);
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

/// Installs the downloaded update now, and opens the new version with Settings.
pub fn restart_now(cx: &mut App) {
    let Some(pending) = cx.try_global::<Updates>().and_then(|u| u.pending.clone()) else {
        return;
    };
    let Some(version) = Version::parse(&pending.version) else {
        return;
    };
    set(Status::Installing(version), cx);
    let file = folder().join(&pending.file);
    cx.spawn(async move |cx| {
        let installed = cx
            .background_executor()
            .spawn(async move { crate::platform::install_update(&file, true) })
            .await;
        match installed {
            // The installer takes over from here and opens the new version.
            Ok(()) => cx.update(|cx| cx.quit()),
            Err(why) => cx.update(|cx| set(Status::Failed(why), cx)),
        }
    })
    .detach();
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

/// Looks for a newer version and downloads it. Does nothing while one is being checked,
/// downloaded or installed, or once one is ready.
pub fn check_now(cx: &mut App) {
    let Some(system) = SYSTEM else { return };
    let Some(updates) = cx.try_global::<Updates>() else {
        return;
    };
    if updates.status.busy() || matches!(updates.status, Status::Ready(_)) {
        return;
    }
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
        // Downloaded earlier and still waiting: nothing to fetch.
        if let Some((pending, _)) = waiting()
            && pending.version == update.version.to_string()
        {
            let version = update.version;
            cx.update(|cx| {
                cx.global_mut::<Updates>().pending = Some(pending);
                set(Status::Ready(version), cx);
            });
            return;
        }
        cx.update(|cx| set(Status::Downloading(update.version), cx));
        let fetched = cx
            .background_executor()
            .spawn(async move { fetch(&update).map(|pending| (update.version, pending)) })
            .await;
        match fetched {
            Ok((version, pending)) => cx.update(|cx| {
                cx.global_mut::<Updates>().pending = Some(pending);
                set(Status::Ready(version), cx);
            }),
            Err(why) => finish(Status::Failed(why), cx),
        }
    })
    .detach();
}

/// Downloads the update into an emptied updates folder and records it as waiting.
fn fetch(update: &Update) -> Result<Pending, String> {
    let folder = folder();
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let file = folder.join(&update.name);
    let job = update.clone();
    let target = file.clone();
    blocking(async move |client| {
        releases::download(client, &job, &target)
            .await
            .map_err(|e| e.to_string())
    })?;
    let pending = Pending {
        version: update.version.to_string(),
        file: update.name.clone(),
        sha256: hash(&file).ok_or("could not read the download")?,
    };
    let json = serde_json::to_vec(&pending).map_err(|e| e.to_string())?;
    std::fs::write(record(), json).map_err(|e| e.to_string())?;
    Ok(pending)
}

fn finish(status: Status, cx: &mut AsyncApp) {
    cx.update(|cx| set(status, cx));
}

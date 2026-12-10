#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::*;

/// What was chosen from pAutofill's icon in the menu bar or notification area.
#[derive(Clone, Copy, Debug)]
pub enum Chosen {
    /// The Settings tab, offered while signed in.
    Settings,
    /// The window as it opens on its own: the sign-in page while signed out.
    Open,
    CheckUpdates,
    Quit,
}

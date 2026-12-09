# Handoff

## Gaps between the extension and the desktop app

Each is something one side does and the other does not, with the reason.

- **Search and arrow keys in the list.** The desktop picker takes the keyboard, so typing filters and the arrow keys, Return and Tab work in it. The extension's panel on a page never takes focus from the field it fills, so it is mouse only; the toolbar popup has search.
- **Tab fills an arriving code.** Desktop only: while its small offer is showing, the app holds Tab system-wide. A page's Tab belongs to the page, so the extension's suggestion is clicked.
- **Per-context "Recent".** The extension keys last use by page origin, the desktop app by the front app's identifier (the bundle identifier on macOS). The rule is the same: one list, newest first, of codes by arrival and entries by last use.
- **An email code's time on a page.** The extension's email offer carries no arrival time until it is redeemed, so the panel lists it as the newest. The desktop app knows when it arrived.
- **Authenticators without a Papamo account.** Both sync every authenticator while a Papamo account is signed in and unlocked, and hold that plan's limit (5 on Free, 5,000 on Plus; Business counts as Plus until the account names its plan). With a self-hosted pVault and no account, both keep the device's own authenticators (the extension's owner `local`) and sync them with that server's vault at `<server>/authenticator-vault?format=2`, behind its browser token. The vault key uses the salt `psms` in place of an account subject, so the server holds only ciphertext; its limit is 50,000. A server older than the vault answers 404, which both show as "Update your pVault server to sync authenticators." The desktop app also keeps authenticators with nothing connected; they stay on that computer.
- **Adding entries.** Both take a setup key or link, QR images (one account fills the form, a batch adds them all), Google Authenticator transfers and decrypted backups (2FAS, Aegis, andOTP, Bitwarden, CSV, 1Password `export.data`), through the same parser (`extension/import-totp.js`, `desktop/core/src/import.rs`). Only the extension scans the open page, which the app has none of, and reads a 1Password `.1pux` archive; the app asks for its `export.data`. To do: unzip `.1pux` in the app.
- **Tagged text messages.** A text tagged for a site (`@host #code`) is offered only on that site by the extension and never by the desktop app, which has no site to match.
- **Hotkey, open at login, menu-bar item.** The backend stores the hotkey and open-at-login settings; Settings does not offer them yet. The app takes the first free shortcut of Ctrl + Alt + Space, then Win + Shift + A, then Win + Alt + A (⌃ ⌥ Space, ⌃ ⇧ A, ⌃ ⌥ A on the Mac), because other apps hold the first. Windows has a notification-area icon (Settings, Quit) and the installer offers open at login; the Mac has no menu-bar item yet.
- **Welcome screen.** The desktop app opens on a welcome screen while nothing is set up (Sign in with Papamo, Use my own server, or skip). The extension shows the same two choices in its Settings tab.
- **Linux.** Only the macOS and Windows platform modules exist. Typing, field lookup, backdrops and a tray for Linux are to do.

## Windows

- `platform/windows.rs` types with `SendInput` (no permission needed) and finds the text cursor from the system caret, then UI Automation, then MSAA, on a thread it gives up on after 700 ms. It hands the keyboard back to the window the picker was opened over before typing, because Windows does not always do that by itself.
- The picker is one window that draws its own panel, border, shadow and arrow: Windows cannot cut its acrylic to the arrow's shape, and a separate arrow window cannot be made that small. The offer uses Windows 11 acrylic with the system's rounded corners; Windows 10 gets plain colours. Settings sits on Mica with the accent colour on its main buttons.
- `build.rs` puts the icon (resource 1, which GPUI and the tray load) and version details into `pautofill.exe`. Release builds have no console.
- `desktop/packaging/windows/package.ps1` makes the zip, and with Inno Setup 6 the per-user installer (Start menu entry, optional start at sign-in with `--background`). Neither is signed, so SmartScreen warns on first run.
- Not yet checked on Windows 10, on a display with a different scale from the main one, or against elevated apps: Windows does not let a normal app type into an app running as administrator.

## Updates

- The desktop app updates itself from GitHub releases (`desktop/core/src/update.rs`, `desktop/app/src/update.rs`): 30 seconds after it starts and every six hours, while "Install updates automatically" is on in Settings. It downloads this system's file, checks it against the release's `SHA256SUMS`, waits until no pAutofill window is open, then installs and reopens in the background. "Check now" installs at once and reopens Settings.
- Mac: the new app is copied out of the disk image beside the old one, its signature and bundle identifier checked, and a small script swaps them once the old process has quit. Windows: the installer runs silently and starts the new version. A copy that cannot replace itself (run from the disk image, from a folder it may not write to, or from the Windows zip) links to the release instead.
- Versions up to 0.1.2 have no updater and were signed ad hoc, so people install the first updating version by hand and allow Accessibility once more; after that the certificate keeps it.
- Linux has no release and no updater yet. The browser extension is updated by its stores.
- Settings may show a status change only when its window is next drawn: GPUI does not draw a window that is fully covered.

## Not deployed

The desktop app's own sign-in needs server changes that are written but not deployed: pVault hosted (apply `schema.sql`), then the receiver, then the Papamo site, in that order.

## Developing

- `desktop/packaging/macos/bundle.sh debug` builds `target/debug/pAutofill.app`. Debug bundles are signed by identifier so the Accessibility permission survives rebuilds.
- `PAUTOFILL_DEMO=1` fills the picker with made-up rows. `PAUTOFILL_NO_FOCUS=1` keeps the picker and offer from taking the keyboard or Tab, and `PAUTOFILL_AT=x,y,height` stands in for the text cursor; together they are for screenshots.

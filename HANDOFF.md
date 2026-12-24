# Handoff

## Gaps between the extension and the desktop app

Each is something one side does and the other does not, with the reason.

- **Search and arrow keys in the list.** The desktop picker takes the keyboard, so typing filters and the arrow keys, Return and Tab work in it. The extension's panel on a page never takes focus from the field it fills, so it is mouse only; the toolbar popup has search.
- **Tab fills an arriving code.** Desktop only: while its small offer is showing, the app holds Tab system-wide. A page's Tab belongs to the page, so the extension's suggestion is clicked.
- **Per-context "Recent".** The extension keys last use by page origin, the desktop app by the front app's identifier (the bundle identifier on macOS). The rule is the same: one list, newest first, of codes by arrival and entries by last use.
- **An email code's time on a page.** The extension's email offer carries no arrival time until it is redeemed, so the panel lists it as the newest. The desktop app knows when it arrived.
- **Connecting an inbox.** Each connected email address has its own connector address (`/v1/inboxes` on the receiver, up to 20 an account), and its codes carry `inbox`. The extension's setup and pVault on the web connect and remove inboxes; the desktop app lists them in Settings and copies their addresses, because it has no page for Gmail's confirmation or the test code. A self-hosted receiver makes one alias per website instead and has no inboxes, so its codes carry no `inbox`. Mail to the account's older shared alias still arrives, without `inbox`.
- **Authenticators without a Papamo account.** Both sync every authenticator while a Papamo account is signed in and unlocked, and hold that plan's limit (5 on Free, 5,000 on Plus; Business counts as Plus until the account names its plan). With a self-hosted pVault and no account, both keep the device's own authenticators (the extension's owner `local`) and sync them with that server's vault at `<server>/authenticator-vault?format=2`, behind its browser token. The vault key uses the salt `psms` in place of an account subject, so the server holds only ciphertext; its limit is 50,000. A server older than the vault answers 404, which both show as "Update your pVault server to sync authenticators." The desktop app also keeps authenticators with nothing connected; they stay on that computer.
- **Adding entries.** Both take a setup key or link, QR images (one account fills the form, a batch adds them all), Google Authenticator transfers and decrypted backups (2FAS, Aegis, andOTP, Bitwarden, CSV, 1Password `export.data`), through the same parser (`extension/import-totp.js`, `desktop/core/src/import.rs`). Only the extension scans the open page, which the app has none of, and reads a 1Password `.1pux` archive; the app asks for its `export.data`. To do: unzip `.1pux` in the app.
- **Exporting authenticators.** Extension only, on a page of its own (`extension/export.html`): tick the accounts and save them as `otpauth://` links (`.txt`) or a `name,login_totp` CSV, both of which either side imports. Entries saved without export access are left out. To do: the same in the app's Settings.
- **The Papamo Plus offer.** Only the extension's Settings shows it, on the Free plan, and hides it for a week when closed. The app names the plan beside the account instead.
- **Authenticators named after a site.** The extension offers an entry on a page when it is linked to the site, used there before, or named after it ("GitHub:ana" on github.com, `namedAfterSite` in `extension/recent.js`). The app's picker lists every entry, so it needs no such rule.
- **Tagged text messages.** A text tagged for a site (`@host #code`) is offered only on that site by the extension and never by the desktop app, which has no site to match.
- **Hotkey.** The backend stores a hotkey; Settings does not offer a choice yet. The app takes the first free shortcut of Ctrl + Alt + Space, then Win + Shift + A, then Win + Alt + A (⌃ ⌥ Space, ⌃ ⇧ A, ⌃ ⌥ A on the Mac), because other apps hold the first.
- **Open at login and the menu-bar icon.** Desktop only, both on by default and switched in Settings › App. Open at login uses `SMAppService` on the Mac (macOS 13 and later, listed in System Settings › Login Items) and the current user's `Run` key on Windows, the same value the installer writes. It is given to the system once, on the first start of a release build; after that the system's own list counts. The icon sits in the Mac's menu bar or the Windows notification area, with Settings, Check for updates and Quit.
- **Welcome screen.** The desktop app opens on a welcome screen while nothing is set up (Sign in with Papamo, Use my own server, or skip). The extension shows the same two choices in its Settings tab.
- **Locking.** Both lock 10 minutes after they were last used, when the screen locks, after the computer slept, and at start (the app's launch, the browser's start); while locked they show and hand out no codes (`desktop/app/src/backend/lock.rs`, `extension/lock.js`). Both need a Papamo account or a self-hosted pVault: signed out, they show only a sign-in page (username and password, or "Use my own server"), then a recovery kit page (the 12 or 24 words or the kit PDF, read alike in `recovery.rs` and `lock.js`) while the text message key is missing ("Skip" for those without a phone), with no tabs. They sign in through `papamo.dev/api/pautofill/sign-in` and unlock with the password through `/check`; the lock page has Log out. Differences:
  - Touch ID and Windows Hello are desktop only: an extension cannot ask the system. They are off until switched on in Settings › App, and the password still works.
  - Without a Papamo account the app unlocks with the computer's own sign-in (Touch ID or the Mac password; Windows Hello). The extension has nothing to unlock with there, so a self-hosted extension does not lock; nor does the app on Windows without Windows Hello.
  - The app keeps its login in the keychain. The extension keeps it in `storage.local` encrypted under a key from the password (PBKDF2-SHA-256, 600,000 rounds), so a browser restart needs only the password. If the password changed on papamo.dev before the extension was unlocked with it, it needs the recovery words once more.
  - The app counts the picker and clicks or keys in Settings as use, the extension its popup and codes filled on pages.
  - Windows treats a User Account Control prompt like a locked screen, which locks the app.
- **24-word kits.** Both derive pVault's messages key from a 24-word kit and use it for text messages and the authenticator vault. pVault on the web can also make a 24-word kit for an account that keeps its older 12-word messages key inside the password vault (`pvault:messages-key/<account>`). Neither side reads that vault, so there they ask for the older 12-word kit once the account's messages show the new one does not open them. To do: read the older key from the password vault.
- **Phone health.** Both ask the connected pSMS for `/otp/health` (when an inbox connects, then every ten minutes) and warn by the pSMS inbox's own rules when the phone has stopped sending texts: a text the Mac saw that the phone never sent, a daily check-in over 26 hours old, or 36 quiet hours from a phone that sends 14 texts a week (`extension/health.js`, `desktop/core/src/health.rs`, checked against each other in the vectors). A closed warning stays away for a day unless a different one takes its place, and nothing shows while locked. Differences:
  - The extension shows it over the Codes tab of its popup and puts a "!" on its toolbar button. The app shows it over every tab of Settings and as one line in the picker, which opens the guide.
  - The page suggestion under a field does not carry it. To do: say so there when a code field is focused and no code has come.
  - A phone without the pSMS Check-in automation and without pSMS for Mac is only caught by the quiet rule. To do: offer the check-in shortcut where the warning would be.
- **Accounts that signed up with Google or Discord** have no Papamo password, so they cannot sign in to either until they set one. Setting a password on an existing account belongs to the identity service (`16competitive.papamo.dev`), which is not in these repositories. To do: a page on papamo.dev for it, then a link to it beside both sign-in forms.
- **Linux.** Only the macOS and Windows platform modules exist. Typing, field lookup, backdrops and a tray for Linux are to do.

## Windows

- `platform/windows.rs` types with `SendInput` (no permission needed) and finds the text cursor from the system caret, then UI Automation, then MSAA, on a thread it gives up on after 700 ms. It hands the keyboard back to the window the picker was opened over before typing, because Windows does not always do that by itself.
- The picker is one window that draws its own panel, border, shadow and arrow: Windows cannot cut its acrylic to the arrow's shape, and a separate arrow window cannot be made that small. The offer uses Windows 11 acrylic with the system's rounded corners; Windows 10 gets plain colours. Settings sits on Mica with the accent colour on its main buttons.
- `build.rs` puts the icon (resource 1, which GPUI and the tray load) and version details into `pautofill.exe`. Release builds have no console.
- `desktop/packaging/windows/package.ps1` makes the zip, and with Inno Setup 6 the per-user installer (Start menu entry, optional start at sign-in with `--background`). Neither is signed, so SmartScreen warns on first run.
- Not yet checked on Windows 10, on a display with a different scale from the main one, or against elevated apps: Windows does not let a normal app type into an app running as administrator.

## Updates

- The desktop app updates itself from GitHub releases (`desktop/core/src/update.rs`, `desktop/app/src/update.rs`): 30 seconds after it starts, every six hours, and when the version row in Settings › App is clicked. It downloads this system's file into `updates/` in its data folder and checks it against the release's `SHA256SUMS`. Settings then offers "Restart now"; otherwise the update is checked again and installed first thing at the next start, before any window opens.
- Mac: the new app is copied out of the disk image beside the old one, its signature and bundle identifier checked, and a small script swaps them once the old process has quit. Windows: the installer runs silently and starts the new version. A copy that cannot replace itself (run from the disk image, from a folder it may not write to, or from the Windows zip) links to the release instead.
- Versions up to 0.1.2 have no updater and were signed ad hoc, so people install the first updating version by hand and allow Accessibility once more; after that the certificate keeps it.
- Linux has no release and no updater yet. The browser extension is updated by its stores.
- Settings may show a status change only when its window is next drawn: GPUI does not draw a window that is fully covered.

## Not deployed

The phone health warning needs `/otp/health`, which is written in the pvault repository (hosted and self-hosted) but not deployed. Until it is, the server answers 404 and both show nothing.

Connected inboxes need the receiver deployed first (it adds the `verified_inboxes` table by itself). The extension's email setup, and pVault's email step in the Papamo site, call `/v1/inboxes` and cannot connect without it. Older clients keep working against the new receiver.

The desktop app's own sign-in needs server changes that are written but not deployed: pVault hosted (apply `schema.sql`), then the receiver, then the Papamo site, in that order. Signing in with a password in the app and the extension needs `app/api/pautofill/[action]/route.ts` in the Papamo site deployed.

## Developing

- `desktop/packaging/macos/bundle.sh debug` builds `target/debug/pAutofill.app`. Debug bundles are signed by identifier so the Accessibility permission survives rebuilds.
- `PAUTOFILL_DEMO=1` fills the picker with made-up rows. `PAUTOFILL_NO_FOCUS=1` keeps the picker and offer from taking the keyboard or Tab, and `PAUTOFILL_AT=x,y,height` stands in for the text cursor; together they are for screenshots.

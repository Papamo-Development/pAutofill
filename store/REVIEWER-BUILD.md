# Build pAutofill 0.10.3 for Firefox

## Environment

Build on macOS, Linux or Windows with Python 3.8 or newer and its standard library, including zlib. The submitted package was built on Windows with Python 3.13. No Node.js, npm, Bun, browser, account, or network access is required to run the build.

## Steps

1. Extract this source ZIP and open a terminal in the directory containing this README.
2. Run `python3 --version`. If Python is missing on Ubuntu, run `sudo apt-get update` and `sudo apt-get install python3`. On macOS, install Python 3 using the macOS installer from https://www.python.org/downloads/macos/ and reopen the terminal.
3. Run `python3 scripts/package.py`.
4. The Firefox add-on is written to `dist/pautofill-firefox.zip`. Extract it to compare its files with the submitted add-on. ZIP timestamps can vary between builds.

## Build inputs

The extension directory contains the first-party JavaScript, HTML, CSS, artwork and manifest used in this release. The packaging script derives the Firefox manifest from the shared manifest and copies the other extension files directly. The bundled third-party jsQR and fflate libraries are included with their licenses and are copied as supplied. No dependencies are downloaded during packaging.

## Network access

The add-on talks to Papamo services over HTTPS, to self-hosted pSMS servers the user enters, and on this computer only to `http://127.0.0.1`: port 47832 for the pSMS desktop app and, new in 0.9.0, port 47835 for the optional pAutofill desktop app (`extension/bridge.js`). Both are covered by the existing `http://127.0.0.1/*` host permission; no permission was added. The pAutofill app link starts only after the user chooses Connect desktop app in Settings and approves it in the app. New in 0.9.1, a self-hosted pSMS server the user connected also keeps their authenticators: the add-on sends them to that server's `/authenticator-vault`, each one encrypted on the device first (`extension/vault.js`). This uses the host permission the user already granted for that server.

New in 0.10.0, pAutofill locks when it is not in use: 10 minutes after it was last used, when the screen locks, after the computer slept and when the browser starts (`extension/lock.js`). The new `idle` permission is used only to learn that the screen locked (`idle.onStateChanged`, state `locked`). Signing in and unlocking send the Papamo username and password to `https://www.papamo.dev/api/pautofill/sign-in` and `/check` over HTTPS. The password is never stored: the sign-in it returns is kept in `storage.local` encrypted with AES-GCM under a key derived from the password (PBKDF2-SHA-256, 600,000 rounds), so after a browser restart the password alone unlocks it. The key derived from the password is held in `storage.session` (memory only) while the browser runs, so the recovery words entered after signing in can be added to that kept sign-in without asking for the password again. The extension now needs a Papamo account or a self-hosted pSMS server: signed out, the toolbar shows the sign-in page (`lock.html`).

New in 0.10.1, email codes may mix letters and digits (4 to 8 characters with at least one digit, such as `ab12cd34`), as some services send them; the add-on accepts that shape from the email alias, the desktop app and its recent codes (`extension/email.js`, `setup.js`, `bridge.js`, `recent.js`) and can fill a field that already holds letters (`extension/field.js`). Sending a setup test email now gives up after 20 seconds (`extension/setup.js`). No permission or network access changed.

New in 0.10.2, the recovery words may be pasted as the numbered list copied from a recovery kit (`01view02rocket…`): anything but letters separates the words (`extension/lock.js`). In Firefox, Choose recovery kit PDF opens a page of its own (`kit.html`) in a tab, because the toolbar popup closes when a file chooser opens; the tab closes once the kit is read (`extension/kit.js`). The authenticator Import QR and Read a QR image buttons do the same: on Firefox they open the popup (`popup.html?pick=…`) in a tab at the same button (`extension/popup.js`). `tabs.create` needs no permission. Export authenticators opens a page (`export.html`) to choose the accounts and save them as setup links or a CSV file, built and downloaded in the page with no network access. Authenticators kept in pVault sync on their own after signing in rather than from a Sync button, using the same request as before (`extension/background.js`). An authenticator named after the site, such as GitHub on github.com, is offered there before it is first used. The popup links its guide to `https://www.papamo.dev/docs/autofill/setup` and says Log out of pVault. No permission or network access changed.

New in 0.10.3, each email address the user connects gets a forwarding address of its own, so a code shows the inbox it came to (`extension/setup.js`). Connecting one sends that email address to `https://autofill.papamo.dev/v1/inboxes`, where it is kept until the user removes the inbox; the test code already sent it there. The popup also asks the user's pSMS server for the phone's last check-in every ten minutes and shows a warning when the phone stops sending texts (`extension/health.js`); the answer holds times and a count, never a message. No permission was added.

Also in 0.10.3, the recovery kit may have 24 words as well as 12 (`extension/lock.js`). When a kit is entered, the add-on tries it on the messages the user's pSMS server already returns from `/otp/recent` and refuses one that opens none of them; nothing about the kit is sent. The sign-in page is centered when it opens in a tab (`extension/lock.html`).

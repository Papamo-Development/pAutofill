# pAutofill

A browser extension for verification codes and other non-password fields. It fills pSMS text message codes and receives encrypted email codes through site-specific aliases. A Rust service runs the alias API and SMTP receiver in one process.

## Release downloads

Download published receiver and browser builds from [GitHub Releases](https://github.com/Papamo-Development/pAutofill/releases). Receiver releases use tags such as `receiver-v1.0.0` and include the Linux x86-64 binary archive and a standalone source archive. Browser extension releases use tags such as `extension-v0.8.6` and include the Chrome and Firefox ZIPs and the Firefox reviewer source package.

When publishing, tag the exact source revision used to build the assets and upload the packages to its GitHub release. Link the self-hosting guide directly to the versioned receiver assets.

## Browser extension

Run `python3 scripts/package.py` to build Chrome and Firefox ZIPs under `dist/`. Chrome users can load the unpacked Chrome ZIP in developer mode. Firefox users can load the Firefox ZIP as a temporary add-on. Firefox packages retain the existing Gecko ID, `autofill@papamo.dev`.

For an existing unpacked Chrome install, replace the files **in the original installation directory** and reload the extension in chrome://extensions. Loading the new repository directory as a second extension gives it a different identity. The server selection and per-site preferences live in local extension storage. The token and recovery key live in session storage. If the popup asks, reconnect after an update or browser restart.

Open the popup and connect to local pSMS, sign in to a hosted Papamo inbox, or enter a self-hosted pSMS API address, browser token and recovery key. A recent code appears beneath a verification field on an enabled HTTPS site. Click to fill. Site-tagged SMS is matched to the exact hostname; untagged candidates show the sender supplied in the message.

Authenticator suggestions list the entry you last used on that site first, then entries linked to the site, then the rest by recent use. Only linked entries are offered on a page. Usage is kept per account in local extension storage (`totpUsage:<subject>`, at most 200 sites and 20 entries each) and is not synced.

### Desktop app (optional)

When the pAutofill desktop app runs on the same computer, Settings shows **Connect desktop app**. Choose it and click Allow in the app. The extension then talks to the app at `http://127.0.0.1:47835` with a bridge token kept in local extension storage: it shares its Papamo sign-in and pSMS pairing with the app, takes them back from the app after a browser restart instead of asking for the recovery kit (never replacing a sign-in of a different account), keeps export-enabled authenticators in step both ways with the vault's three-way merge, and offers email codes the app receives without the setup tab open. **Disconnect desktop app** forgets the token. Without the app, nothing changes. `bun tests/mock-bridge.ts` runs a stand-in for the app's listener for trying this by hand.

The extension's historical commits were extracted from Papamo-Development/pvault through source revision b0700da10f7ee46e9d65d46f2205c61353db1b97. Make new extension changes here. The existing pVault release checkout still packages its historical snapshot. Keep distributing existing release assets until this repository has a published replacement.

## Receiver setup

The extension links to a [step-by-step self-hosting guide](https://www.papamo.dev/docs/autofill/self-host-email) under **Email setup → Use a self-hosted receiver**.

Build the standalone binary with `cargo build --locked --release --manifest-path receiver/Cargo.toml`. Set `PAUTOFILL_MAIL_DOMAIN` and `PAUTOFILL_DB`, then use the same database for `pautofill-receiver issue-token` and `pautofill-receiver serve`. See the linked guide for downloads, DNS, SMTP and HTTPS setup.

The NA deployment builds with `--features hosted` for Papamo account exchange, inbox verification and authenticator sync. It uses the same SQLite database and credential files as earlier releases.

## Set up SMS and email

1. Open **Open pAutofill setup** and continue with your Papamo account. The same login works for pSMS and email.
2. Connect your pSMS inbox. Unlock it with your recovery kit if requested. The wizard validates that SMS and email belong to the same account.
3. Enter each email address you get codes on. Each gets its own connector address. Keep the setup tab open and add that address in the inbox's Gmail forwarding settings. Review the confirmation on Google and select the verification messages to forward with a filter.
4. Finish setup. Click the email suggestion displaying the destination website to fill the field. The code stays in extension memory until you accept the suggestion.

The website verifies the Papamo session before a server-to-server exchange issues a 24-hour email grant for the same account on any browser. For NA, derive the account exchange credential with HMAC-SHA256 using the existing hosted pVault identity exchange key and the message `pautofill-account-exchange-v1`. Store its hexadecimal result in the protected account-key credential file. Earlier per-site credentials and self-hosted endpoints continue working.

## Delivery and retention

SMTP and MIME parsing take place in RAM. The receiver accepts bounded messages for registered aliases, extracts one unambiguous 4–8 digit code or a recognized Google forwarding link, and discards the message. For each online listener it encrypts the event with a fresh AES-256-GCM key and wraps that key with the extension's ephemeral RSA-OAEP/SHA-256 public key. The receiver can read ordinary incoming email during processing. Encryption covers delivery from the receiver to the extension.

SQLite holds only owner credential digests, IDs, origins, alias addresses, and the email address of each inbox an account connects, with whether it was verified. Removing an inbox deletes its row. During email setup the receiver keeps the latest recognized Gmail forwarding link for that alias in RAM. Finishing setup, restarting the receiver, or reaching the 15-minute setup timeout clears it. Reopening setup during this window retrieves the link over the encrypted stream. Ordinary mail and OTPs have no replay buffer. The extension keeps a received code in memory for up to five minutes and releases an account code on a user click for the active HTTPS origin. Gmail and the sending service control their own copies. A third-party mail relay, proxy body logs, swap or process dumps can introduce retention outside the application.

## Checks

Run `cargo test --locked --manifest-path receiver/Cargo.toml --features hosted` for the receiver, `bun test` for extension tests and `python3 scripts/package.py` for browser packages. Build the hosted debug binary and run `python3 receiver/tests/smoke.py receiver/target/debug/pautofill-receiver` for the SMTP-to-browser integration check. The repository inherits the pVault AGPL license and retains the bundled wordlist's license.

Hosted onboarding requires a sample email after the Gmail setup step. Configure the receiver with a Resend sending key in `RESEND_API_KEY` authorized for `autofill-test@papamo.dev`. Set the user's Gmail filter to include that sender. The recipient address goes to Resend for delivery. The server keeps a five-minute challenge in memory and validates a receipt that came back through that inbox's own connector address, delivered only over the account stream. Clicking the sample field's autofill suggestion completes setup.

### Authenticator sync

Free accounts can store and sync up to 5 authenticators. Papamo Plus accounts can store and sync up to 5,000. Enable encrypted sync in extension Settings on each browser. Connect the same personal pSMS inbox and unlock it through the existing recovery PDF or phrase flow. The extension derives a separate AES-GCM key from that archive key using HKDF; the vault service receives an encrypted snapshot and revision. Keep the original recovery kit. A different kit cannot unlock an existing backup.

Only export-enabled authenticators participate. Older non-exportable keys must be reimported from their original setup material to opt in. Edits and removals sync on changes and every five minutes while the extension is running and signed in. Pausing stops sync for that browser. Offline edits merge on reconnection; concurrent different edits of the same account retain both versions.

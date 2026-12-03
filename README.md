# pAutofill

A browser extension for verification codes and other non-password fields. It fills pSMS codes and receives encrypted email codes through site-specific aliases. A Bun service runs the alias API and SMTP receiver in one process.

## Browser extension

Run `python3 scripts/package.py` to build Chrome and Firefox ZIPs under `dist/`. Chrome users can load the unpacked Chrome ZIP in developer mode. Firefox users can load the Firefox ZIP as a temporary add-on. Firefox packages retain the existing Gecko ID, `autofill@papamo.dev`.

For an existing unpacked Chrome install, replace the files **in the original installation directory** and reload the extension in chrome://extensions. Loading the new repository directory as a second extension gives it a different identity. The server selection and per-site preferences live in local extension storage. The token and recovery key live in session storage. If the popup asks, reconnect after an update or browser restart.

Open the popup and connect to local pSMS, sign in to a hosted Papamo inbox, or enter a self-hosted pSMS API address, browser token and recovery key. A recent code appears beneath a verification field on an enabled HTTPS site. Click to fill. Site-tagged SMS is matched to the exact hostname; untagged candidates show the sender supplied in the message.

The extension's historical commits were extracted from keenplify/psms through source revision b0700da10f7ee46e9d65d46f2205c61353db1b97. Make new extension changes here. The existing pSMS release checkout still packages its historical snapshot. Keep distributing existing release assets until this repository has a published replacement.

## Receiver setup

The extension links to a [step-by-step self-hosting guide](https://www.papamo.dev/docs/autofill/self-host-email) under **Email setup → Use a self-hosted receiver**.

Requires Bun. From the repository root, set an alias domain and start the service:

```sh
bun install --frozen-lockfile
export PAUTOFILL_MAIL_DOMAIN=mail.example.test
bun backend/main.ts serve
```

In another terminal using the same domain, working directory and database, issue a development owner credential and reserve an alias:

```sh
export PAUTOFILL_MAIL_DOMAIN=mail.example.test
owner_token=$(bun backend/main.ts issue-token)
curl --fail-with-body http://127.0.0.1:47833/v1/aliases \
  -H "Authorization: Bearer $owner_token" -H 'Content-Type: application/json' \
  -d '{"origin":"https://shop.example"}'
```

Each token issued creates a separate owner. Repeating the request with the same owner and HTTPS origin returns the same address across restarts. SQLite persists credential digests, owner IDs and site-to-alias mappings. The service binds to loopback. Set `PAUTOFILL_DB` to select a database file and `PORT` to change the listener. Use `GET /healthz` to check the running process.

The local SMTP listener defaults to `127.0.0.1:2525`. For public delivery:

1. Choose a receiving domain you control. Set `PAUTOFILL_MAIL_DOMAIN` to it. Publish its MX record pointing to the receiver hostname and set the hostname's A/AAAA records to the reachable server.
2. Route inbound TCP port 25 to the receiver. Set `SMTP_HOST`, `SMTP_PORT`, `SMTP_CERT` (certificate chain path) and `SMTP_KEY` (private key path). On public binds the receiver requires STARTTLS before accepting recipients. Its SMTP envelope recipient determines the destination alias.
3. Expose the loopback HTTP API through HTTPS. Disable buffering, caching and request/response body logging on the delivery route. Run both listeners in the same service instance. The local example domain cannot receive public email.
4. Issue one owner token per user with `bun backend/main.ts issue-token`. Give the user their token and the public HTTPS API origin through a private channel.

## Set up SMS and email

1. Open **Open pAutofill setup** and continue with your Papamo account. The same login works for pSMS and email.
2. Connect your pSMS inbox. Unlock it with your recovery kit if requested. The wizard validates that SMS and email belong to the same account.
3. Copy the account alias. Keep the setup tab open and use the alias directly or add it in Gmail forwarding settings. Review the confirmation on Google and select the verification messages to forward with a filter.
4. Finish setup. Click the email suggestion displaying the destination website to fill the field. The code stays in extension memory until you accept the suggestion.

The website verifies the Papamo session before a server-to-server exchange issues a 24-hour email grant for the same account on any browser. For NA, derive the account exchange credential with HMAC-SHA256 using the existing hosted pSMS identity exchange key and the message `pautofill-account-exchange-v1`. Store its hexadecimal result in the protected account-key credential file. Earlier per-site credentials and self-hosted endpoints continue working.

## Delivery and retention

SMTP and MIME parsing take place in RAM. The receiver accepts bounded messages for registered aliases, extracts one unambiguous 4–8 digit code or a recognized Google forwarding link, and discards the message. For each online listener it encrypts the event with a fresh AES-256-GCM key and wraps that key with the extension's ephemeral RSA-OAEP/SHA-256 public key. The receiver can read ordinary incoming email during processing. Encryption covers delivery from the receiver to the extension.

SQLite holds only owner credential digests, IDs, origins and alias addresses. During email setup the receiver keeps the latest recognized Gmail forwarding link for that alias in RAM. Finishing setup, restarting the receiver, or reaching the 15-minute setup timeout clears it. Reopening setup during this window retrieves the link over the encrypted stream. Ordinary mail and OTPs have no replay buffer. The extension keeps a received code in memory for up to five minutes and releases an account code on a user click for the active HTTPS origin. Gmail and the sending service control their own copies. A third-party mail relay, proxy body logs, swap or process dumps can introduce retention outside the application.

## Checks

Run `bun test` and `python3 scripts/package.py`. The repository inherits the pSMS AGPL license and retains the bundled wordlist's license.

Hosted onboarding requires a sample email after the Gmail setup step. Configure the receiver with a Resend sending key in `RESEND_API_KEY` authorized for `autofill-test@papamo.dev`. Set the user's Gmail filter to include that sender. The recipient address goes to Resend for delivery and is not written to the alias database. The server keeps a five-minute challenge in memory and validates a receipt delivered only over the account alias stream. Clicking the sample field's autofill suggestion completes setup.

### Authenticator sync

Free accounts can store and sync up to 5 authenticators. Papamo Plus accounts can store and sync up to 5,000. Enable encrypted sync in extension Settings on each browser. Connect the same personal pSMS inbox and unlock it through the existing recovery PDF or phrase flow. The extension derives a separate AES-GCM key from that archive key using HKDF; the vault service receives an encrypted snapshot and revision. Keep the original recovery kit. A different kit cannot unlock an existing backup.

Only export-enabled authenticators participate. Older non-exportable keys must be reimported from their original setup material to opt in. Edits and removals sync on changes and every five minutes while the extension is running and signed in. Pausing stops sync for that browser. Offline edits merge on reconnection; concurrent different edits of the same account retain both versions.

# pAutofill

A browser extension for verification codes and other non-password fields. It fills pSMS codes and receives encrypted email codes through site-specific aliases. A Bun service runs the alias API and SMTP receiver in one process.

## Browser extension

Run `python3 scripts/package.py` to build Chrome and Firefox ZIPs under `dist/`. Chrome users can load the unpacked Chrome ZIP in developer mode. Firefox users can load the Firefox ZIP as a temporary add-on. Firefox packages retain the existing Gecko ID, `autofill@papamo.dev`.

For an existing unpacked Chrome install, replace the files **in the original installation directory** and reload the extension in chrome://extensions. Loading the new repository directory as a second extension gives it a different identity. The server selection and per-site preferences live in local extension storage. The token and recovery key live in session storage. If the popup asks, reconnect after an update or browser restart.

Open the popup and connect to local pSMS, sign in to a hosted Papamo inbox, or enter a self-hosted pSMS API address, browser token and recovery key. A recent code appears beneath a verification field on an enabled HTTPS site. Click to fill. Site-tagged SMS is matched to the exact hostname; untagged candidates show the sender supplied in the message.

The extension's historical commits were extracted from keenplify/psms through source revision b0700da10f7ee46e9d65d46f2205c61353db1b97. Make new extension changes here. The existing pSMS release checkout still packages its historical snapshot. Keep distributing existing release assets until this repository has a published replacement.

## Receiver setup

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

## Get an alias and connect Gmail

1. Visit the HTTPS site where you enter the OTP. Open pAutofill and choose **Set up email autofill**.
2. The hosted receiver creates a private browser credential and prepares the site's alias automatically. If setup opens without an HTTPS site, enter the website once. Copy the alias and keep the tab open. The hosted credential stays in extension-page storage; removing the extension or clearing that storage loses access to its hosted aliases. For an existing operator-issued token, choose **Receiver settings → Use a self-hosted receiver** and enter the receiver and token. Self-hosted deployments keep browser enrollment disabled unless explicitly enabled.
3. Open the Gmail forwarding settings using the guide’s link. Check the selected Google account, choose **Add a forwarding address**, paste the alias, and proceed. [Gmail forwarding settings](https://mail.google.com/mail/u/0/#settings/fwdandpop)
4. Back in pAutofill, choose **Review forwarding request on Google** when it appears. Complete Google's confirmation there. The link expires from the extension after five minutes.
5. In Gmail, leave global forwarding off and create a filter for that site's verification messages. Select **Forward it to** and the verified alias. Inspect which messages the filter matches. [Google's forwarding guide](https://support.google.com/mail/answer/10957)
6. Request a code on the original site and click the suggestion under its verification field. To use the alias directly at signup, enter it on the site and skip the Gmail steps.

## Delivery and retention

SMTP and MIME parsing take place in RAM. The receiver accepts bounded messages for registered aliases, extracts one unambiguous 4–8 digit code or a recognized Google forwarding link, and discards the message. For each online listener it encrypts the event with a fresh AES-256-GCM key and wraps that key with the extension's ephemeral RSA-OAEP/SHA-256 public key. The receiver can read ordinary incoming email during processing. Encryption covers delivery from the receiver to the extension.

SQLite holds only owner credential digests, IDs, origins and alias addresses. The application has no mail spool, replay queue or message-content logs. If the listener is closed, offline or disconnected, reconnect and request a new message. The extension keeps a received code in memory for up to five minutes and offers it only on the alias's HTTPS origin. Gmail and the sending service control their own copies. A third-party mail relay, proxy body logs, swap or process dumps can introduce retention outside the application.

## Checks

Run `bun test` and `python3 scripts/package.py`. The repository inherits the pSMS AGPL license and retains the bundled wordlist's license.

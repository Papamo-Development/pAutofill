<h1 align="center"><img src="docs/readme-banner.webp" alt="pAutofill — verification codes for the site you’re signing in to" width="100%"></h1>

<p align="center"><a href="https://www.papamo.dev/autofill">Get pAutofill</a> · <a href="#quick-start">Quick start</a> · <a href="docs/guide.md">Setup guide</a> · <a href="https://github.com/Papamo-Development/pAutofill/releases">Releases</a> · <a href="LICENSE">License</a></p>

pAutofill brings SMS, email and authenticator codes to the sign-in field. The browser extension offers codes on enabled HTTPS sites. The optional desktop app shares your pairing and exportable authenticators with the extension.

## Quick start

1. Install the browser extension and open its popup. [Downloads](https://www.papamo.dev/autofill)
2. Connect your pSMS inbox, set up an email alias, or import an authenticator. Link the authenticator to the site where you use it.
3. Visit the sign-in page and choose the suggested code beneath the verification field.

Synced authenticators are encrypted on your device. If your hosted archive migrates to a shared 24-word kit, unlock pAutofill with the new words before syncing. [Account setup, recovery and self-hosting](docs/guide.md)

## Build from source

```sh
python3 scripts/package.py
```

The Chrome and Firefox packages appear in `dist/`. For development, install Rust and Node.js with npm, then run `lefthook install` to enable formatting, Clippy and CodeInt before commits. [Receiver setup and project checks](docs/guide.md#checks)

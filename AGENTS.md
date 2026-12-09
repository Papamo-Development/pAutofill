# pAutofill

A browser extension (`extension/`, plain JavaScript), a desktop app (`desktop/`, Rust) and an email receiver (`receiver/`, Rust).

## Commits

Create commits only when asked. Never add AI attribution: no `Co-authored-by`, `Signed-off-by`, "generated with" lines, assistant names or similar trailers. Never sign as the user or use their signing key. Keep the user's Git configuration as it is.

## Checks

Run all of these before delivering a change:

- `cargo fmt --all -- --check`
- `cargo clippy --locked --all-targets -- -D warnings`
- `cargo test --locked`
- `cargo test --locked --manifest-path receiver/Cargo.toml --features hosted`
- `bun test`
- `python3 scripts/package.py`
- For receiver changes: build the hosted debug binary and run `python3 receiver/tests/smoke.py receiver/target/debug/pautofill-receiver`.

`lefthook.yml` runs the first two on commit. CI runs everything except the smoke test on pull requests and manual runs.

## Secrets

Never log or print codes, TOTP secrets, archive keys, tokens, message bodies or senders, in any language. Rust types that hold them redact them in `Debug`; keep it that way when adding fields.

## Parity between the extension and the desktop app

Anything both can do must work the same in both: the same parsing, matching, merge rules, limits and messages. `desktop/core` ports the extension's logic and `desktop/core/tests/vectors.rs` checks it against output of the extension's own code. When you change `extension/totp.js`, `match.js`, `vault.js`, `envelope.js` or `usage.js`, change the Rust port in the same change and rerun `bun desktop/core/tests/vectors/generate.mjs` to refresh the fixture. When a feature lands on one side only, add it to the other or record the gap and its reason in `HANDOFF.md`.

## Layout

- The Cargo workspace at the root holds `desktop/core` (`pautofill-core`: logic and HTTP clients, no UI, no system calls) and later `desktop/app`.
- `receiver/` is outside the workspace on purpose: it keeps its own `Cargo.lock`, which `scripts/package-receiver.py` packages for reproducible receiver builds. Build and test it with `--manifest-path receiver/Cargo.toml`.

## GitHub and releases

- The repository is `Papamo-Development/pAutofill`. Old `keenplify/pAutofill` links redirect; use the new name in anything you write.
- Commits here are authored by `papamo-dev <367010849+papamo-dev@users.noreply.github.com>` and pushed with papamo-dev's gh login. Both are set in this repository's own Git config (`user.*`, an `origin` URL with `papamo-dev@`, and a `credential.https://github.com.helper` that runs `gh auth token -u papamo-dev`), so they work whichever gh account is active. Don't change them or the global config.
- Release the desktop app by tag only: set `version` in `desktop/app/Cargo.toml`, commit, then push `desktop-vX.Y.Z`. `.github/workflows/desktop-release.yml` checks the tag matches the version, builds the universal Mac disk image and the Windows installer and zip, and publishes them on one release. It publishes nothing if either system fails, so never upload one system's installer by hand. Run it by hand with an existing tag to rebuild that release's files.
- Every desktop release must carry `SHA256SUMS`: the app's updater (`desktop/core/src/update.rs`, `desktop/app/src/update.rs`) installs only a file that matches it. The workflow writes it; when fixing a release by hand, keep it in step.
- Mac releases are signed with pAutofill's own self-signed certificate (secrets `MACOS_SIGNING_P12` and `MACOS_SIGNING_PASSWORD`), so the designated requirement stays the same between versions and an update keeps the Accessibility permission. Never go back to ad hoc signing for releases. If the certificate is lost, make a new one with the subject `Papamo Software pAutofill` and replace both secrets; everyone then allows Accessibility once more.
- Platform code is compiled only for its own system, so CI lints on macOS, Windows and Linux. A change in `desktop/app/src/platform/` must build on all three.
- After a desktop release, set the versions in `app/autofill/page.tsx` in the papamo repository.

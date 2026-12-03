# pAutofill email receiver

Run the Rust receiver to create site-specific aliases and deliver email verification codes to pAutofill. The Linux x86-64 archive includes the executable. To compile the source on another platform, install Rust 1.98 or newer and a C toolchain, then run `cargo build --locked --release`. The executable will be in `target/release/`.

Set `PAUTOFILL_MAIL_DOMAIN` to your alias domain and `PAUTOFILL_DB` to the path of a persistent SQLite file. Use `pautofill-receiver issue-token` to create an owner, then `pautofill-receiver serve` to start the API and SMTP listeners. The default listeners are on loopback ports 47833 and 2525.

Follow the [self-hosting guide](https://www.papamo.dev/docs/autofill/self-host-email) for mail routing, TLS, extension setup and troubleshooting.

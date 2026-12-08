# Handoff

## Gaps between the extension and the desktop app

Each is something one side does and the other does not, with the reason.

- **Search and arrow keys in the list.** The desktop picker takes the keyboard, so typing filters and the arrow keys, Return and Tab work in it. The extension's panel on a page never takes focus from the field it fills, so it is mouse only; the toolbar popup has search.
- **Tab fills an arriving code.** Desktop only: while its small offer is showing, the app holds Tab system-wide. A page's Tab belongs to the page, so the extension's suggestion is clicked.
- **Per-context "Recent".** The extension keys last use by page origin, the desktop app by the front app's identifier (the bundle identifier on macOS). The rule is the same: one list, newest first, of codes by arrival and entries by last use.
- **An email code's time on a page.** The extension's email offer carries no arrival time until it is redeemed, so the panel lists it as the newest. The desktop app knows when it arrived.
- **Authenticator sync.** The extension makes encrypted vault sync opt-in; the desktop app syncs whenever it is signed in and unlocked. To do: an off switch in the desktop Settings.
- **Adding entries.** The extension scans a page's QR code, reads a QR image and imports a Google Authenticator transfer. The desktop app takes a setup key or an `otpauth://` link only. To do: QR image and transfer import.
- **Tagged text messages.** A text tagged for a site (`@host #code`) is offered only on that site by the extension and never by the desktop app, which has no site to match.
- **Hotkey, open at login, menu-bar item.** The backend stores the hotkey and open-at-login settings; Settings does not offer them yet, and there is no menu-bar item.
- **Windows and Linux.** Only the macOS platform module exists. The picker, offer and Settings are written once; typing, field lookup, backdrops and trays for the other two systems are to do.

## Not deployed

The desktop app's own sign-in needs server changes that are written but not deployed: pSMS hosted (apply `schema.sql`), then the receiver, then the Papamo site, in that order.

## Developing

- `desktop/packaging/macos/bundle.sh debug` builds `target/debug/pAutofill.app`. Debug bundles are signed by identifier so the Accessibility permission survives rebuilds.
- `PAUTOFILL_DEMO=1` fills the picker with made-up rows. `PAUTOFILL_NO_FOCUS=1` keeps the picker and offer from taking the keyboard or Tab, and `PAUTOFILL_AT=x,y,height` stands in for the text cursor; together they are for screenshots.

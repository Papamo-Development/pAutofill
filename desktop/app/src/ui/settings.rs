//! The app's main window: what opens when someone launches pAutofill from their apps. It looks
//! and reads like the browser extension's popup: codes, authenticator entries and settings on
//! three tabs at the bottom.
use super::picker::{self, Section};
use crate::backend::{Backend, BrowserKind, EmailState, SmsState};
use crate::platform;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        button::{Button, ButtonVariants},
        checkbox::Checkbox,
        input::{Input, InputEvent, InputState},
        menu::{DropdownMenu as _, PopupMenuItem},
        scroll::ScrollableElement as _,
        switch::Switch,
        *,
    },
    *,
};
use pautofill_core::email::Inbox;
use std::{cmp::Reverse, collections::HashMap, fmt::Write as _, rc::Rc, time::Duration};

const CHROME_STORE: &str =
    "https://chromewebstore.google.com/detail/psms-autofill/kfenemchnddldcdajamkllejlbekfphe";
const FIREFOX_STORE: &str = "https://addons.mozilla.org/en-US/firefox/addon/pautofill/";
const PLANS: &str = "https://www.papamo.dev/sms#plans";
const GUIDE: &str = "https://www.papamo.dev/docs/autofill/setup";
const TEXT_MESSAGES: &str = "https://www.papamo.dev/sms/inbox";

/// The window's colours: the system's own, with the fills Windows 11 and macOS give a card.
#[derive(Clone, Copy)]
struct Look {
    paper: Hsla,
    ink: Hsla,
    muted: Hsla,
    line: Hsla,
    /// An icon button under the pointer.
    hover: Hsla,
    /// A row under the pointer, and the chosen tab.
    on: Hsla,
    /// Rows at rest.
    surface: Hsla,
    danger: Hsla,
    accent: Hsla,
}

fn look(cx: &App) -> Look {
    let theme = cx.theme();
    let dark = theme.mode.is_dark();
    let fill = |dark_fill: u32, light_fill: u32| -> Hsla {
        rgba(if dark { dark_fill } else { light_fill }).into()
    };
    let windows = cfg!(target_os = "windows");
    Look {
        // Over Mica the page has no colour of its own.
        paper: if mica() {
            transparent_black()
        } else {
            theme.background
        },
        ink: theme.foreground,
        muted: theme.muted_foreground,
        line: theme.border,
        hover: fill(0xffff_ff0f, 0x0000_0009),
        on: if windows {
            fill(0xffff_ff15, 0xf6f6_f6ff)
        } else {
            fill(0xffff_ff1a, 0x0000_000f)
        },
        surface: if windows {
            fill(0xffff_ff0d, 0xffff_ffb3)
        } else {
            fill(0xffff_ff0d, 0x0000_0008)
        },
        danger: theme.danger,
        accent: theme.primary,
    }
}

/// Whether the window sits on Mica: Windows 11 from its 2022 update on.
fn mica() -> bool {
    cfg!(target_os = "windows") && super::backdrop::has_material()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Codes,
    Authenticator,
    Settings,
}

/// Accounts read from imported files, as the extension's popup lists them: each with a title
/// to edit and, when there are several, a tick box.
struct Batch {
    entries: Vec<pautofill_core::totp::Entry>,
    names: Vec<Entity<InputState>>,
    keep: Vec<bool>,
    skipped: usize,
    parts: Vec<String>,
}

impl Batch {
    fn chosen(&self) -> usize {
        self.keep.iter().filter(|keep| **keep).count()
    }
}

/// "Issuer:account" as "Issuer: account", as the popup lists imported accounts.
fn label(name: &str) -> String {
    match name.split_once(':') {
        Some((issuer, account)) => format!("{issuer}: {}", account.trim_start()),
        None => name.to_owned(),
    }
}

/// Free places on the plan and the limit, or none for a self-hosted setup.
fn room(cx: &App) -> Option<(usize, usize)> {
    let counts = service(cx)?.snapshot().counts;
    let limit = counts.authenticator_limit?;
    Some((limit.saturating_sub(counts.authenticators), limit))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Welcome {
    Offered,
    Skipped,
}

/// What the system says about Touch ID or Windows Hello, opening at login and typing. Asking
/// is slow (each is a call into a system service), and Settings draws on every frame while it
/// scrolls, so the answers are kept for two seconds.
#[derive(Clone, Copy)]
struct System {
    quick_unlock: Option<&'static str>,
    opens_at_login: Option<bool>,
    can_type: bool,
}

thread_local! {
    static SYSTEM: std::cell::Cell<Option<(std::time::Instant, System)>> =
        const { std::cell::Cell::new(None) };
}

fn system() -> System {
    SYSTEM.with(|kept| {
        if let Some((at, system)) = kept.get()
            && at.elapsed() < Duration::from_secs(2)
        {
            return system;
        }
        let system = System {
            quick_unlock: platform::quick_unlock(),
            opens_at_login: platform::opens_at_login(),
            can_type: platform::can_type(),
        };
        kept.set(Some((std::time::Instant::now(), system)));
        system
    })
}

/// Asks the system again on the next draw, after changing what it reports.
fn forget_system() {
    SYSTEM.with(|kept| kept.set(None));
}

/// A file chooser is open: a second click must not open another.
static PICKING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Holds the one file chooser while it is open; dropping it lets the next one open.
struct Picking;
impl Picking {
    fn start() -> Option<Self> {
        (!PICKING.swap(true, std::sync::atomic::Ordering::Relaxed)).then_some(Self)
    }
}
impl Drop for Picking {
    fn drop(&mut self) {
        PICKING.store(false, std::sync::atomic::Ordering::Relaxed);
    }
}

struct Open(Option<AnyWindowHandle>);
impl Global for Open {}

/// The open Settings view, told to draw again when something it shows changes.
struct View(WeakEntity<Settings>);
impl Global for View {}

#[allow(
    clippy::struct_excessive_bools,
    reason = "independent switches and flags, not the states of one thing"
)]
pub struct Settings {
    tab: Tab,
    search: Entity<InputState>,
    /// Whether the form for a new authenticator is showing.
    adding: bool,
    /// The authenticator whose title is being edited.
    editing: Option<String>,
    /// Whether Remove was pressed once in the edit form; the second press removes.
    removing: bool,
    rename: Entity<InputState>,
    words: Entity<InputState>,
    /// The Papamo sign-in form.
    username: Entity<InputState>,
    password: Entity<InputState>,
    /// The password on the lock screen.
    unlock_password: Entity<InputState>,
    /// Whether Touch ID or Windows Hello was offered for this lock, so it is asked only once.
    asked_system: bool,
    /// Whether Touch ID or Windows Hello is asking right now: the lock page then waits on it.
    asking: bool,
    /// Whether the screen is being scanned for a QR code.
    scanning: bool,
    /// "Skip" on the recovery words page, for this window.
    recovery_skipped: bool,
    /// Whose name the lock page's password field shows.
    unlock_for: String,
    secret: Entity<InputState>,
    title: Entity<InputState>,
    server: Entity<InputState>,
    token: Entity<InputState>,
    key: Entity<InputState>,
    /// Whether the form for a self-hosted pVault is showing.
    own_server: bool,
    /// Accounts read from imported files, waiting to be chosen and added.
    found: Option<Batch>,
    /// The welcome screen shows while nothing is set up, unless it was skipped.
    welcome: Welcome,
    /// What the last action on each tab or area came to, shown under it.
    /// Why open at login could not be changed, if it could not.
    login_problem: Option<String>,
    said: HashMap<&'static str, String>,
    /// The row whose code was just copied, and when: it lights up and fades back.
    flash: Option<(String, std::time::Instant)>,
    /// Redraws the fading row.
    flash_redraw: Option<Task<()>>,
    /// Redraws the codes as they count down.
    _tick: Task<()>,
}

fn service(cx: &App) -> Option<Backend> {
    cx.try_global::<crate::Service>()
        .map(|service| service.0.clone())
}

/// Opens the window on the Settings tab, or brings it forward and turns to that tab.
pub fn show_settings(cx: &mut App) {
    show(cx);
    if let Some(view) = cx.try_global::<View>().and_then(|view| view.0.upgrade()) {
        view.update(cx, |this, cx| {
            this.tab = Tab::Settings;
            cx.notify();
        });
    }
}

/// Opens the window, or brings it forward if it is already open.
pub fn show(cx: &mut App) {
    if let Some(handle) = cx.try_global::<Open>().and_then(|open| open.0)
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        cx.activate(true);
        return;
    }
    // A window in the Dock and the app switcher while it is open; back to a quiet background
    // app when it closes.
    cx.set_activation_policy(ActivationPolicy::Regular);
    let size = size(px(400.), px(600.));
    // Something to show on the Codes tab: otherwise start where the setting up is done.
    // `PAUTOFILL_TAB` opens on a given tab, or `self-hosted` on the server form, for screenshots.
    let asked = std::env::var("PAUTOFILL_TAB").ok();
    let tab = match service(cx).map(|backend| backend.snapshot()) {
        _ if asked.as_deref() == Some("authenticator") => Tab::Authenticator,
        _ if matches!(asked.as_deref(), Some("settings" | "self-hosted")) => Tab::Settings,
        _ if std::env::var_os("PAUTOFILL_DEMO").is_some() => Tab::Codes,
        Some(state)
            if state.account.is_some()
                || !state.authenticators.is_empty()
                || !matches!(state.sms, SmsState::NotConnected) =>
        {
            Tab::Codes
        }
        _ => Tab::Settings,
    };
    let opened = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
            titlebar: Some(TitlebarOptions {
                title: Some("pAutofill".into()),
                ..Default::default()
            }),
            window_min_size: Some(gpui_kit::size(px(340.), px(440.))),
            // Windows 11 puts Mica behind an app's main window.
            window_background: if mica() {
                WindowBackgroundAppearance::MicaBackdrop
            } else {
                WindowBackgroundAppearance::Opaque
            },
            ..Default::default()
        },
        cx,
        |window, cx| {
            let dark = ThemeMode::from(window.appearance()).is_dark();
            Theme::change(
                if dark {
                    ThemeMode::Dark
                } else {
                    ThemeMode::Light
                },
                Some(window),
                cx,
            );
            if cfg!(target_os = "windows") {
                fluent(dark, picker::accent(window), cx);
            }
            let view = cx.new(|cx| {
                let mut field =
                    |placeholder: &'static str, masked: bool, cx: &mut Context<Settings>| {
                        cx.new(|cx| {
                            InputState::new(window, cx)
                                .masked(masked)
                                .placeholder(placeholder)
                        })
                    };
                let search = field("Search codes", false, cx);
                cx.subscribe(&search, |_, _, _: &InputEvent, cx| cx.notify())
                    .detach();
                let username = field("Papamo username", false, cx);
                let password = field("Password", true, cx);
                let unlock_password = field("Password", true, cx);

                let tick = cx.spawn(async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(500))
                            .await;
                        let alive = this.update(cx, |this, cx| {
                            if this.tab != Tab::Settings {
                                cx.notify();
                            }
                        });
                        if alive.is_err() {
                            break;
                        }
                    }
                });
                let settings = Settings {
                    tab,
                    search,
                    adding: false,
                    editing: None,
                    removing: false,
                    rename: field("Title", false, cx),
                    words: field("Your 12 or 24 recovery words", false, cx),
                    username,
                    password,
                    unlock_password,
                    asked_system: false,
                    recovery_skipped: false,
                    unlock_for: String::new(),
                    secret: field("", true, cx),
                    title: field("e.g. Work account", false, cx),
                    server: field("https://sms.example.com/v1", false, cx),
                    token: field("Browser token", true, cx),
                    key: field("Recovery words or original key", true, cx),
                    own_server: asked
                        .as_ref()
                        .is_some_and(|tab| tab.ends_with("self-hosted")),
                    found: None,
                    // Screenshots of the tabs skip the welcome screen.
                    welcome: if asked
                        .as_ref()
                        .is_some_and(|tab| !tab.starts_with("welcome"))
                    {
                        Welcome::Skipped
                    } else {
                        Welcome::Offered
                    },
                    login_problem: None,
                    said: HashMap::new(),
                    flash: None,
                    asking: false,
                    scanning: false,
                    flash_redraw: None,
                    _tick: tick,
                };
                // The sign-in page starts with the username last used.
                if let Some(name) = service(cx).and_then(|backend| backend.settings().last_username)
                {
                    settings
                        .username
                        .update(cx, |field, cx| field.set_value(name, window, cx));
                }
                // Enter in a password field does what its button does.
                cx.subscribe_in(
                    &settings.password,
                    window,
                    |this, _, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            this.sign_in(window, cx);
                        }
                    },
                )
                .detach();
                cx.subscribe_in(
                    &settings.unlock_password,
                    window,
                    |this, _, event: &InputEvent, window, cx| {
                        if matches!(event, InputEvent::PressEnter { .. }) {
                            this.unlock_app(window, cx);
                        }
                    },
                )
                .detach();
                settings
            });
            cx.set_global(View(view.downgrade()));
            // `PAUTOFILL_IMPORT` with the demo lists a file's accounts, for screenshots.
            if std::env::var_os("PAUTOFILL_DEMO").is_some()
                && let Some(path) = std::env::var_os("PAUTOFILL_IMPORT")
                && let Ok(found) = crate::import::read(&[path])
            {
                view.update(cx, |this, cx| this.show_found(found, window, cx));
            }
            view
        },
    );
    if let Ok((handle, _)) = opened {
        cx.set_global(Open(Some(handle)));
        cx.activate(true);
    }
}

/// Dresses the controls as Windows 11 does its own: its typeface and sizes, its corners, the
/// accent colour for the main button, and fills faint enough for Mica to show through.
fn fluent(dark: bool, accent: u32, cx: &mut App) {
    // Through `update`, which carries the colours on to the tokens the controls read.
    Theme::update(cx, |theme| fluent_colours(theme, dark, accent));
}

fn fluent_colours(theme: &mut Theme, dark: bool, accent: u32) {
    theme.font_family = "Segoe UI Variable Text".into();
    theme.font_size = px(14.);
    theme.radius = px(super::backdrop::CONTROL);
    theme.radius_lg = px(super::backdrop::radius(8.));
    theme.shadow = false;
    // The main button in the accent colour, the others the faint fill of a Windows button.
    theme.primary = rgb(accent).into();
    theme.primary_hover = rgba(accent << 8 | 0xe6).into();
    theme.primary_active = rgba(accent << 8 | 0xcc).into();
    theme.button_primary = theme.primary;
    theme.button_primary_hover = theme.primary_hover;
    theme.button_primary_active = theme.primary_active;
    theme.ring = rgb(accent).into();
    let (button, hover, pressed) = if dark {
        (0xffff_ff0f_u32, 0xffff_ff15_u32, 0xffff_ff08_u32)
    } else {
        (0xffff_ffb3, 0xf9f9_f980, 0xf9f9_f94d)
    };
    theme.button = rgba(button).into();
    theme.button_hover = rgba(hover).into();
    theme.button_active = rgba(pressed).into();
    theme.button_secondary = theme.button;
    theme.button_secondary_hover = theme.button_hover;
    theme.button_secondary_active = theme.button_active;
    if dark {
        theme.background = rgb(0x0020_2020).into();
        theme.foreground = rgb(0x00ff_ffff).into();
        theme.muted_foreground = rgba(0xffff_ffc8).into();
        theme.primary_foreground = rgb(0x0000_0000).into();
        theme.button_primary_foreground = theme.primary_foreground;
        theme.button_foreground = rgb(0x00ff_ffff).into();
        theme.button_secondary_foreground = theme.button_foreground;
        theme.secondary = rgba(0xffff_ff0f).into();
        theme.muted = rgba(0xffff_ff0a).into();
        theme.border = rgba(0xffff_ff14).into();
        theme.input = rgba(0xffff_ff8b).into();
    } else {
        theme.background = rgb(0x00f3_f3f3).into();
        theme.foreground = rgb(0x001b_1b1b).into();
        theme.muted_foreground = rgba(0x0000_009e).into();
        theme.primary_foreground = rgb(0x00ff_ffff).into();
        theme.button_primary_foreground = theme.primary_foreground;
        theme.button_foreground = rgb(0x001b_1b1b).into();
        theme.button_secondary_foreground = theme.button_foreground;
        theme.secondary = rgba(0xffff_ffb3).into();
        theme.muted = rgba(0x0000_0008).into();
        theme.border = rgba(0x0000_000f).into();
        theme.input = rgba(0x0000_0072).into();
    }
}

/// Redraws the window, if it is open, after the backend's state changed.
pub fn refresh(cx: &mut App) {
    // The view, not just its window: GPUI draws a view again only when told it changed.
    if let Some(view) = cx.try_global::<View>().and_then(|view| view.0.upgrade()) {
        view.update(cx, |_, cx| cx.notify());
    }
}

/// Called when any window closes: once this one is gone the app leaves the Dock again.
pub fn closed(cx: &mut App) {
    let open = cx.try_global::<Open>().and_then(|open| open.0);
    if let Some(handle) = open
        && !cx.windows().contains(&handle)
    {
        cx.set_global(Open(None));
        cx.set_activation_policy(ActivationPolicy::Accessory);
    }
}

/// The heading over a group of rows, as Windows Settings and System Settings head theirs.
fn heading(text: impl Into<SharedString>, look: Look) -> Div {
    div()
        .pt(px(10.))
        .pb(px(2.))
        .px(px(2.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(look.ink)
        .child(text.into())
}

fn note(text: impl Into<SharedString>, look: Look) -> Div {
    div()
        .text_size(px(12.))
        .text_color(look.muted)
        .child(text.into())
}

/// What went wrong. "upgrade your plan" in the Free limit message links to the plans.
fn problem(text: impl Into<SharedString>, look: Look) -> Div {
    let text: SharedString = text.into();
    let line = div().text_size(px(12.)).text_color(look.danger);
    let phrase = "upgrade your plan";
    let Some(at) = text.find(phrase) else {
        return line.child(text);
    };
    line.flex()
        .flex_wrap()
        .items_center()
        .child(text[..at].to_owned())
        .child(
            div()
                .id("plans")
                .flex()
                .items_center()
                .gap(px(3.))
                .underline()
                .cursor_pointer()
                .child(phrase)
                .child(
                    svg()
                        .path("icons/external-link.svg")
                        .size(px(12.))
                        .text_color(look.danger),
                )
                .on_click(|_, _, cx| cx.open_url(PLANS)),
        )
        .child(text[at + phrase.len()..].to_owned())
}

/// The phone has stopped sending texts to pSMS: what happened, how to fix it, and a button
/// that puts the warning away for a day. It sits over every tab.
fn phone_warning(warning: crate::backend::PhoneWarning, look: Look) -> Div {
    let amber: Hsla = rgba(0xe2a1_0038).into();
    div()
        .flex_none()
        .mx(px(14.))
        .mt(px(4.))
        .mb(px(2.))
        .px(px(14.))
        .py(px(10.))
        .flex()
        .items_start()
        .gap(px(10.))
        .rounded(px(8.))
        .bg(amber)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(warning.title))
                .child(div().text_size(px(12.)).child(warning.detail))
                .child(
                    div()
                        .id("phone-warning-guide")
                        .flex()
                        .items_center()
                        .gap(px(3.))
                        .text_size(px(12.))
                        .underline()
                        .cursor_pointer()
                        .child("How to fix")
                        .child(
                            svg()
                                .path("icons/external-link.svg")
                                .size(px(12.))
                                .text_color(look.ink),
                        )
                        .on_click(|_, _, cx| cx.open_url(pautofill_core::health::GUIDE)),
                ),
        )
        .child(
            div()
                .id("phone-warning-close")
                .flex_none()
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .cursor_pointer()
                .hover(move |style| style.bg(look.hover))
                .child(svg().path("icons/x.svg").size(px(12.)).text_color(look.ink))
                .on_click(|_, _, cx| {
                    if let Some(backend) = service(cx) {
                        backend.close_phone_warning();
                    }
                }),
        )
}

/// One card of a list, as Windows Settings draws them, lit under the pointer. Its actions are in
/// the "row" group.
fn row(id: impl Into<ElementId>, look: Look) -> Stateful<Div> {
    div()
        .id(id)
        .group("row")
        .flex()
        .items_center()
        .gap(px(12.))
        .min_h(px(48.))
        .pl(px(14.))
        .pr(px(8.))
        .py(px(7.))
        .rounded(px(super::backdrop::CONTROL))
        .border_1()
        .border_color(look.line)
        .bg(look.surface)
        .hover(move |style| style.bg(look.on))
}

/// A row lit by a copy: the colour stays under the pointer too, which would otherwise hide it.
fn lit(row: Stateful<Div>, tint: Hsla) -> Stateful<Div> {
    row.bg(tint).hover(move |style| style.bg(tint))
}

/// Key caps in the window's colours.
fn caps(look: Look) -> super::shortcut::Caps {
    super::shortcut::Caps {
        ink: look.ink,
        line: look.line,
        face: look.on,
    }
}

/// A round icon button on a row, shown only while the row is under the pointer.
fn action(id: impl Into<ElementId>, icon: &'static str, look: Look) -> Stateful<Div> {
    div()
        .id(id)
        .flex_none()
        .size(px(32.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(super::backdrop::CONTROL))
        .cursor_pointer()
        .opacity(0.)
        .group_hover("row", |style| style.opacity(1.))
        .hover(move |style| style.bg(look.hover))
        .child(svg().path(icon).size(px(17.)).text_color(look.ink))
}

/// A row in the Settings tab: an icon, what it does, and where it leads.
fn choice(
    id: impl Into<ElementId>,
    icon: &'static str,
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    look: Look,
) -> Stateful<Div> {
    row(id, look)
        .gap(px(14.))
        .px(px(14.))
        .py(px(10.))
        .cursor_pointer()
        .child(svg().path(icon).size(px(18.)).text_color(look.ink))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().child(title.into()))
                .children(detail.map(|detail| note(detail, look))),
        )
        .child(
            svg()
                .path("icons/chevron-right.svg")
                .size(px(15.))
                .text_color(look.muted),
        )
}

/// A row in the Settings tab that only tells something.
fn fact(
    id: impl Into<ElementId>,
    icon: &'static str,
    title: impl Into<SharedString>,
    detail: impl Into<SharedString>,
    look: Look,
) -> Stateful<Div> {
    row(id, look)
        .gap(px(14.))
        .px(px(14.))
        .py(px(10.))
        .child(svg().path(icon).size(px(18.)).text_color(look.ink))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().child(title.into()))
                .child(note(detail, look)),
        )
}

/// A row in the Settings tab with a switch at its end.
fn switch_row(
    id: impl Into<ElementId>,
    icon: &'static str,
    title: impl Into<SharedString>,
    detail: SharedString,
    look: Look,
    switch: Switch,
) -> Stateful<Div> {
    row(id, look)
        .gap(px(14.))
        .px(px(14.))
        .py(px(10.))
        .child(svg().path(icon).size(px(18.)).text_color(look.ink))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(div().child(title.into()))
                .child(note(detail, look)),
        )
        .child(switch)
}

fn labelled(label: &'static str, input: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label),
        )
        .child(input)
}

/// A colour as `0xRRGGBBAA`, as the picker's drawing takes it.
fn hex(colour: Hsla) -> u32 {
    let colour = Rgba::from(colour);
    let channel = |value: f32| (value.clamp(0., 1.) * 255.).round() as u32;
    channel(colour.r) << 24 | channel(colour.g) << 16 | channel(colour.b) << 8 | channel(colour.a)
}

/// The circle at a code's left: the countdown of an authenticator code, or where a code came
/// from.
fn badge(item: &picker::Item, look: Look) -> Div {
    let circle = div()
        .flex_none()
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(look.hover);
    match (item.section, item.period) {
        (Section::Totp, Some(period)) => circle.child(picker::countdown(
            item.left(),
            period as f32,
            hex(look.ink) >> 8,
            hex(look.line),
        )),
        _ => circle.child(
            svg()
                .path(item.section.icon())
                .size(px(15.))
                .text_color(look.muted),
        ),
    }
}

/// What a code row says: its name and where it came from, and the code.
fn code_text(item: &picker::Item, look: Look) -> Div {
    let when = item.when();
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .gap(px(4.))
                .text_size(px(12.))
                .overflow_hidden()
                .child(div().flex_none().child(item.name.clone()))
                .when(!when.is_empty(), |line| {
                    line.child(div().truncate().text_color(look.muted).child(when))
                }),
        )
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(picker::spaced(&item.code)),
        )
}

impl Settings {
    fn say(&mut self, area: &'static str, said: impl Into<String>, cx: &mut Context<Self>) {
        self.said.insert(area, said.into());
        cx.notify();
    }
    /// The colour of a row whose code was just copied: the accent, fading back to the row's own
    /// colour over 0.45 seconds.
    fn flash_tint(&self, id: &str, look: Look) -> Option<Hsla> {
        let (_, at) = self.flash.as_ref().filter(|(flashed, _)| flashed == id)?;
        let left = 1.0 - (at.elapsed().as_secs_f32() / 0.45).min(1.0);
        (left > 0.0).then(|| look.surface.blend(look.accent.opacity(0.4 * left * left)))
    }

    /// A connected inbox and its connector address, copied with a click.
    fn inbox_row(&self, inbox: &Inbox, look: Look, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = format!("inbox:{}", inbox.email);
        let (copied, address) = (id.clone(), inbox.address.clone());
        // One line: the long random part is cut short, the domain stays.
        let detail = if inbox.verified {
            let at = inbox.address.rfind('@').unwrap_or(inbox.address.len());
            let (name, domain) = inbox.address.split_at(at);
            div()
                .flex()
                .child(note(name.to_owned(), look).min_w_0().truncate())
                .child(note(domain.to_owned(), look).flex_none())
        } else {
            note("Finish setup in the browser extension", look).truncate()
        };
        row(SharedString::from(id.clone()), look)
            .when_some(self.flash_tint(&id, look), lit)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(address.clone()));
                this.flash_row(&copied, cx);
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().child(inbox.email.clone()))
                    .child(detail),
            )
            .child(
                svg()
                    .path("icons/copy.svg")
                    .size(px(15.))
                    .text_color(look.muted),
            )
    }

    fn outcome(&self, area: &'static str, look: Look) -> Option<Div> {
        self.said.get(area).map(|said| note(said.clone(), look))
    }

    /// Copies the current code of `id`, read again so it is never one that has just run out.
    fn copy(&mut self, id: &str, area: &'static str, cx: &mut Context<Self>) {
        let (items, _) = picker::load("", cx);
        match items.iter().find(|item| item.id == id) {
            Some(item) if item.left() > 0. => {
                cx.write_to_clipboard(ClipboardItem::new_string(item.code.to_string()));
                self.said.remove(area);
                self.flash_row(id, cx);
            }
            _ => self.say(area, "That code has run out.", cx),
        }
    }

    /// Lights up the row `id` and fades it back, to show something was copied from it.
    fn flash_row(&mut self, id: &str, cx: &mut Context<Self>) {
        self.flash = Some((id.to_owned(), std::time::Instant::now()));
        self.flash_redraw = Some(cx.spawn(async move |this, cx| {
            for _ in 0..30 {
                cx.background_executor()
                    .timer(Duration::from_millis(16))
                    .await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                this.flash = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn add_entry(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = service(cx) else { return };
        let secret = self.secret.read(cx).value();
        let title = self.title.read(cx).value();
        let title = title.trim();
        match backend.add_entry(secret.trim(), (!title.is_empty()).then_some(title)) {
            Ok(_) => {
                for field in [&self.secret, &self.title] {
                    field.update(cx, |field, cx| field.set_value("", window, cx));
                }
                self.adding = false;
                self.say(
                    "authenticator",
                    "Added. Its codes are in the picker now.",
                    cx,
                );
            }
            Err(why) => self.say("add", why, cx),
        }
    }

    /// Create, from the + menu: the form for a setup key or link.
    fn start_create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = true;
        self.found = None;
        self.said.remove("add");
        self.said.remove("authenticator");
        self.secret.focus_handle(cx).focus(window, cx);
        cx.notify();
    }

    /// Asks for files to read. `from_key` is the QR button beside the setup key: one account
    /// fills in the form, several are added straight away. Otherwise, from Import QR, what was
    /// found is listed to choose from.
    fn import_files(from_key: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picking) = Picking::start() else {
            return;
        };
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: !from_key,
            prompt: Some("Import".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            drop(picking);
            let Ok(Ok(Some(paths))) = chosen else {
                return;
            };
            let found = cx
                .background_spawn(async move { crate::import::read(&paths) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| match found {
                Err(why) if from_key => this.say("add", why, cx),
                Err(why) => {
                    this.adding = false;
                    this.found = None;
                    this.say("authenticator", why, cx);
                }
                Ok(found) if from_key && found.entries.len() == 1 => {
                    let entry = &found.entries[0];
                    let link = pautofill_core::totp::to_uri(entry);
                    let name = entry.name.clone();
                    this.secret
                        .update(cx, |field, cx| field.set_value(link, window, cx));
                    this.title
                        .update(cx, |field, cx| field.set_value(name, window, cx));
                    this.said.remove("add");
                    cx.notify();
                }
                Ok(found) if from_key => {
                    let count = found.entries.len();
                    let Some(backend) = service(cx) else { return };
                    match backend.add_entries(&found.entries) {
                        Ok(()) => {
                            this.adding = false;
                            this.say(
                                "authenticator",
                                format!(
                                    "{count} accounts added. Use edit to rename or remove them."
                                ),
                                cx,
                            );
                        }
                        Err(why) => this.say("add", why, cx),
                    }
                }
                Ok(found) => this.show_found(found, window, cx),
            });
        })
        .detach();
    }

    /// Looks for an authenticator QR code on the screen, as the extension scans a page. The
    /// window steps aside for the picture, so the code can be behind it.
    fn scan_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.scanning {
            return;
        }
        self.scanning = true;
        self.said.remove("authenticator");
        window.minimize_window();
        cx.spawn_in(window, async move |this, cx| {
            // Time for the window to get out of the way.
            cx.background_executor()
                .timer(Duration::from_millis(450))
                .await;
            let found = cx
                .background_spawn(async move {
                    platform::capture_screens().and_then(crate::import::scan)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.scanning = false;
                // Minimizing handed the front to another app: take it back with the window.
                cx.activate(true);
                window.activate_window();
                match found {
                    Ok(found) => this.show_found(found, window, cx),
                    Err(why) => this.say("authenticator", why, cx),
                }
            });
        })
        .detach();
    }

    /// Lists what an import found, ticking as many as fit on the plan.
    fn show_found(
        &mut self,
        found: crate::import::Found,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fits = room(cx).map_or(usize::MAX, |(slots, _)| slots);
        let names = found
            .entries
            .iter()
            .map(|entry| {
                let name = label(&entry.name);
                cx.new(|cx| InputState::new(window, cx).default_value(name))
            })
            .collect();
        let keep = (0..found.entries.len()).map(|i| i < fits).collect();
        self.found = Some(Batch {
            entries: found.entries,
            names,
            keep,
            skipped: found.skipped,
            parts: found.parts,
        });
        self.tab = Tab::Authenticator;
        self.adding = true;
        self.said.remove("add");
        self.said.remove("authenticator");
        cx.notify();
    }

    /// Adds the accounts ticked in the imported list, with their titles.
    fn add_found(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(batch)) = (service(cx), self.found.as_ref()) else {
            return;
        };
        let mut entries = Vec::new();
        for ((entry, name), keep) in batch.entries.iter().zip(&batch.names).zip(&batch.keep) {
            if !keep {
                continue;
            }
            let mut entry = entry.clone();
            let name = name.read(cx).value();
            if !name.trim().is_empty() {
                name.trim().clone_into(&mut entry.name);
            }
            entries.push(entry);
        }
        let count = entries.len();
        let (parts, skipped) = (batch.parts.join(", "), batch.skipped);
        match backend.add_entries(&entries) {
            Ok(()) => {
                self.found = None;
                self.adding = false;
                let mut said = if count == 1 {
                    "1 account added.".to_owned()
                } else {
                    format!("{count} accounts added.")
                };
                if !parts.is_empty() {
                    let _ = write!(said, " Transfer parts {parts}.");
                }
                if skipped > 0 {
                    let _ = write!(said, " {skipped} skipped.");
                }
                self.say("authenticator", said, cx);
            }
            Err(why) => self.say("add", why, cx),
        }
    }

    fn save_title(&mut self, cx: &mut Context<Self>) {
        let (Some(backend), Some(id)) = (service(cx), self.editing.clone()) else {
            return;
        };
        let name = self.rename.read(cx).value();
        match backend.rename_entry(&id, &name) {
            Ok(()) => {
                self.editing = None;
                self.say("authenticator", "Saved.", cx);
            }
            Err(why) => self.say("edit", why, cx),
        }
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        if !self.removing {
            self.removing = true;
            cx.notify();
            return;
        }
        if let (Some(backend), Some(id)) = (service(cx), self.editing.take()) {
            backend.remove_entry(&id);
        }
        self.removing = false;
        self.say("authenticator", "Removed.", cx);
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = service(cx) else { return };
        let words = self.words.read(cx).value();
        match backend.unlock_with_words(words.trim()) {
            Ok(()) => {
                self.words
                    .update(cx, |field, cx| field.set_value("", window, cx));
                self.said.remove("recovery");
                cx.notify();
            }
            Err(why) => self.say("recovery", why, cx),
        }
    }

    /// Asks for the recovery kit PDF and unlocks with it.
    fn unlock_with_kit(cx: &mut Context<Self>) {
        let Some(picking) = Picking::start() else {
            return;
        };
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Unlock".into()),
        });
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            drop(picking);
            let Ok(Ok(Some(paths))) = chosen else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let Some(backend) = service(cx) else { return };
                match backend.unlock_with_kit(&path) {
                    Ok(()) => {
                        this.said.remove("recovery");
                        cx.notify();
                    }
                    Err(why) => this.say("recovery", why, cx),
                }
            });
        })
        .detach();
    }

    /// Signs in with the Papamo username and password. The recovery words come on the next page.
    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = service(cx) else { return };
        let read = |field: &Entity<InputState>| field.read(cx).value();
        let (username, password) = (read(&self.username), read(&self.password));
        match backend.sign_in_with_password(&username, &password, None) {
            Ok(()) => {
                self.password
                    .update(cx, |field, cx| field.set_value("", window, cx));
                self.recovery_skipped = false;
                self.said.remove("account");
                cx.notify();
            }
            Err(why) => self.say("account", why, cx),
        }
    }

    /// Unlocks with the Papamo password typed on the lock screen.
    fn unlock_app(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = service(cx) else { return };
        let password = self.unlock_password.read(cx).value();
        if password.is_empty() {
            return;
        }
        backend.unlock_with_password(&password);
        self.unlock_password
            .update(cx, |field, cx| field.set_value("", window, cx));
    }

    /// Asks the system who is at the computer and unlocks once it is confirmed: Touch ID or
    /// Windows Hello only when `quick`, otherwise the computer's own password as well.
    fn confirm_owner(&mut self, quick: bool, cx: &mut Context<Self>) {
        self.asking = true;
        cx.notify();
        let reason = if cfg!(target_os = "macos") {
            "show your codes"
        } else {
            "Unlock pAutofill"
        };
        let answer = platform::confirm_owner(reason, quick);
        cx.spawn(async move |this, cx| {
            let confirmed = answer.await.unwrap_or(false);
            let _ = this.update(cx, |this, cx| {
                this.asking = false;
                if confirmed && let Some(backend) = service(cx) {
                    backend.unlock_by_system();
                    this.said.remove("lock");
                } else if !quick {
                    this.say("lock", "Not unlocked. Try again.", cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// What shows while pAutofill is locked: the Papamo password and Log out, or the system's own
    /// check; Touch ID or Windows Hello below, once switched on.
    fn lock_page(
        &mut self,
        state: &crate::backend::Snapshot,
        quick: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        use crate::backend::UnlockWith;
        let look = look(cx);
        let quick_name = system().quick_unlock;
        let system = matches!(state.unlock_with, UnlockWith::System);
        // Offer Touch ID or Windows Hello once as the window comes forward, never out of the
        // blue while it sits behind other windows.
        let offer = if system {
            true
        } else {
            quick && quick_name.is_some()
        };
        if offer && !self.asked_system && window.is_window_active() && !state.unlocking {
            self.asked_system = true;
            self.confirm_owner(!system, cx);
        }
        let mut body = div().flex().flex_col().gap(px(10.));
        // While the system asks, show that instead of the password field it may replace.
        if self.asking {
            let name = quick_name.unwrap_or(if cfg!(target_os = "macos") {
                "Touch ID"
            } else {
                "Windows Hello"
            });
            body = body.child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.))
                    .py(px(18.))
                    .child(spinner::Spinner::new().large().color(look.accent))
                    .child(
                        div()
                            .text_color(look.ink)
                            .child(format!("Waiting for {name}…")),
                    )
                    .child(note("Confirm it's you in the system's prompt.", look)),
            );
            return Self::simple_page(body, look, cx);
        }
        match &state.unlock_with {
            UnlockWith::Password { username } => {
                if self.unlock_for != *username {
                    self.unlock_for.clone_from(username);
                    self.unlock_password.update(cx, |field, cx| {
                        field.set_placeholder(format!("Password for {username}"), window, cx);
                    });
                }
                body = body
                    .child(Input::new(&self.unlock_password).disabled(state.unlocking))
                    .children(state.errors.unlock.clone().map(|why| problem(why, look)))
                    .child(
                        Button::new("unlock")
                            .primary()
                            .w_full()
                            .h(px(38.))
                            .font_semibold()
                            .label(if state.unlocking {
                                "Checking…"
                            } else {
                                "Unlock"
                            })
                            .loading(state.unlocking)
                            .disabled(state.unlocking)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.unlock_app(window, cx)),
                            ),
                    )
                    .child(
                        Button::new("lock-log-out")
                            .ghost()
                            .w_full()
                            .h(px(34.))
                            .label("Log out")
                            .on_click(cx.listener(|_, _, window, cx| {
                                Self::confirm_sign_out(window, cx);
                            })),
                    )
                    .when_some(quick_name.filter(|_| quick), |body, name| {
                        body.child(
                            Button::new("unlock-quick")
                                .outline()
                                .w_full()
                                .h(px(38.))
                                .icon(Icon::empty().path("icons/fingerprint-pattern.svg"))
                                .label(format!("Use {name}"))
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.confirm_owner(true, cx)),
                                ),
                        )
                    });
            }
            UnlockWith::System => {
                let label = quick_name
                    .map_or_else(|| "Unlock".to_owned(), |name| format!("Unlock with {name}"));
                body = body
                    .child(
                        Button::new("unlock-system")
                            .primary()
                            .w_full()
                            .h(px(38.))
                            .font_semibold()
                            .label(label)
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_owner(false, cx))),
                    )
                    .children(self.said.get("lock").map(|why| problem(why.clone(), look)));
            }
        }
        Self::simple_page(body, look, cx)
    }

    fn connect_own(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = service(cx) else { return };
        let read = |field: &Entity<InputState>| field.read(cx).value();
        let (server, token, key) = (read(&self.server), read(&self.token), read(&self.key));
        match backend.connect_self_hosted(server.trim(), token.trim(), key.trim()) {
            Ok(()) => {
                for field in [&self.token, &self.key] {
                    field.update(cx, |field, cx| field.set_value("", window, cx));
                }
                self.own_server = false;
                self.say("account", "Connected to your server.", cx);
            }
            Err(why) => self.say("account", why, cx),
        }
    }

    /// Texts, emails and recently used entries newest first, then the other entries: the same
    /// groups as the picker and the extension.
    fn codes_tab(&self, look: Look, cx: &mut Context<Self>) -> Div {
        let (items, _) = picker::load("", cx);
        let query = self.search.read(cx).value().trim().to_lowercase();
        let matches: Vec<Rc<picker::Item>> = items
            .into_iter()
            .filter(|item| {
                query.is_empty()
                    || [&item.name, &item.detail, &item.code]
                        .iter()
                        .any(|text| text.to_lowercase().contains(&query))
            })
            .collect();
        let mut recent: Vec<&Rc<picker::Item>> = matches
            .iter()
            .filter(|item| item.group() == Section::Recent)
            .collect();
        recent.sort_by_key(|item| Reverse(item.at_ms));
        let others = matches.iter().filter(|item| item.group() == Section::Totp);
        let mut list = div().flex().flex_col().gap(px(4.)).child(
            div().mb(px(4.)).child(
                Input::new(&self.search)
                    .prefix(
                        svg()
                            .path("icons/search.svg")
                            .size(px(14.))
                            .text_color(look.muted),
                    )
                    .cleanable(true),
            ),
        );
        for (title, group) in [
            ("Recent", recent),
            ("Authenticator", others.collect::<Vec<_>>()),
        ] {
            if group.is_empty() {
                continue;
            }
            list = list.child(heading(title, look));
            for item in group {
                let id = item.id.clone();
                list = list.child(
                    row(SharedString::from(format!("code-{}", item.id)), look)
                        .when_some(self.flash_tint(&item.id, look), lit)
                        .cursor_pointer()
                        .on_click({
                            let id = item.id.clone();
                            cx.listener(move |this, _, _, cx| this.copy(&id, "codes", cx))
                        })
                        .child(badge(item, look))
                        .child(code_text(item, look))
                        .child(
                            action(
                                SharedString::from(format!("copy-{}", item.id)),
                                "icons/copy.svg",
                                look,
                            )
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    this.copy(&id, "codes", cx);
                                },
                            )),
                        ),
                );
            }
        }
        if matches.is_empty() {
            list = list.child(note(
                if query.is_empty() {
                    "New codes will appear here."
                } else {
                    "No matching codes."
                },
                look,
            ));
        }
        list.children(self.outcome("codes", look))
    }

    fn authenticator_tab(&self, look: Look, cx: &mut Context<Self>) -> Div {
        let state = service(cx)
            .map(|backend| backend.snapshot())
            .unwrap_or_default();
        let this = cx.entity().downgrade();
        let top = div()
            .flex()
            .items_center()
            .justify_between()
            .child(heading("Authenticator", look).pt_0())
            .when(!self.adding && self.editing.is_none(), |top| {
                top.child(
                    Button::new("add")
                        .primary()
                        .rounded_full()
                        .size(px(30.))
                        .icon(Icon::empty().path("icons/plus.svg"))
                        .tooltip("Add an authenticator")
                        .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                            let (create, import, scan) = (this.clone(), this.clone(), this.clone());
                            menu.item(
                                PopupMenuItem::new("Scan screen")
                                    .icon(Icon::empty().path("icons/monitor-dot.svg"))
                                    .on_click(move |_, window, cx| {
                                        let _ = scan.update(cx, |this, cx| {
                                            this.scan_screen(window, cx);
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("Create")
                                    .icon(Icon::empty().path("icons/pencil.svg"))
                                    .on_click(move |_, window, cx| {
                                        let _ = create.update(cx, |this, cx| {
                                            this.start_create(window, cx);
                                        });
                                    }),
                            )
                            .item(
                                PopupMenuItem::new("Import QR")
                                    .icon(Icon::empty().path("icons/upload.svg"))
                                    .on_click(move |_, window, cx| {
                                        let _ = import.update(cx, |_, cx| {
                                            Self::import_files(false, window, cx);
                                        });
                                    }),
                            )
                        }),
                )
            });
        let page = div().flex().flex_col().gap(px(8.)).child(top);

        if let Some(batch) = &self.found {
            return page.child(self.found_list(batch, look, cx));
        }
        if self.adding {
            return page
                .child(labelled(
                    "Setup key or link",
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(div().flex_1().child(Input::new(&self.secret)))
                        .child(
                            Button::new("secret-qr")
                                .icon(Icon::empty().path("icons/scan.svg"))
                                .tooltip("Read a QR image")
                                .on_click(cx.listener(|_, _, window, cx| {
                                    Self::import_files(true, window, cx);
                                })),
                        ),
                ))
                .child(labelled("Title", Input::new(&self.title)))
                .children(self.said.get("add").map(|why| problem(why.clone(), look)))
                .child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .pt(px(4.))
                        .child(
                            Button::new("add-entry")
                                .primary()
                                .flex_1()
                                .h(px(38.))
                                .font_semibold()
                                .label("Add authenticator")
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.add_entry(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("cancel-add")
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.adding = false;
                                    cx.notify();
                                })),
                        ),
                );
        }
        if self.editing.is_some() {
            return page
                .child(labelled("Title", Input::new(&self.rename)))
                .children(self.said.get("edit").map(|why| problem(why.clone(), look)))
                .child(
                    div()
                        .flex()
                        .gap(px(10.))
                        .pt(px(4.))
                        .child(
                            Button::new("save")
                                .primary()
                                .label("Save")
                                .on_click(cx.listener(|this, _, _, cx| this.save_title(cx))),
                        )
                        .child(
                            Button::new("cancel-edit")
                                .label("Cancel")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.editing = None;
                                    this.removing = false;
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("remove")
                                .label(if self.removing {
                                    "Remove for good?"
                                } else {
                                    "Remove"
                                })
                                .on_click(cx.listener(|this, _, _, cx| this.remove(cx))),
                        ),
                );
        }

        let (items, _) = picker::load("", cx);
        let mut entries: Vec<&Rc<picker::Item>> = items
            .iter()
            .filter(|item| item.section == Section::Totp)
            .collect();
        entries.sort_by_key(|item| item.name.to_lowercase());
        let mut page = page;
        for item in entries {
            let (copy, edit) = (item.id.clone(), item.id.clone());
            let label = if item.detail.is_empty() {
                item.name.to_string()
            } else {
                format!("{}: {}", item.name, item.detail)
            };
            page = page.child(
                row(SharedString::from(format!("entry-{}", item.id)), look)
                    .when_some(self.flash_tint(&item.id, look), lit)
                    .child(badge(item, look))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(12.)).truncate().child(label.clone()))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(picker::spaced(&item.code)),
                            ),
                    )
                    .child(
                        action(
                            SharedString::from(format!("copy-{}", item.id)),
                            "icons/copy.svg",
                            look,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.copy(&copy, "authenticator", cx);
                        })),
                    )
                    .child(
                        action(
                            SharedString::from(format!("edit-{}", item.id)),
                            "icons/pencil.svg",
                            look,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.rename.update(cx, |field, cx| {
                                    field.set_value(label.clone(), window, cx);
                                });
                                this.editing = Some(edit.clone());
                                this.removing = false;
                                this.said.remove("edit");
                                cx.notify();
                            },
                        )),
                    ),
            );
        }
        if state.authenticators.is_empty() && std::env::var_os("PAUTOFILL_DEMO").is_none() {
            page = page.child(note("No authenticators yet.", look));
        }
        page.child(note(
            match state.counts.authenticator_limit {
                Some(limit) => format!(
                    "{} of {limit} used. Add the setup key or QR a site gives you when you turn \
                     on two-step sign-in.",
                    state.counts.authenticators
                ),
                None => "Add the setup key or QR a site gives you when you turn on two-step \
                         sign-in."
                    .to_owned(),
            },
            look,
        ))
        .children(self.outcome("authenticator", look))
    }

    /// The layout of the pages without tabs: a big logo over a short form, centred, with the
    /// privacy policy and terms at the foot.
    fn simple_page(body: Div, look: Look, cx: &mut Context<Self>) -> Div {
        let link = |id: &'static str, label: &'static str, url: &'static str| {
            div()
                .id(id)
                .cursor_pointer()
                .hover(move |style| style.text_color(look.ink))
                .child(label)
                .on_click(move |_, _, cx: &mut App| cx.open_url(url))
        };
        let _ = cx;
        div()
            .min_h_full()
            .flex()
            .flex_col()
            .px(px(28.))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(10.))
                    .py(px(28.))
                    .child(
                        div()
                            .flex()
                            .justify_center()
                            .pb(px(18.))
                            .child(img(picker::logo()).size(px(88.)).rounded(px(20.))),
                    )
                    .child(body),
            )
            .child(
                div()
                    .flex()
                    .justify_center()
                    .gap(px(16.))
                    .pb(px(16.))
                    .text_size(px(12.))
                    .text_color(look.muted)
                    .child(link(
                        "privacy",
                        "Privacy policy",
                        "https://www.papamo.dev/privacy",
                    ))
                    .child(link("terms", "Terms", "https://www.papamo.dev/terms")),
            )
    }

    /// Signed out: the username and password, or a self-hosted pVault. pAutofill needs one of
    /// the two.
    fn sign_in_page(&mut self, state: &crate::backend::Snapshot, cx: &mut Context<Self>) -> Div {
        let look = look(cx);
        let error = state
            .errors
            .sign_in
            .clone()
            .or_else(|| self.said.get("account").cloned());
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(Input::new(&self.username).disabled(state.signing_in))
            .child(Input::new(&self.password).disabled(state.signing_in))
            .children(error.map(|why| problem(why, look)))
            .child(
                Button::new("sign-in")
                    .primary()
                    .w_full()
                    .h(px(38.))
                    .font_semibold()
                    .label(if state.signing_in {
                        "Signing in…"
                    } else {
                        "Sign in"
                    })
                    .loading(state.signing_in)
                    .disabled(state.signing_in)
                    .on_click(cx.listener(|this, _, window, cx| this.sign_in(window, cx))),
            )
            .child(
                Button::new("self-hosted")
                    .ghost()
                    .w_full()
                    .h(px(34.))
                    .label("Use my own server")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.own_server = !this.own_server;
                        cx.notify();
                    })),
            );
        if self.own_server {
            body = body.child(self.own_server_form(look, cx));
        }
        Self::simple_page(body, look, cx)
    }

    /// Signed in, but the text message archive still needs its key: the recovery words or the
    /// recovery kit PDF. Skipped by those who have not connected a phone.
    fn recovery_page(&mut self, cx: &mut Context<Self>) -> Div {
        let look = look(cx);
        let body = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(note(
                "Your recovery kit unlocks the codes texted to you. It is asked once.",
                look,
            ))
            .child(Input::new(&self.words))
            .children(
                self.said
                    .get("recovery")
                    .map(|why| problem(why.clone(), look)),
            )
            .child(
                Button::new("recovery-continue")
                    .primary()
                    .w_full()
                    .h(px(38.))
                    .font_semibold()
                    .label("Continue")
                    .on_click(cx.listener(|this, _, window, cx| this.unlock(window, cx))),
            )
            .child(
                Button::new("recovery-pdf")
                    .w_full()
                    .h(px(34.))
                    .icon(Icon::empty().path("icons/upload.svg"))
                    .label("Choose recovery kit PDF")
                    .on_click(cx.listener(|_, _, _, cx| Self::unlock_with_kit(cx))),
            )
            .child(
                Button::new("recovery-skip")
                    .ghost()
                    .w_full()
                    .h(px(34.))
                    .label("Skip, I have not connected a phone")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.recovery_skipped = true;
                        this.said.remove("recovery");
                        cx.notify();
                    })),
            );
        Self::simple_page(body, look, cx)
    }

    /// The form for a self-hosted pVault.
    fn own_server_form(&self, look: Look, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(note(
                "From your pSMS server: its API address, a Browser autofill token from its \
                 Settings, and the recovery phrase or key from pairing.",
                look,
            ))
            .child(labelled("Server API address", Input::new(&self.server)))
            .child(labelled("Browser autofill token", Input::new(&self.token)))
            .child(labelled(
                "Recovery phrase or original key",
                Input::new(&self.key),
            ))
            .child(
                Button::new("connect-own")
                    .primary()
                    .w_full()
                    .h(px(38.))
                    .font_semibold()
                    .label("Connect")
                    .on_click(cx.listener(|this, _, window, cx| this.connect_own(window, cx))),
            )
    }

    /// Signing in with Papamo, or connecting a self-hosted pVault: in Settings and on the welcome
    /// screen.
    fn account_setup(
        &self,
        state: &crate::backend::Snapshot,
        look: Look,
        cx: &mut Context<Self>,
    ) -> Div {
        let signed_in = state.account.is_some();
        let mut page = div().flex().flex_col().gap(px(4.));
        if let Some(who) = &state.account {
            let plan = if who.plus { "Papamo Plus" } else { "Free" };
            page = page.child(fact(
                "who",
                "icons/shield-check.svg",
                who.username.clone(),
                format!("Signed in · {plan}"),
                look,
            ));
        }
        if self.own_server && !signed_in {
            page = page.child(self.own_server_form(look, cx));
        }
        page
    }

    fn settings_tab(&self, look: Look, cx: &mut Context<Self>) -> Div {
        let can_type = system().can_type;
        let state = service(cx)
            .map(|backend| backend.snapshot())
            .unwrap_or_default();
        let signed_in = state.account.is_some();
        let mut page = div().flex().flex_col().gap(px(4.));

        if cfg!(target_os = "macos") && !can_type {
            page = page.child(heading("Typing codes", look)).child(
                choice(
                    "accessibility",
                    "icons/key.svg",
                    "Allow pAutofill to type codes",
                    Some("macOS asks before an app may type into another app.".into()),
                    look,
                )
                .on_click(|_, _, _| platform::request_typing_permission()),
            );
        }

        page = page.child(heading("Papamo account", look));
        page = page.child(self.account_setup(&state, look, cx));
        // Where codes come from, once something is connected.
        if signed_in || !matches!(state.sms, SmsState::NotConnected) {
            let texts = match &state.sms {
                SmsState::NotConnected => "Not connected",
                SmsState::Locked => "Locked. Unlock it with your recovery kit below.",
                SmsState::Ready { live: true, .. } => "On",
                SmsState::Ready { .. } => "Reconnecting",
            };
            let email = match &state.email {
                EmailState::NotConnected => "Not connected".to_owned(),
                EmailState::Connecting => "Connecting".to_owned(),
                EmailState::Listening { .. } if !state.inboxes.is_empty() => {
                    "Each inbox forwards to its own address. Click one to copy it.".to_owned()
                }
                EmailState::Listening { address } => format!("Codes sent to {address}"),
            };
            let alias = match &state.email {
                EmailState::Listening { address } if state.inboxes.is_empty() => {
                    Some(address.clone())
                }
                _ => None,
            };
            page = page
                .child(
                    choice(
                        "texts",
                        "icons/message-square.svg",
                        "Text messages",
                        Some(texts.into()),
                        look,
                    )
                    .on_click(|_, _, cx| cx.open_url(TEXT_MESSAGES)),
                )
                .child(
                    row("email", look)
                        .when_some(self.flash_tint("email", look), lit)
                        .when_some(alias.clone(), |row, alias| {
                            row.cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(alias.clone()));
                                    this.flash_row("email", cx);
                                }))
                        })
                        .gap(px(14.))
                        .px(px(14.))
                        .py(px(10.))
                        .child(
                            svg()
                                .path("icons/mail.svg")
                                .size(px(18.))
                                .text_color(look.ink),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().child("Email"))
                                // The alias is long: one line, cut short after that.
                                .child(note(email, look).truncate()),
                        )
                        .when(alias.is_some(), |row| {
                            row.child(
                                svg()
                                    .path("icons/copy.svg")
                                    .size(px(15.))
                                    .text_color(look.muted),
                            )
                        }),
                );
            for inbox in &state.inboxes {
                page = page.child(self.inbox_row(inbox, look, cx));
            }
        }
        let problems = [
            &state.errors.sign_in,
            &state.errors.sms,
            &state.errors.email,
            &state.errors.vault,
            &state.errors.storage,
        ];
        for why in problems.into_iter().flatten() {
            page = page.child(problem(why.clone(), look));
        }
        page = page.children(self.outcome("account", look));

        // The recovery words only matter while text messages are locked.
        if matches!(state.sms, SmsState::Locked) {
            page = page
                .child(heading("Recovery", look))
                .child(
                    choice(
                        "kit",
                        "icons/lock.svg",
                        "Choose recovery kit PDF…",
                        Some("Unlocks text message codes on this computer".into()),
                        look,
                    )
                    .on_click(cx.listener(|_, _, _, cx| Self::unlock_with_kit(cx))),
                )
                .child(labelled(
                    "Or enter its recovery words",
                    Input::new(&self.words),
                ))
                .child(
                    Button::new("unlock")
                        .label("Unlock with words")
                        .on_click(cx.listener(|this, _, window, cx| this.unlock(window, cx))),
                );
        }
        page = page.children(self.outcome("recovery", look));

        page = page.child(heading("Browser extension", look));
        for (index, request) in state.requests.iter().enumerate() {
            let (allow, deny) = (request.id.clone(), request.id.clone());
            page = page.child(
                row(("request", index), look)
                    .p(px(10.))
                    .flex_wrap()
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .flex()
                            .flex_col()
                            .child(format!("Allow {} to connect?", browser_name(request.kind)))
                            .child(note("Allow it only if you asked just now.", look)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                Button::new(("allow", index))
                                    .primary()
                                    .label("Allow")
                                    .on_click(move |_, _, cx| {
                                        if let Some(backend) = service(cx) {
                                            backend.approve(&allow, true);
                                        }
                                    }),
                            )
                            .child(Button::new(("deny", index)).label("Deny").on_click(
                                move |_, _, cx| {
                                    if let Some(backend) = service(cx) {
                                        backend.approve(&deny, false);
                                    }
                                },
                            )),
                    ),
            );
        }
        for (index, linked) in state.browsers.iter().enumerate() {
            let id = linked.id.clone();
            page = page.child(
                row(("browser", index), look)
                    .gap(px(12.))
                    .p(px(10.))
                    .child(
                        svg()
                            .path("icons/monitor.svg")
                            .size(px(18.))
                            .text_color(look.ink),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(browser_name(linked.kind))
                            .child(note("Connected", look)),
                    )
                    .child(
                        Button::new(("disconnect", index))
                            .label("Disconnect")
                            .on_click(move |_, _, cx| {
                                if let Some(backend) = service(cx) {
                                    backend.disconnect_browser(&id);
                                }
                            }),
                    ),
            );
        }
        if let Some(why) = &state.errors.bridge {
            page = page.child(problem(why.clone(), look));
        }
        page.child(
            choice(
                "chrome",
                "icons/external-link.svg",
                "Get it for Chrome",
                Some("Chrome, Edge, Brave and other Chromium browsers".into()),
                look,
            )
            .on_click(|_, _, cx| cx.open_url(CHROME_STORE)),
        )
        .child(
            choice(
                "firefox",
                "icons/external-link.svg",
                "Get it for Firefox",
                None,
                look,
            )
            .on_click(|_, _, cx| cx.open_url(FIREFOX_STORE)),
        )
        .child(note(
            "In the extension's Settings, choose Connect desktop app, then allow it here. \
             Whichever is signed in shares its sign-in with the other.",
            look,
        ))
        .child(heading("Picker", look))
        .child({
            let keys = crate::Shortcuts::picker(cx);
            let detail = if keys.is_some() {
                "Opens the picker in any app. Click to change it."
            } else {
                "Other apps hold pAutofill's shortcuts. Click to choose one."
            };
            row("shortcut", look)
                .gap(px(14.))
                .px(px(14.))
                .py(px(10.))
                .cursor_pointer()
                .child(
                    svg()
                        .path("icons/key.svg")
                        .size(px(18.))
                        .text_color(look.ink),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().child("Shortcut"))
                        .child(note(detail, look)),
                )
                .children(keys.map(|keys| super::shortcut::caps_row(&keys, caps(look))))
                .on_click(move |_, window, cx| {
                    super::shortcut::open(caps(look), look.muted, look.danger, window, cx);
                })
        })
        .child(heading("Help", look))
        .child(
            choice(
                "guide",
                "icons/external-link.svg",
                "Guide",
                Some("How pAutofill works, step by step".into()),
                look,
            )
            .on_click(|_, _, cx| cx.open_url(GUIDE)),
        )
        .child(heading("App", look))
        .child(self.app_rows(look, cx))
        .when(signed_in, |page| {
            page.child(div().h(px(16.))).child(
                row("sign-out", look)
                    .gap(px(14.))
                    .px(px(14.))
                    .py(px(10.))
                    .cursor_pointer()
                    .border_color(look.danger.opacity(0.45))
                    .child(
                        svg()
                            .path("icons/log-out.svg")
                            .size(px(18.))
                            .text_color(look.danger),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_color(look.danger)
                            .child("Log out of pVault"),
                    )
                    .on_click(cx.listener(|_, _, window, cx| Self::confirm_sign_out(window, cx))),
            )
        })
    }

    /// Asks before logging out: it forgets the account and the recovery kit on this computer.
    fn confirm_sign_out(window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let this = this.clone();
            alert
                .confirm()
                .title("Log out of pVault?")
                .description(
                    "pAutofill forgets your account and recovery kit on this computer. To get \
                     your text message and email codes back, sign in again with your password \
                     and recovery kit. Your authenticators stay here.",
                )
                .ok_text("Log out")
                .ok_variant(button::ButtonVariant::Danger)
                .cancel_text("Cancel")
                .on_ok(move |_, _, cx| {
                    if let Some(backend) = service(cx) {
                        backend.sign_out();
                    }
                    let _ = this.update(cx, |this, cx| {
                        this.tab = Tab::Settings;
                        cx.notify();
                    });
                    true
                })
        });
    }

    /// The app itself: its version, which checks for updates when clicked and offers to
    /// restart into one that is ready; opening at login; and its icon in the menu bar.
    fn app_rows(&self, look: Look, cx: &mut Context<Self>) -> Div {
        use crate::update::{self, Status};
        let status = update::status(cx);
        let button = match &status {
            Status::Ready(_) => Some(
                Button::new("restart")
                    .primary()
                    .label("Restart now")
                    .on_click(|_, _, cx| {
                        cx.stop_propagation();
                        update::restart_now(cx);
                    }),
            ),
            Status::Manual { version, page } => {
                let page = page.clone();
                Some(
                    Button::new("download")
                        .primary()
                        .label(format!("Download {version}"))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cx.open_url(&page);
                        }),
                )
            }
            _ => None,
        };
        let can_check = !status.busy() && status != Status::Unsupported;
        let version = row("version", look)
            .gap(px(14.))
            .px(px(14.))
            .py(px(10.))
            .when(can_check, Styled::cursor_pointer)
            .child(
                svg()
                    .path("icons/refresh-cw.svg")
                    .size(px(18.))
                    .text_color(look.ink),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().child(format!("pAutofill {}", update::CURRENT)))
                    .child(note(status.describe(), look)),
            )
            .children(button)
            .on_click(move |_, _, cx| {
                if can_check {
                    update::check_now(cx);
                }
            });

        let settings = service(cx).map(|backend| backend.settings());
        let available = system().opens_at_login;
        let at_login = available
            .or_else(|| settings.as_ref().map(|s| s.open_at_login))
            .unwrap_or(true);
        let login_detail: SharedString = match (&self.login_problem, available) {
            (Some(problem), _) => problem.clone().into(),
            (None, None) => "Available once pAutofill is in your Applications folder".into(),
            (None, Some(_)) => {
                "Starts quietly in the background, so the shortcut always works".into()
            }
        };
        let login = switch_row(
            "login",
            "icons/power.svg",
            "Open at login",
            login_detail,
            look,
            Switch::new("login-switch")
                .checked(at_login)
                .disabled(available.is_none())
                .on_click(cx.listener(|this, on: &bool, _, cx| {
                    this.login_problem = platform::set_open_at_login(*on).err();
                    forget_system();
                    if this.login_problem.is_none()
                        && let Some(backend) = service(cx)
                    {
                        backend.set_open_at_login(*on);
                        backend.set_login_applied();
                    }
                    cx.notify();
                })),
        );

        let in_bar = settings.as_ref().is_none_or(|s| s.menu_bar);
        let (bar_title, bar_detail) = if cfg!(target_os = "windows") {
            (
                "Show in the notification area",
                "pAutofill's icon by the clock, with Settings and Quit",
            )
        } else {
            (
                "Show in the menu bar",
                "pAutofill's icon by the clock, with Settings and Quit",
            )
        };
        let bar = switch_row(
            "menu-bar",
            "icons/panel-top.svg",
            bar_title,
            bar_detail.into(),
            look,
            Switch::new("menu-bar-switch")
                .checked(in_bar)
                .on_click(|on: &bool, _, cx| {
                    if let Some(backend) = service(cx) {
                        backend.set_menu_bar(*on);
                    }
                    platform::tray::show(*on);
                }),
        );

        let snapshot = service(cx).map(|backend| backend.snapshot());
        let password = snapshot
            .as_ref()
            .is_some_and(|s| matches!(s.unlock_with, crate::backend::UnlockWith::Password { .. }));
        let quick = system().quick_unlock.filter(|_| password).map(|name| {
            switch_row(
                "quick-unlock",
                "icons/fingerprint-pattern.svg",
                format!("Unlock with {name}"),
                "Instead of your Papamo password, which still works".into(),
                look,
                Switch::new("quick-unlock-switch")
                    .checked(settings.as_ref().is_some_and(|s| s.quick_unlock))
                    .on_click(cx.listener(|_, on: &bool, _, cx| {
                        if let Some(backend) = service(cx) {
                            backend.set_quick_unlock(*on);
                        }
                        cx.notify();
                    })),
            )
        });
        let lock_now = choice(
            "lock-now",
            "icons/lock.svg",
            "Lock now",
            Some("pAutofill also locks after 10 minutes unused, and with your computer".into()),
            look,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            // Locked by hand: no Touch ID or Windows Hello prompt straight away. It is
            // offered when pAutofill is opened again, or with the button on the lock page.
            this.asked_system = true;
            if let Some(backend) = service(cx) {
                backend.lock_now();
            }
        }));

        div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(version)
            .child(login)
            .child(bar)
            .children(quick)
            .when(snapshot.is_some_and(|s| s.can_lock), |rows| {
                rows.child(lock_now)
            })
    }

    /// The accounts an import found: how many, the free places on the plan, and each account
    /// with its title and, when there are several, a tick box. Only as many as fit start ticked.
    fn found_list(&self, batch: &Batch, look: Look, cx: &mut Context<Self>) -> Div {
        let count = batch.entries.len();
        let chosen = batch.chosen();
        let room = room(cx);
        let mut head = if count == 1 {
            "1 account found".to_owned()
        } else {
            format!("{count} accounts found")
        };
        if batch.skipped > 0 {
            let _ = write!(head, " · {} skipped", batch.skipped);
        }
        if let Some((slots, limit)) = room {
            let slots_text = if slots == 1 {
                "1 slot".to_owned()
            } else {
                format!("{slots} slots")
            };
            let _ = write!(head, " · {slots_text} left of {limit}");
        }
        let over = room.filter(|&(slots, _)| chosen > slots || slots == 0);
        let mut list = div().flex().flex_col().gap(px(4.));
        for (index, name) in batch.names.iter().enumerate() {
            let keep = batch.keep[index];
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .when(count > 1, |line| {
                        line.child(Checkbox::new(("keep", index)).checked(keep).on_click(
                            cx.listener(move |this, checked: &bool, _, cx| {
                                if let Some(batch) = &mut this.found {
                                    batch.keep[index] = *checked;
                                }
                                cx.notify();
                            }),
                        ))
                    })
                    .child(div().flex_1().child(Input::new(name).disabled(!keep))),
            );
        }
        let message = over.map(|(slots, limit)| {
            let rule = pautofill_core::totp::limit_message(limit);
            if slots > 0 {
                format!("Choose up to {slots}. {rule}")
            } else {
                rule.to_owned()
            }
        });
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_color(look.muted)
                    .child(
                        svg()
                            .path("icons/check.svg")
                            .size(px(14.))
                            .text_color(look.muted),
                    )
                    .child(head),
            )
            .child(list)
            .when(count > 1, |page| {
                page.child(note("Rename or remove each account after adding.", look))
            })
            .children(
                message
                    .or_else(|| self.said.get("add").cloned())
                    .map(|why| problem(why, look)),
            )
            .child(
                div()
                    .flex()
                    .gap(px(10.))
                    .pt(px(4.))
                    .child(
                        Button::new("add-found")
                            .primary()
                            .flex_1()
                            .h(px(38.))
                            .font_semibold()
                            .disabled(over.is_some() || chosen == 0)
                            .label(if chosen <= 1 {
                                "Add authenticator".to_owned()
                            } else {
                                format!("Add {chosen} authenticators")
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.add_found(cx))),
                    )
                    .child(
                        Button::new("cancel-found")
                            .label("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.found = None;
                                this.adding = false;
                                cx.notify();
                            })),
                    ),
            )
    }

    /// One tab: a Windows 11 selector bar item, underlined in the accent colour while chosen,
    /// or a segment of a Mac segmented control.
    fn tab_button(&self, tab: Tab, look: Look, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, icon, label) = match tab {
            Tab::Codes => ("tab-codes", "icons/inbox.svg", "Codes"),
            Tab::Authenticator => ("tab-auth", "icons/shield-check.svg", "Authenticator"),
            Tab::Settings => ("tab-settings", "icons/settings.svg", "Settings"),
        };
        let chosen = self.tab == tab;
        let colour = if chosen { look.ink } else { look.muted };
        let item = div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .text_color(colour)
            .child(svg().path(icon).size(px(16.)).text_color(colour))
            .child(label)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.tab = tab;
                cx.notify();
            }));
        if cfg!(target_os = "macos") {
            return item
                .flex_1()
                .justify_center()
                .py(px(3.))
                .rounded(px(5.))
                .text_size(px(12.))
                .when(chosen, |item| item.bg(look.on).shadow_xs());
        }
        item.relative()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(super::backdrop::CONTROL))
            .when(chosen, |item| item.font_weight(FontWeight::SEMIBOLD))
            .hover(move |style| style.bg(look.hover))
            .when(chosen, |item| {
                item.child(
                    div()
                        .absolute()
                        .bottom(px(1.))
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(div().w(px(16.)).h(px(3.)).rounded(px(1.5)).bg(look.accent)),
                )
            })
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = look(cx);
        let demo = std::env::var_os("PAUTOFILL_DEMO").is_some();
        // A page of its own, with no tabs: signing in, the recovery kit, or the lock.
        let alone = |id: &'static str, page: Div| {
            div()
                .id(id)
                .size_full()
                .bg(look.paper)
                .text_color(look.ink)
                .child(page)
                .overflow_y_scrollbar()
                .into_any_element()
        };
        // With the demo, `PAUTOFILL_TAB=locked`, `sign-in` or `recovery` shows that page for a
        // made-up account, for screenshots; otherwise the demo shows the tabs.
        let state = if demo {
            let asked = std::env::var("PAUTOFILL_TAB").unwrap_or_default();
            let made_up = crate::backend::Snapshot {
                locked: asked == "locked",
                unlock_with: crate::backend::UnlockWith::Password {
                    username: "ana".into(),
                },
                ..Default::default()
            };
            match asked.as_str() {
                "locked" => {
                    // Shows the Touch ID button without asking for Touch ID.
                    self.asked_system = true;
                    return alone("lock-page", self.lock_page(&made_up, true, window, cx));
                }
                "sign-in" => return alone("sign-in-page", self.sign_in_page(&made_up, cx)),
                "recovery" => return alone("recovery-page", self.recovery_page(cx)),
                _ => None,
            }
        } else {
            service(cx).map(|backend| (backend.snapshot(), backend.settings()))
        };
        if let Some((state, settings)) = state {
            let offered = self.welcome == Welcome::Offered;
            // Neither a Papamo account nor a pVault server of one's own: sign in first.
            let signed_out = state.account.is_none() && matches!(state.sms, SmsState::NotConnected);
            if offered && signed_out {
                self.asked_system = false;
                return alone("sign-in-page", self.sign_in_page(&state, cx));
            }
            if state.locked {
                let page = self.lock_page(&state, settings.quick_unlock, window, cx);
                return alone("lock-page", page);
            }
            if offered
                && state.account.is_some()
                && matches!(state.sms, SmsState::Locked)
                && !self.recovery_skipped
            {
                self.asked_system = false;
                return alone("recovery-page", self.recovery_page(cx));
            }
        }
        self.asked_system = false;
        // Clicks and keys here count as use, which keeps pAutofill unlocked.
        let used = |cx: &mut App| {
            if let Some(backend) = service(cx) {
                backend.touch();
            }
        };
        let body = match self.tab {
            Tab::Codes => self.codes_tab(look, cx),
            Tab::Authenticator => self.authenticator_tab(look, cx),
            Tab::Settings => self.settings_tab(look, cx),
        };
        let tabs = [Tab::Codes, Tab::Authenticator, Tab::Settings]
            .map(|tab| self.tab_button(tab, look, cx));
        let warning = if demo {
            None
        } else {
            service(cx).and_then(|backend| backend.phone_warning())
        };
        div()
            .id("settings-page")
            .size_full()
            .flex()
            .flex_col()
            .bg(look.paper)
            .text_color(look.ink)
            .capture_any_mouse_down(move |_, _, cx| used(cx))
            .capture_key_down(move |_, _, cx| used(cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .px(px(12.))
                    .pt(px(8.))
                    .pb(px(4.))
                    .map(|bar| {
                        if cfg!(target_os = "macos") {
                            bar.child(
                                div()
                                    .flex_1()
                                    .flex()
                                    .gap(px(2.))
                                    .p(px(2.))
                                    .rounded(px(7.))
                                    .bg(look.surface)
                                    .children(tabs),
                            )
                        } else {
                            bar.gap(px(2.)).children(tabs)
                        }
                    }),
            )
            .children(warning.map(|warning| phone_warning(warning, look)))
            .child(
                div()
                    .id("page")
                    .flex_1()
                    .min_h_0()
                    .px(px(14.))
                    .pt(px(6.))
                    .pb(px(14.))
                    .child(body)
                    .overflow_y_scrollbar(),
            )
            .into_any_element()
    }
}

fn browser_name(kind: BrowserKind) -> &'static str {
    match kind {
        BrowserKind::Chrome => "Chrome",
        BrowserKind::Firefox => "Firefox",
        BrowserKind::Safari => "Safari",
    }
}

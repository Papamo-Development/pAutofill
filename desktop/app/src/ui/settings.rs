//! The Settings window: what opens when someone launches pAutofill from their apps. It is
//! where they connect a Papamo account, their browser and their authenticator entries.
use crate::backend::{Backend, BrowserKind, EmailState, SmsState};
use crate::platform;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    component::{
        button::{Button, ButtonVariants},
        input::{Input, InputState},
        *,
    },
    *,
};

/// The shortcut as this system's keyboards label it.
pub const SHORTCUT: &str = if cfg!(target_os = "macos") {
    "⌃ ⌥ Space"
} else {
    "Ctrl + Alt + Space"
};
const CHROME_STORE: &str =
    "https://chromewebstore.google.com/detail/psms-autofill/kfenemchnddldcdajamkllejlbekfphe";
const FIREFOX_STORE: &str = "https://addons.mozilla.org/en-US/firefox/addon/pautofill/";

struct Open(Option<AnyWindowHandle>);
impl Global for Open {}

pub struct Settings {
    words: Entity<InputState>,
    secret: Entity<InputState>,
    title: Entity<InputState>,
    server: Entity<InputState>,
    token: Entity<InputState>,
    key: Entity<InputState>,
    /// Whether the form for a self-hosted pSMS is showing.
    own_server: bool,
    /// What the last action in each section came to, shown under it.
    said: std::collections::HashMap<&'static str, String>,
}

fn service(cx: &App) -> Option<Backend> {
    cx.try_global::<crate::Service>()
        .map(|service| service.0.clone())
}

/// Opens Settings, or brings it forward if it is already open.
pub fn show(cx: &mut App) {
    if let Some(handle) = cx.try_global::<Open>().and_then(|open| open.0)
        && handle
            .update(cx, |_, window, _| window.activate_window())
            .is_ok()
    {
        cx.activate(true);
        return;
    }
    // A window in the Dock and the app switcher while Settings is open; back to a quiet
    // background app when it closes.
    cx.set_activation_policy(ActivationPolicy::Regular);
    let size = size(px(520.), px(640.));
    let opened = gpui_kit::open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size, cx))),
            titlebar: Some(TitlebarOptions {
                title: Some("pAutofill".into()),
                ..Default::default()
            }),
            window_min_size: Some(gpui_kit::size(px(440.), px(420.))),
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
            cx.new(|cx| Settings {
                words: cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("Your 12 recovery words")
                }),
                secret: cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("Setup key or otpauth:// link")
                }),
                title: cx.new(|cx| InputState::new(window, cx).placeholder("Name, e.g. Work VPN")),
                server: cx.new(|cx| {
                    InputState::new(window, cx).placeholder("Server, e.g. https://sms.example.com")
                }),
                token: cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("Browser token")
                }),
                key: cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(true)
                        .placeholder("Archive key")
                }),
                own_server: false,
                said: std::collections::HashMap::new(),
            })
        },
    );
    if let Ok((handle, _)) = opened {
        cx.set_global(Open(Some(handle)));
        cx.activate(true);
    }
}

/// Redraws Settings, if it is open, after the backend's state changed.
pub fn refresh(cx: &mut App) {
    if let Some(handle) = cx.try_global::<Open>().and_then(|open| open.0) {
        let _ = handle.update(cx, |_, window, _| window.refresh());
    }
}

/// Called when any window closes: once Settings is gone the app leaves the Dock again.
pub fn closed(cx: &mut App) {
    let open = cx.try_global::<Open>().and_then(|open| open.0);
    if let Some(handle) = open
        && !cx.windows().contains(&handle)
    {
        cx.set_global(Open(None));
        cx.set_activation_policy(ActivationPolicy::Accessory);
    }
}

impl Settings {
    fn section(title: &'static str, cx: &App) -> Div {
        div()
            .v_flex()
            .gap_3()
            .p_4()
            .rounded_lg()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
    }
    /// One entry in a list: what it is on the left, what can be done with it on the right.
    fn item(name: impl Into<SharedString>, detail: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .h_flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .rounded_md()
            .bg(cx.theme().muted)
            .child(
                div()
                    .v_flex()
                    .min_w_0()
                    .child(div().text_sm().child(name.into()))
                    .child(Self::note(detail, cx)),
            )
    }
    /// What the last action in a section came to.
    fn outcome(&self, section: &'static str, cx: &App) -> Option<Div> {
        self.said
            .get(section)
            .map(|said| Self::note(said.clone(), cx))
    }
    fn say(&mut self, section: &'static str, said: impl Into<String>, cx: &mut Context<Self>) {
        self.said.insert(section, said.into());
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
                self.say(
                    "authenticator",
                    "Added. Its codes are in the picker now.",
                    cx,
                );
            }
            Err(why) => self.say("authenticator", why, cx),
        }
    }
    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(backend) = service(cx) else { return };
        let words = self.words.read(cx).value();
        match backend.unlock_with_words(words.trim()) {
            Ok(()) => {
                self.words
                    .update(cx, |field, cx| field.set_value("", window, cx));
                self.say("recovery", "Unlocked.", cx);
            }
            Err(why) => self.say("recovery", why, cx),
        }
    }
    /// Asks for the recovery kit PDF and unlocks with it.
    fn unlock_with_kit(cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Unlock".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = chosen.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |this, cx| {
                let Some(backend) = service(cx) else { return };
                match backend.unlock_with_kit(&path) {
                    Ok(()) => this.say("recovery", "Unlocked.", cx),
                    Err(why) => this.say("recovery", why, cx),
                }
            });
        })
        .detach();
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
    fn note(text: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .text_sm()
            .text_color(cx.theme().muted_foreground)
            .child(text.into())
    }
}

impl Render for Settings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let can_type = platform::can_type();
        let state = service(cx)
            .map(|backend| backend.snapshot())
            .unwrap_or_default();
        let signed_in = state.account.is_some();
        let connected = signed_in || !matches!(state.sms, SmsState::NotConnected);

        let mut account = Self::section("Papamo account", cx);
        if let Some(who) = &state.account {
            let plan = if who.plus { "Plus" } else { "Free" };
            account = account.child(
                Self::item(who.username.clone(), format!("Signed in · {plan}"), cx).child(
                    Button::new("sign-out")
                        .label("Sign out")
                        .on_click(cx.listener(|this, _, _, cx| {
                            if let Some(backend) = service(cx) {
                                backend.sign_out();
                            }
                            this.say("account", "Signed out.", cx);
                        })),
                ),
            );
        } else if state.signing_in {
            account = account
                .child(Self::note(
                    "Finish signing in in your browser. This page updates when you are done.",
                    cx,
                ))
                .child(
                    div()
                        .h_flex()
                        .child(Button::new("cancel").label("Cancel").on_click(|_, _, cx| {
                            if let Some(backend) = service(cx) {
                                backend.cancel_sign_in();
                            }
                        })),
                );
        } else {
            account = account
                .child(Self::note(
                    "Sign in to get the codes texted and emailed to you, and to keep your \
                     authenticator entries in step with your other devices.",
                    cx,
                ))
                .child(
                    div()
                        .h_flex()
                        .gap_2()
                        .child(
                            Button::new("sign-in")
                                .primary()
                                .label("Sign in with Papamo")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let Some(backend) = service(cx) else { return };
                                    match backend.sign_in() {
                                        Ok(()) => {
                                            this.said.remove("account");
                                            cx.notify();
                                        }
                                        Err(why) => this.say("account", why, cx),
                                    }
                                })),
                        )
                        .when(matches!(state.sms, SmsState::NotConnected), |row| {
                            row.child(
                                Button::new("self-hosted")
                                    .label("Use my own server")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.own_server = !this.own_server;
                                        cx.notify();
                                    })),
                            )
                        }),
                );
        }
        if self.own_server && !signed_in {
            account = account
                .child(Self::note(
                    "For a pSMS you host yourself: its address, the browser token and the \
                     archive key, as the extension asks for them.",
                    cx,
                ))
                .child(Input::new(&self.server))
                .child(Input::new(&self.token))
                .child(Input::new(&self.key))
                .child(
                    div().h_flex().child(
                        Button::new("connect-own")
                            .primary()
                            .label("Connect")
                            .on_click(
                                cx.listener(|this, _, window, cx| this.connect_own(window, cx)),
                            ),
                    ),
                );
        }
        // Where codes are coming from, once something is connected.
        if connected {
            let texts = match &state.sms {
                SmsState::NotConnected => "Text messages: not connected".to_owned(),
                SmsState::Locked => {
                    "Text messages: locked. Enter your recovery words below.".to_owned()
                }
                SmsState::Ready { live: true, .. } => "Text messages: on".to_owned(),
                SmsState::Ready { .. } => "Text messages: reconnecting".to_owned(),
            };
            let email = match &state.email {
                EmailState::NotConnected => "Email: not connected".to_owned(),
                EmailState::Connecting => "Email: connecting".to_owned(),
                EmailState::Listening { address } => format!("Email: codes sent to {address}"),
            };
            account = account
                .child(Self::note(texts, cx))
                .child(Self::note(email, cx));
        }
        let problems = [
            &state.errors.sign_in,
            &state.errors.sms,
            &state.errors.email,
            &state.errors.vault,
            &state.errors.storage,
        ];
        for problem in problems.into_iter().flatten() {
            account = account.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(problem.clone()),
            );
        }
        account = account.children(self.outcome("account", cx));

        let mut browser = Self::section("Browser extension", cx);
        for (index, request) in state.requests.iter().enumerate() {
            let (allow, deny) = (request.id.clone(), request.id.clone());
            browser = browser.child(
                Self::item(
                    format!("Allow {} to connect?", browser_name(request.kind)),
                    "Its pAutofill extension asked just now. Allow it only if that was you.",
                    cx,
                )
                .child(
                    div()
                        .h_flex()
                        .gap_2()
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
            browser = browser.child(
                Self::item(browser_name(linked.kind), "Connected", cx).child(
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
        if let Some(problem) = &state.errors.bridge {
            browser = browser.child(
                div()
                    .text_sm()
                    .text_color(cx.theme().danger)
                    .child(problem.clone()),
            );
        }
        browser = browser
            .child(Self::note(
                "With the pAutofill extension installed, open its Settings and choose Connect \
                 desktop app. A request to allow it appears here. Whichever is signed in shares \
                 its sign-in with the other.",
                cx,
            ))
            .child(
                div()
                    .h_flex()
                    .gap_2()
                    .child(
                        Button::new("chrome")
                            .label("Get it for Chrome")
                            .on_click(|_, _, cx| cx.open_url(CHROME_STORE)),
                    )
                    .child(
                        Button::new("firefox")
                            .label("Get it for Firefox")
                            .on_click(|_, _, cx| cx.open_url(FIREFOX_STORE)),
                    ),
            );

        let mut authenticator = Self::section("Authenticator", cx);
        for (index, entry) in state.authenticators.iter().enumerate() {
            let id = entry.id.clone();
            authenticator = authenticator.child(
                Self::item(
                    entry.name.clone(),
                    entry.account.clone().unwrap_or_default(),
                    cx,
                )
                .child(Button::new(("remove", index)).label("Remove").on_click(
                    move |_, _, cx| {
                        if let Some(backend) = service(cx) {
                            backend.remove_entry(&id);
                        }
                    },
                )),
            );
        }
        authenticator = authenticator
            .child(Self::note(
                format!(
                    "Add the setup key or link a site gives you when you turn on two-step \
                     sign-in. Its codes then appear in the picker. {} of {} used.",
                    state.counts.authenticators, state.counts.authenticator_limit
                ),
                cx,
            ))
            .child(Input::new(&self.title))
            .child(Input::new(&self.secret))
            .child(
                div().h_flex().child(
                    Button::new("add-entry")
                        .primary()
                        .label("Add authenticator")
                        .on_click(cx.listener(|this, _, window, cx| this.add_entry(window, cx))),
                ),
            )
            .children(self.outcome("authenticator", cx));

        div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                div()
                    .v_flex()
                    .gap_4()
                    .p_5()
                    .child(
                        div()
                            .h_flex()
                            .gap_3()
                            .items_center()
                            .child(img(super::picker::logo()).size(px(40.)).rounded(px(10.)))
                            .child(
                                div()
                                    .v_flex()
                                    .child(
                                        div()
                                            .text_lg()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child("pAutofill"),
                                    )
                                    .child(Self::note(
                                        format!("Press {SHORTCUT} in any app to fill a code."),
                                        cx,
                                    )),
                            ),
                    )
                    .when(cfg!(target_os = "macos") && !can_type, |page| {
                        page.child(
                            Self::section("Allow pAutofill to type codes", cx)
                                .child(Self::note(
                                    "macOS asks for Accessibility permission before an app may \
                                     type into another app or see which field you are in.",
                                    cx,
                                ))
                                .child(div().h_flex().child(
                                    Button::new("accessibility")
                                        .primary()
                                        .label("Open Accessibility settings")
                                        .on_click(|_, _, _| platform::request_typing_permission()),
                                )),
                        )
                    })
                    .child(account)
                    .child(browser)
                    .child(authenticator)
                    // The recovery words only matter while text messages are locked.
                    .when(matches!(state.sms, SmsState::Locked), |page| {
                        page.child(
                            Self::section("Recovery", cx)
                                .child(Self::note(
                                    "Choose your recovery kit PDF, or enter its 12 recovery words, \
                                     to unlock text message codes on this computer.",
                                    cx,
                                ))
                                .child(div().h_flex().child(
                                    Button::new("kit")
                                        .primary()
                                        .label("Choose recovery kit PDF…")
                                        .on_click(cx.listener(|_, _, _, cx| {
                                            Self::unlock_with_kit(cx);
                                        })),
                                ))
                                .child(Input::new(&self.words))
                                .child(div().h_flex().child(
                                    Button::new("unlock").label("Unlock with words").on_click(
                                        cx.listener(|this, _, window, cx| this.unlock(window, cx)),
                                    ),
                                ))
                                .children(self.outcome("recovery", cx)),
                        )
                    })
                    .children(
                        (!matches!(state.sms, SmsState::Locked))
                            .then(|| self.outcome("recovery", cx))
                            .flatten(),
                    ),
            )
    }
}

fn browser_name(kind: BrowserKind) -> &'static str {
    match kind {
        BrowserKind::Chrome => "Chrome",
        BrowserKind::Firefox => "Firefox",
        BrowserKind::Safari => "Safari",
    }
}

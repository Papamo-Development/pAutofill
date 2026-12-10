//! pAutofill for desktop: stays running in the background, shows a picker of one-time codes on
//! a hotkey, and opens Settings when launched from the system's list of apps.
// A release build for Windows is a windowed program, with no console behind it. Debug builds
// keep the console for `PAUTOFILL_DEBUG`.
#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]
#[allow(dead_code)]
mod backend;
mod import;
// Screen geometry moves between the system's f64 and GPUI's f32, and counts between usize
// and isize, in ranges where the casts lose nothing that matters.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
mod platform;
// GPUI views are written against its prelude, with colours as hex and one long builder chain
// per view.
#[allow(
    clippy::wildcard_imports,
    clippy::unreadable_literal,
    clippy::too_many_lines,
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::cast_possible_wrap
)]
mod ui;
mod update;

use futures_util::StreamExt as _;
use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
#[allow(clippy::wildcard_imports)]
use gpui_kit::*;
use std::{path::PathBuf, time::Duration};

/// The running backend: accounts, code sources, authenticator entries and the browser bridge.
pub struct Service(pub backend::Backend);
impl Global for Service {}

/// The system-wide shortcuts. Tab is held only while an arriving code is on offer, so that
/// Tab fills it; the rest of the time Tab is left to the app in front.
pub struct Shortcuts {
    manager: Option<GlobalHotKeyManager>,
    tab: HotKey,
    /// The picker's shortcut, or `None` when every one pAutofill tries is held by another app.
    picker: Option<HotKey>,
}
impl Global for Shortcuts {}

/// The shortcuts tried for the picker, in order, with their labels on the Mac and elsewhere.
/// Only one app can hold a shortcut, and others ask for the same ones, so there are spares.
const PICKER_SHORTCUTS: [(Modifiers, Code); 3] = [
    (Modifiers::CONTROL.union(Modifiers::ALT), Code::Space),
    // With the Windows key off the Mac: there Control and Shift with a letter belongs to the
    // app in front, a browser's tab search for one.
    (
        if cfg!(target_os = "macos") {
            Modifiers::CONTROL.union(Modifiers::SHIFT)
        } else {
            Modifiers::SUPER.union(Modifiers::SHIFT)
        },
        Code::KeyA,
    ),
    (
        if cfg!(target_os = "macos") {
            Modifiers::CONTROL.union(Modifiers::ALT)
        } else {
            Modifiers::SUPER.union(Modifiers::ALT)
        },
        Code::KeyA,
    ),
];

impl Shortcuts {
    /// The keys of the shortcut that opens the picker, as keyboards label them, if pAutofill
    /// got one.
    pub fn picker(cx: &App) -> Option<Vec<String>> {
        cx.try_global::<Self>()
            .and_then(|shortcuts| shortcuts.picker)
            .map(|hotkey| key_labels(hotkey.mods, hotkey.key))
    }

    /// Makes `mods` with `key` open the picker, and keeps it for next time. Refused when
    /// another app holds it; the old shortcut then stays.
    pub fn set_picker(mods: Modifiers, key: Code, cx: &mut App) -> Result<(), &'static str> {
        let hotkey = HotKey::new(Some(mods), key);
        let shortcuts = cx
            .try_global::<Self>()
            .ok_or("Shortcuts are unavailable here.")?;
        if shortcuts.picker == Some(hotkey) {
            return Ok(());
        }
        if hotkey.id() == shortcuts.tab.id() {
            return Err("pAutofill already uses that key.");
        }
        let manager = shortcuts
            .manager
            .as_ref()
            .ok_or("Shortcuts are unavailable here.")?;
        manager
            .register(hotkey)
            .map_err(|_| "Another app uses that shortcut. Try another.")?;
        if let Some(old) = shortcuts.picker {
            let _ = manager.unregister(old);
        }
        cx.global_mut::<Self>().picker = Some(hotkey);
        if let Some(service) = cx.try_global::<Service>() {
            service.0.set_hotkey(&hotkey.into_string());
        }
        Ok(())
    }
    /// Takes Tab for pAutofill, or gives it back.
    pub fn hold_tab(hold: bool, cx: &App) {
        let Some(shortcuts) = cx.try_global::<Self>() else {
            return;
        };
        if let Some(manager) = &shortcuts.manager {
            // Failing either way is harmless: the offer can still be clicked.
            let _ = if hold {
                manager.register(shortcuts.tab)
            } else {
                manager.unregister(shortcuts.tab)
            };
        }
    }
}

/// The keys of a shortcut as keyboards label them: the Mac's symbols there, words elsewhere.
pub fn key_labels(mods: Modifiers, key: Code) -> Vec<String> {
    let mac = cfg!(target_os = "macos");
    let mut labels: Vec<String> = [
        (Modifiers::CONTROL, "⌃", "Ctrl"),
        (Modifiers::ALT, "⌥", "Alt"),
        (Modifiers::SHIFT, "⇧", "Shift"),
        (Modifiers::SUPER, "⌘", "Win"),
    ]
    .into_iter()
    .filter(|(modifier, _, _)| mods.contains(*modifier))
    .map(|(_, symbol, word)| (if mac { symbol } else { word }).to_owned())
    .collect();
    let name = format!("{key:?}");
    let name = name
        .strip_prefix("Key")
        .or_else(|| name.strip_prefix("Digit"))
        .or_else(|| name.strip_prefix("Arrow"))
        .unwrap_or(&name);
    labels.push(
        match name {
            "Minus" => "-",
            "Equal" => "=",
            "BracketLeft" => "[",
            "BracketRight" => "]",
            "Semicolon" => ";",
            "Quote" => "'",
            "Comma" => ",",
            "Period" => ".",
            "Slash" => "/",
            "Backslash" => "\\",
            "Backquote" => "`",
            other => other,
        }
        .to_owned(),
    );
    labels
}

/// Where pAutofill keeps its plain files; secrets go to the system keychain.
fn data_dir() -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    let base = match (std::env::var_os("XDG_DATA_HOME"), home) {
        (Some(data), _) if cfg!(target_os = "linux") => PathBuf::from(data),
        (_, Some(home)) if cfg!(target_os = "macos") => {
            PathBuf::from(home).join("Library/Application Support")
        }
        (_, Some(home)) if cfg!(target_os = "windows") => {
            std::env::var_os("APPDATA").map_or_else(|| PathBuf::from(home), PathBuf::from)
        }
        (_, Some(home)) => PathBuf::from(home).join(".local/share"),
        (_, None) => std::env::temp_dir(),
    };
    // The demo has its own folder as well as its own keychain items: see `store`.
    base.join(if std::env::var_os("PAUTOFILL_DEMO").is_some() {
        "pAutofill Demo"
    } else {
        "pAutofill"
    })
}

/// What a launch asks the running app to do.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// Open Settings: a plain launch, as from the Dock, Launchpad or the Start menu.
    Settings,
    /// Open the picker: `pautofill pick`, for a shortcut set in the desktop's own settings.
    Pick,
    /// Show a sample of the offer that appears when a code arrives: `pautofill offer`, for
    /// trying it before any account is connected.
    Offer,
    /// Start quietly: `pautofill --background`, used when opening at login.
    Nothing,
}

impl Ask {
    fn from_args() -> Self {
        match std::env::args().nth(1).as_deref() {
            Some("--background") => Self::Nothing,
            Some(word) => Self::from_word(word),
            None => Self::Settings,
        }
    }
    fn from_word(word: &str) -> Self {
        match word {
            "pick" => Self::Pick,
            "offer" => Self::Offer,
            // A second `--background` launch, such as an update opening the new version
            // while the old one is still closing, leaves an empty request: nothing to show.
            "" => Self::Nothing,
            _ => Self::Settings,
        }
    }
    /// Opening at login starts quietly in the menu bar. On the Mac the system opens login
    /// items with no arguments, so only the launch itself tells; this must run while the
    /// app is finishing its launch.
    fn at_launch(self) -> Self {
        #[cfg(target_os = "macos")]
        if self == Self::Settings && platform::launched_at_login() {
            return Self::Nothing;
        }
        self
    }
    fn word(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Pick => "pick",
            Self::Offer => "offer",
            Self::Nothing => "",
        }
    }
    fn act(self, cx: &mut App) {
        match self {
            Self::Settings => ui::settings::show(cx),
            Self::Pick => ui::picker::toggle(cx),
            Self::Offer => ui::mini::show(
                ui::mini::Offer {
                    source: "Northwind Bank".into(),
                    kind: "Text message",
                    code: "234200".into(),
                },
                cx,
            ),
            Self::Nothing => {}
        }
    }
}

/// Where a second launch leaves its request for the one already running.
fn request_file() -> PathBuf {
    std::env::temp_dir().join("pautofill.request")
}

/// Open at login is on unless turned off. It is given to the system once; after that the
/// system's own list counts, so turning it off there sticks. Builds from source leave the
/// login items alone.
fn apply_login_once(service: &backend::Backend, settings: &backend::Settings) {
    if !settings.login_applied
        && !cfg!(debug_assertions)
        && platform::set_open_at_login(settings.open_at_login).is_ok()
    {
        service.set_login_applied();
    }
}

/// pAutofill's icon in the menu bar, or the notification area on Windows, which keeps
/// background apps there. It can be hidden from Settings.
fn install_tray(show: bool, cx: &mut App) {
    let Some(mut choices) = platform::tray::install(show) else {
        return;
    };
    cx.spawn(async move |cx| {
        while let Some(chosen) = choices.next().await {
            cx.update(|cx| match chosen {
                platform::Chosen::Settings => ui::settings::show_settings(cx),
                platform::Chosen::Open => ui::settings::show(cx),
                platform::Chosen::CheckUpdates => {
                    ui::settings::show_settings(cx);
                    update::check_now(cx);
                }
                platform::Chosen::Quit => cx.quit(),
            });
        }
    })
    .detach();
}

/// Tells the icon's menu whether to offer Settings or Sign in.
fn tray_account(cx: &App) {
    if let Some(service) = cx.try_global::<Service>() {
        platform::tray::signed_in(service.0.snapshot().account.is_some());
    }
}

fn main() {
    let ask = Ask::from_args();
    // One pAutofill at a time: a second launch passes its request to the running one and quits.
    let lock = std::env::temp_dir().join("pautofill.lock");
    let Ok(instance) = std::fs::File::create(lock) else {
        return;
    };
    if instance.try_lock().is_err() {
        let _ = std::fs::write(request_file(), ask.word());
        return;
    }
    let _ = std::fs::remove_file(request_file());
    gpui_kit::application()
        .with_assets(gpui_kit::assets::AllAssets)
        // pAutofill keeps running with no window open; off the Mac the toolkit would quit
        // when the last one closes.
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx| {
            gpui_kit::init(cx);
            // No Dock icon while there is no window; Settings brings one while it is open.
            cx.set_activation_policy(ActivationPolicy::Accessory);
            let ask = ask.at_launch();
            // An update downloaded earlier and not yet installed goes in now; the installer
            // opens the new version, asked for Settings if this launch was.
            if update::install_waiting(ask == Ask::Settings) {
                cx.quit();
                return;
            }
            cx.on_window_closed(|cx, _| ui::settings::closed(cx))
                .detach();

            let service = backend::Backend::start(data_dir());
            let mut events = service.subscribe();
            let settings = service.settings();
            apply_login_once(&service, &settings);
            cx.set_global(Service(service));
            update::start(cx);
            // A code that has just arrived is offered beside the focused field; anything else
            // only needs Settings to show the new state.
            cx.spawn(async move |cx| {
                while let Some(event) = events.next().await {
                    cx.update(|cx| {
                        if let backend::Event::Code { source } = event {
                            ui::mini::arrived(source, cx);
                        }
                        ui::settings::refresh(cx);
                        tray_account(cx);
                    });
                }
            })
            .detach();

            let manager = GlobalHotKeyManager::new().ok();
            // The shortcut chosen in Settings, else the first one no other app holds. With
            // none, Settings still opens and says so.
            let chosen = (settings.hotkey != backend::DEFAULT_HOTKEY)
                .then(|| settings.hotkey.parse::<HotKey>().ok())
                .flatten();
            let picker = manager.as_ref().and_then(|manager| {
                chosen
                    .into_iter()
                    .chain(
                        PICKER_SHORTCUTS
                            .into_iter()
                            .map(|(keys, key)| HotKey::new(Some(keys), key)),
                    )
                    .find(|hotkey| manager.register(*hotkey).is_ok())
            });
            let tab = HotKey::new(None, Code::Tab);
            cx.set_global(Shortcuts {
                manager,
                tab,
                picker,
            });
            let (sender, mut presses) = futures_channel::mpsc::unbounded();
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                if event.state == HotKeyState::Pressed {
                    let _ = sender.unbounded_send(event.id);
                }
            }));
            cx.spawn(async move |cx| {
                let _keep = instance;
                while let Some(id) = presses.next().await {
                    cx.update(|cx| {
                        if id == tab.id() {
                            ui::mini::take(cx);
                        } else {
                            ui::picker::toggle(cx);
                        }
                    });
                }
            })
            .detach();
            install_tray(settings.menu_bar, cx);
            tray_account(cx);
            // Requests from later launches.
            cx.spawn(async move |cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(250))
                        .await;
                    let Ok(word) = std::fs::read_to_string(request_file()) else {
                        continue;
                    };
                    // Windows refuses to remove a file something still has open, a virus
                    // scanner for one. The request is acted on once it can be taken away, so
                    // it is never acted on twice.
                    if std::fs::remove_file(request_file()).is_err() {
                        continue;
                    }
                    cx.update(|cx| Ask::from_word(&word).act(cx));
                }
            })
            .detach();
            ask.act(cx);
        });
}

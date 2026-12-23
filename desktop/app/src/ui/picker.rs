use crate::platform;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::rc::Rc;

/// What the key that confirms a choice is called on this system's keyboards.
const ENTER_KEY: &str = if cfg!(target_os = "macos") {
    "return"
} else {
    "Enter"
};

/// Windows draws its flyouts differently from the Mac's popovers: no arrow, tighter corners,
/// rows that are plain until chosen, and the bar as part of the panel.
const WINDOWS: bool = cfg!(target_os = "windows");

/// The picker's window while it is showing, and the small windows that hold its arrow and
/// its bar.
struct Open(Option<(AnyWindowHandle, [Option<AnyWindowHandle>; 2])>);
impl Global for Open {}

pub struct Picker {
    focus: FocusHandle,
    /// The row the arrow keys are on, as an index into the filtered rows; Enter fills it.
    selected: usize,
    /// What has been typed to narrow the list.
    query: String,
    scroll: ScrollHandle,
    /// The codes on offer, read from the backend when the picker opens and again whenever
    /// one of them runs out.
    items: Vec<Rc<Item>>,
    /// When to read them again, in milliseconds since the Unix epoch.
    reload_at: i64,
    /// The app the picker was opened over: authenticator use is remembered under it.
    context: String,
    /// The window that had the keyboard when the picker opened, which a code is typed into.
    front: Rc<platform::Front>,
    /// The arrow, where the picker draws it itself instead of in a window of its own.
    arrow: Option<Arrow>,
    /// Set while the phone has stopped sending texts to pSMS: shown over the list, since the
    /// text message code being waited for will not come.
    warning: Option<SharedString>,
}

/// The groups the picker lists, in order. A group with nothing in it is left out, along with
/// its button in the bar at the bottom.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Section {
    Recent,
    Sms,
    Email,
    Totp,
}

impl Section {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Recent => "Recent",
            Self::Sms => "Text messages",
            Self::Email => "Email",
            Self::Totp => "Authenticator",
        }
    }
    pub(super) fn icon(self) -> &'static str {
        match self {
            Self::Recent => "icons/clock.svg",
            Self::Sms => "icons/message-square.svg",
            Self::Email => "icons/mail.svg",
            Self::Totp => "icons/shield-check.svg",
        }
    }
}

pub(super) struct Item {
    /// What kind of code it is: `Sms`, `Email` or `Totp`.
    pub(super) section: Section,
    pub(super) id: String,
    pub(super) name: SharedString,
    pub(super) detail: SharedString,
    pub(super) code: SharedString,
    /// When the code arrived or the entry was last used in this app, in milliseconds since
    /// the Unix epoch; `None` for an authenticator entry not used here yet.
    pub(super) at_ms: Option<i64>,
    pub(super) expires_ms: i64,
    /// An authenticator's period in seconds.
    pub(super) period: Option<u32>,
}

pub(super) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        })
}

/// The phone warning's title, while there is one to show.
fn phone_warning(cx: &App) -> Option<SharedString> {
    if std::env::var_os("PAUTOFILL_DEMO").is_some() {
        return None;
    }
    let warning = cx.try_global::<crate::Service>()?.0.phone_warning()?;
    Some(warning.title.into())
}

/// Reads the codes for an app from the backend, and when they next need reading.
pub(super) fn load(context: &str, cx: &App) -> (Vec<Rc<Item>>, i64) {
    let now = now_ms();
    if std::env::var_os("PAUTOFILL_DEMO").is_some() {
        let mut items = demo(now);
        // Accounts added while trying the demo, such as one from Scan screen, join its rows.
        if let Some(service) = cx.try_global::<crate::Service>() {
            for row in service.0.codes(context, now).totp {
                if !items.iter().any(|item| *item.name == *row.name) {
                    items.push(Rc::new(Item {
                        section: Section::Totp,
                        id: row.id,
                        name: row.name.into(),
                        detail: row.detail.into(),
                        code: row.code.into(),
                        at_ms: None,
                        expires_ms: row.expires_ms,
                        period: row.period,
                    }));
                }
            }
            let first = items
                .iter()
                .position(|item| item.at_ms.is_none())
                .unwrap_or(0);
            items[first..].sort_by_key(|item| item.name.to_lowercase());
        }
        return (items, now + 1000);
    }
    let Some(service) = cx.try_global::<crate::Service>() else {
        return (Vec::new(), i64::MAX);
    };
    let codes = service.0.codes(context, now);
    let rows = [
        (Section::Totp, codes.recent),
        (Section::Sms, codes.sms),
        (Section::Email, codes.email),
        (Section::Totp, codes.totp),
    ];
    let items: Vec<Rc<Item>> = rows
        .into_iter()
        .flat_map(|(section, rows)| {
            rows.into_iter().map(move |row| {
                Rc::new(Item {
                    section,
                    id: row.id,
                    name: row.name.into(),
                    detail: row.detail.into(),
                    code: row.code.into(),
                    at_ms: row.at_ms,
                    expires_ms: row.expires_ms,
                    period: row.period,
                })
            })
        })
        .collect();
    let next = items.iter().map(|item| item.expires_ms).min();
    (items, next.unwrap_or(i64::MAX).max(now + 250))
}

/// Made-up rows for screenshots and for trying the picker with nothing connected, shown when
/// `PAUTOFILL_DEMO` is set. None of them is a real code.
fn demo(now: i64) -> Vec<Rc<Item>> {
    let minute = 60_000;
    let turn = (now / 30_000 + 1) * 30_000;
    let row = |section, name: &str, detail: &str, code: &str, ago: Option<i64>| {
        let totp = section == Section::Totp;
        Rc::new(Item {
            section,
            id: name.to_owned(),
            name: name.to_owned().into(),
            detail: detail.to_owned().into(),
            code: code.to_owned().into(),
            at_ms: ago.map(|minutes| now - minutes * minute),
            expires_ms: if totp { turn } else { now + 5 * minute },
            period: totp.then_some(30),
        })
    };
    vec![
        row(
            Section::Email,
            "Stripe",
            "ana@example.com",
            "771204",
            Some(1),
        ),
        row(Section::Sms, "GCash", "", "481516", Some(2)),
        row(Section::Totp, "OpenVPN", "work", "123456", Some(5)),
        row(Section::Totp, "GitHub", "octocat", "654321", Some(60)),
        row(Section::Totp, "AWS", "root", "445566", None),
        row(
            Section::Totp,
            "admin.northwind-engineering.example",
            "accounts@remote.northwind-engineering.example",
            "335577",
            None,
        ),
        row(
            Section::Totp,
            "Cloudflare",
            "me@example.com",
            "778899",
            None,
        ),
        row(Section::Totp, "Discord", "me", "246810", None),
        row(Section::Totp, "Google", "me@example.com", "908172", None),
        row(Section::Totp, "Slack", "work", "121314", None),
    ]
}

/// A six-digit code as two groups of three; others as they are.
pub(super) fn spaced(code: &str) -> String {
    if code.len() == 6 && code.is_ascii() {
        format!("{} {}", &code[..3], &code[3..])
    } else {
        code.to_owned()
    }
}

impl Item {
    /// The heading it is listed under: texts, emails and entries used in this app before
    /// are one list; the other authenticator entries follow.
    pub(super) fn group(&self) -> Section {
        match self.section {
            Section::Totp if self.at_ms.is_none() => Section::Totp,
            _ => Section::Recent,
        }
    }
    /// Seconds since the code arrived or the entry was last used: what "Recent" orders by.
    fn age(&self) -> i64 {
        self.at_ms
            .map_or(i64::MAX, |at| (now_ms() - at).max(0) / 1000)
    }
    /// Seconds until the code changes or stops working.
    pub(super) fn left(&self) -> f32 {
        (self.expires_ms - now_ms()).max(0) as f32 / 1000.
    }
    /// The small text beside the name. Codes say when they arrived and recently used entries
    /// when they were last used, in the same words, since the list orders one against the
    /// other.
    pub(super) fn when(&self) -> String {
        let ago = match self.age() / 60 {
            0 => "just now".to_owned(),
            minutes @ 1..60 => format!("{minutes} min ago"),
            minutes => format!("{} hr ago", minutes / 60),
        };
        match self.section {
            Section::Sms => format!("Text · {ago}"),
            Section::Email => format!("{} · {ago}", self.detail),
            Section::Totp if self.at_ms.is_some() && self.detail.is_empty() => {
                format!("used {ago}")
            }
            Section::Totp if self.at_ms.is_some() => format!("{} · used {ago}", self.detail),
            Section::Recent | Section::Totp => self.detail.to_string(),
        }
    }
}

const ROW: f32 = 48.;
/// The height of the bar that floats over the bottom of the list.
const BAR: f32 = 42.;
const HEIGHT: f32 = 354.;
/// How much of the list's bottom the bar covers: all of the bar where it floats over the
/// list, none where it sits under it.
const COVERED: f32 = if WINDOWS { 0. } else { BAR };

/// The picker's colours, as `0xRRGGBBAA` except the ink.
#[derive(Clone, Copy)]
pub struct Colours {
    /// Text, as `0xRRGGBB`.
    pub ink: u32,
    pub muted: u32,
    /// Laid over the material so text stays readable over any background.
    pub tint: u32,
    /// Controls at rest: the search field, the close button, a key's cap.
    pub row: u32,
    /// A row of the list that is not the chosen one.
    rest: u32,
    pub chosen: u32,
    /// The outline of the chosen row, and the scrollbar's thumb.
    ring: u32,
    /// The bar under the list.
    veil: u32,
    /// The line round the panel where pAutofill draws it itself; nothing on the Mac, where
    /// the system outlines the glass.
    edge: u32,
}

pub fn colours(window: &Window) -> Colours {
    let dark = matches!(
        window.appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    );
    if WINDOWS {
        // Windows 11's own flyout colours, painted plain: the panel and its arrow are one
        // shape, which the system's materials cannot be cut to.
        return if dark {
            Colours {
                ink: 0xffffff,
                muted: 0xffffffc8,
                tint: 0x2c2c2cff,
                row: 0xffffff0f,
                rest: 0,
                chosen: 0xffffff17,
                ring: 0xffffff8b,
                veil: 0x00000026,
                edge: 0x484848ff,
            }
        } else {
            Colours {
                ink: 0x1b1b1b,
                muted: 0x0000009e,
                tint: 0xf9f9f9ff,
                row: 0x0000000a,
                rest: 0,
                chosen: 0x0000000f,
                ring: 0x00000072,
                veil: 0x00000008,
                edge: 0xd4d4d4ff,
            }
        };
    }
    // Glass takes its brightness from what is behind it, so a tint in the system's own
    // light or dark keeps the text readable over any background.
    if dark {
        Colours {
            ink: 0xffffff,
            muted: 0xffffffb3,
            tint: 0x0000002e,
            row: 0xffffff14,
            rest: 0xffffff0d,
            chosen: 0xffffff33,
            ring: 0xffffff59,
            veil: 0x00000040,
            edge: 0,
        }
    } else {
        Colours {
            ink: 0x16181d,
            muted: 0x16181db3,
            tint: 0xffffff40,
            row: 0xffffff59,
            rest: 0xffffff40,
            chosen: 0xffffffe6,
            ring: 0x16181d40,
            veil: 0xffffff40,
            edge: 0,
        }
    }
}

/// The colour Windows marks the chosen row with: the accent from its Settings, lightened in
/// dark mode as the system's own lists do.
pub fn accent(window: &Window) -> u32 {
    #[cfg(target_os = "windows")]
    {
        let accent = platform::accent();
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        if !dark {
            return accent;
        }
        let lighter = |shift: u32| {
            let channel = (accent >> shift) & 0xff;
            (channel + (255 - channel) * 45 / 100) << shift
        };
        lighter(16) | lighter(8) | lighter(0)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window;
        0
    }
}

/// One child of the scrolling list: a group's heading or one of its rows.
#[derive(Clone)]
enum Line {
    Heading(Section),
    /// Position among the selectable rows, and the item it shows.
    Row(usize, Rc<Item>),
}

impl Picker {
    fn matches(&self) -> Vec<Rc<Item>> {
        let query = self.query.to_lowercase();
        let mut found: Vec<Rc<Item>> = self
            .items
            .iter()
            .filter(|item| {
                item.name.to_lowercase().contains(&query)
                    || item.detail.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();
        // Everything recent is one list, newest first: a code by when it arrived, an entry by
        // when it was last used here. The authenticator's own order is kept.
        found.sort_by_key(|item| match item.group() {
            Section::Totp => (1, 0),
            _ => (0, item.age()),
        });
        found
    }
    /// The list as drawn: each group that has rows, headed by its title.
    fn lines(&self) -> Vec<Line> {
        let mut lines = Vec::new();
        for (position, item) in self.matches().into_iter().enumerate() {
            let new_group =
                !matches!(lines.last(), Some(Line::Row(_, last)) if last.group() == item.group());
            if new_group {
                lines.push(Line::Heading(item.group()));
            }
            lines.push(Line::Row(position, item));
        }
        lines
    }
    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.matches().len();
        if count > 0 {
            self.selected = (self.selected as isize + by).rem_euclid(count as isize) as usize;
            self.reveal_selected();
        }
        cx.notify();
    }
    fn reveal_selected(&self) {
        let lines = self.lines();
        let at = lines
            .iter()
            .position(|l| matches!(l, Line::Row(p, _) if *p == self.selected));
        let (Some(at), view) = (at.filter(|at| *at != 1), self.scroll.bounds()) else {
            // Keep the first group's heading in view with its first row.
            self.scroll.scroll_to_item(0);
            return;
        };
        let Some(item) = self.scroll.bounds_for_item(at) else {
            self.scroll.scroll_to_item(at);
            return;
        };
        // The bar covers the bottom of the list, so a row has to clear it to count as showing.
        let floor = view.bottom() - px(COVERED);
        let mut offset = self.scroll.offset();
        if item.bottom() > floor {
            offset.y -= item.bottom() - floor;
        } else if item.top() < view.top() {
            offset.y += view.top() - item.top();
        }
        self.scroll.set_offset(offset);
    }
    /// Scrolls a group to the top and puts the selection on its first row.
    fn jump(&mut self, section: Section, cx: &mut Context<Self>) {
        let lines = self.lines();
        let heading = lines
            .iter()
            .position(|l| matches!(l, Line::Heading(s) if *s == section));
        if let Some(heading) = heading {
            self.scroll.scroll_to_top_of_item(heading);
            if let Some(Line::Row(position, _)) = lines.get(heading + 1) {
                self.selected = *position;
            }
        }
        cx.notify();
    }
    /// The groups to offer in the bar, and the one showing. With a single group there is
    /// nothing to switch between, so none are offered.
    fn groups(&self) -> (Vec<Section>, Option<Section>) {
        let lines = self.lines();
        let sections: Vec<Section> = lines
            .iter()
            .filter_map(|line| match line {
                Line::Heading(section) => Some(*section),
                Line::Row(..) => None,
            })
            .collect();
        let sections = if sections.len() > 1 {
            sections
        } else {
            Vec::new()
        };
        (sections, self.current(&lines))
    }
    /// The group at the top of what is showing, which the bar marks as current.
    fn current(&self, lines: &[Line]) -> Option<Section> {
        // At the very bottom the last group is current even if it cannot reach the top.
        let at_bottom = self.scroll.max_offset().y > px(0.)
            && self.scroll.max_offset().y + self.scroll.offset().y < px(1.);
        let top = if at_bottom {
            lines.len().saturating_sub(1)
        } else {
            self.scroll.top_item()
        };
        lines
            .iter()
            .take(top + 1)
            .rev()
            .chain(lines.first())
            .map(|line| match line {
                Line::Heading(section) => *section,
                Line::Row(_, item) => item.group(),
            })
            .next()
    }
}

/// Closes the picker and types the code into the app that had focus.
fn fill(
    item: &Item,
    context: &str,
    front: &Rc<platform::Front>,
    window: &mut Window,
    cx: &mut App,
) {
    // An entry just used is the likeliest one wanted next time, so it leads "Recent".
    if item.section == Section::Totp
        && let Some(service) = cx.try_global::<crate::Service>()
    {
        service.0.record_use(context, &item.id);
    }
    let code = item.code.to_string();
    #[cfg(target_os = "windows")]
    front.activate();
    close(window, cx);
    #[cfg(target_os = "macos")]
    let front = Rc::clone(front);
    #[cfg(target_os = "macos")]
    cx.spawn(async move |cx| {
        let Some(pid) = front.activate() else { return };
        for _ in 0..40 {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(25))
                .await;
            if front.restore_field(pid) {
                std::thread::spawn(move || platform::type_into(pid, &code));
                break;
            }
        }
    })
    .detach();
    #[cfg(target_os = "windows")]
    front.type_when_focused(code);
}

/// The pAutofill mark, the same image the extension uses.
pub fn logo() -> std::sync::Arc<Image> {
    static LOGO: std::sync::OnceLock<std::sync::Arc<Image>> = std::sync::OnceLock::new();
    LOGO.get_or_init(|| {
        std::sync::Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../../assets/icon.png").to_vec(),
        ))
    })
    .clone()
}

/// The shortcut while locked: Touch ID or Windows Hello, where they unlock, then the picker
/// over the app in front. Only the Papamo password left, the shortcut opens the lock screen.
fn unlock_then_open(target: Target, cx: &mut App) {
    use std::sync::atomic::{AtomicBool, Ordering};
    // One question at a time, however often the shortcut is pressed.
    static ASKING: AtomicBool = AtomicBool::new(false);
    let Some(service) = cx.try_global::<crate::Service>().map(|s| s.0.clone()) else {
        return;
    };
    let system = matches!(
        service.snapshot().unlock_with,
        crate::backend::UnlockWith::System
    );
    let quick = service.settings().quick_unlock && platform::quick_unlock().is_some();
    let can_ask = (system && platform::can_confirm_owner()) || quick;
    if !can_ask {
        super::settings::show(cx);
        return;
    }
    if ASKING.swap(true, Ordering::SeqCst) {
        return;
    }
    let reason = if cfg!(target_os = "macos") {
        "show your codes"
    } else {
        "Unlock pAutofill"
    };
    // With a Papamo account only Touch ID is asked; the password belongs on the lock screen.
    let answer = platform::confirm_owner(reason, !system);
    cx.spawn(async move |cx| {
        let confirmed = answer.await.unwrap_or(false);
        ASKING.store(false, Ordering::SeqCst);
        if confirmed {
            service.unlock_by_system();
            cx.update(|cx| open(target, cx));
        }
    })
    .detach();
}

pub fn toggle(cx: &mut App) {
    if cx.try_global::<Open>().is_some_and(|open| open.0.is_some()) {
        dismiss(cx);
        return;
    }
    #[cfg(target_os = "windows")]
    let front = Rc::new(platform::front());
    let context = platform::frontmost_app().unwrap_or_default();
    let anchor = platform::focused_field().or_else(platform::pointer);
    #[cfg(target_os = "macos")]
    let front = Rc::new(platform::front());
    let target = Target {
        context,
        anchor,
        front,
    };
    if cx
        .try_global::<crate::Service>()
        .is_some_and(|s| s.0.locked())
        && std::env::var_os("PAUTOFILL_DEMO").is_none()
    {
        unlock_then_open(target, cx);
        return;
    }
    open(target, cx);
}

/// Captured by the shortcut before an authentication prompt can take the keyboard.
struct Target {
    context: String,
    anchor: Option<platform::ScreenRect>,
    front: Rc<platform::Front>,
}

fn open(target: Target, cx: &mut App) {
    if let Some(service) = cx.try_global::<crate::Service>() {
        if service.0.locked() && std::env::var_os("PAUTOFILL_DEMO").is_none() {
            return;
        }
        service.0.touch();
    }
    let Target {
        context,
        anchor,
        front,
    } = target;
    let size = size(px(340.), px(HEIGHT));
    let (bounds, arrow, display) = place(size, anchor, cx);
    // On Windows the window reaches past the panel on every side, leaving room for the
    // arrow and the shadow, which pAutofill draws there itself.
    let frame = if WINDOWS {
        Bounds::new(
            point(bounds.left() - px(SHADE), bounds.top() - px(SHADE)),
            gpui_kit::size(
                bounds.size.width + px(2. * SHADE),
                bounds.size.height + px(2. * SHADE),
            ),
        )
    } else {
        bounds
    };
    if std::env::var_os("PAUTOFILL_DEBUG").is_some() {
        eprintln!(
            "bounds {} {} {} {}",
            f32::from(bounds.origin.x),
            f32::from(bounds.origin.y),
            f32::from(bounds.size.width),
            f32::from(bounds.size.height)
        );
    }
    // The arrow is a window of its own, opened first so the picker ends up with the keyboard, so the picker's window is exactly the glass panel and
    // the system outlines and shades only that.
    // On Windows the arrow is drawn in the picker's own window, joined to the panel.
    let spot = arrow.filter(|_| !WINDOWS).map(|arrow| {
        // Glass bends what is behind it at its own edges, so the arrow's window is larger than
        // the arrow, with clear room round it. It sits above the panel, out of the panel's
        // shadow, and only the triangle shows.
        let height = px(MARGIN + ARROW + LAP);
        let width = px(2. * (ARROW + MARGIN));
        let x = bounds.left() + px(arrow.x) - width / 2.;
        let y = if arrow.top {
            bounds.top() - px(ARROW + MARGIN)
        } else {
            bounds.bottom() - px(LAP)
        };
        Bounds::new(point(x, y), gpui_kit::size(width, height))
    });
    let pointer: Option<AnyWindowHandle> = arrow.zip(spot).and_then(|(arrow, spot)| {
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(spot)),
                titlebar: None,
                kind: WindowKind::PopUp,
                focus: false,
                is_movable: false,
                is_resizable: false,
                window_background: WindowBackgroundAppearance::Transparent,
                display_id: display,
                ..Default::default()
            },
            |window, cx| {
                #[cfg(target_os = "macos")]
                super::backdrop::arrow(window, arrow.top, MARGIN.into(), (LAP - JOIN).into());
                // Elsewhere the panel draws its own arrow and this window is never opened.
                #[cfg(not(target_os = "macos"))]
                let _ = window;
                cx.new(|_| Pointer { top: arrow.top })
            },
        )
        .ok()
        .map(Into::into)
    });
    // The bar is a window of its own over the bottom of the picker, because only the system
    // can frost what is behind a window: the rows blur as they pass under it.
    let strip = Bounds::new(
        point(bounds.left(), bounds.bottom() - px(BAR)),
        gpui_kit::size(bounds.size.width, px(BAR)),
    );
    let bar = (!WINDOWS)
        .then(|| {
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(strip)),
                    titlebar: None,
                    kind: WindowKind::PopUp,
                    focus: false,
                    is_movable: false,
                    is_resizable: false,
                    window_background: WindowBackgroundAppearance::Transparent,
                    ..Default::default()
                },
                |window, cx| {
                    super::backdrop::frost(window, 18.);
                    cx.new(|cx| {
                        cx.observe_window_activation(window, |_, window, cx| {
                            if !window.is_window_active() {
                                settle(cx);
                            }
                        })
                        .detach();
                        Bar { picker: None }
                    })
                },
            )
            .ok()
        })
        .flatten();
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(frame)),
            titlebar: None,
            kind: WindowKind::PopUp,
            // A screenshot run must not take the keyboard from whoever is typing.
            focus: std::env::var_os("PAUTOFILL_NO_FOCUS").is_none(),
            is_movable: false,
            is_resizable: false,
            window_background: WindowBackgroundAppearance::Transparent,
            display_id: display,
            ..Default::default()
        },
        |window, cx| {
            if WINDOWS {
                super::backdrop::bare(window);
            } else {
                super::backdrop::install(window, 18.);
            }
            let view = cx.new(|cx| {
                // A click anywhere else, or switching apps, puts the picker away.
                if std::env::var_os("PAUTOFILL_NO_FOCUS").is_none() {
                    cx.observe_window_activation(window, |_, window, cx| {
                        if !window.is_window_active() {
                            settle(cx);
                        }
                    })
                    .detach();
                }
                let (items, reload_at) = load(&context, cx);
                Picker {
                    focus: cx.focus_handle(),
                    selected: 0,
                    query: String::new(),
                    scroll: ScrollHandle::new(),
                    items,
                    reload_at,
                    context,
                    front,
                    arrow: arrow.filter(|_| WINDOWS),
                    warning: phone_warning(cx),
                }
            });
            let focus = view.read(cx).focus.clone();
            window.focus(&focus, cx);
            view
        },
    );
    let Ok(handle) = opened else {
        if let Some(pointer) = pointer {
            let _ = pointer.update(cx, |_, window, _| window.remove_window());
        }
        if let Some(bar) = bar {
            let _ = bar.update(cx, |_, window, _| window.remove_window());
        }
        return;
    };
    // Windows leaves a new window behind the one in front unless it is asked forward.
    if WINDOWS && std::env::var_os("PAUTOFILL_NO_FOCUS").is_none() {
        let _ = handle.update(cx, |_, window, _| super::backdrop::take_keyboard(window));
    }
    if let Some(bar) = bar {
        let picker = handle.update(cx, |_, _, cx| cx.entity()).ok();
        let native = bar.update(cx, |bar, window, cx| {
            bar.picker = picker;
            cx.notify();
            super::backdrop::native_window(window)
        });
        // Tied to the picker so it always sits just above it.
        if let Ok(Some(native)) = native {
            let _ = handle.update(cx, |_, window, _| super::backdrop::adopt(window, native));
        }
    }
    // The arrow sits just above the picker, out of the panel's shadow.
    if let Some(pointer) = pointer {
        let native = pointer.update(cx, |_, window, _| super::backdrop::native_window(window));
        if let Ok(Some(native)) = native {
            let _ = handle.update(cx, |_, window, _| super::backdrop::adopt(window, native));
        }
    }
    cx.set_global(Open(Some((handle.into(), [pointer, bar.map(Into::into)]))));
}

/// Called when the picker or its bar stops being the window with the keyboard. The keyboard
/// may only have moved between the two, or be on its way back, so this looks again a moment
/// later and closes the picker only if neither has it: a click elsewhere, or another app.
fn settle(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(std::time::Duration::from_millis(120))
            .await;
        cx.update(|cx| {
            let Some((picker, extras)) = cx.try_global::<Open>().and_then(|open| open.0) else {
                return;
            };
            let has_keyboard = |handle: AnyWindowHandle, cx: &mut App| {
                handle
                    .update(cx, |_, window, _| window.is_window_active())
                    .unwrap_or(false)
            };
            if has_keyboard(picker, cx) {
                return;
            }
            if extras[1].is_some_and(|bar| has_keyboard(bar, cx)) {
                // A click on the bar took the keyboard; typing still belongs to the picker.
                let _ = picker.update(cx, |_, window, _| window.activate_window());
                return;
            }
            dismiss(cx);
        });
    })
    .detach();
}

/// Closes the picker and its arrow from outside the picker's window, as the hotkey does.
fn dismiss(cx: &mut App) {
    let Some(Open(Some((picker, extras)))) = cx.try_global::<Open>().map(|open| Open(open.0))
    else {
        return;
    };
    cx.set_global(Open(None));
    for handle in extras.into_iter().flatten().chain([picker]) {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

/// The arrow on the picker's edge, aimed at the text cursor the picker was opened for. The
/// system draws it in the same glass as the panel, and it takes the colour of the edge it
/// stands on.
struct Pointer {
    top: bool,
}

impl Render for Pointer {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // Pointing down it comes out of the bar, which is lighter: the bar's colour goes over
        // the panel's.
        let colours = colours(window);
        let mut shape = div()
            .size_full()
            .relative()
            .child(tail(self.top, colours.tint, 0).absolute().size_full());
        if !self.top {
            shape = shape.child(tail(false, colours.veil, 0).absolute().size_full());
        }
        // A border along its two outer edges, in the shade of the glass's own rim.
        let dark = matches!(
            window.appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        let rim = if dark { 0xffffff47_u32 } else { 0x0000002e };
        shape = shape.child(tail(self.top, 0, rim).absolute().size_full());
        let room = div().size_full().px(px(MARGIN));
        if self.top {
            room.pt(px(MARGIN)).pb(px(LAP - JOIN)).child(shape)
        } else {
            room.pt(px(LAP - JOIN)).pb(px(MARGIN)).child(shape)
        }
    }
}

/// The arrow's shape: a triangle from the edge it stands on to its tip, filled in the
/// panel's shade with a rim along its two outer edges.
fn tail(top: bool, shade: u32, rim: u32) -> Canvas<()> {
    {
        canvas(
            |_, _, _| {},
            move |bounds, (), window, _| {
                let (base, tip) = if top {
                    (bounds.bottom(), bounds.top() + px(1.))
                } else {
                    (bounds.top(), bounds.bottom() - px(1.))
                };
                let (left, right) = (point(bounds.left(), base), point(bounds.right(), base));
                let tip = point(bounds.center().x, tip);
                let mut fill = PathBuilder::fill();
                fill.move_to(left);
                fill.line_to(tip);
                fill.line_to(right);
                fill.close();
                if let Ok(path) = fill.build() {
                    window.paint_path(path, rgba(shade));
                }
                let mut edge = PathBuilder::stroke(px(1.));
                edge.move_to(left);
                edge.line_to(tip);
                edge.line_to(right);
                if let Ok(path) = edge.build() {
                    window.paint_path(path, rgba(rim));
                }
            },
        )
    }
}

/// The small pointer on the picker's edge, aimed at the text cursor it was opened for.
#[derive(Clone, Copy)]
struct Arrow {
    /// On the top edge, with the picker below the cursor; otherwise on the bottom edge.
    top: bool,
    /// How far along the edge its tip is.
    x: f32,
}

/// How far the arrow reaches out from the panel's edge.
const ARROW: f32 = 9.;
/// How far the Mac's arrow window reaches over the panel, and the clear room round the arrow
/// in it. Only the triangle shows, overlapping the panel's edge by `JOIN`.
const LAP: f32 = 16.;
const MARGIN: f32 = 8.;
const JOIN: f32 = 1.;
/// The clear margin round the panel on Windows, where its shadow and arrow are drawn.
const SHADE: f32 = 20.;

/// Puts the picker just under the focused field's text cursor with its arrow on the cursor, or
/// above it when there is no room below; at the pointer when the field cannot be found;
/// otherwise mid-screen with no arrow.
fn place(
    size: Size<Pixels>,
    anchor: Option<platform::ScreenRect>,
    cx: &App,
) -> (Bounds<Pixels>, Option<Arrow>, Option<DisplayId>) {
    const GAP: f32 = 2.;
    const EDGE: f32 = 6.;
    // How far the panel stands off the cursor: room for the arrow.
    const REACH: f32 = ARROW;
    let Some(anchor) = anchor else {
        return (Bounds::centered(None, size, cx), None, None);
    };
    let at = point(px(anchor.x as f32), px(anchor.y as f32));
    let below = at.y + px(anchor.height as f32 + GAP);
    let display = cx
        .displays()
        .into_iter()
        .find(|display| display.visible_bounds().contains(&at));
    let Some(display) = display else {
        return (Bounds::centered(None, size, cx), None, None);
    };
    let screen = display.visible_bounds();
    // Windows measures a window's place by its display's own scale, so it is told which
    // display that is; the Mac's coordinates are the same on every display.
    let display = WINDOWS.then(|| display.id());
    let below = below + px(REACH);
    let top = below + size.height <= screen.bottom();
    let y = if top {
        below
    } else {
        (at.y - size.height - px(GAP + REACH)).max(screen.top())
    };
    // The arrow sits a little in from the picker's left edge, as a popover's does.
    let x = (at.x - px(44.))
        .min(screen.right() - size.width - px(EDGE))
        .max(screen.left() + px(EDGE));
    let tip = f32::from(at.x - x).clamp(26., f32::from(size.width) - 26.);
    (
        Bounds::new(point(x, y), size),
        Some(Arrow { top, x: tip }),
        display,
    )
}

/// A small pie that empties as an authenticator code runs out, as authenticator apps show.
pub(super) fn countdown(left: f32, period: f32, ink: u32, track: u32) -> impl IntoElement {
    let remaining = left / period.max(1.);
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let center = bounds.center();
            let radius = bounds.size.width / 2.;
            let top = point(center.x, center.y - radius);
            let mut ring = PathBuilder::fill();
            ring.move_to(top);
            ring.arc_to(
                point(radius, radius),
                px(0.),
                false,
                true,
                point(center.x, center.y + radius),
            );
            ring.arc_to(point(radius, radius), px(0.), false, true, top);
            ring.close();
            if let Ok(path) = ring.build() {
                window.paint_path(path, rgba(track));
            }
            // The wedge still to run, clockwise from the top.
            let share = remaining.clamp(0.01, 0.999);
            let angle = share * std::f32::consts::TAU;
            let end = point(
                center.x + radius * angle.sin(),
                center.y - radius * angle.cos(),
            );
            let mut wedge = PathBuilder::fill();
            wedge.move_to(center);
            wedge.line_to(top);
            wedge.arc_to(point(radius, radius), px(0.), share > 0.5, true, end);
            wedge.close();
            if let Ok(path) = wedge.build() {
                // Red and blinking for the last five seconds, when the code is about to change.
                let colour = if left < 5. {
                    // It pulses once a second, fading out and back, until the code changes.
                    let pulse = (left * std::f32::consts::TAU).cos() * 0.5 + 0.5;
                    0xff6b_6100 | (64. + 191. * pulse) as u32
                } else {
                    ink << 8 | 0xb3
                };
                window.paint_path(path, rgba(colour));
            }
        },
    )
    .size(px(14.))
    .flex_none()
}

/// Closes the picker from inside its own window, along with its arrow.
fn close(window: &mut Window, cx: &mut App) {
    // The picker's window is the one in hand here, so it is removed directly; only the arrow
    // has to be reached through its handle.
    window.remove_window();
    let extras = cx
        .try_global::<Open>()
        .and_then(|open| open.0)
        .map(|(_, extras)| extras)
        .unwrap_or_default();
    cx.set_global(Open(None));
    for handle in extras.into_iter().flatten() {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

impl Render for Picker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Colours {
            ink,
            muted,
            tint,
            row,
            rest,
            chosen,
            ring,
            edge,
            ..
        } = colours(window);
        let mark = accent(window);
        let corner = px(super::backdrop::CONTROL);
        // Codes change as time passes: read them again when the first one runs out.
        if now_ms() >= self.reload_at {
            (self.items, self.reload_at) = load(&self.context, cx);
            self.warning = phone_warning(cx);
            self.selected = self.selected.min(self.matches().len().saturating_sub(1));
        }
        // The countdown circles sweep smoothly, so the picker redraws every frame while open.
        window.request_animation_frame();
        let nothing = self.items.is_empty();
        let lines = self.lines();
        let searching = !self.query.is_empty();
        // Where the scrollbar's thumb sits, when there is more than fits.
        let view = f32::from(self.scroll.bounds().size.height);
        let more = f32::from(self.scroll.max_offset().y);
        let thumb = (more > 0. && view > BAR).then(|| {
            let track = view - COVERED - 4.;
            let length = (track * view / (view + more)).max(24.);
            let done = (-f32::from(self.scroll.offset().y) / more).clamp(0., 1.);
            ((track - length) * done, length)
        });
        let panel = div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(super::backdrop::radius(18.)))
            .bg(rgba(tint))
            .text_color(rgb(ink))
            // Windows sets body text at 14 pixels in its own typeface.
            .when(WINDOWS, |panel| {
                panel
                    .text_size(px(14.))
                    .font_family("Segoe UI Variable Text")
            })
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let keys = &event.keystroke;
                match keys.key.as_str() {
                    "escape" if !this.query.is_empty() => {
                        this.query.clear();
                        this.selected = 0;
                        this.scroll.scroll_to_item(0);
                        cx.notify();
                    }
                    "escape" => close(window, cx),
                    "enter" => {
                        if let Some(item) = this.matches().get(this.selected) {
                            fill(item, &this.context.clone(), &this.front, window, cx);
                        }
                    }
                    "down" => this.step(1, cx),
                    "up" => this.step(-1, cx),
                    // Tab moves between groups, as the bar at the bottom does.
                    "tab" => {
                        let lines = this.lines();
                        let groups: Vec<Section> = lines
                            .iter()
                            .filter_map(|l| match l {
                                Line::Heading(s) => Some(*s),
                                Line::Row(..) => None,
                            })
                            .collect();
                        let now = this.matches().get(this.selected).map(|item| item.group());
                        let at = groups.iter().position(|s| Some(*s) == now).unwrap_or(0);
                        if !groups.is_empty() {
                            let step = if keys.modifiers.shift {
                                groups.len() - 1
                            } else {
                                1
                            };
                            this.jump(groups[(at + step) % groups.len()], cx);
                        }
                    }
                    "backspace" => {
                        this.query.pop();
                        this.selected = 0;
                        this.scroll.scroll_to_item(0);
                        cx.notify();
                    }
                    _ => {
                        let typed = keys
                            .key_char
                            .as_deref()
                            .filter(|_| !keys.modifiers.platform && !keys.modifiers.control);
                        if let Some(typed) = typed {
                            this.query.push_str(typed);
                            this.selected = 0;
                            this.scroll.scroll_to_item(0);
                            cx.notify();
                        }
                    }
                }
            }))
            .child(
                div()
                    .px_3()
                    .pt_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(img(logo()).size(px(20.)).rounded(px(5.)))
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(rgba(muted))
                            .child("pAutofill"),
                    )
                    .child(
                        div()
                            .id("close")
                            .size(px(20.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .map(|button| {
                                if WINDOWS {
                                    button.rounded(corner)
                                } else {
                                    button.rounded_full().bg(rgba(row))
                                }
                            })
                            .cursor_pointer()
                            .hover(|style| style.bg(rgba(chosen)))
                            .on_click(cx.listener(|_, _, window, cx| close(window, cx)))
                            .child(
                                svg()
                                    .path("icons/x.svg")
                                    .size(px(11.))
                                    .text_color(rgba(muted)),
                            ),
                    ),
            )
            .child(
                div()
                    .h(px(28.))
                    .mx_3()
                    .px_2()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .rounded(corner)
                    .bg(rgba(row))
                    // A Windows text box is underlined in the accent colour while it takes
                    // typing, as this one always does.
                    .when(WINDOWS, |field| {
                        field.h(px(30.)).border_b_2().border_color(rgb(mark))
                    })
                    .text_sm()
                    .child(
                        svg()
                            .path("icons/search.svg")
                            .size(px(13.))
                            .text_color(rgba(muted)),
                    )
                    .child(if searching {
                        div().child(self.query.clone())
                    } else {
                        div().text_color(rgba(muted)).child("Type to search")
                    }),
            )
            // The phone stopped sending texts: say so here, where a code is being waited for.
            .children(self.warning.clone().map(|title| {
                div()
                    .id("phone-warning")
                    .mx_3()
                    .px_2()
                    .py_1()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .rounded(corner)
                    .bg(rgba(0xe2a1_0038))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgba(0xe2a1_0055)))
                    .on_click(cx.listener(|_, _, window, cx| {
                        cx.open_url(pautofill_core::health::GUIDE);
                        close(window, cx);
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().flex_none().underline().child("How to fix"))
            }))
            // The list runs to the panel's bottom edge, under the bar that floats over it.
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                div()
                    .id("rows")
                    .flex_1()
                    .min_h_0()
                    .px_3()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(lines.iter().map(|line| {
                        match line.clone() {
                            Line::Heading(section) => div()
                                .flex_none()
                                .h(px(18.))
                                .px_1()
                                .flex()
                                .items_end()
                                .text_xs()
                                .text_color(rgba(muted))
                                .child(section.title())
                                .into_any_element(),
                            Line::Row(position, item) => {
                                let selected = position == self.selected;
                                let (left, period) = (item.left(), item.period);
                                let picked = item.clone();
                                div()
                                    .id(position)
                                    .flex_none()
                                    .h(px(ROW))
                                    .px_3()
                                    .relative()
                                    .rounded(corner)
                                    .border_1()
                                    .border_color(rgba(if selected && !WINDOWS { ring } else { 0 }))
                                    .bg(rgba(if selected { chosen } else { rest }))
                                    // Windows marks the chosen row with a short bar in the
                                    // accent colour at its left edge.
                                    .when(WINDOWS && selected, |row| {
                                        row.child(
                                            div()
                                                .absolute()
                                                .left(px(0.))
                                                .top(px((ROW - 18.) / 2.))
                                                .w(px(3.))
                                                .h(px(16.))
                                                .rounded(px(1.5))
                                                .bg(rgb(mark)),
                                        )
                                    })
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .cursor_pointer()
                                    .on_mouse_move(cx.listener(move |this, _, _, cx| {
                                        if this.selected != position {
                                            this.selected = position;
                                            cx.notify();
                                        }
                                    }))
                                    .on_click(
                                        cx.listener(move |this, _, window, cx| {
                                            let context = this.context.clone();
                                            fill(&picked, &context, &this.front, window, cx);
                                        }),
                                    )
                                    .gap_3()
                                    // What it is: an authenticator's time left, or where a
                                    // code came from.
                                    .child(
                                        div()
                                            .flex_none()
                                            .w(px(16.))
                                            .flex()
                                            .justify_center()
                                            .map(|slot| match period {
                                                Some(period) => slot.child(countdown(
                                                    left,
                                                    period as f32,
                                                    ink,
                                                    row,
                                                )),
                                                None => slot.child(
                                                    svg()
                                                        .path(item.section.icon())
                                                        .size(px(14.))
                                                        .text_color(rgba(muted)),
                                                ),
                                            }),
                                    )
                                    // The name over the account or where it came from. Both
                                    // give way to the code when they run long.
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .flex()
                                            .flex_col()
                                            .child(
                                                div()
                                                    .truncate()
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .child(item.name.clone()),
                                            )
                                            .child(
                                                div()
                                                    .truncate()
                                                    .text_xs()
                                                    .text_color(rgba(muted))
                                                    .child(item.when()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(spaced(&item.code)),
                                    )
                                    .into_any_element()
                            }
                        }
                    }))
                    .when(lines.is_empty() && !nothing, |list| {
                        list.child(
                            div()
                                .p_3()
                                .text_sm()
                                .text_color(rgba(muted))
                                .child("No codes match"),
                        )
                    })
                    // Nothing connected yet: say so, and offer the way to Settings.
                    .when(nothing, |list| {
                        list.child(
                            div()
                                .p_3()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .text_sm()
                                .text_color(rgba(muted))
                                .child("No codes yet. Add an authenticator or sign in to see them here.")
                                .child(
                                    div()
                                        .id("open-settings")
                                        .text_color(rgb(ink))
                                        .underline()
                                        .cursor_pointer()
                                        .on_click(cx.listener(|_, _, window, cx| {
                                            close(window, cx);
                                            super::settings::show(cx);
                                        }))
                                        .child("Open pAutofill settings"),
                                ),
                        )
                    })
                    // Room for the last row to come out from under the bar.
                    .child(div().flex_none().h(px(COVERED.max(6.)))),
            )
            .children(thumb.map(|(top, length)| {
                div()
                    .absolute()
                    .top(px(top))
                    .right(px(4.))
                    .w(px(4.))
                    .h(px(length))
                    .rounded_full()
                    .bg(rgba(ring))
            }))
            )
            // On Windows the bar is the panel's own footer, under the list.
            .when(WINDOWS, |panel| {
                let (sections, current) = self.groups();
                panel.child(
                    bar(&cx.entity(), sections, current, colours(window))
                        .flex_none()
                        .h(px(BAR)),
                )
            });
        if !WINDOWS {
            return panel.into_any_element();
        }
        // On Windows the system draws none of this, so the panel gets its outline and
        // shadow here, with the arrow laid over its edge so the two are one shape.
        let arrow = self.arrow.map(|arrow| {
            let reach = px(SHADE - ARROW + 1.);
            div()
                .absolute()
                .left(px(SHADE + arrow.x - (ARROW + 2.)))
                .map(|place| {
                    if arrow.top {
                        place.top(reach)
                    } else {
                        place.bottom(reach)
                    }
                })
                .w(px(2. * (ARROW + 2.)))
                .h(px(ARROW))
                .child(tail(arrow.top, tint, edge).size_full())
        });
        div()
            .size_full()
            .p(px(SHADE))
            .relative()
            // A click on the clear margin is a click outside the picker.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_, _, window, cx| close(window, cx)),
            )
            .child(
                panel
                    .border_1()
                    .border_color(rgba(edge))
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
            )
            .children(arrow)
            .into_any_element()
    }
}

/// The bar over the bottom of the picker: a button for each group, and what Enter does.
struct Bar {
    picker: Option<Entity<Picker>>,
}

impl Render for Bar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(picker) = self.picker.clone() else {
            return div().into_any_element();
        };
        // The marked group follows the list as it scrolls.
        window.request_animation_frame();
        let (sections, current) = picker.read(cx).groups();
        bar(&picker, sections, current, colours(window))
            .size_full()
            .into_any_element()
    }
}

/// What the bar shows, whether it floats in a window of its own or closes the panel.
fn bar(
    picker: &Entity<Picker>,
    sections: Vec<Section>,
    current: Option<Section>,
    colours: Colours,
) -> Div {
    let Colours {
        ink,
        muted,
        veil,
        row,
        chosen,
        ..
    } = colours;
    {
        div()
                    .px_3()
                    .rounded_b(px(super::backdrop::radius(18.)))
                    .border_t_1()
                    .border_color(rgba(row))
                    .bg(rgba(veil))
                    .flex()
                    .items_center()
                    .justify_between()
                    // The bar of groups: the one in view is marked, and a click jumps to one.
                    .child(div().flex().items_center().gap_1().children(sections.into_iter().map(
                        |section| {
                            let on = current == Some(section);
                            div()
                                .id(section.title())
                                .size(px(26.))
                                .flex()
                                .items_center()
                                .justify_center()
                                // A circle on the Mac, a Windows button's corners there.
                                .rounded(px(if WINDOWS { super::backdrop::CONTROL } else { 13. }))
                                .cursor_pointer()
                                .bg(rgba(if on { chosen } else { 0 }))
                                .on_click({
                                    let picker = picker.clone();
                                    move |_, _, cx| picker.update(cx, |this, cx| this.jump(section, cx))
                                })
                                .child(
                                    svg()
                                        .path(section.icon())
                                        .size(px(14.))
                                        .text_color(rgba(if on { ink << 8 | 0xff } else { muted })),
                                )
                        },
                    )))
                    .child(if platform::can_type() {
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_xs()
                            .text_color(rgba(muted))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_1p5()
                                    .py_0p5()
                                    .rounded(px(5.))
                                    .bg(rgba(row))
                                    .text_color(rgb(ink))
                                    .child(
                                        svg()
                                            .path("icons/corner-down-left.svg")
                                            .size(px(11.))
                                            .text_color(rgb(ink)),
                                    )
                                    .child(ENTER_KEY),
                            )
                            .child("to autofill")
                            .into_any_element()
                    } else {
                        // A link to the system setting that lets pAutofill type.
                        div()
                            .id("allow")
                            .text_xs()
                            .text_color(rgb(ink))
                            .underline()
                            .cursor_pointer()
                            .on_click(|_, window, cx| {
                                // This window goes first; the rest are reached by handle.
                                window.remove_window();
                                dismiss(cx);
                                platform::request_typing_permission();
                            })
                            .child("Allow Accessibility to type")
                            .into_any_element()
                    })
    }
}

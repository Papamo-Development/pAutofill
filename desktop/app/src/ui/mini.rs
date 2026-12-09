//! The small offer shown beside the focused field when a code arrives, as the extension shows
//! under a field on a web page. It never takes the keyboard: a click types the code.
use crate::platform;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use std::time::Duration;

/// A code that has just arrived.
pub struct Offer {
    /// Who sent it, as the picker's row would name it.
    pub source: String,
    /// "Text message" or "Email".
    pub kind: &'static str,
    pub code: String,
}

/// The offer's window while one is showing, and the code it offers.
struct Showing(Option<(AnyWindowHandle, String)>);
impl Global for Showing {}

/// What the key that fills the offer is called on this system's keyboards.
const TAB_KEY: &str = if cfg!(target_os = "macos") {
    "tab"
} else {
    "Tab"
};
const WIDTH: f32 = 360.;
const HEIGHT: f32 = 52.;
/// How long an offer stays up when nothing is done with it.
const STAYS: Duration = Duration::from_secs(30);

struct Mini {
    offer: Offer,
}

/// Shows the offer under the focused field, or in the screen's top corner when no text field
/// has the keyboard. A newer offer takes the place of the one showing.
pub fn show(offer: Offer, cx: &mut App) {
    dismiss(cx);
    let code = offer.code.clone();
    let (bounds, display) = place(cx);
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            focus: false,
            is_movable: false,
            is_resizable: false,
            window_background: super::backdrop::panel(),
            display_id: display,
            ..Default::default()
        },
        |window, cx| {
            super::backdrop::install(window, 14.);
            super::backdrop::passive(window);
            cx.new(|_| Mini { offer })
        },
    );
    let Ok(handle) = opened else { return };
    let handle: AnyWindowHandle = handle.into();
    cx.set_global(Showing(Some((handle, code))));
    // A screenshot run must not take Tab from whoever is typing.
    if std::env::var_os("PAUTOFILL_NO_FOCUS").is_none() {
        crate::Shortcuts::hold_tab(true, cx);
    }
    cx.spawn(async move |cx| {
        cx.background_executor().timer(STAYS).await;
        cx.update(|cx| {
            // Only if it is still this offer: a newer one has its own timer.
            if showing(cx).is_some_and(|(open, _)| open == handle) {
                dismiss(cx);
            }
        });
    })
    .detach();
}

/// Puts the offer away from outside its window.
pub fn dismiss(cx: &mut App) {
    let showing = showing(cx);
    cx.set_global(Showing(None));
    crate::Shortcuts::hold_tab(false, cx);
    if let Some((handle, _)) = showing {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
}

fn showing(cx: &App) -> Option<(AnyWindowHandle, String)> {
    cx.try_global::<Showing>()
        .and_then(|showing| showing.0.clone())
}

/// Types a code into the app in front, or asks for the permission that needs.
fn fill(code: String) {
    if !platform::can_type() {
        platform::request_typing_permission();
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        platform::type_text(&code);
    });
}

/// Fills the code on offer: what Tab does while an offer is showing.
pub fn take(cx: &mut App) {
    if let Some((_, code)) = showing(cx) {
        dismiss(cx);
        fill(code);
    }
}

/// Offers the newest code of the kind that has just arrived.
pub fn arrived(source: crate::backend::CodeSource, cx: &mut App) {
    let Some(service) = cx.try_global::<crate::Service>() else {
        return;
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| {
            i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
        });
    let codes = service.0.codes("", now);
    let (rows, kind) = match source {
        crate::backend::CodeSource::Sms => (codes.sms, "Text message"),
        crate::backend::CodeSource::Email => (codes.email, "Email"),
    };
    if let Some(row) = rows.into_iter().next() {
        show(
            Offer {
                source: row.name,
                kind,
                code: row.code,
            },
            cx,
        );
    }
}

/// Puts the offer away from inside its own window.
fn close(window: &mut Window, cx: &mut App) {
    window.remove_window();
    cx.set_global(Showing(None));
    crate::Shortcuts::hold_tab(false, cx);
}

fn place(cx: &App) -> (Bounds<Pixels>, Option<DisplayId>) {
    const GAP: f32 = 4.;
    const EDGE: f32 = 6.;
    // Windows measures a window's place by its display's own scale, so it is told which
    // display that is; the Mac's coordinates are the same on every display.
    let named = |display: &std::rc::Rc<dyn PlatformDisplay>| {
        cfg!(target_os = "windows").then(|| display.id())
    };
    let size = size(px(WIDTH), px(HEIGHT));
    let found = platform::focused_field().and_then(|field| {
        let at = point(px(field.x as f32), px(field.y as f32));
        let display = cx
            .displays()
            .into_iter()
            .find(|display| display.visible_bounds().contains(&at))?;
        let screen = display.visible_bounds();
        let below = at.y + px(field.height as f32 + GAP);
        let y = if below + size.height <= screen.bottom() {
            below
        } else {
            (at.y - size.height - px(GAP)).max(screen.top())
        };
        let x =
            at.x.min(screen.right() - size.width - px(EDGE))
                .max(screen.left() + px(EDGE));
        Some((Bounds::new(point(x, y), size), named(&display)))
    });
    found.unwrap_or_else(|| {
        // With no field to sit under, it goes where the system's own notices appear: the
        // top corner on the Mac, the bottom one on Windows.
        let display = cx.primary_display();
        let screen = display
            .as_ref()
            .map(|display| display.visible_bounds())
            .unwrap_or_default();
        let y = if cfg!(target_os = "windows") {
            screen.bottom() - size.height - px(16.)
        } else {
            screen.top() + px(16.)
        };
        let corner = point(screen.right() - size.width - px(16.), y);
        (Bounds::new(corner, size), display.as_ref().and_then(named))
    })
}

/// A six-digit code as two groups of three, as the picker shows it; others as they are.
fn spaced(code: &str) -> String {
    if code.len() == 6 && code.is_ascii() {
        format!("{} {}", &code[..3], &code[3..])
    } else {
        code.to_owned()
    }
}

impl Render for Mini {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let windows = cfg!(target_os = "windows");
        let super::picker::Colours {
            ink,
            muted,
            tint,
            row,
            chosen,
            ..
        } = super::picker::colours(window);
        let code = self.offer.code.clone();
        let hint = if platform::can_type() {
            format!("{} · ⇥ {TAB_KEY} to fill", self.offer.kind)
        } else {
            format!("{} · click to allow Accessibility", self.offer.kind)
        };
        div()
            .id("offer")
            .size_full()
            .px_3()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(super::backdrop::radius(14.)))
            .bg(rgba(tint))
            // Windows sets body text at 14 pixels in its own typeface.
            .when(windows, |offer| {
                offer
                    .text_size(px(14.))
                    .font_family("Segoe UI Variable Text")
            })
            .hover(|style| style.bg(rgba(row)))
            .text_color(rgb(ink))
            .cursor_pointer()
            .on_click(move |_, window, cx| {
                close(window, cx);
                fill(code.clone());
            })
            .child(img(super::picker::logo()).size(px(22.)).rounded(px(5.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_nowrap()
                    .flex()
                    .flex_col()
                    .child(div().text_sm().truncate().child(self.offer.source.clone()))
                    .child(div().text_xs().text_color(rgba(muted)).child(hint)),
            )
            .child(div().flex_none().child(spaced(&self.offer.code)))
            .child(
                div()
                    .id("close")
                    .size(px(18.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded(px(if windows { super::backdrop::CONTROL } else { 9. }))
                    .bg(rgba(if windows { 0 } else { row }))
                    .hover(|style| style.bg(rgba(chosen)))
                    .on_click(|_, window, cx| {
                        cx.stop_propagation();
                        close(window, cx);
                    })
                    .child(
                        svg()
                            .path("icons/x.svg")
                            .size(px(10.))
                            .text_color(rgba(muted)),
                    ),
            )
    }
}

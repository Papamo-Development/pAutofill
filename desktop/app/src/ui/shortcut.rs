//! Choosing the picker's shortcut: a dialog that shows the keys as they are pressed, drawn as
//! keyboard keys, and keeps the shortcut once it is saved.
use global_hotkey::hotkey::{Code, Modifiers as HotKeyModifiers};
use gpui_kit::{
    component::{
        WindowExt as _,
        button::{Button, ButtonVariants as _},
        dialog::DialogFooter,
    },
    *,
};

/// The colours of a key cap: its letters, its edge and its face.
#[derive(Clone, Copy)]
pub struct Caps {
    pub ink: Hsla,
    pub line: Hsla,
    pub face: Hsla,
}

/// One keyboard key, drawn as a key cap.
pub fn cap(label: impl Into<SharedString>, caps: Caps) -> Div {
    div()
        .min_w(px(26.))
        .h(px(26.))
        .px(px(7.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .border_1()
        .border_b_2()
        .border_color(caps.line)
        .bg(caps.face)
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(caps.ink)
        .child(label.into())
}

/// The keys of a shortcut side by side.
pub fn caps_row(labels: &[String], caps: Caps) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .children(labels.iter().map(|label| cap(label.clone(), caps)))
}

/// What the person has pressed so far.
struct Recorder {
    focus: FocusHandle,
    /// The modifiers held down right now, before a key is pressed.
    held: Modifiers,
    /// The shortcut pressed, ready to save.
    chosen: Option<(HotKeyModifiers, Code)>,
    /// Every key has been let go since the last shortcut was pressed, so the next modifier
    /// pressed starts a new one.
    released: bool,
    problem: Option<SharedString>,
    caps: Caps,
    muted: Hsla,
    danger: Hsla,
}

fn hotkey_modifiers(held: Modifiers) -> HotKeyModifiers {
    let mut mods = HotKeyModifiers::empty();
    for (on, modifier) in [
        (held.control, HotKeyModifiers::CONTROL),
        (held.alt, HotKeyModifiers::ALT),
        (held.shift, HotKeyModifiers::SHIFT),
        (held.platform, HotKeyModifiers::SUPER),
    ] {
        if on {
            mods |= modifier;
        }
    }
    mods
}

/// The key a keystroke names, as global shortcuts know it.
fn code(key: &str) -> Option<Code> {
    let name = match key {
        "space" => "Space".to_owned(),
        "enter" => "Enter".to_owned(),
        "backspace" => "Backspace".to_owned(),
        "delete" => "Delete".to_owned(),
        "home" => "Home".to_owned(),
        "end" => "End".to_owned(),
        "pageup" => "PageUp".to_owned(),
        "pagedown" => "PageDown".to_owned(),
        "up" => "ArrowUp".to_owned(),
        "down" => "ArrowDown".to_owned(),
        "left" => "ArrowLeft".to_owned(),
        "right" => "ArrowRight".to_owned(),
        "-" => "Minus".to_owned(),
        "=" => "Equal".to_owned(),
        "[" => "BracketLeft".to_owned(),
        "]" => "BracketRight".to_owned(),
        ";" => "Semicolon".to_owned(),
        "'" => "Quote".to_owned(),
        "," => "Comma".to_owned(),
        "." => "Period".to_owned(),
        "/" => "Slash".to_owned(),
        "\\" => "Backslash".to_owned(),
        "`" => "Backquote".to_owned(),
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_alphabetic() => {
            format!("Key{}", key.to_ascii_uppercase())
        }
        _ if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() => format!("Digit{key}"),
        _ if key.len() <= 3
            && key.starts_with('f')
            && key[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            key.to_ascii_uppercase()
        }
        _ => return None,
    };
    name.parse().ok()
}

impl Recorder {
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        // Escape closes the dialog; Tab moves to its buttons.
        if matches!(stroke.key.as_str(), "escape" | "tab") && !stroke.modifiers.modified() {
            cx.propagate();
            return;
        }
        cx.stop_propagation();
        let mods = stroke.modifiers;
        let Some(key) = code(&stroke.key) else {
            self.problem = Some("That key can't be part of a shortcut.".into());
            cx.notify();
            return;
        };
        if !(mods.control || mods.alt || mods.platform) {
            self.problem = Some(
                if cfg!(target_os = "macos") {
                    "Hold ⌃, ⌥ or ⌘ with the key."
                } else {
                    "Hold Ctrl, Alt or Win with the key."
                }
                .into(),
            );
            cx.notify();
            return;
        }
        self.chosen = Some((hotkey_modifiers(mods), key));
        self.released = false;
        self.problem = None;
        cx.notify();
    }

    fn modifiers_changed(
        &mut self,
        event: &ModifiersChangedEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (was, now) = (self.held, event.modifiers);
        self.held = now;
        // A shortcut once pressed stays until every key has been let go and a modifier is
        // pressed again. Windows can report the keys changing while they are released, so
        // nothing short of a fresh press clears it.
        if !now.modified() {
            self.released = true;
            return cx.notify();
        }
        let pressed = (now.control && !was.control)
            || (now.alt && !was.alt)
            || (now.shift && !was.shift)
            || (now.platform && !was.platform);
        if pressed && (self.chosen.is_none() || self.released) {
            self.chosen = None;
            self.problem = None;
        }
        cx.notify();
    }
}

impl Render for Recorder {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let labels = if let Some((mods, key)) = self.chosen {
            crate::key_labels(mods, key)
        } else {
            let mut held = crate::key_labels(hotkey_modifiers(self.held), Code::Space);
            held.pop();
            held
        };
        let hint: SharedString = self.problem.clone().unwrap_or_else(|| {
            if self.chosen.is_some() {
                "Save to use it, or press other keys.".into()
            } else if cfg!(target_os = "macos") {
                "Press the keys together, such as ⌃ ⇧ K.".into()
            } else {
                "Press the keys together, such as Ctrl + Shift + K.".into()
            }
        });
        div()
            .id("recorder")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_modifiers_changed(cx.listener(Self::modifiers_changed))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(12.))
            .min_h(px(110.))
            .p(px(14.))
            .rounded(px(10.))
            .border_1()
            .border_color(self.caps.line)
            .child(if labels.is_empty() {
                div()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .text_color(self.muted)
                    .child("Waiting for keys…")
            } else {
                caps_row(&labels, self.caps).h(px(28.))
            })
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(if self.problem.is_some() {
                        self.danger
                    } else {
                        self.muted
                    })
                    .child(hint),
            )
    }
}

/// Opens the dialog. `done` runs once a new shortcut is in use.
pub fn open(caps: Caps, muted: Hsla, danger: Hsla, window: &mut Window, cx: &mut App) {
    let recorder = cx.new(|cx| Recorder {
        focus: cx.focus_handle(),
        held: Modifiers::default(),
        chosen: None,
        released: true,
        problem: None,
        caps,
        muted,
        danger,
    });
    let first = std::cell::Cell::new(true);
    window.open_dialog(cx, move |dialog, window, cx| {
        if first.replace(false) {
            recorder.read(cx).focus.clone().focus(window, cx);
        }
        let save = recorder.clone();
        dialog
            .title("Picker shortcut")
            .w(px(340.))
            .child(recorder.clone())
            .footer(
                DialogFooter::new()
                    .child(
                        Button::new("shortcut-cancel")
                            .label("Cancel")
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("shortcut-save")
                            .primary()
                            .label("Save")
                            .on_click(move |_, window, cx| {
                                let Some((mods, key)) = save.read(cx).chosen else {
                                    save.update(cx, |this, cx| {
                                        this.problem = Some("Press a shortcut first.".into());
                                        cx.notify();
                                    });
                                    return;
                                };
                                match crate::Shortcuts::set_picker(mods, key, cx) {
                                    Ok(()) => {
                                        window.close_dialog(cx);
                                        super::settings::refresh(cx);
                                    }
                                    Err(why) => save.update(cx, |this, cx| {
                                        this.problem = Some(why.into());
                                        cx.notify();
                                    }),
                                }
                            }),
                    ),
            )
    });
}

//! pAutofill's icon in the menu bar, beside the clock and the battery. A click opens its menu:
//! Settings, Check for Updates and Quit. It can be hidden from Settings.
use std::cell::RefCell;

use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use objc2::{
    MainThreadMarker, MainThreadOnly, class, define_class, msg_send,
    rc::{Allocated, Retained},
    runtime::{AnyObject, NSObject, Sel},
    sel,
};
use objc2_foundation::NSString;

pub use super::super::Chosen;

thread_local! {
    /// The icon, its menu's target and where choices go, kept on the main thread.
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

struct Tray {
    item: Retained<AnyObject>,
    _target: Retained<Target>,
    choices: UnboundedSender<Chosen>,
}

define_class!(
    /// Receives the menu's clicks.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "PautofillMenuTarget"]
    struct Target;

    impl Target {
        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            send(Chosen::Settings);
        }

        #[unsafe(method(checkForUpdates:))]
        fn check_for_updates(&self, _sender: Option<&AnyObject>) {
            send(Chosen::CheckUpdates);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: Option<&AnyObject>) {
            send(Chosen::Quit);
        }
    }
);

fn send(chosen: Chosen) {
    TRAY.with_borrow(|tray| {
        if let Some(tray) = tray {
            let _ = tray.choices.unbounded_send(chosen);
        }
    });
}

/// Puts the icon in the menu bar, shown or not. Must be called on the main thread; what is
/// chosen from its menu arrives on the returned channel.
pub fn install(show: bool) -> Option<UnboundedReceiver<Chosen>> {
    let main = MainThreadMarker::new()?;
    let (sender, choices) = unbounded();
    // SAFETY: every message is a documented AppKit selector with matching argument and return
    // types, sent on the main thread. The objects made here are kept in `TRAY`; menu items
    // hold their target weakly, so it is kept there too.
    unsafe {
        let target: Retained<Target> = msg_send![Target::alloc(main), init];
        let bar: *mut AnyObject = msg_send![class!(NSStatusBar), systemStatusBar];
        if bar.is_null() {
            return None;
        }
        // NSVariableStatusItemLength.
        let item: Option<Retained<AnyObject>> = msg_send![bar, statusItemWithLength: -1.0f64];
        let item = item?;
        let button: *mut AnyObject = msg_send![&*item, button];
        if !button.is_null() {
            // The arrow of pAutofill's own icon, drawn by the system in the menu bar's colour.
            let name = NSString::from_str("arrow.turn.down.right");
            let label = NSString::from_str("pAutofill");
            let image: *mut AnyObject = msg_send![
                class!(NSImage),
                imageWithSystemSymbolName: &*name,
                accessibilityDescription: &*label
            ];
            if image.is_null() {
                let _: () = msg_send![button, setTitle: &*label];
            } else {
                let _: () = msg_send![image, setTemplate: true];
                let _: () = msg_send![button, setImage: image];
            }
            let _: () = msg_send![button, setToolTip: &*label];
        }
        let menu: Retained<AnyObject> = msg_send![class!(NSMenu), new];
        let entries: [(&str, Option<Sel>); 4] = [
            ("Settings…", Some(sel!(openSettings:))),
            ("Check for Updates…", Some(sel!(checkForUpdates:))),
            ("", None),
            ("Quit pAutofill", Some(sel!(quit:))),
        ];
        for (title, action) in entries {
            let entry: Retained<AnyObject> = match action {
                Some(action) => {
                    let title = NSString::from_str(title);
                    let key = NSString::from_str(if action == sel!(quit:) { "q" } else { "" });
                    let entry: Allocated<AnyObject> = msg_send![class!(NSMenuItem), alloc];
                    let entry: Retained<AnyObject> = msg_send![
                        entry,
                        initWithTitle: &*title,
                        action: action,
                        keyEquivalent: &*key
                    ];
                    let _: () = msg_send![&*entry, setTarget: &*target];
                    entry
                }
                None => msg_send![class!(NSMenuItem), separatorItem],
            };
            let _: () = msg_send![&*menu, addItem: &*entry];
        }
        let _: () = msg_send![&*item, setMenu: &*menu];
        let _: () = msg_send![&*item, setVisible: show];
        TRAY.with_borrow_mut(|tray| {
            *tray = Some(Tray {
                item,
                _target: target,
                choices: sender,
            });
        });
    }
    Some(choices)
}

/// Shows or hides the icon.
pub fn show(on: bool) {
    TRAY.with_borrow(|tray| {
        if let Some(tray) = tray {
            // SAFETY: the item is a live NSStatusItem, used on the main thread it lives on.
            unsafe {
                let _: () = msg_send![&*tray.item, setVisible: on];
            }
        }
    });
}

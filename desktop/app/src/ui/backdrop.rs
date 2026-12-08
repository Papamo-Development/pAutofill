//! The native material behind the picker. GPUI draws the rows on a transparent surface; the
//! system draws what is behind them.
use gpui_kit::Window;

/// The `AppKit` view GPUI draws into, for windows on macOS.
#[cfg(target_os = "macos")]
fn native_view(window: &Window) -> Option<*mut objc2::runtime::AnyObject> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let handle = HasWindowHandle::window_handle(window).ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return None;
    };
    Some(handle.ns_view.as_ptr().cast())
}

/// Puts the system's glass behind everything GPUI draws in this window, filling it.
#[cfg(target_os = "macos")]
pub fn install(window: &Window, radius: f64) {
    use objc2::{
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject},
    };
    use objc2_foundation::NSRect;

    let Some(view) = native_view(window) else {
        return;
    };
    // SAFETY: GPUI hands out its live NSView, and this runs on the main thread during window
    // creation. Every message below is a documented AppKit selector with matching types.
    unsafe {
        let host: *mut AnyObject = msg_send![view, superview];
        if host.is_null() {
            return;
        }
        let frame: NSRect = msg_send![host, bounds];
        let glass = AnyClass::get(c"NSGlassEffectView");
        let class = glass.or_else(|| AnyClass::get(c"NSVisualEffectView"));
        let Some(class) = class else { return };
        let backdrop: Allocated<AnyObject> = msg_send![class, alloc];
        let backdrop: Option<Retained<AnyObject>> = msg_send![backdrop, initWithFrame: frame];
        let Some(backdrop) = backdrop else { return };
        if glass.is_some() {
            let _: () = msg_send![&*backdrop, setCornerRadius: radius];
        } else {
            // Popover material, always active, blending with what is behind the window.
            let _: () = msg_send![&*backdrop, setMaterial: 6isize];
            let _: () = msg_send![&*backdrop, setState: 1isize];
            let _: () = msg_send![&*backdrop, setBlendingMode: 0isize];
            let _: () = msg_send![&*backdrop, setWantsLayer: true];
            let layer: *mut AnyObject = msg_send![&*backdrop, layer];
            if !layer.is_null() {
                let _: () = msg_send![layer, setCornerRadius: radius];
                let _: () = msg_send![layer, setMasksToBounds: true];
            }
        }
        // NSWindowBelow = -1: under GPUI's own view.
        let _: () = msg_send![host, addSubview: &*backdrop, positioned: -1isize, relativeTo: view];
        // The window may not have its final size yet, so the backdrop is fitted again once the
        // first frame is drawn. The picker never resizes after that.
        window.on_next_frame(move |_, _| {
            // SAFETY: the host view belongs to the window this callback runs for, so it is
            // still alive, and the backdrop is kept alive by this closure.
            let frame: NSRect = msg_send![host, bounds];
            let _: () = msg_send![&*backdrop, setFrame: frame];
        });
    }
}

/// Makes a window nothing but what GPUI draws in it: no shadow, no rim, no colour of its own,
/// and clicks pass through. Used for the picker's arrow.
#[cfg(target_os = "macos")]
pub fn bare(window: &Window) {
    use objc2::{class, msg_send, runtime::AnyObject};
    let Some(view) = native_view(window) else {
        return;
    };
    // SAFETY: as in `install`; the window is the live one this view belongs to.
    unsafe {
        let native: *mut AnyObject = msg_send![view, window];
        if native.is_null() {
            return;
        }
        let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
        let _: () = msg_send![native, setHasShadow: false];
        let _: () = msg_send![native, setBackgroundColor: clear];
        let _: () = msg_send![native, setIgnoresMouseEvents: true];
    }
}

/// The `AppKit` window a GPUI window is, as a number that can be handed to `adopt`.
#[cfg(target_os = "macos")]
pub fn native_window(window: &Window) -> Option<usize> {
    use objc2::{msg_send, runtime::AnyObject};
    let view = native_view(window)?;
    // SAFETY: GPUI's live view answers `window` with its window or nil.
    let native: *mut AnyObject = unsafe { msg_send![view, window] };
    (!native.is_null()).then_some(native as usize)
}

/// Keeps another window just above this one, moving and closing with it.
#[cfg(target_os = "macos")]
pub fn adopt(window: &Window, child: usize) {
    use objc2::{msg_send, runtime::AnyObject};
    let Some(view) = native_view(window) else {
        return;
    };
    // SAFETY: `child` came from `native_window` for a window that is still open, and both
    // windows belong to this app, on the main thread.
    unsafe {
        let parent: *mut AnyObject = msg_send![view, window];
        if !parent.is_null() {
            // NSWindowAbove = 1.
            let _: () = msg_send![parent, addChildWindow: child as *mut AnyObject, ordered: 1isize];
        }
    }
}

/// Keeps a click in this window from taking the keyboard away from the window that has it.
#[cfg(target_os = "macos")]
pub fn passive(window: &Window) {
    use objc2::{msg_send, runtime::AnyObject};
    let Some(view) = native_view(window) else {
        return;
    };
    // SAFETY: GPUI's pop-up windows are NSPanels, which take this setting.
    unsafe {
        let native: *mut AnyObject = msg_send![view, window];
        if !native.is_null() {
            let _: () = msg_send![native, setBecomesKeyOnlyIfNeeded: true];
        }
    }
}

/// Frosts whatever is behind this window, other windows of this app included, with the
/// bottom corners rounded. The window has no shadow or colour of its own and never takes the
/// keyboard. Used for the bar that floats over the picker's list.
#[cfg(target_os = "macos")]
pub fn frost(window: &Window, radius: f64) {
    use objc2::{
        class, msg_send,
        rc::{Allocated, Retained},
        runtime::AnyObject,
    };
    use objc2_foundation::NSRect;

    passive(window);
    let Some(view) = native_view(window) else {
        return;
    };
    // SAFETY: as in `install`.
    unsafe {
        let native: *mut AnyObject = msg_send![view, window];
        let host: *mut AnyObject = msg_send![view, superview];
        if native.is_null() || host.is_null() {
            return;
        }
        let clear: *mut AnyObject = msg_send![class!(NSColor), clearColor];
        let _: () = msg_send![native, setHasShadow: false];
        let _: () = msg_send![native, setBackgroundColor: clear];
        let frame: NSRect = msg_send![host, bounds];
        let blur: Allocated<AnyObject> = msg_send![class!(NSVisualEffectView), alloc];
        let blur: Option<Retained<AnyObject>> = msg_send![blur, initWithFrame: frame];
        let Some(blur) = blur else { return };
        // HUD material, always active, blending with what is behind the window.
        let _: () = msg_send![&*blur, setMaterial: 13isize];
        let _: () = msg_send![&*blur, setState: 1isize];
        let _: () = msg_send![&*blur, setBlendingMode: 0isize];
        let _: () = msg_send![&*blur, setWantsLayer: true];
        let layer: *mut AnyObject = msg_send![&*blur, layer];
        if !layer.is_null() {
            let _: () = msg_send![layer, setCornerRadius: radius];
            // The two bottom corners only: the top edge is straight across the list.
            let _: () = msg_send![layer, setMaskedCorners: 3usize];
            let _: () = msg_send![layer, setMasksToBounds: true];
        }
        let _: () = msg_send![host, addSubview: &*blur, positioned: -1isize, relativeTo: view];
        window.on_next_frame(move |_, _| {
            // SAFETY: as in `install`.
            let frame: NSRect = msg_send![host, bounds];
            let _: () = msg_send![&*blur, setFrame: frame];
        });
    }
}

#[cfg(not(target_os = "macos"))]
pub fn native_window(_window: &Window) -> Option<usize> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn adopt(_window: &Window, _child: usize) {}

#[cfg(not(target_os = "macos"))]
pub fn passive(_window: &Window) {}

#[cfg(not(target_os = "macos"))]
pub fn frost(_window: &Window, _radius: f64) {}

#[cfg(not(target_os = "macos"))]
pub fn install(_window: &Window, _radius: f64) {}

#[cfg(not(target_os = "macos"))]
pub fn bare(_window: &Window) {}

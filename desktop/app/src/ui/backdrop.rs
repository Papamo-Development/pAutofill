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

/// Core Graphics' path, only ever handled by pointer.
#[cfg(target_os = "macos")]
#[repr(C)]
struct CGPath {
    _opaque: [u8; 0],
}

// SAFETY: the encoding AppKit gives `CGPathRef`, a pointer to an opaque struct.
#[cfg(target_os = "macos")]
unsafe impl objc2::RefEncode for CGPath {
    const ENCODING_REF: objc2::Encoding =
        objc2::Encoding::Pointer(&objc2::Encoding::Struct("CGPath", &[]));
}

/// Fills this window with the same glass as the picker, cut to the arrow's triangle: `margin`
/// in from the sides and the tip's edge, `lap` in from the edge over the panel. It points up
/// when `up`. The window has no shadow or colour of its own, and clicks pass through.
#[cfg(target_os = "macos")]
pub fn arrow(window: &Window, up: bool, margin: f64, lap: f64) {
    use objc2::{
        class, msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject},
    };
    use objc2_foundation::{NSPoint, NSRect};

    bare(window);
    let Some(view) = native_view(window) else {
        return;
    };
    // SAFETY: as in `install`. The mask's path is copied by the shape layer, and every view
    // and layer made here is retained by the view it is added to.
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
            let _: () = msg_send![&*backdrop, setCornerRadius: 0f64];
        } else {
            // The popover material, as `install` uses.
            let _: () = msg_send![&*backdrop, setMaterial: 6isize];
            let _: () = msg_send![&*backdrop, setState: 1isize];
            let _: () = msg_send![&*backdrop, setBlendingMode: 0isize];
        }
        let _: () = msg_send![&*backdrop, setWantsLayer: true];
        let _: () = msg_send![host, addSubview: &*backdrop, positioned: -1isize, relativeTo: view];
        let shape = move |frame: NSRect| {
            // AppKit's y runs upwards: the tip is at the top for an arrow that points up.
            let height = frame.size.height;
            let (base, tip) = if up {
                (lap, height - margin)
            } else {
                (height - lap, margin)
            };
            let (left, right) = (margin, frame.size.width - margin);
            let path: *mut AnyObject = msg_send![class!(NSBezierPath), bezierPath];
            let _: () = msg_send![path, moveToPoint: NSPoint::new(left, base)];
            let _: () = msg_send![path, lineToPoint: NSPoint::new(frame.size.width / 2., tip)];
            let _: () = msg_send![path, lineToPoint: NSPoint::new(right, base)];
            let _: () = msg_send![path, closePath];
            let cg: *const CGPath = msg_send![path, CGPath];
            let mask: Retained<AnyObject> = msg_send![class!(CAShapeLayer), new];
            let _: () = msg_send![&*mask, setPath: cg];
            mask
        };
        let fit = move |frame: NSRect| {
            let _: () = msg_send![&*backdrop, setFrame: frame];
            let layer: *mut AnyObject = msg_send![&*backdrop, layer];
            if !layer.is_null() {
                let mask = shape(frame);
                let _: () = msg_send![layer, setMask: &*mask];
            }
        };
        fit(frame);
        // As in `install`: fitted again once the window has its final size.
        window.on_next_frame(move |_, _| {
            // SAFETY: as above; the host view outlives the window's first frame.
            let frame: NSRect = msg_send![host, bounds];
            fit(frame);
        });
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

/// How round a panel's corners are. Windows rounds every pop-up the same; the Mac's panels
/// each have a radius of their own.
pub const fn radius(mac: f32) -> f32 {
    if cfg!(target_os = "windows") { 8. } else { mac }
}

/// How round the controls inside a panel are: rows, buttons and the search field.
pub const CONTROL: f32 = if cfg!(target_os = "windows") { 4. } else { 8. };

/// Whether the system draws a material behind a panel. Where it does not (Windows 10), the
/// panel is opened opaque and paints a plain colour of its own.
pub fn has_material() -> bool {
    #[cfg(target_os = "windows")]
    return crate::platform::build() >= 22621;
    #[cfg(not(target_os = "windows"))]
    true
}

/// What a panel's window is opened with so the material shows through what GPUI draws.
pub fn panel() -> gpui_kit::WindowBackgroundAppearance {
    use gpui_kit::WindowBackgroundAppearance as Background;
    if !cfg!(target_os = "windows") {
        Background::Transparent
    } else if has_material() {
        // Opened as Mica, which `install` then swaps for the acrylic of flyouts and menus.
        Background::MicaBackdrop
    } else {
        Background::Opaque
    }
}

#[cfg(target_os = "windows")]
mod win {
    use gpui_kit::Window;
    use std::ffi::c_void;
    use windows::Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Dwm::{
            DWMNCRP_DISABLED, DWMSBT_TRANSIENTWINDOW, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE,
            DWMWA_NCRENDERING_POLICY, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_WINDOW_CORNER_PREFERENCE,
            DWMWCP_DONOTROUND, DWMWCP_ROUND, DwmSetWindowAttribute,
        },
        System::Threading::{AttachThreadInput, GetCurrentThreadId},
        UI::{
            Input::KeyboardAndMouse::SetFocus,
            Shell::{DefSubclassProc, SetWindowSubclass},
            WindowsAndMessaging::{
                GWL_EXSTYLE, GetForegroundWindow, GetWindowLongPtrW, GetWindowThreadProcessId,
                MA_NOACTIVATE, SetForegroundWindow, SetWindowLongPtrW, WM_MOUSEACTIVATE,
                WS_EX_NOACTIVATE,
            },
        },
    };

    fn native(window: &Window) -> Option<HWND> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let handle = HasWindowHandle::window_handle(window).ok()?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return None;
        };
        Some(HWND(handle.hwnd.get() as *mut c_void))
    }

    /// Makes the window a flyout as Windows 11 draws its own: acrylic behind what GPUI
    /// draws, with the system's rounded corners, hairline border and shadow.
    pub fn install(window: &Window, _radius: f64) {
        let Some(native) = native(window) else {
            return;
        };
        let set = |attribute, value: i32| {
            // SAFETY: the window is GPUI's live one, and each attribute set here takes a
            // 32-bit value. Windows 10 does not know them and refuses, which is ignored.
            unsafe {
                let _ = DwmSetWindowAttribute(
                    native,
                    attribute,
                    (&raw const value).cast(),
                    size_of::<i32>() as u32,
                );
            }
        };
        set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0);
        set(DWMWA_SYSTEMBACKDROP_TYPE, DWMSBT_TRANSIENTWINDOW.0);
    }

    /// Makes a window nothing but what GPUI draws in it: square, with no border or shadow
    /// from the system. Used for the picker, which draws its own panel, arrow and shadow.
    pub fn bare(window: &Window) {
        let Some(native) = native(window) else {
            return;
        };
        let set = |attribute, value: u32| {
            // SAFETY: as in `install`.
            unsafe {
                let _ = DwmSetWindowAttribute(
                    native,
                    attribute,
                    (&raw const value).cast(),
                    size_of::<u32>() as u32,
                );
            }
        };
        set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND.0 as u32);
        set(DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE);
        // No shadow or frame drawn outside the client area.
        set(DWMWA_NCRENDERING_POLICY, DWMNCRP_DISABLED.0 as u32);
    }

    /// Brings the window forward with the keyboard. GPUI's own way presses Alt to be allowed
    /// to, which the app in front takes as a press of its own and opens its menu's key tips,
    /// so a code typed into it afterwards goes to the menu. Joining the input of the window in
    /// front for a moment gives the same permission without a key press.
    pub fn take_keyboard(window: &Window) {
        let Some(native) = native(window) else {
            return;
        };
        // SAFETY: plain window calls on GPUI's live window from its own thread; the input
        // queues are joined only for the call in between and always separated again.
        unsafe {
            if SetForegroundWindow(native).as_bool() {
                return;
            }
            let mine = GetCurrentThreadId();
            let theirs = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let joined =
                theirs != 0 && theirs != mine && AttachThreadInput(mine, theirs, true).as_bool();
            let _ = SetForegroundWindow(native);
            let _ = SetFocus(Some(native));
            if joined {
                let _ = AttachThreadInput(mine, theirs, false);
            }
        }
    }

    /// Keeps a click in this window from taking the keyboard away from the window that has
    /// it.
    pub fn passive(window: &Window) {
        let Some(native) = native(window) else {
            return;
        };
        // SAFETY: the window is GPUI's live one, on its own thread. The subclass procedure
        // lives as long as the program and goes with the window when it is destroyed.
        unsafe {
            let style = GetWindowLongPtrW(native, GWL_EXSTYLE);
            SetWindowLongPtrW(native, GWL_EXSTYLE, style | WS_EX_NOACTIVATE.0 as isize);
            let _ = SetWindowSubclass(native, Some(stay_passive), 1, 0);
        }
    }

    /// GPUI answers every click by taking the keyboard; this answers first.
    unsafe extern "system" fn stay_passive(
        window: HWND,
        message: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if message == WM_MOUSEACTIVATE {
            return LRESULT(MA_NOACTIVATE as isize);
        }
        // SAFETY: passes on exactly what this procedure was called with.
        unsafe { DefSubclassProc(window, message, wparam, lparam) }
    }
}
#[cfg(target_os = "windows")]
pub use win::{bare, install, passive, take_keyboard};

/// Only Windows needs asking: elsewhere a window opened with focus has the keyboard.
#[cfg(not(target_os = "windows"))]
pub fn take_keyboard(_window: &Window) {}

#[cfg(not(target_os = "macos"))]
pub fn native_window(_window: &Window) -> Option<usize> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn adopt(_window: &Window, _child: usize) {}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn passive(_window: &Window) {}

#[cfg(not(target_os = "macos"))]
pub fn frost(_window: &Window, _radius: f64) {}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn install(_window: &Window, _radius: f64) {}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn bare(_window: &Window) {}

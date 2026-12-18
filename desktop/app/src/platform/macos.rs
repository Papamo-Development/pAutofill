use core_graphics::{
    event::{CGEvent, CGEventTapLocation},
    event_source::{CGEventSource, CGEventSourceStateID},
};
use std::time::Duration;

pub mod tray;

unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const std::ffi::c_void) -> bool;
}

pub fn can_type() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Types text into the app in front, one character at a time.
pub fn type_text(text: &str) {
    send_text(text, |event| event.post(CGEventTapLocation::HID));
}

pub fn type_into(pid: i32, text: &str) {
    send_text(text, |event| event.post_to_pid(pid));
}

fn send_text(text: &str, post: impl Fn(&CGEvent)) {
    let Ok(source) = CGEventSource::new(CGEventSourceStateID::HIDSystemState) else {
        return;
    };
    for ch in text.chars() {
        for down in [true, false] {
            if let Ok(event) = CGEvent::new_keyboard_event(source.clone(), 0, down) {
                event.set_string(&ch.to_string());
                post(&event);
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}

/// A rectangle on screen in points, measured from the top left of the main display.
#[derive(Clone, Copy, Debug)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    /// Zero when only the text cursor is known.
    #[allow(dead_code)]
    pub width: f64,
    pub height: f64,
}

mod ax {
    use core_foundation::base::{CFRelease, CFTypeRef, TCFType};
    use core_foundation::string::{CFString, CFStringRef};
    use std::ffi::c_void;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Point {
        pub x: f64,
        pub y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Size {
        pub width: f64,
        pub height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    pub struct Rect {
        pub origin: Point,
        pub size: Size,
    }
    pub const POINT: u32 = 1;
    pub const SIZE: u32 = 2;
    pub const RECT: u32 = 3;

    #[link(name = "ApplicationServices", kind = "framework")]
    unsafe extern "C" {
        fn AXUIElementCreateSystemWide() -> CFTypeRef;
        fn AXUIElementCreateApplication(pid: i32) -> CFTypeRef;
        fn AXUIElementCopyAttributeValue(
            element: CFTypeRef,
            attribute: CFStringRef,
            value: *mut CFTypeRef,
        ) -> i32;
        fn AXUIElementCopyParameterizedAttributeValue(
            element: CFTypeRef,
            attribute: CFStringRef,
            parameter: CFTypeRef,
            value: *mut CFTypeRef,
        ) -> i32;
        fn AXUIElementSetAttributeValue(
            element: CFTypeRef,
            attribute: CFStringRef,
            value: CFTypeRef,
        ) -> i32;
        fn AXValueGetValue(value: CFTypeRef, kind: u32, out: *mut c_void) -> bool;
    }

    /// An owned Core Foundation value, released when dropped.
    pub struct Owned(CFTypeRef);
    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the pointer came from a Copy or Create function and is released once.
            unsafe { CFRelease(self.0) }
        }
    }

    pub fn system() -> Option<Owned> {
        // SAFETY: takes no arguments and returns an owned element or null.
        let element = unsafe { AXUIElementCreateSystemWide() };
        (!element.is_null()).then(|| Owned(element))
    }

    /// The accessibility element of a running app.
    pub fn app(pid: i32) -> Option<Owned> {
        // SAFETY: takes a process id by value and returns an owned element or null.
        let element = unsafe { AXUIElementCreateApplication(pid) };
        (!element.is_null()).then(|| Owned(element))
    }

    impl Owned {
        pub fn same(&self, other: &Self) -> bool {
            // SAFETY: both owned references outlive the comparison.
            unsafe { core_foundation::base::CFEqual(self.0, other.0) != 0 }
        }

        pub fn attribute(&self, name: &'static str) -> Option<Owned> {
            let name = CFString::from_static_string(name);
            let mut value: CFTypeRef = std::ptr::null();
            // SAFETY: the element and attribute name are live for the call, and `value` is a
            // valid place for the result, which the caller then owns.
            let status = unsafe {
                AXUIElementCopyAttributeValue(self.0, name.as_concrete_TypeRef(), &raw mut value)
            };
            if std::env::var_os("PAUTOFILL_DEBUG").is_some() {
                eprintln!("ax {name} -> {status}");
            }
            (status == 0 && !value.is_null()).then(|| Owned(value))
        }
        pub fn parameterized(&self, name: &'static str, parameter: &Owned) -> Option<Owned> {
            let name = CFString::from_static_string(name);
            let mut value: CFTypeRef = std::ptr::null();
            // SAFETY: as in `attribute`; the parameter is a live value this process owns.
            let status = unsafe {
                AXUIElementCopyParameterizedAttributeValue(
                    self.0,
                    name.as_concrete_TypeRef(),
                    parameter.0,
                    &raw mut value,
                )
            };
            (status == 0 && !value.is_null()).then(|| Owned(value))
        }
        /// The value as text, when it is a string.
        pub fn text(&self) -> Option<String> {
            use core_foundation::base::CFGetTypeID;
            // SAFETY: the value is live, and it is only read as a string after its type is
            // checked; the get rule leaves this wrapper's own reference in place.
            unsafe {
                (CFGetTypeID(self.0) == CFString::type_id())
                    .then(|| CFString::wrap_under_get_rule(self.0.cast()).to_string())
            }
        }
        /// Sets a boolean attribute to true; apps that do not know it ignore the request.
        pub fn enable(&self, name: &'static str) {
            use core_foundation::boolean::CFBoolean;
            let name = CFString::from_static_string(name);
            // SAFETY: the element, name and value are all live for the call.
            unsafe {
                AXUIElementSetAttributeValue(
                    self.0,
                    name.as_concrete_TypeRef(),
                    CFBoolean::true_value().as_CFTypeRef(),
                );
            }
        }
        /// Reads an `AXValue` of the given kind into `T`, which must be that kind's C type.
        pub fn value<T: Default>(&self, kind: u32) -> Option<T> {
            let mut out = T::default();
            // SAFETY: callers pair each kind with its matching `repr(C)` type, and
            // AXValueGetValue returns false without writing when the value is another kind.
            let ok = unsafe { AXValueGetValue(self.0, kind, (&raw mut out).cast()) };
            ok.then_some(out)
        }
    }
}

/// Where the text cursor of the focused field is, or failing that the field itself. Needs
/// Accessibility permission, and the app in front has to report it; many do not.
pub fn focused_field() -> Option<ScreenRect> {
    // For screenshots: `PAUTOFILL_AT=x,y,height` stands in for the text cursor.
    if let Ok(at) = std::env::var("PAUTOFILL_AT") {
        let mut parts = at
            .split(',')
            .filter_map(|part| part.trim().parse::<f64>().ok());
        if let (Some(x), Some(y), Some(height)) = (parts.next(), parts.next(), parts.next()) {
            return Some(ScreenRect {
                x,
                y,
                width: 0.,
                height,
            });
        }
    }
    if !can_type() {
        return None;
    }
    if let Some(found) = read_field() {
        return Some(found);
    }
    // Chromium and Electron apps build their accessibility tree only when asked. Ask, give the
    // app a moment, and look again; the tree stays on for later presses.
    let app = front_app()?;
    app.enable("AXManualAccessibility");
    app.enable("AXEnhancedUserInterface");
    std::thread::sleep(Duration::from_millis(150));
    read_field()
}

/// The app in front, asked by process id: the system-wide element often has no answer.
fn front_app() -> Option<ax::Owned> {
    frontmost_pid()
        .and_then(ax::app)
        .or_else(|| ax::system()?.attribute("AXFocusedApplication"))
}

fn read_field() -> Option<ScreenRect> {
    let field = front_app()
        .and_then(|app| app.attribute("AXFocusedUIElement"))
        .or_else(|| ax::system()?.attribute("AXFocusedUIElement"));
    let field = field?;
    // Only something text goes into counts; a focused button or list is not a place to point.
    let role = field
        .attribute("AXRole")
        .and_then(|role| role.text())
        .unwrap_or_default();
    let page = role == "AXWebArea";
    if !page
        && !["AXTextField", "AXTextArea", "AXComboBox", "AXSearchField"].contains(&role.as_str())
    {
        return None;
    }
    let caret = field
        .attribute("AXSelectedTextRange")
        .and_then(|range| field.parameterized("AXBoundsForRange", &range))
        .and_then(|bounds| bounds.value::<ax::Rect>(ax::RECT))
        // Some apps answer with an empty rectangle at the origin when they cannot tell.
        .filter(|rect| rect.size.height > 0. && (rect.origin.x != 0. || rect.origin.y != 0.));
    let frame = field
        .attribute("AXPosition")
        .and_then(|v| v.value::<ax::Point>(ax::POINT))
        .zip(
            field
                .attribute("AXSize")
                .and_then(|v| v.value::<ax::Size>(ax::SIZE)),
        );
    // Some apps, Electron ones among them, report a stale cursor somewhere outside the field.
    let caret = caret.filter(|rect| {
        frame.is_none_or(|(origin, size)| {
            let (x, y) = (rect.origin.x, rect.origin.y + rect.size.height / 2.);
            x >= origin.x - 2.
                && x <= origin.x + size.width + 2.
                && y >= origin.y - 2.
                && y <= origin.y + size.height + 2.
        })
    });
    if std::env::var_os("PAUTOFILL_DEBUG").is_some() {
        eprintln!(
            "caret {:?} frame {:?}",
            caret.map(|r| (r.origin.x, r.origin.y, r.size.height)),
            frame.map(|(o, s)| (o.x, o.y, s.width, s.height))
        );
    }
    let rect = match (caret, frame) {
        (Some(rect), _) => rect,
        // A whole page or document rather than a field says nothing about where to point.
        (None, Some((origin, size))) if !page && size.height <= 160. => ax::Rect { origin, size },
        _ => return None,
    };
    (rect.size.height > 0.).then_some(ScreenRect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    })
}

/// Where the pointer is, for when the focused field cannot be found.
pub fn pointer() -> Option<ScreenRect> {
    let source = CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok()?;
    let at = CGEvent::new(source).ok()?.location();
    Some(ScreenRect {
        x: at.x,
        y: at.y,
        width: 0.,
        height: 0.,
    })
}

/// The process id of the app in front, the one whose field the picker is for.
pub fn frontmost_pid() -> Option<i32> {
    use objc2::{class, msg_send, runtime::AnyObject};
    // SAFETY: documented AppKit selectors with matching types; both objects may be nil.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return None;
        }
        let app: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if app.is_null() {
            return None;
        }
        let pid: i32 = msg_send![app, processIdentifier];
        (pid > 0).then_some(pid)
    }
}

/// The bundle identifier of the app in front: the context authenticator use is remembered
/// under, so each app lists the entries used in it first.
pub fn frontmost_app() -> Option<String> {
    use objc2::{class, msg_send, runtime::AnyObject};
    // SAFETY: documented AppKit selectors with matching types; any of the objects may be nil,
    // and the UTF-8 pointer is read before the string it belongs to can go away.
    unsafe {
        let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
        if workspace.is_null() {
            return None;
        }
        let app: *mut AnyObject = msg_send![workspace, frontmostApplication];
        if app.is_null() {
            return None;
        }
        let name: *mut AnyObject = msg_send![app, bundleIdentifier];
        if name.is_null() {
            return None;
        }
        let text: *const std::ffi::c_char = msg_send![name, UTF8String];
        (!text.is_null()).then(|| {
            std::ffi::CStr::from_ptr(text)
                .to_string_lossy()
                .into_owned()
        })
    }
}

/// The keyboard destination from before either Touch ID or the picker took focus.
pub struct Front {
    pid: Option<i32>,
    window: Option<ax::Owned>,
    field: Option<ax::Owned>,
}

pub fn front() -> Front {
    let pid = frontmost_pid();
    let app = pid.and_then(ax::app);
    Front {
        pid,
        window: app
            .as_ref()
            .and_then(|app| app.attribute("AXFocusedWindow")),
        field: app.and_then(|app| app.attribute("AXFocusedUIElement")),
    }
}

impl Front {
    pub fn activate(&self) -> Option<i32> {
        use objc2::{class, msg_send, runtime::AnyObject};
        let pid = self.pid?;
        // SAFETY: AppKit looks up a live application by pid. The object is used immediately.
        unsafe {
            let app: *mut AnyObject = msg_send![class!(NSRunningApplication), runningApplicationWithProcessIdentifier: pid];
            if app.is_null() {
                return None;
            }
            let picker: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
            let can_yield: bool =
                msg_send![picker, respondsToSelector: objc2::sel!(yieldActivationToApplication:)];
            let requested: bool = if can_yield {
                let (): () = msg_send![picker, yieldActivationToApplication: app];
                let current: *mut AnyObject =
                    msg_send![class!(NSRunningApplication), currentApplication];
                msg_send![app, activateFromApplication: current, options: 0usize]
            } else {
                // NSApplicationActivateIgnoringOtherApps on macOS 13.
                msg_send![app, activateWithOptions: 2usize]
            };
            if !requested && frontmost_pid() != Some(pid) {
                return None;
            }
        }
        Some(pid)
    }

    /// Activation and accessibility focus changes can take several run-loop turns.
    pub fn restore_field(&self, pid: i32) -> bool {
        if frontmost_pid() != Some(pid) {
            return false;
        }
        let Some(app) = ax::app(pid) else {
            return false;
        };
        for (saved, attribute, focus) in [
            (&self.window, "AXFocusedWindow", "AXMain"),
            (&self.field, "AXFocusedUIElement", "AXFocused"),
        ] {
            if let Some(saved) = saved
                && !app
                    .attribute(attribute)
                    .is_some_and(|current| saved.same(&current))
            {
                saved.enable(focus);
                return false;
            }
        }
        true
    }
}

/// Asks macOS to let pAutofill type: shows the system's own request and opens the
/// Accessibility pane of System Settings, where pAutofill is switched on.
pub fn request_typing_permission() {
    use core_foundation::{
        base::TCFType as _, boolean::CFBoolean, dictionary::CFDictionary, string::CFString,
    };
    if !can_type() {
        // A switch left on from an earlier copy of the app no longer counts, and macOS will
        // neither honour it nor ask again while it is there. Clearing pAutofill's own entry
        // lets the request below start afresh.
        let _ = std::process::Command::new("/usr/bin/tccutil")
            .args(["reset", "Accessibility", "dev.papamo.pautofill"])
            .status();
        let ask = CFDictionary::from_CFType_pairs(&[(
            CFString::from_static_string("AXTrustedCheckOptionPrompt"),
            CFBoolean::true_value(),
        )]);
        // SAFETY: the dictionary is a live CFDictionary for the length of the call.
        unsafe { AXIsProcessTrustedWithOptions(ask.as_concrete_TypeRef().cast()) };
    }
    let _ = std::process::Command::new("/usr/bin/open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

/// The `pAutofill.app` this copy runs from, if it can replace it: an app bundle in a folder
/// it may write to, so not one opened straight from the disk image.
fn own_bundle() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    // …/pAutofill.app/Contents/MacOS/pautofill
    let app = exe.parent()?.parent()?.parent()?.to_path_buf();
    // A copy pAutofill cannot replace: one opened from its disk image, which is read-only, or
    // one macOS runs from a hidden read-only folder after it was opened straight from Downloads
    // (App Translocation). Copies on other drives under /Volumes update like any other; the
    // write check below turns away the read-only ones.
    if app.extension()? != "app"
        || app
            .components()
            .any(|part| part.as_os_str() == "AppTranslocation")
    {
        return None;
    }
    let folder = app.parent()?;
    let probe = folder.join(".pAutofill-update-probe");
    std::fs::create_dir(&probe).ok()?;
    let _ = std::fs::remove_dir(&probe);
    Some(app)
}

// SMAppService, which opens apps at login and lists them in System Settings › Login Items.
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// This app's entry in the login items, on macOS 13 and later, for an app in a bundle.
fn login_service() -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    use objc2::{msg_send, runtime::AnyClass};
    std::env::current_exe()
        .ok()?
        .ancestors()
        .any(|folder| folder.extension().is_some_and(|ext| ext == "app"))
        .then_some(())?;
    let class = AnyClass::get(c"SMAppService")?;
    // SAFETY: `mainAppService` is a class property returning the shared service object.
    unsafe { msg_send![class, mainAppService] }
}

/// Whether pAutofill opens at login, as System Settings has it; `None` where that cannot be
/// set from here.
pub fn opens_at_login() -> Option<bool> {
    use objc2::msg_send;
    let service = login_service()?;
    // SAFETY: `status` is an NSInteger property. 1 is enabled, 2 waiting for approval in
    // System Settings, which still counts as on.
    let status: isize = unsafe { msg_send![&*service, status] };
    Some(matches!(status, 1 | 2))
}

/// Whether the system opened pAutofill as a login item. Login items open with no arguments,
/// so this reads the launch's Apple event instead. Only answers while the app is finishing
/// its launch.
pub fn launched_at_login() -> bool {
    use objc2::{msg_send, rc::Retained, runtime::AnyClass, runtime::AnyObject};
    let code = |four: &[u8; 4]| u32::from_be_bytes(*four);
    let Some(class) = AnyClass::get(c"NSAppleEventManager") else {
        return false;
    };
    // SAFETY: `sharedAppleEventManager` returns the shared manager, `currentAppleEvent` the
    // event being handled or nil, `eventID` and `enumCodeValue` are four-character codes and
    // `paramDescriptorForKeyword:` returns a descriptor or nil.
    unsafe {
        let manager: Option<Retained<AnyObject>> = msg_send![class, sharedAppleEventManager];
        let Some(manager) = manager else {
            return false;
        };
        let event: Option<Retained<AnyObject>> = msg_send![&*manager, currentAppleEvent];
        let Some(event) = event else {
            return false;
        };
        let id: u32 = msg_send![&*event, eventID];
        if id != code(b"oapp") {
            return false;
        }
        let property: Option<Retained<AnyObject>> =
            msg_send![&*event, paramDescriptorForKeyword: code(b"prdt")];
        property.is_some_and(|property| {
            let value: u32 = msg_send![&*property, enumCodeValue];
            value == code(b"lgit")
        })
    }
}

/// Adds pAutofill to the login items, or takes it out.
pub fn set_open_at_login(on: bool) -> Result<(), String> {
    use objc2::{msg_send, runtime::AnyObject};
    let service = login_service().ok_or("Open at login needs macOS 13 or later.")?;
    let mut error: *mut AnyObject = std::ptr::null_mut();
    // SAFETY: both selectors take an `NSError **` and return a BOOL.
    let done: bool = unsafe {
        if on {
            msg_send![&*service, registerAndReturnError: &mut error]
        } else {
            msg_send![&*service, unregisterAndReturnError: &mut error]
        }
    };
    if done || (!on && opens_at_login() == Some(false)) {
        Ok(())
    } else {
        Err("macOS did not allow it. Check System Settings › General › Login Items.".into())
    }
}

/// Whether this copy can install an update over itself.
pub fn can_replace_self() -> bool {
    own_bundle().is_some()
}

/// Installs the app from a downloaded, checked disk image: copies it out next to this one and
/// checks its signature and identity while this copy still runs, so a bad image changes
/// nothing. Then a small script waits for this copy to quit, swaps the two and opens the new
/// one, in the background or, when `show` is set, with Settings.
pub fn install_update(image: &std::path::Path, show: bool) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let app = own_bundle().ok_or("pAutofill cannot replace itself where it is")?;
    let folder = app.parent().ok_or("no folder")?;
    let staged = folder.join(".pAutofill.app.update");
    let mount = std::env::temp_dir().join("pautofill-update-mount");
    let _ = std::fs::remove_dir_all(&staged);
    let _ = Command::new("/usr/bin/hdiutil")
        .args(["detach", "-quiet", "-force"])
        .arg(&mount)
        .status();
    std::fs::create_dir_all(&mount).map_err(|e| e.to_string())?;
    let run = |command: &mut Command, what: &str| -> Result<(), String> {
        let ok = command
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success());
        if ok {
            Ok(())
        } else {
            Err(format!("could not {what}"))
        }
    };
    run(
        Command::new("/usr/bin/hdiutil")
            .args([
                "attach",
                "-nobrowse",
                "-readonly",
                "-noautoopen",
                "-mountpoint",
            ])
            .arg(&mount)
            .arg(image),
        "open the update's disk image",
    )?;
    let copied = run(
        Command::new("/usr/bin/ditto")
            .arg(mount.join("pAutofill.app"))
            .arg(&staged),
        "copy the new version",
    );
    let _ = Command::new("/usr/bin/hdiutil")
        .args(["detach", "-quiet", "-force"])
        .arg(&mount)
        .status();
    let _ = std::fs::remove_dir(&mount);
    copied?;
    let checked = run(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&staged),
        "check the new version's signature",
    )
    .and_then(|()| {
        let id = Command::new("/usr/bin/defaults")
            .arg("read")
            .arg(staged.join("Contents/Info"))
            .arg("CFBundleIdentifier")
            .output()
            .map_err(|e| e.to_string())?;
        if String::from_utf8_lossy(&id.stdout).trim() == "dev.papamo.pautofill" {
            Ok(())
        } else {
            Err("the update is not pAutofill".into())
        }
    });
    if let Err(why) = checked {
        let _ = std::fs::remove_dir_all(&staged);
        return Err(why);
    }
    // Waits for this copy to quit, puts the new one in its place (or the old one back if that
    // fails), and opens whichever is there.
    let script = r#"
        while kill -0 "$1" 2>/dev/null; do sleep 0.2; done
        old="$2.old"
        rm -rf "$old"
        if mv "$2" "$old"; then
          if mv "$3" "$2"; then rm -rf "$old"; else mv "$old" "$2"; fi
        fi
        rm -rf "$3" "$5"
        /usr/bin/open -n "$2" --args "$4"
    "#;
    Command::new("/bin/sh")
        .args(["-c", script, "pautofill-update"])
        .arg(std::process::id().to_string())
        .arg(&app)
        .arg(&staged)
        .arg(if show { "settings" } else { "--background" })
        .arg(image.parent().unwrap_or(image))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(drop)
        .map_err(|e| format!("could not start the installer: {e}"))
}

// The screen lock and the system's own check of who is at the computer, for pAutofill's lock.
#[link(name = "LocalAuthentication", kind = "framework")]
unsafe extern "C" {}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSessionCopyCurrentDictionary() -> core_foundation::dictionary::CFDictionaryRef;
}

/// Whether the screen is locked now.
pub fn screen_locked() -> bool {
    use core_foundation::{
        base::{CFType, TCFType},
        boolean::CFBoolean,
        dictionary::CFDictionary,
        string::CFString,
    };
    // SAFETY: returns a new dictionary we own, or null outside a graphical session.
    let raw = unsafe { CGSessionCopyCurrentDictionary() };
    if raw.is_null() {
        return false;
    }
    // SAFETY: `raw` is a non-null CFDictionary from a Copy function.
    let session: CFDictionary<CFString, CFType> =
        unsafe { CFDictionary::wrap_under_create_rule(raw) };
    session
        .find(CFString::from_static_string("CGSSessionScreenIsLocked"))
        .and_then(|value| value.downcast::<CFBoolean>())
        .is_some_and(bool::from)
}

/// `LAPolicyDeviceOwnerAuthenticationWithBiometrics` and `LAPolicyDeviceOwnerAuthentication`.
const BIOMETRICS: isize = 1;
const OWNER: isize = 2;

fn auth_context() -> Option<objc2::rc::Retained<objc2::runtime::AnyObject>> {
    use objc2::{msg_send, runtime::AnyClass};
    let class = AnyClass::get(c"LAContext")?;
    // SAFETY: `new` returns a fresh LAContext.
    unsafe { msg_send![class, new] }
}

/// What the quicker unlock is called here, when this Mac can use it: "Touch ID".
pub fn quick_unlock() -> Option<&'static str> {
    use objc2::{msg_send, runtime::AnyObject};
    let context = auth_context()?;
    // SAFETY: `canEvaluatePolicy:error:` takes an NSInteger and an optional NSError**.
    let can: bool = unsafe {
        msg_send![&*context, canEvaluatePolicy: BIOMETRICS, error: std::ptr::null_mut::<*mut AnyObject>()]
    };
    can.then_some("Touch ID")
}

/// Asks the system who is at the computer: Touch ID only when `quick`, otherwise Touch ID or
/// the Mac's own password. Answers true once confirmed.
pub fn confirm_owner(reason: &str, quick: bool) -> futures_channel::oneshot::Receiver<bool> {
    use block2::RcBlock;
    use objc2::{
        msg_send,
        runtime::{AnyObject, Bool},
    };
    use objc2_foundation::NSString;
    let (tx, rx) = futures_channel::oneshot::channel();
    let Some(context) = auth_context() else {
        let _ = tx.send(false);
        return rx;
    };
    let tx = std::sync::Mutex::new(Some(tx));
    // The context goes in the reply so it lives until the system answers.
    let held = context.clone();
    let reply = RcBlock::new(move |done: Bool, _error: *mut AnyObject| {
        let _ = &held;
        if let Some(tx) = tx.lock().ok().and_then(|mut tx| tx.take()) {
            let _ = tx.send(done.as_bool());
        }
    });
    let reason = NSString::from_str(reason);
    let policy = if quick { BIOMETRICS } else { OWNER };
    // SAFETY: `evaluatePolicy:localizedReason:reply:` takes an NSInteger, an NSString and a
    // block `void (^)(BOOL, NSError *)`, which it calls once on some queue.
    unsafe {
        let _: () = msg_send![
            &*context,
            evaluatePolicy: policy,
            localizedReason: &*reason,
            reply: &*reply
        ];
    }
    rx
}

/// Whether macOS can confirm who is at the computer: Touch ID or the Mac's password, which
/// every Mac account has.
pub fn can_confirm_owner() -> bool {
    use objc2::{msg_send, runtime::AnyObject};
    auth_context().is_some_and(|context| {
        // SAFETY: as in `quick_unlock`.
        unsafe {
            msg_send![&*context, canEvaluatePolicy: OWNER, error: std::ptr::null_mut::<*mut AnyObject>()]
        }
    })
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
}

/// A picture of each display, to find a QR code on. macOS asks once for Screen Recording; until
/// it is allowed the pictures would hold only the desktop, so this says how to allow it.
pub fn capture_screens() -> Result<Vec<image::DynamicImage>, String> {
    // SAFETY: both take nothing and only report or ask for the permission.
    if !unsafe { CGPreflightScreenCaptureAccess() } {
        unsafe { CGRequestScreenCaptureAccess() };
        return Err(
            "Allow pAutofill under System Settings → Privacy & Security → Screen & \
                    System Audio Recording, then scan again."
                .to_owned(),
        );
    }
    let dir = std::env::temp_dir().join(format!("pautofill-scan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|_| "Could not take a picture of the screen.")?;
    // One file per display, up to six; `-x` keeps it silent.
    let files: Vec<_> = (0..6).map(|n| dir.join(format!("{n}.png"))).collect();
    let taken = std::process::Command::new("/usr/sbin/screencapture")
        .arg("-x")
        .arg("-t")
        .arg("png")
        .args(&files)
        .status();
    let screens: Vec<_> = files
        .iter()
        .filter_map(|file| std::fs::read(file).ok())
        .filter_map(|bytes| image::load_from_memory(&bytes).ok())
        .collect();
    let _ = std::fs::remove_dir_all(&dir);
    if taken.is_err() || screens.is_empty() {
        return Err("Could not take a picture of the screen.".to_owned());
    }
    Ok(screens)
}

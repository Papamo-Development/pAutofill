//! Windows: codes are typed with `SendInput`, and the text cursor is found through whichever
//! of the system caret, UI Automation and MSAA the app in front answers.
pub mod tray;

use std::time::Duration;
use windows::Win32::{
    Foundation::{CloseHandle, HWND, POINT},
    Graphics::{
        Dwm::DwmGetColorizationColor,
        Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromPoint},
    },
    System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    },
    UI::{
        Accessibility::{IUIAutomation, IUIAutomationElement},
        HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
        Input::KeyboardAndMouse::{
            INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP,
            KEYEVENTF_UNICODE, SendInput, VIRTUAL_KEY,
        },
        WindowsAndMessaging::{
            GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId, SetForegroundWindow,
        },
    },
};

/// Windows lets any app type into another without asking.
pub fn can_type() -> bool {
    true
}

/// Nothing to ask for on Windows.
pub fn request_typing_permission() {}

/// Submits the text as one batch of Unicode keyboard events.
pub fn type_text(text: &str) {
    let keys: Vec<_> = text
        .encode_utf16()
        .flat_map(|unit| {
            let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: VIRTUAL_KEY(0),
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | flags,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)]
        })
        .collect();
    // One input batch keeps the characters together in the system input stream.
    unsafe { SendInput(&keys, size_of::<INPUT>() as i32) };
}

/// A rectangle on screen in the toolkit's points: pixels divided by the scale of the display
/// it is on.
#[derive(Clone, Copy, Debug)]
pub struct ScreenRect {
    pub x: f64,
    pub y: f64,
    /// Zero when only the text cursor is known.
    #[allow(dead_code)]
    pub width: f64,
    pub height: f64,
}

/// A rectangle on screen in pixels, as Windows reports it to a DPI-aware app.
#[derive(Clone, Copy, Debug)]
struct PixelRect {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl PixelRect {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.left - 2.
            && x <= self.left + self.width + 2.
            && y >= self.top - 2.
            && y <= self.top + self.height + 2.
    }
    fn in_points(self) -> ScreenRect {
        let at = POINT {
            x: self.left as i32,
            y: self.top as i32,
        };
        let (mut dpi, mut vertical) = (96_u32, 96_u32);
        // SAFETY: both calls take plain values and valid places for their results; a failed
        // lookup leaves the standard 96 dots per inch in place.
        unsafe {
            let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &raw mut dpi, &raw mut vertical);
        }
        let scale = f64::from(dpi.max(1)) / 96.;
        ScreenRect {
            x: self.left / scale,
            y: self.top / scale,
            width: self.width / scale,
            height: self.height / scale,
        }
    }
}

mod caret {
    use super::PixelRect;
    use std::{ffi::c_void, time::Duration};
    use windows::{
        Win32::{
            Foundation::{HWND, POINT},
            Graphics::Gdi::ClientToScreen,
            System::{
                Com::{
                    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
                    CoUninitialize, SAFEARRAY,
                },
                Ole::{SafeArrayAccessData, SafeArrayDestroy, SafeArrayUnaccessData},
                Variant::VARIANT,
            },
            UI::{
                Accessibility::{
                    AccessibleObjectFromWindow, CUIAutomation, IAccessible, IUIAutomation,
                    IUIAutomationElement, IUIAutomationTextPattern, IUIAutomationTextPattern2,
                    IUIAutomationTextRange, TextPatternRangeEndpoint_Start, TextUnit_Character,
                    UIA_ComboBoxControlTypeId, UIA_DocumentControlTypeId, UIA_EditControlTypeId,
                    UIA_TextPattern2Id, UIA_TextPatternId,
                },
                WindowsAndMessaging::{
                    GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId,
                    OBJID_CARET,
                },
            },
        },
        core::{BOOL, Interface as _},
    };

    /// COM on this thread, for as long as the value lives.
    pub(super) struct Com;
    impl Com {
        pub(super) fn start() -> Option<Self> {
            // SAFETY: plain initialisation of a thread nothing else has set up; it is undone
            // in `drop` only when it succeeded.
            unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }
                .is_ok()
                .then(|| Self)
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: pairs with the successful CoInitializeEx in `start`.
            unsafe { CoUninitialize() };
        }
    }

    /// Where the text cursor of the focused field is, or failing that the field itself.
    pub fn find() -> Option<PixelRect> {
        // SAFETY: takes no arguments; the answer may be null.
        let window = unsafe { GetForegroundWindow() };
        if window.is_invalid() {
            return None;
        }
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: the window handle is only looked up, and `gui` is a valid structure with
        // its size filled in.
        let known = unsafe {
            let thread = GetWindowThreadProcessId(window, None);
            GetGUIThreadInfo(thread, &raw mut gui).is_ok()
        };
        // Apps built on the system's own text boxes keep a system caret, which costs nothing
        // to read.
        if known && let Some(caret) = system_caret(&gui) {
            return Some(caret);
        }
        let focus = if known && !gui.hwndFocus.is_invalid() {
            gui.hwndFocus
        } else {
            window
        };
        let _com = Com::start()?;
        for attempt in 0..2 {
            let (caret, field) = automation().unwrap_or_default();
            let inside = |caret: &PixelRect| {
                // Some apps report a stale cursor somewhere outside the field.
                field.is_none_or(|(frame, _)| {
                    frame.contains(caret.left, caret.top + caret.height / 2.)
                })
            };
            if let Some(caret) = caret.filter(inside) {
                return Some(caret);
            }
            if let Some(caret) = accessible_caret(focus).filter(inside) {
                return Some(caret);
            }
            // A whole page or document rather than a field says nothing about where to point.
            if let Some((frame, true)) = field
                && frame.height > 0.
                && frame.height <= 240.
            {
                return Some(frame);
            }
            // Chromium and Electron apps build their accessibility tree only once asked. The
            // lookups above asked; give the app a moment and look again.
            if attempt == 0 {
                std::thread::sleep(Duration::from_millis(150));
            }
        }
        None
    }

    fn system_caret(gui: &GUITHREADINFO) -> Option<PixelRect> {
        let caret = gui.rcCaret;
        if gui.hwndCaret.is_invalid() || caret.bottom <= caret.top {
            return None;
        }
        let mut corner = POINT {
            x: caret.left,
            y: caret.top,
        };
        // SAFETY: the window is only used to translate the point, which is a valid place.
        unsafe { ClientToScreen(gui.hwndCaret, &raw mut corner) }
            .as_bool()
            .then(|| PixelRect {
                left: f64::from(corner.x),
                top: f64::from(corner.y),
                width: 0.,
                height: f64::from(caret.bottom - caret.top),
            })
    }

    /// The caret as MSAA reports it, which browsers answer for their pages.
    fn accessible_caret(window: HWND) -> Option<PixelRect> {
        let mut caret: Option<IAccessible> = None;
        // SAFETY: `caret` is a valid place for an interface pointer of the type named by the
        // identifier passed with it.
        unsafe {
            AccessibleObjectFromWindow(
                window,
                OBJID_CARET.0 as u32,
                &IAccessible::IID,
                (&raw mut caret).cast::<*mut c_void>(),
            )
        }
        .ok()?;
        let caret = caret?;
        let (mut left, mut top, mut width, mut height) = (0, 0, 0, 0);
        // SAFETY: the four places are valid, and child 0 is the object itself.
        unsafe {
            caret.accLocation(
                &raw mut left,
                &raw mut top,
                &raw mut width,
                &raw mut height,
                &VARIANT::from(0_i32),
            )
        }
        .ok()?;
        // An empty rectangle at the origin is how apps say they cannot tell.
        (height > 0 && (left != 0 || top != 0)).then(|| PixelRect {
            left: f64::from(left),
            top: f64::from(top),
            width: 0.,
            height: f64::from(height),
        })
    }

    /// From UI Automation: the text cursor of the focused element, and the element's own
    /// frame with whether it is a field text goes into.
    #[allow(clippy::type_complexity)]
    fn automation() -> Option<(Option<PixelRect>, Option<(PixelRect, bool)>)> {
        // SAFETY: COM is running on this thread, and every call below is a documented method
        // on a live interface.
        unsafe {
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let element = automation.GetFocusedElement().ok()?;
            let kind = element.CurrentControlType().ok()?;
            let page = kind == UIA_DocumentControlTypeId;
            let field = kind == UIA_EditControlTypeId || kind == UIA_ComboBoxControlTypeId;
            let frame = element.CurrentBoundingRectangle().ok().map(|rect| {
                let frame = PixelRect {
                    left: f64::from(rect.left),
                    top: f64::from(rect.top),
                    width: f64::from(rect.right - rect.left),
                    height: f64::from(rect.bottom - rect.top),
                };
                (frame, field)
            });
            // Only something text goes into counts; a focused button or list is not a place
            // to point.
            let caret = (page || field)
                .then(|| caret_range(&element))
                .flatten()
                .and_then(|range| range_rect(&range));
            Some((caret, frame.filter(|_| page || field)))
        }
    }

    /// The range the text cursor is at: a collapsed one, or the selection.
    unsafe fn caret_range(element: &IUIAutomationElement) -> Option<IUIAutomationTextRange> {
        // SAFETY: the caller holds a live element on a thread with COM running.
        unsafe {
            if let Ok(text) =
                element.GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id)
            {
                let mut active = BOOL::default();
                if let Ok(range) = text.GetCaretRange(&raw mut active) {
                    return Some(range);
                }
            }
            let text = element
                .GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                .ok()?;
            text.GetSelection().ok()?.GetElement(0).ok()
        }
    }

    /// Where a range starts on screen.
    unsafe fn range_rect(range: &IUIAutomationTextRange) -> Option<PixelRect> {
        // SAFETY: the caller holds a live range on a thread with COM running.
        unsafe {
            if let Some(rect) = first_rect(range) {
                return Some(PixelRect { width: 0., ..rect });
            }
            // A collapsed range has no rectangle of its own. The character after it starts
            // where the cursor is; at the end of the text, the one before it ends there.
            let after = range.Clone().ok()?;
            after.ExpandToEnclosingUnit(TextUnit_Character).ok()?;
            if let Some(rect) = first_rect(&after) {
                return Some(PixelRect { width: 0., ..rect });
            }
            let before = range.Clone().ok()?;
            before
                .MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -1)
                .ok()?;
            first_rect(&before).map(|rect| PixelRect {
                left: rect.left + rect.width,
                width: 0.,
                ..rect
            })
        }
    }

    unsafe fn first_rect(range: &IUIAutomationTextRange) -> Option<PixelRect> {
        // SAFETY: the array is the one UI Automation just handed over: one dimension of
        // doubles, four to a rectangle. It is read while locked and destroyed once.
        unsafe {
            let rects: *mut SAFEARRAY = range.GetBoundingRectangles().ok()?;
            if rects.is_null() {
                return None;
            }
            let mut data: *mut c_void = std::ptr::null_mut();
            let mut found = None;
            if (*rects).rgsabound[0].cElements >= 4
                && SafeArrayAccessData(rects, &raw mut data).is_ok()
            {
                let numbers = std::slice::from_raw_parts(data.cast::<f64>(), 4);
                found = Some(PixelRect {
                    left: numbers[0],
                    top: numbers[1],
                    width: numbers[2],
                    height: numbers[3],
                });
                let _ = SafeArrayUnaccessData(rects);
            }
            let _ = SafeArrayDestroy(rects);
            found.filter(|rect| rect.height > 0.)
        }
    }
}

/// Where the text cursor of the focused field is, or failing that the field itself. The app
/// in front has to report it; some do not.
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
    // The lookup calls into the app in front, which may be slow or hung, so it runs on a
    // thread of its own and is given up on after a moment.
    let (sender, found) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = sender.send(caret::find());
    });
    let found = found
        .recv_timeout(Duration::from_millis(700))
        .ok()
        .flatten();
    if std::env::var_os("PAUTOFILL_DEBUG").is_some() {
        eprintln!("caret {found:?}");
    }
    found.map(PixelRect::in_points)
}

/// Where the pointer is, for when the focused field cannot be found.
pub fn pointer() -> Option<ScreenRect> {
    let mut at = POINT::default();
    // SAFETY: `at` is a valid place for the position.
    unsafe { GetCursorPos(&raw mut at) }.ok()?;
    let at = PixelRect {
        left: f64::from(at.x),
        top: f64::from(at.y),
        width: 0.,
        height: 0.,
    };
    Some(at.in_points())
}

/// The program in front, by its file name in lower case (`chrome.exe`): the context
/// authenticator use is remembered under, so each app lists the entries used in it first.
pub fn frontmost_app() -> Option<String> {
    let mut path = [0_u16; 1024];
    let mut length = path.len() as u32;
    // SAFETY: the process handle is opened for reading its name only and closed again, and
    // the buffer is as long as `length` says.
    unsafe {
        let mut process_id = 0;
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&raw mut process_id));
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id).ok()?;
        let named = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(path.as_mut_ptr()),
            &raw mut length,
        );
        let _ = CloseHandle(process);
        named.ok()?;
    }
    let path = String::from_utf16_lossy(&path[..length as usize]);
    path.rsplit(['\\', '/']).next().map(str::to_lowercase)
}

/// The window and native keyboard focus that existed when the shortcut was pressed.
#[derive(Clone, Copy, PartialEq, Eq)]
struct KeyboardFocus {
    window: usize,
    control: usize,
    thread: u32,
    process: u32,
}

impl KeyboardFocus {
    fn current() -> Option<Self> {
        use windows::Win32::UI::WindowsAndMessaging::{GUITHREADINFO, GetGUIThreadInfo};
        let mut gui = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut process = 0;
        // SAFETY: the handles are only queried and the output structures live through the calls.
        unsafe {
            let window = GetForegroundWindow();
            let thread = GetWindowThreadProcessId(window, Some(&raw mut process));
            if thread == 0
                || GetGUIThreadInfo(thread, &raw mut gui).is_err()
                || gui.hwndActive != window
                || gui.hwndFocus.is_invalid()
            {
                return None;
            }
            Some(Self {
                window: window.0 as usize,
                control: gui.hwndFocus.0 as usize,
                thread,
                process,
            })
        }
    }

    fn activate(self) {
        let window = HWND(self.window as *mut _);
        let mut process = 0;
        // SAFETY: validate the saved window's owner before requesting foreground activation.
        unsafe {
            if GetWindowThreadProcessId(window, Some(&raw mut process)) == self.thread
                && process == self.process
                && GetForegroundWindow() != window
            {
                let _ = SetForegroundWindow(window);
            }
        }
    }

    fn fill_when_focused(self, field: Option<&(IUIAutomation, IUIAutomationElement)>, code: &str) {
        let deadline = std::time::Instant::now() + Duration::from_secs(1);
        let mut requested_focus = false;
        while std::time::Instant::now() < deadline {
            if let Some(current) = KeyboardFocus::current()
                && current.window == self.window
                && current.process == self.process
                && current.thread == self.thread
            {
                // Browser fields can share a native window. Compare their automation
                // elements and request focus on the original field if it moved.
                let matches = field.is_none_or(|(automation, field)| unsafe {
                    automation
                        .GetFocusedElement()
                        .and_then(|current| automation.CompareElements(field, &current))
                        .is_ok_and(windows::core::BOOL::as_bool)
                });
                if matches
                    && KeyboardFocus::current() == Some(self)
                    && std::time::Instant::now() < deadline
                {
                    type_text(code);
                    return;
                }
                if !matches
                    && !requested_focus
                    && KeyboardFocus::current() == Some(current)
                    && std::time::Instant::now() < deadline
                    && let Some((_, field)) = field
                {
                    requested_focus = true;
                    unsafe {
                        let _ = field.SetFocus();
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }
}

pub struct Front {
    native: Option<KeyboardFocus>,
    fill: std::sync::mpsc::Sender<String>,
}

pub fn front() -> Front {
    use windows::Win32::{
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Accessibility::CUIAutomation,
    };
    let native = KeyboardFocus::current();
    let (fill, selected) = std::sync::mpsc::channel::<String>();
    let (captured, ready) = std::sync::mpsc::channel();
    if let Some(target) = native {
        // Keep the automation element on its original COM thread until selection or dismissal.
        std::thread::spawn(move || {
            let com = caret::Com::start();
            // SAFETY: COM interfaces are created, used and dropped on this worker.
            let field = com.as_ref().and_then(|_| unsafe {
                let automation: IUIAutomation =
                    CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
                let field = automation.GetFocusedElement().ok()?;
                Some((automation, field))
            });
            if KeyboardFocus::current() != Some(target) || captured.send(()).is_err() {
                return;
            }
            let Ok(code) = selected.recv() else { return };
            target.fill_when_focused(field.as_ref(), &code);
        });
        // If an app hangs in UI Automation, discard the request before opening the picker.
        let _ = ready.recv_timeout(Duration::from_millis(700));
    }
    Front { native, fill }
}

impl Front {
    /// Request activation while the picker still owns the foreground.
    pub fn activate(&self) {
        if let Some(target) = self.native {
            target.activate();
        }
    }

    pub fn type_when_focused(&self, text: String) {
        let _ = self.fill.send(text);
    }
}

/// The build of Windows that is running: 22000 and later are Windows 11.
pub fn build() -> u32 {
    use windows::{
        Wdk::System::SystemServices::RtlGetVersion,
        Win32::System::SystemInformation::OSVERSIONINFOW,
    };
    static BUILD: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
    *BUILD.get_or_init(|| {
        let mut version = OSVERSIONINFOW {
            dwOSVersionInfoSize: size_of::<OSVERSIONINFOW>() as u32,
            ..Default::default()
        };
        // SAFETY: `version` is a valid structure with its size filled in.
        let status = unsafe { RtlGetVersion(&raw mut version) };
        if status.is_ok() {
            version.dwBuildNumber
        } else {
            0
        }
    })
}

/// The accent colour chosen in Settings → Personalisation, as `0xRRGGBB`.
pub fn accent() -> u32 {
    let mut colour = 0_u32;
    let mut opaque = windows::core::BOOL::default();
    // SAFETY: both arguments are valid places for the results.
    let known = unsafe { DwmGetColorizationColor(&raw mut colour, &raw mut opaque) }.is_ok();
    if known {
        colour & 0x00ff_ffff
    } else {
        0x0000_78d4
    }
}

/// Where Windows keeps what opens at sign-in, under the current user. The installer's "Start
/// pAutofill when I sign in" writes the same value.
const RUN_KEY: windows::core::PCWSTR =
    windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const RUN_VALUE: windows::core::PCWSTR = windows::core::w!("pAutofill");

/// Whether pAutofill opens at sign-in. Always known here; the Mac may not know.
#[allow(clippy::unnecessary_wraps, reason = "the same signature as on the Mac")]
pub fn opens_at_login() -> Option<bool> {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    // SAFETY: only asks whether the value exists; no buffer is passed.
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            RUN_VALUE,
            RRF_RT_REG_SZ,
            None,
            None,
            None,
        )
    };
    Some(found.is_ok())
}

/// Opens pAutofill at sign-in, in the background, or stops doing so.
pub fn set_open_at_login(on: bool) -> Result<(), String> {
    use windows::Win32::{
        Foundation::ERROR_FILE_NOT_FOUND,
        System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW},
    };
    let done = if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let command = format!("\"{}\" --background", exe.display());
        let wide: Vec<u16> = command.encode_utf16().chain([0]).collect();
        let bytes = u32::try_from(wide.len() * 2).map_err(|e| e.to_string())?;
        // SAFETY: `wide` is a NUL-terminated UTF-16 string of `bytes` bytes, alive for the call.
        unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                RUN_VALUE,
                REG_SZ.0,
                Some(wide.as_ptr().cast()),
                bytes,
            )
        }
    } else {
        // SAFETY: deletes one named value under the current user's Run key.
        let done = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, RUN_VALUE) };
        if done == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        done
    };
    done.ok().map_err(|e| e.message())
}

/// Whether this copy was put in place by the installer, which an update runs again. The
/// portable zip is left for the person to replace.
pub fn can_replace_self() -> bool {
    let Some(programs) = std::env::var_os("LOCALAPPDATA").map(|local| {
        std::path::PathBuf::from(local)
            .join("Programs")
            .join("pAutofill")
    }) else {
        return false;
    };
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(std::path::Path::to_path_buf))
        .is_some_and(|folder| {
            folder
                .as_os_str()
                .eq_ignore_ascii_case(programs.as_os_str())
        })
}

/// Runs a downloaded, checked installer without any window. It closes this copy, installs
/// over it and opens the new one, in the background or, when `show` is set, with Settings.
pub fn install_update(installer: &std::path::Path, show: bool) -> Result<(), String> {
    std::process::Command::new(installer)
        .args([
            "/VERYSILENT",
            "/SUPPRESSMSGBOXES",
            "/NORESTART",
            "/CLOSEAPPLICATIONS",
            if show {
                "/launch=settings"
            } else {
                "/launch=--background"
            },
        ])
        .spawn()
        .map(drop)
        .map_err(|e| format!("could not start the installer: {e}"))
}

/// Whether the screen is locked now: the lock screen holds the input desktop, so it cannot be
/// opened. A User Account Control prompt does the same for a moment.
pub fn screen_locked() -> bool {
    use windows::Win32::System::StationsAndDesktops::{
        CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_SWITCHDESKTOP, OpenInputDesktop,
    };
    // SAFETY: opens the input desktop and closes the handle straight away.
    match unsafe { OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_SWITCHDESKTOP) } {
        Ok(desktop) => {
            // SAFETY: `desktop` was just opened.
            let _ = unsafe { CloseDesktop(desktop) };
            false
        }
        Err(_) => true,
    }
}

/// Whether Windows Hello is set up (a PIN, face or fingerprint). Asked once.
fn hello() -> bool {
    use windows::Security::Credentials::UI::{
        UserConsentVerifier, UserConsentVerifierAvailability,
    };
    static HELLO: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HELLO.get_or_init(|| {
        UserConsentVerifier::CheckAvailabilityAsync()
            .and_then(|asked| asked.join())
            .is_ok_and(|answer| answer == UserConsentVerifierAvailability::Available)
    })
}

/// What the quicker unlock is called here, when this computer can use it.
pub fn quick_unlock() -> Option<&'static str> {
    hello().then_some("Windows Hello")
}

/// Whether Windows can confirm who is at the computer, to unlock a setup with no Papamo account.
pub fn can_confirm_owner() -> bool {
    hello()
}

/// Asks Windows Hello who is at the computer. `quick` makes no difference here: Hello takes the
/// PIN as well as a face or fingerprint. Answers true once confirmed.
pub fn confirm_owner(reason: &str, _quick: bool) -> futures_channel::oneshot::Receiver<bool> {
    use windows::{
        Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier},
        Win32::{
            System::WinRT::IUserConsentVerifierInterop,
            UI::WindowsAndMessaging::GetForegroundWindow,
        },
        core::HSTRING,
    };
    use windows_future::IAsyncOperation;
    let (tx, rx) = futures_channel::oneshot::channel();
    let reason = HSTRING::from(reason);
    std::thread::spawn(move || {
        let asked = || -> windows::core::Result<bool> {
            let interop =
                windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>()?;
            // SAFETY: shows the Hello prompt over the window in front, which is pAutofill's.
            let asking: IAsyncOperation<UserConsentVerificationResult> = unsafe {
                interop.RequestVerificationForWindowAsync(GetForegroundWindow(), &reason)
            }?;
            Ok(asking.join()? == UserConsentVerificationResult::Verified)
        };
        let _ = tx.send(asked().unwrap_or(false));
    });
    rx
}

/// A picture of the whole desktop, every display, to find a QR code on.
pub fn capture_screens() -> Result<Vec<image::DynamicImage>, String> {
    use windows::Win32::{
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleBitmap,
            CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits,
            ReleaseDC, SRCCOPY, SelectObject,
        },
        UI::WindowsAndMessaging::{
            GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
            SM_YVIRTUALSCREEN,
        },
    };
    const FAILED: &str = "Could not take a picture of the screen.";
    // SAFETY: plain GDI calls on handles made and released here; the buffer is sized for the
    // 32-bit rows GetDIBits writes.
    unsafe {
        let (x, y) = (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
        );
        let (width, height) = (
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        );
        if width <= 0 || height <= 0 {
            return Err(FAILED.to_owned());
        }
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap = CreateCompatibleBitmap(screen, width, height);
        let old = SelectObject(memory, bitmap.into());
        let copied = BitBlt(
            memory,
            0,
            0,
            width,
            height,
            Some(screen),
            x,
            y,
            SRCCOPY | CAPTUREBLT,
        );
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negative: rows from the top down.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = vec![0u8; width as usize * height as usize * 4];
        let rows = GetDIBits(
            memory,
            bitmap,
            0,
            height as u32,
            Some(pixels.as_mut_ptr().cast()),
            &raw mut info,
            DIB_RGB_COLORS,
        );
        SelectObject(memory, old);
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        if copied.is_err() || rows == 0 {
            return Err(FAILED.to_owned());
        }
        // Blue, green, red, unused: put red first and make every pixel opaque.
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        image::RgbaImage::from_raw(width as u32, height as u32, pixels)
            .map(|picture| vec![image::DynamicImage::ImageRgba8(picture)])
            .ok_or_else(|| FAILED.to_owned())
    }
}

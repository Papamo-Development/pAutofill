//! The pAutofill icon in the notification area, where Windows keeps apps that run in the
//! background. A click opens pAutofill; a right click offers Settings (Sign in while signed
//! out), Check for Updates and Quit. It is pAutofill's icon in one colour, white on a dark
//! taskbar and black on a light one, as Windows draws its own. It can be hidden from Settings.
use futures_channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use std::sync::{
    OnceLock,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        System::LibraryLoader::{
            GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        },
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
                NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
                Shell_NotifyIconW,
            },
            WindowsAndMessaging::{
                AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW,
                DefWindowProcW, DestroyIcon, DestroyMenu, GetCursorPos, GetSystemMetrics, HICON,
                IDI_APPLICATION, IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED, LoadIconW, LoadImageW,
                MF_SEPARATOR, MF_STRING, RegisterClassW, RegisterWindowMessageW, SM_CXSMICON,
                SM_CYSMICON, SetForegroundWindow, SetMenuDefaultItem, TPM_BOTTOMALIGN,
                TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WINDOW_EX_STYLE,
                WINDOW_STYLE, WM_APP, WM_CONTEXTMENU, WM_SETTINGCHANGE, WNDCLASSW,
            },
        },
    },
    core::{PCSTR, PCWSTR, w},
};

pub use super::super::Chosen;

static CHOICES: OnceLock<UnboundedSender<Chosen>> = OnceLock::new();
/// The message Explorer broadcasts when the taskbar is created again, after it restarts.
static TASKBAR_CREATED: OnceLock<u32> = OnceLock::new();
/// The message the icon's clicks arrive as.
const NOTICE: u32 = WM_APP + 1;
const SETTINGS: usize = 1;
const QUIT: usize = 2;
const CHECK: usize = 3;
const SIGN_IN: usize = 4;
/// Whether a Papamo account is signed in: the menu then offers Settings instead of Sign in.
static SIGNED_IN: AtomicBool = AtomicBool::new(false);
/// The one-colour icon now in the notification area, to free when it is replaced.
static DRAWN: AtomicUsize = AtomicUsize::new(0);
/// Whether the icon is wanted in the notification area.
static VISIBLE: AtomicBool = AtomicBool::new(true);
/// The hidden window the icon belongs to, as a number so it can be kept in a static.
static WINDOW: AtomicUsize = AtomicUsize::new(0);
/// A press of Space or Enter on the icon, as against a click: `NIN_SELECT` with the key flag.
const KEY_SELECT: u32 = NIN_SELECT | 1;

/// Puts the icon in the notification area, shown or not. Must be called on the thread that
/// runs the app's message loop; what is chosen from the icon arrives on the returned channel.
pub fn install(show: bool) -> Option<UnboundedReceiver<Chosen>> {
    let (sender, choices) = unbounded();
    CHOICES.set(sender).ok()?;
    // SAFETY: the class and window are created once, on the calling thread, with a window
    // procedure that lives as long as the program.
    unsafe {
        let module = GetModuleHandleW(None).ok()?;
        let class = WNDCLASSW {
            lpfnWndProc: Some(on_message),
            hInstance: module.into(),
            lpszClassName: w!("pAutofillTray"),
            ..Default::default()
        };
        if RegisterClassW(&raw const class) == 0 {
            return None;
        }
        let _ = TASKBAR_CREATED.set(RegisterWindowMessageW(w!("TaskbarCreated")));
        // Never shown: it only receives the icon's messages.
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("pAutofillTray"),
            w!("pAutofill"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(module.into()),
            None,
        )
        .ok()?;
        dark_menus();
        WINDOW.store(window.0 as usize, Ordering::Relaxed);
        VISIBLE.store(show, Ordering::Relaxed);
        // At sign-in the taskbar may not be there yet; the icon is added when it announces
        // itself.
        if show {
            add(window);
        }
    }
    Some(choices)
}

/// Shows or hides the icon.
pub fn show(on: bool) {
    let window = WINDOW.load(Ordering::Relaxed);
    if window == 0 || VISIBLE.swap(on, Ordering::Relaxed) == on {
        return;
    }
    let window = HWND(window as *mut _);
    if on {
        add(window);
    } else {
        remove(window);
    }
}

/// Offers Settings while signed in to Papamo, and Sign in while signed out.
pub fn signed_in(on: bool) {
    SIGNED_IN.store(on, Ordering::Relaxed);
}

/// Whether the taskbar is light, so the icon is drawn in black. Dark is the default.
fn light_taskbar() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    let mut value = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: the buffer is a u32 and its size is passed with it.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("SystemUsesLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&raw mut size),
        )
    };
    read.is_ok() && value == 1
}

/// pAutofill's icon in the taskbar's colour, made from the PNG built into the program.
fn one_colour() -> Option<HICON> {
    static BLACK: &[u8] = include_bytes!("../../../assets/tray-black.png");
    static WHITE: &[u8] = include_bytes!("../../../assets/tray-white.png");
    let png = if light_taskbar() { BLACK } else { WHITE };
    // SAFETY: Windows reads PNG data as an icon resource since Vista; the bytes live for the
    // whole program. The icon made is freed in `describe` when replaced.
    unsafe {
        CreateIconFromResourceEx(
            png,
            true,
            0x0003_0000,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
        .ok()
    }
}

fn send(chosen: Chosen) {
    if let Some(choices) = CHOICES.get() {
        let _ = choices.unbounded_send(chosen);
    }
}

fn describe(window: HWND) -> NOTIFYICONDATAW {
    let mut icon = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: 1,
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: NOTICE,
        ..Default::default()
    };
    icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    for (place, unit) in icon.szTip.iter_mut().zip("pAutofill".encode_utf16()) {
        *place = unit;
    }
    if let Some(drawn) = one_colour() {
        let old = DRAWN.swap(drawn.0 as usize, Ordering::Relaxed);
        if old != 0 {
            // SAFETY: the previous icon was made by `one_colour` and is no longer shown once
            // this one replaces it; at worst Windows still holds its own copy.
            unsafe {
                let _ = DestroyIcon(HICON(old as *mut _));
            }
        }
        icon.hIcon = drawn;
        return icon;
    }
    // SAFETY: resource 1 is the app icon the build puts in the program; a shared icon is
    // owned by the system and needs no freeing.
    unsafe {
        let own = GetModuleHandleW(None).ok().and_then(|module| {
            LoadImageW(
                Some(module.into()),
                PCWSTR(std::ptr::without_provenance(1)),
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                LR_DEFAULTCOLOR | LR_SHARED,
            )
            .ok()
        });
        icon.hIcon = match own {
            Some(handle) => HICON(handle.0),
            None => LoadIconW(None, IDI_APPLICATION).unwrap_or_default(),
        };
    }
    icon
}

fn add(window: HWND) {
    let icon = describe(window);
    // SAFETY: `icon` is fully initialised with its size filled in.
    unsafe {
        if Shell_NotifyIconW(NIM_ADD, &raw const icon).as_bool() {
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &raw const icon);
        }
    }
}

fn remove(window: HWND) {
    let icon = describe(window);
    // SAFETY: as in `add`.
    unsafe {
        let _ = Shell_NotifyIconW(NIM_DELETE, &raw const icon);
    }
}

/// Shows the icon's menu at the pointer and acts on what is chosen.
fn menu(window: HWND) {
    // SAFETY: the menu is created, shown and destroyed here, on the window's own thread.
    let chosen = unsafe {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let first = if SIGNED_IN.load(Ordering::Relaxed) {
            let _ = AppendMenuW(menu, MF_STRING, SETTINGS, w!("Settings"));
            SETTINGS
        } else {
            let _ = AppendMenuW(menu, MF_STRING, SIGN_IN, w!("Sign in"));
            SIGN_IN
        };
        let _ = AppendMenuW(menu, MF_STRING, CHECK, w!("Check for updates"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, QUIT, w!("Quit pAutofill"));
        let _ = SetMenuDefaultItem(menu, first as u32, 0);
        let mut at = POINT::default();
        let _ = GetCursorPos(&raw mut at);
        // A menu closes on a click elsewhere only if its window is the one in front.
        let _ = SetForegroundWindow(window);
        let chosen = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN,
            at.x,
            at.y,
            None,
            window,
            None,
        );
        let _ = DestroyMenu(menu);
        chosen.0 as usize
    };
    match chosen {
        SETTINGS => send(Chosen::Settings),
        SIGN_IN => send(Chosen::Open),
        CHECK => send(Chosen::CheckUpdates),
        QUIT => {
            remove(window);
            send(Chosen::Quit);
        }
        _ => {}
    }
}

/// Lets the icon's menu follow the system's dark mode, as Explorer's own menus do. Windows
/// has no documented switch for this; these are the two entries of the theme library that
/// its own apps use, present since Windows 10 version 1903.
fn dark_menus() {
    if super::build() < 18362 {
        return;
    }
    // SAFETY: both entries exist with these signatures on the builds checked for above, and
    // the library stays loaded for the life of the program.
    unsafe {
        let Ok(theme) = LoadLibraryExW(w!("uxtheme.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
        else {
            return;
        };
        // 135: SetPreferredAppMode, with 1 for "follow the system".
        if let Some(entry) = GetProcAddress(theme, PCSTR(std::ptr::without_provenance(135))) {
            let set_mode: unsafe extern "system" fn(i32) -> i32 = std::mem::transmute(entry);
            set_mode(1);
        }
        // 136: FlushMenuThemes.
        if let Some(entry) = GetProcAddress(theme, PCSTR(std::ptr::without_provenance(136))) {
            let flush: unsafe extern "system" fn() = std::mem::transmute(entry);
            flush();
        }
    }
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == NOTICE {
        // With version 4 of the icon interface the event is the low word.
        match (lparam.0 as u32) & 0xffff {
            NIN_SELECT | KEY_SELECT => send(Chosen::Open),
            WM_CONTEXTMENU => menu(window),
            _ => {}
        }
        return LRESULT(0);
    }
    // The taskbar switched between light and dark: draw the icon in its new colour.
    if message == WM_SETTINGCHANGE && VISIBLE.load(Ordering::Relaxed) {
        let icon = describe(window);
        // SAFETY: `icon` is fully initialised with its size filled in.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &raw const icon);
        }
    }
    if TASKBAR_CREATED.get() == Some(&message) {
        if VISIBLE.load(Ordering::Relaxed) {
            add(window);
        }
        return LRESULT(0);
    }
    // SAFETY: passes on exactly what this procedure was called with.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

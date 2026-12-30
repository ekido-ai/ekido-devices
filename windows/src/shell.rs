//! What Windows itself provides and GPUI doesn't: the icon beside the clock, hiding the window to
//! it, single-instance locking, start-with-Windows, and `ekido://` sign-in deep links. All plain Win32.

use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::thread;

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DispatchMessageW,
    FindWindowW, GetCursorPos, GetMessageW, IsIconic, LoadIconW, MF_SEPARATOR, MF_STRING, MSG,
    PostMessageW, RegisterClassW, RegisterWindowMessageW, SW_HIDE, SW_RESTORE, SW_SHOW,
    SetForegroundWindow, ShowWindow, TPM_RETURNCMD, TrackPopupMenu, TranslateMessage, WM_APP,
    WM_LBUTTONUP, WM_RBUTTONUP, WNDCLASSW,
};

use crate::core::AppContext;

const TRAY_CLASS: &str = "EkidoTray";
const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "Ekido";
const SCHEME_KEY: &str = r"Software\Classes\ekido";
const SCHEME_CMD_KEY: &str = r"Software\Classes\ekido\shell\open\command";
const SHOW: u32 = WM_APP + 1;
const TRAY_EVENT: u32 = WM_APP + 2;
const MENU_OPEN: usize = 1;
const MENU_TOGGLE: usize = 2;
const MENU_QUIT: usize = 3;

static CONTEXT: OnceLock<AppContext> = OnceLock::new();
static MAIN_WINDOW: AtomicIsize = AtomicIsize::new(0);
/// Explorer sends this when it restarts, and every tray icon has to be added again.
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// `None` when Ekido is already running; that copy is asked to show itself. The returned handle
/// is held until the process ends.
pub fn claim_single_instance() -> Option<isize> {
    let name = wide("Local\\EkidoForWindows");
    // SAFETY: the strings are NUL-terminated and outlive the calls.
    unsafe {
        let mutex = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let other = FindWindowW(wide(TRAY_CLASS).as_ptr(), std::ptr::null());
            if !other.is_null() {
                PostMessageW(other, SHOW, 0, 0);
            }
            return None;
        }
        Some(mutex as isize)
    }
}

/// Saves an `ekido://login/verify?token=...` link sealed with DPAPI (never plaintext on disk).
pub fn save_pending_link(data_dir: &Path, raw: &str) {
    let Some(clean) = validate_pending_link(raw) else {
        return;
    };
    let Some(sealed) = crate::platform::dpapi::seal(clean.as_bytes()) else {
        return;
    };
    let _ = std::fs::create_dir_all(data_dir);
    let tmp = data_dir.join("pending-link.tmp");
    let target = data_dir.join("pending-link");
    if std::fs::write(&tmp, sealed).is_ok() {
        let _ = std::fs::rename(&tmp, &target);
    }
}

pub fn take_pending_link(data_dir: &Path) -> Option<String> {
    let file = data_dir.join("pending-link");
    let sealed = std::fs::read(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    let plain = crate::platform::dpapi::open(&sealed)?;
    let text = String::from_utf8(plain).ok()?;
    validate_pending_link(&text)
}

/// Validates exact `ekido://login/verify?token=<token>` format (no control/whitespace chars).
pub fn validate_pending_link(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() > 2048 || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    let rest = trimmed.strip_prefix("ekido://login/verify?")?;
    let mut found_token = None;
    for part in rest.split('&') {
        if let Some(val) = part.strip_prefix("token=") {
            if val.is_empty() || val.len() > 512 {
                return None;
            }
            found_token = Some(val);
        }
    }
    found_token.map(|_| trimmed.to_string())
}

pub fn is_start_with_windows() -> bool {
    let subkey = wide(RUN_SUBKEY);
    let value = wide(RUN_VALUE);
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_READ, &mut hkey)
            != ERROR_SUCCESS
        {
            return false;
        }
        let status = RegQueryValueExW(
            hkey,
            value.as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        );
        RegCloseKey(hkey);
        status == ERROR_SUCCESS
    }
}

pub fn set_start_with_windows(on: bool) -> Result<(), String> {
    let subkey = wide(RUN_SUBKEY);
    let value = wide(RUN_VALUE);
    if on {
        let exe = std::env::current_exe().map_err(|e| format!("Could not find app path: {e}"))?;
        let quoted = format!("\"{}\"", exe.display());
        write_hkcu_string(RUN_SUBKEY, RUN_VALUE, &quoted)
    } else {
        unsafe {
            let mut hkey: HKEY = std::ptr::null_mut();
            if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_WRITE, &mut hkey)
                != ERROR_SUCCESS
            {
                return Ok(());
            }
            let _ = RegDeleteValueW(hkey, value.as_ptr());
            RegCloseKey(hkey);
        }
        Ok(())
    }
}

/// Registers `ekido://` under HKCU (no admin prompt) so emailed sign-in links open this app.
pub fn register_url_scheme() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let _ = write_hkcu_string(SCHEME_KEY, "", "URL:Ekido Sign-In");
    let _ = write_hkcu_string(SCHEME_KEY, "URL Protocol", "");
    let command = format!("\"{}\" \"%1\"", exe.display());
    let _ = write_hkcu_string(SCHEME_CMD_KEY, "", &command);
}

fn write_hkcu_string(subkey: &str, name: &str, data: &str) -> Result<(), String> {
    let subkey_w = wide(subkey);
    let name_w = wide(name);
    let data_w = wide(data);
    let bytes_len = (data_w.len() * std::mem::size_of::<u16>()) as u32;
    unsafe {
        let mut hkey: HKEY = std::ptr::null_mut();
        let created = RegCreateKeyExW(
            HKEY_CURRENT_USER,
            subkey_w.as_ptr(),
            0,
            std::ptr::null(),
            0,
            KEY_WRITE,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        );
        if created != ERROR_SUCCESS {
            return Err("Could not update Windows settings.".to_string());
        }
        let status = RegSetValueExW(
            hkey,
            name_w.as_ptr(),
            0,
            REG_SZ,
            data_w.as_ptr() as *const u8,
            bytes_len,
        );
        RegCloseKey(hkey);
        if status != ERROR_SUCCESS {
            return Err("Could not save Windows setting.".to_string());
        }
    }
    Ok(())
}

/// Opens only verified `https://` URLs in the default browser.
pub fn open_https_url(url: &str) {
    if !url.starts_with("https://")
        || url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '"')
    {
        return;
    }
    let _ = std::process::Command::new("explorer.exe").arg(url).spawn();
}

pub fn remember_main_window(hwnd: isize) {
    MAIN_WINDOW.store(hwnd, Ordering::Relaxed);
}

pub fn hide_main_window() {
    let window = MAIN_WINDOW.load(Ordering::Relaxed) as HWND;
    if !window.is_null() {
        // SAFETY: a stale handle makes this call fail, nothing more.
        unsafe { ShowWindow(window, SW_HIDE) };
    }
}

pub fn show_main_window() {
    let window = MAIN_WINDOW.load(Ordering::Relaxed) as HWND;
    if window.is_null() {
        return;
    }
    // SAFETY: as above.
    unsafe {
        ShowWindow(
            window,
            if IsIconic(window) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        SetForegroundWindow(window);
    }
}

/// The icon lives on its own thread with its own message loop, so it answers even while the
/// window is busy or hidden.
pub fn start_tray(ctx: AppContext) {
    let _ = CONTEXT.set(ctx);
    thread::spawn(|| {
        let class = wide(TRAY_CLASS);
        // SAFETY: the class name and structures live as long as the loop that uses them.
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let mut definition: WNDCLASSW = std::mem::zeroed();
            definition.lpfnWndProc = Some(tray_proc);
            definition.hInstance = instance;
            definition.lpszClassName = class.as_ptr();
            RegisterClassW(&definition);
            TASKBAR_CREATED.store(
                RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()),
                Ordering::Relaxed,
            );
            // Never shown. A normal window rather than message-only, so a second copy can find it.
            let window = CreateWindowExW(
                0,
                class.as_ptr(),
                class.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null(),
            );
            if window.is_null() {
                return;
            }
            add_icon(window);
            let mut message: MSG = std::mem::zeroed();
            while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    });
}

fn icon_data(window: HWND) -> NOTIFYICONDATAW {
    // SAFETY: NOTIFYICONDATAW is plain data, valid when zeroed.
    let mut data: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    data.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    data.hWnd = window;
    data.uID = 1;
    data
}

fn add_icon(window: HWND) {
    let mut data = icon_data(window);
    data.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    data.uCallbackMessage = TRAY_EVENT;
    for (slot, unit) in data.szTip.iter_mut().zip(wide("Ekido (test network)")) {
        *slot = unit;
    }
    // SAFETY: resource 1 is the icon that build.rs puts in the exe.
    unsafe {
        data.hIcon = LoadIconW(
            GetModuleHandleW(std::ptr::null()),
            std::ptr::without_provenance(1), // a resource number, not an address
        );
        Shell_NotifyIconW(NIM_ADD, &data);
    }
}

unsafe extern "system" fn tray_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == SHOW || (message == TRAY_EVENT && lparam as u32 == WM_LBUTTONUP) {
        show_main_window();
    } else if message == TRAY_EVENT && lparam as u32 == WM_RBUTTONUP {
        show_menu(window);
    } else if message == TASKBAR_CREATED.load(Ordering::Relaxed) {
        add_icon(window);
    }
    // SAFETY: passing the message on unchanged.
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn show_menu(window: HWND) {
    // SAFETY: the menu is created, used and destroyed here; its strings outlive the calls.
    let choice = unsafe {
        let menu = CreatePopupMenu();
        AppendMenuW(menu, MF_STRING, MENU_OPEN, wide("Open Ekido").as_ptr());
        AppendMenuW(menu, MF_STRING, MENU_TOGGLE, wide("Start / Pause").as_ptr());
        AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(menu, MF_STRING, MENU_QUIT, wide("Quit Ekido").as_ptr());
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        // Without this the menu stays open when the user clicks elsewhere.
        SetForegroundWindow(window);
        let choice = TrackPopupMenu(menu, TPM_RETURNCMD, at.x, at.y, 0, window, std::ptr::null());
        DestroyMenu(menu);
        choice as usize
    };
    let Some(ctx) = CONTEXT.get() else {
        return;
    };
    match choice {
        MENU_OPEN => show_main_window(),
        MENU_TOGGLE => {
            let ctx = ctx.clone();
            thread::spawn(move || ctx.toggle());
        }
        MENU_QUIT => {
            // Stop the kit, the bulk engine, and release any active bulk piece before leaving.
            ctx.stop_for_quit();
            // SAFETY: removes the icon added above.
            unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(window)) };
            std::process::exit(0);
        }
        _ => {}
    }
}

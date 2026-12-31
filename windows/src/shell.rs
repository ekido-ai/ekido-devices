//! What Windows itself provides and GPUI doesn't: the icon beside the clock, hiding the window to
//! it, and allowing only one copy of the app. All plain Win32.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};
use std::thread;

use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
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
            // Stop the work before leaving, so nothing is left running.
            ctx.process.stop();
            // SAFETY: removes the icon added above.
            unsafe { Shell_NotifyIconW(NIM_DELETE, &icon_data(window)) };
            std::process::exit(0);
        }
        _ => {}
    }
}

//! Windows owner window. The same main thread pumps messages before and after eframe starts.
use eframe::egui;
use std::{
    cell::{Cell, RefCell},
    io,
    os::windows::io::{FromRawHandle, OwnedHandle},
    ptr::null_mut,
    time::Duration,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        System::{LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{Shell::*, WindowsAndMessaging::*},
    },
};
const CLASS: *const u16 = w!("Ferrum.Core.Tray.v1");
const TRAY: u32 = WM_APP + 21;
const OPEN: u32 = WM_APP + 22;
#[derive(Clone, Copy, PartialEq)]
pub enum Action {
    Show,
    System,
    Telemetry,
    Settings,
    Login,
    Hide,
    Quit,
}
thread_local! {
 static ACTION:Cell<Option<Action>>=const{Cell::new(None)};
 static CTX:RefCell<Option<egui::Context>>=const{RefCell::new(None)};
 static KEEP:Cell<bool>=Cell::new(ferrum_core::connection::keep());
 static KEEP_ERROR:RefCell<Option<String>>=const{RefCell::new(None)};
 static RESTART:Cell<u32>=const{Cell::new(0)};
}
pub fn keep() -> bool {
    KEEP.with(Cell::get)
}
pub fn set_keep(value: bool) {
    match ferrum_core::connection::save_keep(value) {
        Ok(()) => KEEP.with(|v| v.set(value)),
        Err(e) => {
            KEEP_ERROR.with(|v| v.replace(Some(e.to_string())));
            signal(Action::Settings);
        }
    }
}
pub fn keep_error() -> Option<String> {
    KEEP_ERROR.with(|v| v.take())
}
pub fn signal(action: Action) {
    ACTION.with(|a| {
        if a.get() != Some(Action::Quit) {
            a.set(Some(action))
        }
    });
    let ctx = CTX.with(|c| c.borrow().clone());
    if let Some(ctx) = ctx {
        ctx.request_repaint();
    }
}
pub fn attach(ctx: &egui::Context) {
    CTX.with(|c| c.replace(Some(ctx.clone())));
}
pub fn next() -> Option<Action> {
    ACTION.with(Cell::take)
}
fn notify(hwnd: HWND, kind: u32) -> bool {
    // SAFETY: hwnd belongs to this thread, icon is a shared embedded executable resource.
    unsafe {
        let icon = LoadIconW(
            GetModuleHandleW(std::ptr::null()),
            std::ptr::without_provenance(1),
        );
        if icon.is_null() {
            return false;
        }
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: TRAY,
            hIcon: icon,
            ..Default::default()
        };
        for (slot, ch) in data.szTip.iter_mut().zip("Ferrum Core".encode_utf16()) {
            *slot = ch;
        }
        Shell_NotifyIconW(kind, &data) != 0
    }
}
fn menu(hwnd: HWND) {
    // SAFETY: popup and cursor coordinates are local to the tray owner. No foreign pointers.
    unsafe {
        let m = CreatePopupMenu();
        if m.is_null() {
            return;
        }
        AppendMenuW(m, MF_STRING, 1, w!("Ferrum Core öffnen"));
        AppendMenuW(m, MF_STRING, 2, w!("Ausblenden"));
        AppendMenuW(m, MF_STRING, 4, w!("Systemstatus"));
        AppendMenuW(m, MF_STRING, 5, w!("Telemetriestatus"));
        AppendMenuW(m, MF_STRING, 6, w!("Mit Windows starten…"));
        AppendMenuW(
            m,
            MF_STRING | if keep() { MF_CHECKED } else { MF_UNCHECKED },
            7,
            w!("Beim Schließen im Hintergrund weiterlaufen"),
        );
        AppendMenuW(m, MF_STRING, 8, w!("Einstellungen"));
        AppendMenuW(m, MF_SEPARATOR, 0, std::ptr::null());
        AppendMenuW(m, MF_STRING, 3, w!("Ferrum Core beenden"));
        let mut p = POINT::default();
        GetCursorPos(&mut p);
        SetForegroundWindow(hwnd);
        let id = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            p.x,
            p.y,
            0,
            hwnd,
            std::ptr::null(),
        );
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(m);
        match id {
            1 => signal(Action::Show),
            2 => signal(Action::Hide),
            3 => signal(Action::Quit),
            4 => signal(Action::System),
            5 => signal(Action::Telemetry),
            6 => signal(Action::Login),
            7 => {
                set_keep(!keep());
                if let Some(c) = CTX.with(|c| c.borrow().clone()) {
                    c.request_repaint();
                }
            }
            8 => signal(Action::Settings),
            _ => {}
        }
    }
}
unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        OPEN => signal(Action::Show),
        TRAY if w == 1 => match l as u32 {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK => signal(Action::Show),
            WM_RBUTTONUP | WM_CONTEXTMENU => menu(hwnd),
            _ => {}
        },
        WM_CLOSE => signal(Action::Quit),
        _ if msg != 0 && msg == RESTART.with(Cell::get) => {
            if !retry(
                || notify(hwnd, NIM_ADD) || notify(hwnd, NIM_MODIFY),
                std::thread::sleep,
            ) {
                signal(Action::Show);
            }
        }
        // SAFETY: unchanged arguments from the native window callback.
        _ => return unsafe { DefWindowProcW(hwnd, msg, w, l) },
    }
    0
}
pub struct Tray {
    hwnd: HWND,
    _lease: OwnedHandle,
}
impl Tray {
    pub fn create(background: bool) -> io::Result<Option<Self>> {
        // SAFETY: static nul-terminated names, process module and matching callback ABI. No user pointer.
        unsafe {
            let h = CreateMutexW(std::ptr::null(), 0, w!("Local\\Ferrum.Core.Desktop.v1"));
            let exists = GetLastError() == ERROR_ALREADY_EXISTS;
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            let lease = OwnedHandle::from_raw_handle(h);
            if exists {
                if !background {
                    for _ in 0..40 {
                        let target = FindWindowW(CLASS, std::ptr::null());
                        if !target.is_null() {
                            PostMessageW(target, OPEN, 0, 0);
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(25));
                    }
                }
                return Ok(None);
            }
            let instance = GetModuleHandleW(std::ptr::null());
            let class = WNDCLASSW {
                lpfnWndProc: Some(procedure),
                hInstance: instance,
                lpszClassName: CLASS,
                ..Default::default()
            };
            if RegisterClassW(&class) == 0 {
                return Err(io::Error::last_os_error());
            }
            RESTART.with(|id| id.set(RegisterWindowMessageW(w!("TaskbarCreated"))));
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                CLASS,
                w!("Ferrum Core Tray"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                std::ptr::null(),
            );
            if hwnd.is_null() {
                return Err(io::Error::last_os_error());
            }
            let tray = Self {
                hwnd,
                _lease: lease,
            };
            if !retry(|| notify(hwnd, NIM_ADD), std::thread::sleep) {
                return Err(io::Error::other("Notification icon unavailable"));
            }
            Ok(Some(tray))
        }
    }
    pub fn wait(&self) -> bool {
        // SAFETY: blocking message pump for this thread only. No dashboard exists yet.
        unsafe {
            let mut msg = MSG::default();
            loop {
                match next() {
                    Some(
                        a @ (Action::Show
                        | Action::System
                        | Action::Telemetry
                        | Action::Settings
                        | Action::Login),
                    ) => {
                        signal(a);
                        return true;
                    }
                    Some(Action::Quit) => return false,
                    _ => {}
                }
                if GetMessageW(&mut msg, null_mut(), 0, 0) <= 0 {
                    return false;
                }
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        CTX.with(|c| c.take());
        notify(self.hwnd, NIM_DELETE);
        // SAFETY: the owner is dropped on its creating thread.
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

fn retry(mut register: impl FnMut() -> bool, mut wait: impl FnMut(Duration)) -> bool {
    for delay in [0, 250, 500, 1000, 2000, 4000] {
        if delay > 0 {
            wait(Duration::from_millis(delay));
        }
        if register() {
            return true;
        }
    }
    false
}
#[test]
fn shell_delay_is_bounded() {
    let mut n = 0;
    assert!(retry(
        || {
            n += 1;
            n == 3
        },
        |_| {}
    ));
    assert_eq!(n, 3);
    let mut total = Duration::ZERO;
    assert!(!retry(|| false, |d| total += d));
    assert_eq!(total.as_millis(), 7750);
}

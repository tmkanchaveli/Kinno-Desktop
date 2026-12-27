//! Register only while the main window is hidden for a download. Subclass
//! callbacks have no pointer into App, which egui may move between frames.
use eframe::egui::{Context, ViewportCommand};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    cell::Cell,
    ptr,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::HWND,
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::w,
};

const ID: usize = 0x4b4e;
const CALLBACK: u32 = WM_APP + 0x127;
const OPEN: u32 = 1;
const QUIT: u32 = 2;
const KEY_SELECT: u32 = NIN_SELECT | 1;
thread_local! {
    // Single root viewport, read on the same Win32 UI thread.
    static ACTION: Cell<u32> = const {Cell::new(0)};
}

fn notify(hwnd: HWND, message: u32) -> bool {
    let mut data = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ID as u32,
        ..Default::default()
    };
    if message == NIM_ADD || message == NIM_MODIFY {
        data.uFlags = NIF_ICON | NIF_TIP | NIF_MESSAGE | NIF_SHOWTIP;
        data.uCallbackMessage = CALLBACK;
        // SAFETY: WM_GETICON returns a borrowed icon owned by this window.
        unsafe {
            data.hIcon = SendMessageW(hwnd, WM_GETICON, ICON_SMALL as usize, 0) as HICON;
            if data.hIcon.is_null() {
                data.hIcon = SendMessageW(hwnd, WM_GETICON, ICON_BIG as usize, 0) as HICON
            }
            if data.hIcon.is_null() {
                data.hIcon = LoadIconW(ptr::null_mut(), IDI_APPLICATION)
            }
        }
        if data.hIcon.is_null() {
            return false;
        }
        for (slot, unit) in data
            .szTip
            .iter_mut()
            .zip("Kinno · Downloading".encode_utf16())
        {
            *slot = unit
        }
    }
    // SAFETY: shell synchronously copies the structure. Require version 4
    // so mouse, keyboard and context menu callbacks have the same layout.
    unsafe {
        if Shell_NotifyIconW(message, &data) == 0 {
            return false;
        }
        if message == NIM_ADD {
            data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if Shell_NotifyIconW(NIM_SETVERSION, &data) == 0 {
                Shell_NotifyIconW(NIM_DELETE, &data);
                return false;
            }
        }
    }
    true
}

fn popup(hwnd: HWND, position: usize) -> u32 {
    let x = position as i16 as i32;
    let y = (position >> 16) as i16 as i32;
    // SAFETY: the menu belongs only to this synchronous call. The signed
    // coordinates also support monitors left or above the primary display.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return OPEN;
        }
        let ready = AppendMenuW(menu, MF_STRING, OPEN as usize, w!("Open Kinno")) != 0
            && AppendMenuW(menu, MF_STRING, QUIT as usize, w!("Exit Kinno")) != 0;
        let result = if ready {
            SetMenuDefaultItem(menu, OPEN, 0);
            SetForegroundWindow(hwnd);
            let selected = TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_NONOTIFY | TPM_RETURNCMD,
                x,
                y,
                0,
                hwnd,
                ptr::null(),
            ) as u32;
            PostMessageW(hwnd, WM_NULL, 0, 0);
            selected
        } else {
            OPEN
        };
        DestroyMenu(menu);
        if result == 0 {
            notify(hwnd, NIM_SETFOCUS);
        }
        result
    }
}

unsafe extern "system" fn callback(
    hwnd: HWND,
    msg: u32,
    w: usize,
    l: isize,
    id: usize,
    taskbar: usize,
) -> isize {
    // SAFETY: installed and removed on this window's owning UI thread. Only
    // the integer TaskbarCreated message ID is retained by comctl32.
    unsafe {
        // Hidden windows do not receive winit's ordinary redraw requests.
        // Keep the download queue, completion and activation inbox moving.
        if msg == WM_TIMER && w == ID {
            PostMessageW(hwnd, WM_PAINT, 0, 0);
            return 0;
        }
        if msg == WM_NCDESTROY {
            KillTimer(hwnd, ID);
            RemoveWindowSubclass(hwnd, Some(callback), id);
            notify(hwnd, NIM_DELETE);
        }
        let action = if msg == taskbar as u32 {
            if notify(hwnd, NIM_MODIFY) || notify(hwnd, NIM_ADD) {
                0
            } else {
                OPEN
            }
        } else if msg == CALLBACK && (l as u32 >> 16) == ID as u32 {
            match l as u32 & 0xffff {
                NIN_SELECT | KEY_SELECT | WM_LBUTTONUP => OPEN,
                WM_CONTEXTMENU => popup(hwnd, w),
                _ => 0,
            }
        } else {
            return DefSubclassProc(hwnd, msg, w, l);
        };
        if action != 0 {
            ACTION.set(action);
            if action == OPEN {
                ShowWindow(hwnd, SW_SHOW);
                SetForegroundWindow(hwnd);
            } else if action == QUIT {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
        0
    }
}

#[derive(Default)]
pub struct Tray {
    attached: Option<(HWND, Instant)>,
    exiting: bool,
}
impl Tray {
    pub fn hidden(&self) -> bool {
        self.attached.is_some()
    }

    fn detach(&mut self) {
        if let Some((hwnd, _)) = self.attached.take() {
            // SAFETY: matches our subclass and icon IDs, no raw Rust reference.
            unsafe {
                KillTimer(hwnd, ID);
                RemoveWindowSubclass(hwnd, Some(callback), ID);
            }
            notify(hwnd, NIM_DELETE);
        }
        ACTION.set(0);
    }
    fn register(&mut self, hwnd: HWND) -> bool {
        // SAFETY: frame provides the primary viewport HWND on its own thread.
        unsafe {
            let message = RegisterWindowMessageW(w!("TaskbarCreated"));
            if message == 0 || SetWindowSubclass(hwnd, Some(callback), ID, message as usize) == 0 {
                return false;
            }
            if SetTimer(hwnd, ID, 350, None) == 0 || !notify(hwnd, NIM_ADD) {
                KillTimer(hwnd, ID);
                RemoveWindowSubclass(hwnd, Some(callback), ID);
                return false;
            }
        }
        self.attached = Some((hwnd, Instant::now()));
        true
    }

    pub fn handle(
        &mut self,
        ctx: &Context,
        frame: &eframe::Frame,
        can_hide: bool,
        downloads_active: bool,
        activate: bool,
    ) {
        if self.exiting {
            return;
        }
        let close = ctx.input(|i| i.viewport().close_requested());
        if let Some((hwnd, last)) = &mut self.attached {
            let action = ACTION.replace(0);
            let mut restore = activate || action == OPEN || !can_hide;
            if last.elapsed() >= Duration::from_secs(5) {
                *last = Instant::now();
                restore |= !notify(*hwnd, NIM_MODIFY) && !notify(*hwnd, NIM_ADD);
            }
            if action == QUIT || (!downloads_active && !restore) {
                self.exiting = true;
                let window = *hwnd;
                self.detach();
                if !close {
                    // With no more timer messages a hidden frame also needs
                    // the final paint that lets eframe process WM_CLOSE.
                    unsafe {
                        PostMessageW(window, WM_CLOSE, 0, 0);
                        PostMessageW(window, WM_PAINT, 0, 0);
                    }
                }
                return;
            }
            if close {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose)
            }
            if restore {
                self.detach();
                ctx.send_viewport_cmd(ViewportCommand::Visible(true));
                ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(ViewportCommand::Focus);
            }
        } else if close
            && can_hide
            && downloads_active
            && let Ok(handle) = frame.window_handle()
            && let RawWindowHandle::Win32(win) = handle.as_raw()
            && self.register(win.hwnd.get() as HWND)
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        self.detach()
    }
}

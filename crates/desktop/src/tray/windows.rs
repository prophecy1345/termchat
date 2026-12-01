use std::cell::{Cell, RefCell};
use std::mem::size_of;
use std::ptr::{null, null_mut};
use std::rc::{Rc, Weak};

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;
use windows_sys::core::{PCWSTR, w};

use super::{Action, Events, TITLE};

const CLASS: PCWSTR = w!("termchat.Tray");
const MESSAGE: u32 = WM_APP + 1;
const ID: u32 = 1;
const OPEN_ID: i32 = 1;
const QUIT_ID: i32 = 2;
const NIN_KEYSELECT: u32 = NIN_SELECT | NINF_KEY;

thread_local! {
    static TRAY: RefCell<Weak<State>> = const { RefCell::new(Weak::new()) };
}

pub(super) struct Platform {
    instance: HINSTANCE,
    state: Rc<State>,
}

struct State {
    window: HWND,
    events: Events,
    icons: [Icon; 2],
    taskbar_created: u32,
    unread: Cell<bool>,
    ready: Cell<bool>,
}

impl Platform {
    pub(super) fn new(events: Events, _: &eframe::CreationContext<'_>) -> Option<Self> {
        let icons = [Icon::new(false)?, Icon::new(true)?];
        // SAFETY: Null selects this process's executable module.
        let instance = unsafe { GetModuleHandleW(null()) };
        if instance.is_null() {
            return None;
        }
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        // SAFETY: class has a static name and a callback with the Win32 window ABI.
        if unsafe { RegisterClassW(&class) } == 0 {
            return None;
        }
        // SAFETY: CLASS is registered above. This ownerless window stays hidden.
        let window = unsafe {
            CreateWindowExW(
                0,
                CLASS,
                null(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            )
        };
        if window.is_null() {
            // SAFETY: No window was created for this registered class.
            unsafe { UnregisterClassW(CLASS, instance) };
            return None;
        }
        // SAFETY: The message name is a static, NUL-terminated wide string.
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let tray = Self {
            instance,
            state: Rc::new(State {
                window,
                events,
                icons,
                taskbar_created,
                unread: Cell::new(false),
                ready: Cell::new(false),
            }),
        };
        TRAY.with_borrow_mut(|slot| *slot = Rc::downgrade(&tray.state));
        tray.state.register().then_some(tray)
    }

    pub(super) fn can_hide(&self) -> bool {
        self.state.ready.get()
    }

    pub(super) fn show(&mut self, unread: bool) {
        if self.state.unread.replace(unread) != unread {
            let data = self.state.icon_data();
            if !notify(NIM_MODIFY, &data) {
                self.state.register();
            }
        }
    }
}

impl Drop for Platform {
    fn drop(&mut self) {
        TRAY.with_borrow_mut(|slot| *slot = Weak::new());
        notify(NIM_DELETE, &data(self.state.window));
        // SAFETY: This thread owns the window and is finished using its registered class.
        unsafe {
            DestroyWindow(self.state.window);
            UnregisterClassW(CLASS, self.instance);
        }
    }
}

impl State {
    fn register(&self) -> bool {
        let mut data = self.icon_data();
        let added = notify(NIM_ADD, &data);
        data.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        let ready = added && notify(NIM_SETVERSION, &data);
        if added && !ready {
            notify(NIM_DELETE, &data);
        }
        self.ready.set(ready);
        ready
    }

    fn icon_data(&self) -> NOTIFYICONDATAW {
        let mut data = data(self.window);
        data.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        data.uCallbackMessage = MESSAGE;
        data.hIcon = self.icons[usize::from(self.unread.get())].0;
        copy_text(&mut data.szTip, TITLE);
        data
    }
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: window,
        uID: ID,
        ..Default::default()
    }
}

fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    // SAFETY: The initialized data includes its size and the tray's owner and ID.
    unsafe { Shell_NotifyIconW(message, data) != 0 }
}

pub(super) fn alert() {
    if let Some(tray) = TRAY
        .with_borrow(Weak::upgrade)
        .filter(|tray| tray.ready.get())
    {
        let mut data = data(tray.window);
        data.uFlags = NIF_INFO | NIF_REALTIME;
        data.dwInfoFlags = NIIF_NOSOUND | NIIF_RESPECT_QUIET_TIME;
        copy_text(&mut data.szInfoTitle, TITLE);
        copy_text(&mut data.szInfo, "New message");
        notify(NIM_MODIFY, &data);
    }
}

fn copy_text(buf: &mut [u16], text: &str) {
    let limit = buf.len().saturating_sub(1);
    for (cell, ch) in buf.iter_mut().take(limit).zip(text.encode_utf16()) {
        *cell = ch;
    }
}

extern "system" fn window_proc(window: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if let Some(tray) = TRAY
        .with_borrow(Weak::upgrade)
        .filter(|tray| tray.window == window)
    {
        if msg == MESSAGE && (lparam as u32 >> 16) == ID {
            let action = match (lparam as u32) & 0xffff {
                NIN_SELECT | NIN_KEYSELECT | WM_LBUTTONUP | NIN_BALLOONUSERCLICK => {
                    Some(Action::Open)
                }
                WM_CONTEXTMENU => menu(window),
                _ => None,
            };
            if let Some(action) = action {
                tray.events.send(action);
            }
            return 0;
        }
        if msg != 0 && msg == tray.taskbar_created {
            if !tray.register() {
                tray.events.send(Action::Open);
            }
            return 0;
        }
    }
    // SAFETY: Pass events through to the default handler for this Win32 window.
    unsafe { DefWindowProcW(window, msg, wparam, lparam) }
}

fn menu(window: HWND) -> Option<Action> {
    // SAFETY: Create privately owned menu; track it only while its handle is live.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return None;
        }
        let mut choice = 0;
        if AppendMenuW(menu, MF_STRING, OPEN_ID as usize, w!("Open")) != 0
            && AppendMenuW(menu, MF_STRING, QUIT_ID as usize, w!("Quit")) != 0
        {
            let id = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: window,
                uID: ID,
                ..Default::default()
            };
            let mut rect = RECT::default();
            let mut pos = POINT::default();
            let positioned = if Shell_NotifyIconGetRect(&id, &mut rect) >= 0 {
                pos.x = rect.left;
                pos.y = rect.bottom;
                true
            } else {
                GetCursorPos(&mut pos) != 0
            };
            if positioned {
                SetForegroundWindow(window);
                choice = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                    pos.x,
                    pos.y,
                    0,
                    window,
                    null(),
                );
                // Shell requires a benign posted message after a tray menu closes.
                PostMessageW(window, WM_NULL, 0, 0);
                notify(NIM_SETFOCUS, &data(window));
            }
        }
        DestroyMenu(menu);
        match choice {
            OPEN_ID => Some(Action::Open),
            QUIT_ID => Some(Action::Quit),
            _ => None,
        }
    }
}

struct Icon(HICON);

impl Icon {
    fn new(unread: bool) -> Option<Self> {
        let mut icon = super::icon(unread);
        let width = icon.width as usize;
        let mask_stride = width.div_ceil(16) * 2;
        let mut mask = vec![0; mask_stride * icon.height as usize];
        for (i, px) in icon.rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let x = i % width;
            if px[3] == 0 {
                mask[i / width * mask_stride + x / 8] |= 0x80 >> (x % 8);
            }
            px.swap(0, 2); // Win32 wants BGRA.
        }
        // SAFETY: color is packed 32-bpp, mask rows are WORD-aligned, both cover the full icon.
        let icon = unsafe {
            CreateIcon(
                null_mut(),
                icon.width as i32,
                icon.height as i32,
                1,
                32,
                mask.as_ptr(),
                icon.rgba.as_ptr(),
            )
        };
        if icon.is_null() {
            None
        } else {
            Some(Self(icon))
        }
    }
}

impl Drop for Icon {
    fn drop(&mut self) {
        // SAFETY: The icon was privately created by CreateIcon.
        unsafe { DestroyIcon(self.0) };
    }
}

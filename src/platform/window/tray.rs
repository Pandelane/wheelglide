use std::io;
use std::mem::size_of;
use std::ptr::null;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, POINT, RECT};
use windows_sys::Win32::UI::Shell::{
    NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETFOCUS,
    NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
    Shell_NotifyIconGetRect, Shell_NotifyIconW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, DestroyIcon, DestroyMenu, GetCursorPos, GetSystemMetrics,
    ICON_SMALL, IMAGE_ICON, LoadImageW, MF_STRING, PostMessageW, RegisterWindowMessageW,
    SM_CXSMICON, SM_CYSMICON, SendMessageW, SetForegroundWindow, SetMenuDefaultItem,
    TPM_BOTTOMALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, WM_APP,
    WM_COMMAND, WM_CONTEXTMENU, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WM_SETICON,
};
use windows_sys::{core::PCWSTR, w};

use super::last_error;

pub const ICON_RESOURCE: PCWSTR = 201usize as PCWSTR;
pub const CALLBACK: u32 = WM_APP + 1;
pub const OPEN: u16 = 200;
pub const EXIT: u16 = 201;
const ICON_ID: u32 = 1;
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Open,
    Menu,
}

pub struct Tray {
    icon: NOTIFYICONDATAW,
    taskbar_created: u32,
    registered: bool,
    version_4: bool,
}

impl Tray {
    pub fn new(window: HWND, module: HINSTANCE) -> io::Result<Self> {
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        if taskbar_created == 0 {
            return Err(last_error("RegisterWindowMessageW(TaskbarCreated)"));
        }
        let image = unsafe {
            LoadImageW(
                module,
                ICON_RESOURCE,
                IMAGE_ICON,
                GetSystemMetrics(SM_CXSMICON),
                GetSystemMetrics(SM_CYSMICON),
                0,
            )
        };
        if image.is_null() {
            return Err(last_error("LoadImageW (WheelGlide)"));
        }
        let mut tip = [0; 128];
        for (item, ch) in tip.iter_mut().zip("WheelGlide".encode_utf16()) {
            *item = ch;
        }
        let tray = Self {
            icon: NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: window,
                uID: ICON_ID,
                uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
                uCallbackMessage: CALLBACK,
                hIcon: image,
                szTip: tip,
                ..Default::default()
            },
            taskbar_created,
            registered: false,
            version_4: false,
        };
        unsafe { SendMessageW(window, WM_SETICON, ICON_SMALL as usize, image as LPARAM) };
        Ok(tray)
    }

    pub fn ensure_registered(&mut self) -> io::Result<()> {
        if self.registered && unsafe { Shell_NotifyIconW(NIM_MODIFY, &self.icon) } != 0 {
            Ok(())
        } else {
            self.register()
        }
    }

    pub fn is_registered(&self) -> bool {
        self.registered
    }

    pub fn taskbar_restarted(&self, message: u32) -> bool {
        message == self.taskbar_created
    }

    pub fn register(&mut self) -> io::Result<()> {
        self.registered = unsafe {
            Shell_NotifyIconW(NIM_ADD, &self.icon) != 0
                || Shell_NotifyIconW(NIM_MODIFY, &self.icon) != 0
        };
        if !self.registered {
            return Err(io::Error::other(
                "Не удалось добавить значок WheelGlide в область уведомлений.",
            ));
        }
        self.icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        self.version_4 = unsafe { Shell_NotifyIconW(NIM_SETVERSION, &self.icon) != 0 };
        Ok(())
    }

    pub fn remove(&mut self) {
        if self.registered {
            unsafe { Shell_NotifyIconW(NIM_DELETE, &self.icon) };
            self.registered = false;
        }
    }

    pub fn action(&self, lparam: LPARAM) -> Option<Action> {
        callback_action(self.version_4, lparam)
    }
}

fn callback_action(version_4: bool, lparam: LPARAM) -> Option<Action> {
    match (version_4, lparam as u16 as u32) {
        (true, NIN_SELECT | NIN_KEYSELECT) | (false, WM_LBUTTONUP) => Some(Action::Open),
        (true, WM_CONTEXTMENU) | (false, WM_RBUTTONUP) => Some(Action::Menu),
        _ => None,
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
        unsafe { DestroyIcon(self.icon.hIcon) };
    }
}

pub fn show_menu(window: HWND) -> io::Result<()> {
    let position = menu_position(window)?;
    let menu = unsafe { CreatePopupMenu() };
    if menu.is_null() {
        return Err(last_error("CreatePopupMenu"));
    }
    if unsafe { AppendMenuW(menu, MF_STRING, OPEN as usize, w!("Настройки")) } == 0
        || unsafe { AppendMenuW(menu, MF_STRING, EXIT as usize, w!("Выход")) } == 0
    {
        let error = last_error("AppendMenuW");
        unsafe { DestroyMenu(menu) };
        return Err(error);
    }
    let command = unsafe {
        SetMenuDefaultItem(menu, OPEN as u32, 0);
        SetForegroundWindow(window);
        TrackPopupMenu(
            menu,
            TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
            position.x,
            position.y,
            0,
            window,
            null(),
        )
    };
    unsafe {
        DestroyMenu(menu);
        // Allow the next notification-area menu to dismiss on clicks outside it.
        PostMessageW(window, WM_NULL, 0, 0);
    }
    if command != 0 {
        if unsafe { PostMessageW(window, WM_COMMAND, command as usize, 0) } == 0 {
            return Err(last_error("PostMessageW (tray command)"));
        }
    } else {
        let data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: window,
            uID: ICON_ID,
            ..Default::default()
        };
        unsafe { Shell_NotifyIconW(NIM_SETFOCUS, &data) };
    }
    Ok(())
}

fn menu_position(window: HWND) -> io::Result<POINT> {
    let identifier = NOTIFYICONIDENTIFIER {
        cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
        hWnd: window,
        uID: ICON_ID,
        ..Default::default()
    };
    let mut rect = RECT::default();
    if unsafe { Shell_NotifyIconGetRect(&identifier, &mut rect) } >= 0 {
        return Ok(POINT {
            x: rect.left,
            y: rect.top,
        });
    }
    let mut point = POINT::default();
    if unsafe { GetCursorPos(&mut point) } == 0 {
        return Err(last_error("GetCursorPos (tray menu)"));
    }
    Ok(point)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_shell_callbacks_without_opening_the_menu_twice() {
        let pack = |event| ((ICON_ID << 16) | event) as LPARAM;
        assert_eq!(callback_action(true, pack(NIN_SELECT)), Some(Action::Open));
        assert_eq!(
            callback_action(true, pack(NIN_KEYSELECT)),
            Some(Action::Open)
        );
        assert_eq!(
            callback_action(true, pack(WM_CONTEXTMENU)),
            Some(Action::Menu)
        );
        assert_eq!(callback_action(true, pack(WM_RBUTTONUP)), None);
        assert_eq!(
            callback_action(false, WM_RBUTTONUP as LPARAM),
            Some(Action::Menu)
        );
    }
}

use std::cell::RefCell;
use std::collections::VecDeque;
use std::io;
use std::ptr::null_mut;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::{LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemServices::{
    MK_LBUTTON, MK_MBUTTON, MK_RBUTTON, MK_XBUTTON1, MK_XBUTTON2,
};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::HiDpi::PhysicalToLogicalPointForPerMonitorDPI;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_LBUTTON, VK_MBUTTON, VK_RBUTTON, VK_XBUTTON1, VK_XBUTTON2,
};
use windows_sys::Win32::UI::Input::{
    GetCurrentInputMessageSource, IMDT_TOUCHPAD, INPUT_MESSAGE_SOURCE,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, HC_ACTION, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT,
    PM_NOREMOVE, PeekMessageW, PostMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_MOUSE_LL,
    WM_MOUSEWHEEL,
};

use super::{apps::Target, last_error, modifiers_down};
use crate::motion::WHEEL_NOTCH;

thread_local! {
    static HOOK: RefCell<Option<WheelHook>> = const { RefCell::new(None) };
}

struct WheelHook {
    wheel: SyncSender<Input>,
    exclusions: Option<Arc<Decisions>>,
}

pub enum Input {
    Inspect(Target),
    Wheel(Notch),
}

#[derive(Clone, Copy)]
pub struct Notch {
    pub target: Target,
    pub delta: i16,
    pub point: POINT,
    pub buttons: u32,
}

impl Notch {
    pub fn replay(self) -> io::Result<()> {
        if !self.target.is_current() {
            return Ok(());
        }
        let window = self.target.window();
        let mut point = self.point;
        unsafe { PhysicalToLogicalPointForPerMonitorDPI(window, &mut point) };
        let coordinates = point.x as u16 as u32 | (point.y as u16 as u32) << 16;
        let scroll = self.buttons | (self.delta as u16 as u32) << 16;
        if unsafe {
            PostMessageW(
                window,
                WM_MOUSEWHEEL,
                scroll as WPARAM,
                coordinates as LPARAM,
            )
        } == 0
        {
            return Err(last_error("PostMessageW (wheel fallback)"));
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct Decisions(Mutex<VecDeque<(Target, bool)>>);

impl Decisions {
    pub fn lookup(&self, target: Target) -> Option<bool> {
        self.0
            .try_lock()
            .ok()?
            .iter()
            .rev()
            .find_map(|&(known, excluded)| (known == target).then_some(excluded))
    }

    pub fn resolve(&self, target: Target, excluded: &[String]) {
        self.record(target, target.is_excluded(excluded));
    }

    fn record(&self, target: Target, blocked: bool) {
        const MAX_DECISIONS: usize = 32;
        if let Ok(mut decisions) = self.0.lock() {
            decisions.retain(|&(known, _)| known != target);
            if decisions.len() == MAX_DECISIONS {
                decisions.pop_front();
            }
            decisions.push_back((target, blocked));
        }
    }
}

impl WheelHook {
    fn enqueue(&mut self, delta: i16, point: POINT) -> bool {
        let Some(target) = Target::at(point) else {
            return false;
        };
        if !target.is_native_wheel_target() {
            return false;
        }
        if let Some(cache) = &self.exclusions {
            match cache.lookup(target) {
                Some(true) => return false,
                Some(false) => {}
                None => {
                    // Preserve the native notch while the worker resolves an unfamiliar window.
                    let _ = self.wheel.try_send(Input::Inspect(target));
                    return false;
                }
            }
        }
        let buttons = [
            (VK_LBUTTON, MK_LBUTTON),
            (VK_RBUTTON, MK_RBUTTON),
            (VK_MBUTTON, MK_MBUTTON),
            (VK_XBUTTON1, MK_XBUTTON1),
            (VK_XBUTTON2, MK_XBUTTON2),
        ]
        .into_iter()
        .filter_map(|(key, flag)| {
            ((unsafe { GetAsyncKeyState(i32::from(key)) }) < 0).then_some(flag)
        })
        .fold(0, |flags, flag| flags | flag);
        self.wheel
            .try_send(Input::Wheel(Notch {
                target,
                delta,
                point,
                buttons,
            }))
            .is_ok()
    }
}

pub fn run(
    wheel: SyncSender<Input>,
    ready: SyncSender<u32>,
    exclusions: Option<Arc<Decisions>>,
) -> io::Result<()> {
    HOOK.with(|hook| hook.replace(Some(WheelHook { wheel, exclusions })));
    let mut message = MSG::default();
    // Create the message queue before the UI can post WM_QUIT.
    unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };
    let id = unsafe { GetCurrentThreadId() };
    let result = message_loop(&mut message, ready, id);
    HOOK.with(|hook| hook.take());
    result
}

fn message_loop(message: &mut MSG, ready: SyncSender<u32>, id: u32) -> io::Result<()> {
    let module = unsafe { GetModuleHandleW(std::ptr::null()) };
    if module.is_null() {
        return Err(last_error("GetModuleHandleW"));
    }
    let hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), module, 0) };
    if hook.is_null() {
        return Err(last_error("SetWindowsHookExW (WH_MOUSE_LL)"));
    }

    let result = if ready.send(id).is_ok() {
        loop {
            match unsafe { GetMessageW(message, null_mut(), 0, 0) } {
                -1 => break Err(last_error("GetMessageW")),
                0 => break Ok(()),
                _ => {
                    unsafe { DispatchMessageW(message) };
                }
            }
        }
    } else {
        Ok(())
    };

    if unsafe { UnhookWindowsHookEx(hook) } == 0 && result.is_ok() {
        return Err(last_error("UnhookWindowsHookEx"));
    }
    result
}

unsafe extern "system" fn mouse_hook(code: i32, message: WPARAM, data: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 && message == WM_MOUSEWHEEL as WPARAM {
        // For HC_ACTION, Win32 supplies an MSLLHOOKSTRUCT valid for this call.
        let event = unsafe { &*(data as *const MSLLHOOKSTRUCT) };
        let delta = (event.mouseData >> 16) as i16;
        if is_wheel_notch(delta, event.flags) && !modifiers_down() && !from_touchpad() {
            let queued = HOOK.try_with(|hook| {
                hook.try_borrow_mut().ok().is_some_and(|mut hook| {
                    hook.as_mut()
                        .is_some_and(|hook| hook.enqueue(delta, event.pt))
                })
            });
            if queued == Ok(true) {
                return 1;
            }
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, message, data) }
}

fn is_wheel_notch(delta: i16, flags: u32) -> bool {
    delta != 0 && i32::from(delta) % WHEEL_NOTCH == 0 && flags & LLMHF_INJECTED == 0
}

fn from_touchpad() -> bool {
    let mut source = INPUT_MESSAGE_SOURCE::default();
    unsafe { GetCurrentInputMessageSource(&mut source) != 0 && source.deviceType == IMDT_TOUCHPAD }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_full_uninjected_notches_are_candidates() {
        assert!(is_wheel_notch(120, 0));
        assert!(is_wheel_notch(-240, 0));
        assert!(!is_wheel_notch(0, 0));
        assert!(!is_wheel_notch(40, 0));
        assert!(!is_wheel_notch(120, LLMHF_INJECTED));
    }
}

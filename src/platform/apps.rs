use std::mem::size_of;

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM, POINT};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, EnumWindows, GA_ROOT, GUITHREADINFO, GetAncestor, GetClassNameW,
    GetGUIThreadInfo, GetPhysicalCursorPos, GetWindowTextW, GetWindowThreadProcessId,
    IsWindowVisible, SPI_GETMOUSEWHEELROUTING, SystemParametersInfoW, WindowFromPhysicalPoint,
};

use crate::settings::executable_name;

pub struct RunningApp {
    pub name: String,
    pub label: String,
}

pub fn running() -> Vec<RunningApp> {
    let mut apps = Vec::<RunningApp>::new();
    unsafe {
        EnumWindows(
            Some(collect_window),
            (&mut apps as *mut Vec<RunningApp>) as LPARAM,
        )
    };
    apps.sort_unstable_by(|left, right| left.name.cmp(&right.name));
    apps
}

unsafe extern "system" fn collect_window(window: HWND, data: LPARAM) -> i32 {
    let apps = unsafe { &mut *(data as *mut Vec<RunningApp>) };
    let id = process_id(window);
    if id == 0 || id == unsafe { GetCurrentProcessId() } || unsafe { IsWindowVisible(window) } == 0
    {
        return 1;
    }

    let mut caption = [0u16; 181];
    let length = unsafe { GetWindowTextW(window, caption.as_mut_ptr(), caption.len() as i32) };
    if length == 0 {
        return 1;
    }
    if let Some(name) = app_executable(window, id)
        && !apps.iter().any(|app| app.name == name)
    {
        let caption = String::from_utf16_lossy(&caption[..length as usize]);
        let label = format!("{name} — {caption}");
        apps.push(RunningApp { name, label });
    }
    1
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Target {
    window: usize,
    pid: u32,
}

impl Target {
    pub fn at(point: POINT) -> Option<Self> {
        let window = unsafe { WindowFromPhysicalPoint(point) };
        Self::from_window(window)
    }

    pub(super) fn from_window(window: HWND) -> Option<Self> {
        let pid = process_id(window);
        (pid != 0).then_some(Self {
            window: window as usize,
            pid,
        })
    }

    pub fn window(self) -> HWND {
        self.window as HWND
    }

    pub fn is_current(self) -> bool {
        process_id(self.window()) == self.pid
    }

    pub fn is_under_cursor(self) -> bool {
        let mut point = POINT::default();
        (unsafe { GetPhysicalCursorPos(&mut point) }) != 0 && Self::at(point) == Some(self)
    }

    pub fn is_native_wheel_target(self) -> bool {
        let mut routing = 0u32;
        let result = unsafe {
            SystemParametersInfoW(
                SPI_GETMOUSEWHEELROUTING,
                0,
                (&mut routing as *mut u32).cast(),
                0,
            )
        };
        if result != 0 && routing == 2 {
            return true;
        }
        // Synthetic touchpad gestures target the cursor, even in focus routing mode.
        let mut foreground = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        (unsafe { GetGUIThreadInfo(0, &mut foreground) }) != 0
            && foreground.hwndFocus == self.window()
    }

    pub fn is_excluded(self, excluded: &[String]) -> bool {
        if excluded.is_empty() {
            return false;
        }
        let root = unsafe { GetAncestor(self.window(), GA_ROOT) };
        let root_pid = process_id(root);
        if root_pid != 0
            && app_executable(root, root_pid)
                .is_none_or(|name| excluded.binary_search(&name).is_ok())
        {
            return true;
        }
        self.pid != root_pid
            && process_executable(self.pid).is_none_or(|name| excluded.binary_search(&name).is_ok())
    }
}

fn app_executable(window: HWND, pid: u32) -> Option<String> {
    let name = process_executable(pid)?;
    if name != "applicationframehost.exe" {
        return Some(name);
    }
    let mut hosted = HostedApp {
        host: pid,
        name: None,
    };
    unsafe {
        EnumChildWindows(
            window,
            Some(collect_hosted_app),
            (&mut hosted as *mut HostedApp) as LPARAM,
        )
    };
    hosted.name
}

struct HostedApp {
    host: u32,
    name: Option<String>,
}

unsafe extern "system" fn collect_hosted_app(window: HWND, data: LPARAM) -> i32 {
    let hosted = unsafe { &mut *(data as *mut HostedApp) };
    let pid = process_id(window);
    if pid == 0 || pid == hosted.host {
        return 1;
    }
    let mut class = [0u16; 64];
    let count = unsafe { GetClassNameW(window, class.as_mut_ptr(), class.len() as i32) } as usize;
    if String::from_utf16_lossy(&class[..count]) == "Windows.UI.Core.CoreWindow" {
        hosted.name = process_executable(pid).or(hosted.name.take());
        return 0;
    }
    if hosted.name.is_none() {
        hosted.name = process_executable(pid);
    }
    1
}

fn process_id(window: HWND) -> u32 {
    let mut id = 0;
    if !window.is_null() {
        unsafe { GetWindowThreadProcessId(window, &mut id) };
    }
    id
}

fn process_executable(id: u32) -> Option<String> {
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id) };
    if process.is_null() {
        return None;
    }
    let mut buffer = [0u16; 32_768];
    let mut length = buffer.len() as u32;
    let result =
        unsafe { QueryFullProcessImageNameW(process, 0, buffer.as_mut_ptr(), &mut length) };
    unsafe { CloseHandle(process) };
    (result != 0)
        .then(|| String::from_utf16_lossy(&buffer[..length as usize]))
        .and_then(|path| executable_name(&path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn applies_exclusions_to_the_process_that_owns_the_window() {
        let pid = unsafe { GetCurrentProcessId() };
        let name = process_executable(pid).unwrap();
        assert_eq!(
            name,
            executable_name(&std::env::current_exe().unwrap().to_string_lossy()).unwrap()
        );
    }
}

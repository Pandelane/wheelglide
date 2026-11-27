use std::ffi::{OsStr, OsString};
use std::io;
use std::mem::size_of_val;
use std::os::windows::ffi::OsStrExt;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{
    ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, REG_SZ, RRF_RT_ANY, RRF_RT_REG_BINARY, RegDeleteKeyValueW,
    RegGetValueW, RegSetKeyValueW,
};
use windows_sys::{core::PCWSTR, w};

use crate::START_IN_TRAY_ARG;

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const APPROVAL_KEY: PCWSTR =
    w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run");
const ENTRY: PCWSTR = w!("WheelGlide");
const MAX_COMMAND_LEN: usize = 260;

pub fn is_registered() -> io::Result<bool> {
    is_registered_in(HKEY_CURRENT_USER, RUN_KEY)
}

pub fn set_registered(enabled: bool) -> io::Result<()> {
    set_registered_in(HKEY_CURRENT_USER, RUN_KEY, enabled)
}

pub fn blocked_by_windows() -> Option<bool> {
    let mut data = [0u8; 32];
    let mut size = data.len() as u32;
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVAL_KEY,
            ENTRY,
            RRF_RT_REG_BINARY,
            null_mut(),
            data.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match result {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Some(false),
        ERROR_SUCCESS => approval_disabled(&data[..size as usize]),
        _ => None,
    }
}

fn approval_disabled(data: &[u8]) -> Option<bool> {
    // Startup Apps keeps its approval state separately from the Run command.
    match data.get(..4)? {
        [2 | 6, 0, 0, 0] => Some(false),
        [3 | 7, 0, 0, 0] => Some(true),
        _ => None,
    }
}

fn is_registered_in(root: HKEY, subkey: PCWSTR) -> io::Result<bool> {
    let mut size = 0;
    let status = unsafe {
        RegGetValueW(
            root,
            subkey,
            ENTRY,
            RRF_RT_ANY,
            null_mut(),
            null_mut(),
            &mut size,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(true),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(false),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

fn set_registered_in(root: HKEY, subkey: PCWSTR, enabled: bool) -> io::Result<()> {
    let status = if enabled {
        let executable = std::env::current_exe()?;
        let command = startup_command(executable.as_os_str())?;
        if has_command(root, subkey, &command)? {
            return Ok(());
        }
        unsafe {
            RegSetKeyValueW(
                root,
                subkey,
                ENTRY,
                REG_SZ,
                command.as_ptr().cast(),
                size_of_val(command.as_slice()) as u32,
            )
        }
    } else {
        match unsafe { RegDeleteKeyValueW(root, subkey, ENTRY) } {
            ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => ERROR_SUCCESS,
            code => code,
        }
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(status as i32))
    }
}

fn has_command(root: HKEY, subkey: PCWSTR, command: &[u16]) -> io::Result<bool> {
    let mut existing = vec![0u16; command.len()];
    let mut size = size_of_val(existing.as_slice()) as u32;
    let mut kind = 0;
    let status = unsafe {
        RegGetValueW(
            root,
            subkey,
            ENTRY,
            RRF_RT_ANY,
            &mut kind,
            existing.as_mut_ptr().cast(),
            &mut size,
        )
    };
    match status {
        ERROR_SUCCESS => Ok(kind == REG_SZ && existing == command),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND | ERROR_MORE_DATA => Ok(false),
        code => Err(io::Error::from_raw_os_error(code as i32)),
    }
}

fn startup_command(executable: &OsStr) -> io::Result<Vec<u16>> {
    let mut command = OsString::from("\"");
    command.push(executable);
    command.push("\" ");
    command.push(START_IN_TRAY_ARG);
    let wide: Vec<u16> = command.encode_wide().chain([0]).collect();
    if wide.len() > MAX_COMMAND_LEN + 1 {
        return Err(io::Error::other(
            "Путь к WheelGlide слишком длинный для автозапуска Windows.",
        ));
    }
    Ok(wide)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null;
    use windows_sys::Win32::System::Registry::{
        KEY_QUERY_VALUE, KEY_SET_VALUE, REG_CREATED_NEW_KEY, REG_OPTION_VOLATILE, RegCloseKey,
        RegCreateKeyExW, RegDeleteKeyW,
    };

    #[test]
    fn quotes_the_executable_and_starts_in_the_tray() {
        let command = startup_command(OsStr::new(r"C:\Program Files\Мышь\wheelglide.exe")).unwrap();
        let decoded = String::from_utf16(&command[..command.len() - 1]).unwrap();
        assert_eq!(decoded, r#""C:\Program Files\Мышь\wheelglide.exe" --tray"#);
        assert_eq!(command.last(), Some(&0));
    }

    #[test]
    fn rejects_commands_longer_than_the_windows_run_limit() {
        let mut executable = "x".repeat(MAX_COMMAND_LEN - 3 - START_IN_TRAY_ARG.len());
        assert!(startup_command(OsStr::new(&executable)).is_ok());
        executable.push('x');
        assert!(startup_command(OsStr::new(&executable)).is_err());
    }

    #[test]
    fn distinguishes_windows_startup_approval_from_registration() {
        assert_eq!(approval_disabled(&[3, 0, 0, 0]), Some(true));
        assert_eq!(approval_disabled(&[7, 0, 0, 0]), Some(true));
        assert_eq!(approval_disabled(&[2, 0, 0, 0]), Some(false));
        assert_eq!(approval_disabled(&[0, 0, 0, 0]), None);
        assert_eq!(approval_disabled(&[3]), None);
    }

    #[test]
    #[ignore = "creates a volatile user registry key outside the Windows Run key"]
    fn toggles_registration_in_a_disposable_registry_key() {
        struct TestKey(HKEY, Vec<u16>);
        impl Drop for TestKey {
            fn drop(&mut self) {
                unsafe {
                    RegCloseKey(self.0);
                    RegDeleteKeyW(HKEY_CURRENT_USER, self.1.as_ptr());
                }
            }
        }

        let name: Vec<u16> = format!(r"Software\WheelGlide.AutostartTest.{}", std::process::id())
            .encode_utf16()
            .chain([0])
            .collect();
        let mut handle = null_mut();
        let mut disposition = 0;
        let status = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                name.as_ptr(),
                0,
                null(),
                REG_OPTION_VOLATILE,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                null(),
                &mut handle,
                &mut disposition,
            )
        };
        assert_eq!(status, ERROR_SUCCESS);
        if disposition != REG_CREATED_NEW_KEY {
            unsafe { RegCloseKey(handle) };
            panic!("temporary registry key already exists");
        }
        let key = TestKey(handle, name);
        assert!(!is_registered_in(key.0, null()).unwrap());
        let stale = startup_command(OsStr::new(r"C:\Old\wheelglide.exe")).unwrap();
        assert_eq!(
            unsafe {
                RegSetKeyValueW(
                    key.0,
                    null(),
                    ENTRY,
                    REG_SZ,
                    stale.as_ptr().cast(),
                    size_of_val(stale.as_slice()) as u32,
                )
            },
            ERROR_SUCCESS
        );
        let command = startup_command(std::env::current_exe().unwrap().as_os_str()).unwrap();
        assert!(!has_command(key.0, null(), &command).unwrap());
        set_registered_in(key.0, null(), true).unwrap();
        assert!(is_registered_in(key.0, null()).unwrap());
        assert!(has_command(key.0, null(), &command).unwrap());
        set_registered_in(key.0, null(), false).unwrap();
        set_registered_in(key.0, null(), false).unwrap();
        assert!(!is_registered_in(key.0, null()).unwrap());
    }
}

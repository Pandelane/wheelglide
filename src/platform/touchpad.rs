use std::io;
use std::mem::{size_of, transmute};
use std::ptr::null_mut;
use std::time::Instant;

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::HMONITOR;
use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows_sys::Win32::UI::Controls::{
    DestroySyntheticPointerDevice, HSYNTHETICPOINTERDEVICE, POINTER_FEEDBACK_MODE,
    POINTER_FEEDBACK_NONE, POINTER_TYPE_INFO, POINTER_TYPE_INFO_0,
};
use windows_sys::Win32::UI::Input::Pointer::{
    InjectSyntheticPointerInput, POINTER_FLAG_CONFIDENCE, POINTER_FLAG_INCONTACT,
    POINTER_FLAG_INRANGE, POINTER_INFO, POINTER_TOUCH_INFO,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    POINTER_INPUT_TYPE, PT_TOUCHPAD, SystemParametersInfoW,
};
use windows_sys::{s, w};

use super::last_error;
use crate::motion::{Frame, PAD_HEIGHT, PAD_WIDTH};

const SDCO_PHYSICAL_SIZE: i32 = 0x1;
const SDCO_TOUCHPAD_GESTURE_ONLY: i32 = 0x2;
const SPI_GETTOUCHPADPARAMETERS: u32 = 0x00AE;
const TOUCHPAD_PARAMETERS_VERSION_1: u32 = 1;
const SCROLL_DIRECTION_REVERSED: u32 = 1 << 9;

// These two ABI layouts come from WinUser.h and are not in windows-sys 0.61.
#[repr(C)]
struct DeviceCreationParams {
    pointer_type: POINTER_INPUT_TYPE,
    max_count: u32,
    feedback_mode: POINTER_FEEDBACK_MODE,
    monitor: HMONITOR,
    width: u32,
    height: u32,
    options: i32,
}

#[repr(C)]
#[derive(Default)]
struct TouchpadParametersV1 {
    version: u32,
    max_supported_contacts: u32,
    legacy_features: i32,
    status_flags: u32,
    settings_flags: u32,
    sensitivity: i32,
    cursor_speed: u32,
    feedback_intensity: u32,
    click_force_sensitivity: u32,
    right_click_zone_width: u32,
    right_click_zone_height: u32,
}

type CreateTouchpad =
    unsafe extern "system" fn(*const DeviceCreationParams) -> HSYNTHETICPOINTERDEVICE;

pub struct Touchpad {
    device: HSYNTHETICPOINTERDEVICE,
    clock: Instant,
    last_timestamp_ms: u128,
}

impl Touchpad {
    pub fn new() -> io::Result<Self> {
        let module = unsafe { GetModuleHandleW(w!("user32.dll")) };
        if module.is_null() {
            return Err(last_error("GetModuleHandleW(user32.dll)"));
        }
        let Some(create) = (unsafe { GetProcAddress(module, s!("CreateSyntheticPointerDevice2")) })
        else {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "this Windows build does not export CreateSyntheticPointerDevice2",
            ));
        };
        let create =
            unsafe { transmute::<unsafe extern "system" fn() -> isize, CreateTouchpad>(create) };
        let parameters = DeviceCreationParams {
            pointer_type: PT_TOUCHPAD,
            max_count: 2,
            feedback_mode: POINTER_FEEDBACK_NONE,
            monitor: null_mut(),
            width: PAD_WIDTH as u32,
            height: PAD_HEIGHT as u32,
            options: SDCO_PHYSICAL_SIZE | SDCO_TOUCHPAD_GESTURE_ONLY,
        };
        let device = unsafe { create(&parameters) };
        if device.is_null() {
            return Err(last_error("CreateSyntheticPointerDevice2(PT_TOUCHPAD)"));
        }
        Ok(Self {
            device,
            clock: Instant::now(),
            last_timestamp_ms: 0,
        })
    }

    pub fn direction_reversed(&self) -> io::Result<bool> {
        let mut parameters = TouchpadParametersV1 {
            version: TOUCHPAD_PARAMETERS_VERSION_1,
            ..Default::default()
        };
        let result = unsafe {
            SystemParametersInfoW(
                SPI_GETTOUCHPADPARAMETERS,
                size_of::<TouchpadParametersV1>() as u32,
                (&mut parameters as *mut TouchpadParametersV1).cast(),
                0,
            )
        };
        if result == 0 {
            return Err(last_error(
                "SystemParametersInfoW(SPI_GETTOUCHPADPARAMETERS)",
            ));
        }
        Ok(parameters.settings_flags & SCROLL_DIRECTION_REVERSED != 0)
    }

    pub fn send(&mut self, frame: Frame) -> io::Result<()> {
        let (y, flags) = match frame {
            Frame::Contact(y) => (
                y,
                POINTER_FLAG_INRANGE | POINTER_FLAG_INCONTACT | POINTER_FLAG_CONFIDENCE,
            ),
            Frame::Lift(y) => (y, POINTER_FLAG_CONFIDENCE),
        };
        let elapsed = self.clock.elapsed().as_millis();
        let timestamp_ms = elapsed.max(self.last_timestamp_ms + 1);
        let timestamp = (timestamp_ms % u128::from(u32::MAX)) as u32 + 1;
        let contact = |pointer_id, x| POINTER_TYPE_INFO {
            r#type: PT_TOUCHPAD,
            Anonymous: POINTER_TYPE_INFO_0 {
                touchInfo: POINTER_TOUCH_INFO {
                    pointerInfo: POINTER_INFO {
                        pointerId: pointer_id,
                        pointerFlags: flags,
                        ptHimetricLocation: POINT { x, y },
                        dwTime: timestamp,
                        ..Default::default()
                    },
                    ..Default::default()
                },
            },
        };
        let contacts = [contact(0, 3_000), contact(1, 7_000)];
        if unsafe {
            InjectSyntheticPointerInput(self.device, contacts.as_ptr(), contacts.len() as u32)
        } == 0
        {
            return Err(last_error(&format!(
                "InjectSyntheticPointerInput({frame:?})"
            )));
        }
        self.last_timestamp_ms = timestamp_ms;
        Ok(())
    }
}

impl Drop for Touchpad {
    fn drop(&mut self) {
        unsafe { DestroySyntheticPointerDevice(self.device) };
    }
}

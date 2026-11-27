use std::cell::{Cell, RefCell};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use std::sync::mpsc::{TryRecvError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetCursorPos,
    GetPhysicalCursorPos, HWND_TOPMOST, MSG, PM_REMOVE, PeekMessageW, PostThreadMessageW,
    RegisterClassW, SPI_GETMOUSEWHEELROUTING, SWP_NOACTIVATE, SWP_NOSIZE, SetWindowPos,
    SystemParametersInfoW, WM_MOUSEWHEEL, WM_QUIT, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE, WindowFromPoint,
};
use windows_sys::w;

use super::{
    Instance, Touchpad,
    apps::Target,
    hook::{self, Decisions, Input, Notch},
    last_error, modifiers_down, replay_queue, scroll,
};
use crate::motion::{FRAME_INTERVAL, Motion};
use crate::settings::{DEFAULT_GLIDE_MS, DEFAULT_STEP_MM, executable_name};

thread_local! {
    static WHEEL_MESSAGES: RefCell<Vec<(Instant, i16)>> = const { RefCell::new(Vec::new()) };
    static WHEEL_WINDOW: Cell<HWND> = const { Cell::new(null_mut()) };
}

#[test]
#[ignore = "requires an interactive Windows 11 desktop with hover scrolling and a still cursor"]
fn one_notch_reaches_a_win32_window_as_smooth_scroll() {
    let _instance = Instance::acquire().unwrap();
    let mut routing = 0u32;
    assert_ne!(
        unsafe {
            SystemParametersInfoW(
                SPI_GETMOUSEWHEELROUTING,
                0,
                (&mut routing as *mut u32).cast(),
                0,
            )
        },
        0,
        "{}",
        last_error("SPI_GETMOUSEWHEELROUTING")
    );
    assert_eq!(routing, 2, "enable Windows hover scrolling for this test");

    let window = TestWindow::at_cursor();
    let path = std::env::current_exe().unwrap();
    let disabled_app = [executable_name(&path.to_string_lossy()).unwrap()];
    let (send_wheel, receive_wheel) = sync_channel(4);
    let (send_ready, receive_ready) = sync_channel(1);
    let hook_thread = thread::spawn(move || hook::run(send_wheel, send_ready, None));
    let hook_id = receive_ready.recv().unwrap();

    for (notch, glide_ms, disabled) in [
        (120, 100, false),
        (120, DEFAULT_GLIDE_MS, false),
        (-120, DEFAULT_GLIDE_MS, false),
        (120, DEFAULT_GLIDE_MS, true),
    ] {
        let point = cursor_position();
        assert_ne!(
            unsafe {
                SetWindowPos(
                    window.0,
                    HWND_TOPMOST,
                    point.x - 50,
                    point.y - 50,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOACTIVATE,
                )
            },
            0
        );
        window.assert_targeted();
        let mut physical_cursor = POINT::default();
        assert_ne!(unsafe { GetPhysicalCursorPos(&mut physical_cursor) }, 0);
        let target = Target::at(physical_cursor).unwrap();
        assert!(target.is_excluded(&disabled_app));
        WHEEL_MESSAGES.with(|messages| messages.borrow_mut().clear());
        let (play_notch, motion_input) = sync_channel(1);
        let excluded = if disabled {
            disabled_app.to_vec()
        } else {
            Vec::new()
        };
        let decisions = Arc::new(Decisions::default());
        let worker_decisions = Arc::clone(&decisions);
        let worker = thread::spawn(move || {
            let mut touchpad = Touchpad::new()?;
            let sign = if touchpad.direction_reversed()? {
                -1
            } else {
                1
            };
            let mut motion = Motion::new(DEFAULT_STEP_MM as i32 * 100 * sign, glide_ms);
            scroll(
                &motion_input,
                &mut motion,
                &mut touchpad,
                &excluded,
                Some(&worker_decisions),
            )
        });
        window.assert_targeted();
        let input = if disabled {
            Input::Inspect(target)
        } else {
            Input::Wheel(Notch {
                target,
                delta: notch,
                point: physical_cursor,
                buttons: 0,
            })
        };
        assert!(play_notch.send(input).is_ok());
        let deadline = Instant::now() + Duration::from_millis(u64::from(glide_ms) + 300);
        while Instant::now() < deadline {
            window.assert_targeted();
            assert!(
                !modifiers_down(),
                "release Ctrl, Shift and Alt during the test"
            );
            pump_messages();
            thread::sleep(FRAME_INTERVAL);
        }
        drop(play_notch);
        worker.join().unwrap().unwrap();
        WHEEL_MESSAGES.with(|messages| {
            let messages = messages.borrow();
            if disabled {
                assert_eq!(decisions.lookup(target), Some(true));
                assert!(messages.is_empty(), "excluded window received a synthetic gesture");
                println!("Excluded window received no synthetic scroll messages.");
                return;
            }
            assert!(messages.len() >= 2, "expected several scroll messages");
            let span = messages.last().unwrap().0 - messages[0].0;
            let total: i32 = messages.iter().map(|&(_, delta)| i32::from(delta)).sum();
            println!(
                "Glide {glide_ms} ms, wheel delta {notch}: {} scroll messages over {} ms, total delta {total}.",
                messages.len(),
                span.as_millis(),
            );
            assert_eq!(total.signum(), i32::from(notch.signum()));
        });
    }

    let hook_input = receive_wheel.try_recv();
    assert_ne!(unsafe { PostThreadMessageW(hook_id, WM_QUIT, 0, 0) }, 0);
    hook_thread.join().unwrap().unwrap();
    assert!(
        matches!(hook_input, Err(TryRecvError::Empty)),
        "the hook recaptured synthetic scrolling"
    );
}

#[test]
#[ignore = "requires an interactive Windows 11 desktop"]
fn replays_raw_wheel_messages_to_their_original_windows() {
    let first = TestWindow::new(0);
    let second = TestWindow::new(0);
    let first_target = Target::from_window(first.0).unwrap();
    let second_target = Target::from_window(second.0).unwrap();
    let path = std::env::current_exe().unwrap();
    let excluded = [executable_name(&path.to_string_lossy()).unwrap()];
    let decisions = Decisions::default();
    decisions.resolve(first_target, &[]);
    decisions.resolve(second_target, &excluded);
    assert_eq!(decisions.lookup(first_target), Some(false));
    assert_eq!(decisions.lookup(second_target), Some(true));

    let (send, received) = sync_channel(1);
    let notch = |target, delta| {
        Input::Wheel(Notch {
            target,
            delta,
            point: POINT::default(),
            buttons: 0,
        })
    };
    assert!(send.send(notch(first_target, 120)).is_ok());
    let mut touchpad = Touchpad::new().unwrap();
    let mut motion = Motion::new(DEFAULT_STEP_MM as i32 * 100, DEFAULT_GLIDE_MS);
    drop(send);
    scroll(&received, &mut motion, &mut touchpad, &[], None).unwrap();
    pump_messages();
    assert_eq!(WHEEL_WINDOW.get(), first.0);

    let (send, received) = sync_channel(1);
    assert!(send.send(notch(second_target, -120)).is_ok());
    drop(send);
    replay_queue(&received);
    pump_messages();
    assert_eq!(WHEEL_WINDOW.get(), second.0);
    WHEEL_MESSAGES.with(|messages| {
        let deltas: Vec<_> = messages.borrow().iter().map(|&(_, delta)| delta).collect();
        assert_eq!(deltas, [120, -120]);
    });
}

fn pump_messages() {
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
        unsafe { DispatchMessageW(&message) };
    }
}

struct TestWindow(HWND);

impl TestWindow {
    fn at_cursor() -> Self {
        Self::new(WS_VISIBLE)
    }

    fn new(visible: u32) -> Self {
        let cursor = cursor_position();
        let class_name = w!("WheelGlideTestWindow");
        let module = unsafe { GetModuleHandleW(null()) };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            lpszClassName: class_name,
            ..Default::default()
        };
        if unsafe { RegisterClassW(&class) } == 0 {
            let error = std::io::Error::last_os_error();
            assert_eq!(
                error.raw_os_error(),
                Some(ERROR_CLASS_ALREADY_EXISTS as i32),
                "RegisterClassW: {error}"
            );
        }
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                class_name,
                w!("WheelGlide test"),
                WS_POPUP | visible,
                cursor.x - 50,
                cursor.y - 50,
                100,
                100,
                null_mut(),
                null_mut(),
                module,
                null(),
            )
        };
        assert!(!window.is_null(), "{}", last_error("CreateWindowExW"));
        Self(window)
    }

    fn assert_targeted(&self) {
        assert_eq!(
            unsafe { WindowFromPoint(cursor_position()) },
            self.0,
            "the cursor must stay over the test window"
        );
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

fn cursor_position() -> POINT {
    let mut point = POINT::default();
    assert_ne!(
        unsafe { GetCursorPos(&mut point) },
        0,
        "{}",
        last_error("GetCursorPos")
    );
    point
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_MOUSEWHEEL {
        WHEEL_WINDOW.set(window);
        WHEEL_MESSAGES.with(|messages| {
            messages
                .borrow_mut()
                .push((Instant::now(), (wparam >> 16) as i16));
        });
        return 0;
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

mod apps;
mod autostart;
mod hook;
#[cfg(test)]
mod live_test;
mod touchpad;
mod window;

use std::io;
use std::ptr::null;
use std::sync::Arc;
use std::sync::mpsc::SyncSender;
use std::sync::mpsc::{Receiver, TryRecvError, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_ALREADY_EXISTS, ERROR_INVALID_THREAD_ID, GetLastError, HANDLE,
};
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
use windows_sys::Win32::System::Threading::CreateMutexW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_CONTROL, VK_MENU, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{PostThreadMessageW, WM_QUIT};
use windows_sys::w;

use crate::Command;
use crate::motion::{FRAME_INTERVAL, Frame, Motion};
use crate::settings::Settings;
use hook::{Decisions, Input, Notch};
use touchpad::Touchpad;

const QUEUE_CAPACITY: usize = 32;

pub fn execute(command: Command) -> io::Result<()> {
    match command {
        Command::Check => {
            let touchpad = Touchpad::new()?;
            println!("Windows created a gesture-only Precision Touchpad.");
            println!(
                "Touchpad direction reversed: {}",
                touchpad.direction_reversed()?
            );
            Ok(())
        }
        Command::Run {
            step_mm,
            glide_ms,
            invert,
            start_in_tray,
        } => {
            let _instance = match Instance::acquire() {
                Ok(instance) => instance,
                Err(error)
                    if error.kind() == io::ErrorKind::AlreadyExists
                        && (start_in_tray || window::show_running()) =>
                {
                    return Ok(());
                }
                Err(error) => return Err(error),
            };
            window::run(step_mm, glide_ms, invert, start_in_tray)
        }
        Command::Help => unreachable!("help is handled before opening Win32 resources"),
    }
}

pub fn attach_console() {
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

pub fn show_startup_error(error: &io::Error) {
    window::show_error(std::ptr::null_mut(), &error.to_string());
}

struct Engine {
    thread: JoinHandle<io::Result<()>>,
    hook_id: u32,
}

impl Engine {
    fn start(settings: Settings) -> io::Result<Self> {
        let (send_ready, receive_ready) = sync_channel(1);
        let thread = thread::Builder::new()
            .name("wheel-motion".into())
            .spawn(move || run_engine(settings, send_ready))?;
        match receive_ready.recv() {
            Ok(hook_id) => Ok(Self { thread, hook_id }),
            Err(_) => join(thread).and(Err(io::Error::other(
                "could not start the mouse wheel hook",
            ))),
        }
    }

    fn is_finished(&self) -> bool {
        self.thread.is_finished()
    }

    fn request_stop(&self) -> io::Result<()> {
        if self.thread.is_finished() {
            return Ok(());
        }
        request_hook_stop(self.hook_id)
    }

    fn join(self) -> io::Result<()> {
        join(self.thread)
    }
}

fn request_hook_stop(id: u32) -> io::Result<()> {
    if unsafe { PostThreadMessageW(id, WM_QUIT, 0, 0) } == 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INVALID_THREAD_ID as i32) {
            return Err(io::Error::other(format!(
                "PostThreadMessageW(WM_QUIT): {error}"
            )));
        }
    }
    Ok(())
}

fn join(thread: JoinHandle<io::Result<()>>) -> io::Result<()> {
    thread
        .join()
        .map_err(|_| io::Error::other("the WheelGlide worker thread stopped unexpectedly"))?
}

fn run_engine(settings: Settings, ready: SyncSender<u32>) -> io::Result<()> {
    let Settings {
        step_mm,
        glide_ms,
        invert,
        excluded,
    } = settings;
    let mut touchpad = Touchpad::new()?;
    let reversed = touchpad.direction_reversed().unwrap_or_else(|error| {
        eprintln!("WheelGlide: {error}. Use --invert if needed.");
        false
    });
    let direction = if reversed ^ invert { -1 } else { 1 };
    let mut motion = Motion::new(step_mm as i32 * 100 * direction, glide_ms);
    let decisions = (!excluded.is_empty()).then(|| Arc::new(Decisions::default()));
    let (send_wheel, receive_wheel) = sync_channel(QUEUE_CAPACITY);
    let (send_ready, receive_ready) = sync_channel(1);
    let hook_decisions = decisions.clone();
    let hook_thread = thread::Builder::new()
        .name("wheel-hook".into())
        .spawn(move || hook::run(send_wheel, send_ready, hook_decisions))?;

    let Ok(hook_thread_id) = receive_ready.recv() else {
        return join(hook_thread);
    };
    if ready.send(hook_thread_id).is_err() {
        request_hook_stop(hook_thread_id)?;
        let result = join(hook_thread);
        replay_queue(&receive_wheel);
        return result;
    }
    let scroll_result = scroll(
        &receive_wheel,
        &mut motion,
        &mut touchpad,
        &excluded,
        decisions.as_deref(),
    );
    if scroll_result.is_err()
        && let Err(error) = request_hook_stop(hook_thread_id)
    {
        replay_queue(&receive_wheel);
        eprintln!("WheelGlide: {error}");
        return scroll_result;
    }
    let hook_result = join(hook_thread);
    if scroll_result.is_err() {
        replay_queue(&receive_wheel);
    }
    scroll_result.and(hook_result)
}

fn scroll(
    wheel: &Receiver<Input>,
    motion: &mut Motion,
    touchpad: &mut Touchpad,
    excluded: &[String],
    decisions: Option<&Decisions>,
) -> io::Result<()> {
    let mut next = None;
    while let Some(input) = next.take().or_else(|| wheel.recv().ok()) {
        match input {
            Input::Inspect(target) => {
                if let Some(decisions) = decisions {
                    decisions.resolve(target, excluded);
                }
            }
            Input::Wheel(notch) => {
                next = scroll_target(wheel, motion, touchpad, notch)?;
            }
        }
    }
    Ok(())
}

fn scroll_target(
    wheel: &Receiver<Input>,
    motion: &mut Motion,
    touchpad: &mut Touchpad,
    first: Notch,
) -> io::Result<Option<Input>> {
    let mut unsent = vec![first];
    let mut in_contact = false;
    motion.add_wheel(first.delta);

    let next = 'frames: loop {
        if modifiers_down() || !first.target.is_under_cursor() {
            break None;
        }
        let Some(frame) = motion.next_frame() else {
            break None;
        };
        let deadline = Instant::now() + FRAME_INTERVAL;
        if let Err(error) = touchpad.send(frame) {
            replay_unsent(unsent);
            return Err(error);
        }
        match frame {
            Frame::Contact(_) if in_contact => unsent.clear(),
            Frame::Contact(_) => in_contact = true,
            Frame::Lift(_) => in_contact = false,
        }
        // On Windows, thread::sleep uses a high-resolution timer when available.
        thread::sleep(deadline.saturating_duration_since(Instant::now()));
        for _ in 0..QUEUE_CAPACITY {
            match wheel.try_recv() {
                Ok(Input::Wheel(notch)) if notch.target == first.target => {
                    motion.add_wheel(notch.delta);
                    unsent.push(notch);
                }
                Ok(other) => break 'frames Some(other),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break 'frames None,
            }
        }
    };
    let lifted = motion.cancel().map_or(Ok(()), |lift| touchpad.send(lift));
    replay_unsent(unsent);
    if let Err(error) = lifted {
        if let Some(Input::Wheel(notch)) = next {
            replay_unsent([notch]);
        }
        return Err(error);
    }
    Ok(next)
}

fn replay_queue(wheel: &Receiver<Input>) {
    replay_unsent(wheel.try_iter().filter_map(|event| match event {
        Input::Wheel(notch) => Some(notch),
        Input::Inspect(_) => None,
    }));
}

fn replay_unsent(notches: impl IntoIterator<Item = Notch>) {
    for notch in notches {
        if let Err(error) = notch.replay() {
            eprintln!("WheelGlide: {error}");
        }
    }
}

fn modifiers_down() -> bool {
    [VK_CONTROL, VK_SHIFT, VK_MENU]
        .into_iter()
        .any(|key| unsafe { GetAsyncKeyState(i32::from(key)) } < 0)
}

fn last_error(operation: &str) -> io::Error {
    io::Error::other(format!("{operation}: {}", io::Error::last_os_error()))
}

struct Instance(HANDLE);

impl Instance {
    fn acquire() -> io::Result<Self> {
        let mutex = unsafe { CreateMutexW(null(), 0, w!("Local\\WheelGlide.MouseHook")) };
        if mutex.is_null() {
            return Err(last_error("CreateMutexW"));
        }
        let instance = Self(mutex);
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "another WheelGlide instance is already running",
            ));
        }
        Ok(instance)
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

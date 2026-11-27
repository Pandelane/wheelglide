mod tray;

use std::cell::RefCell;
use std::io;
use std::mem::size_of;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, CreateFontIndirectW, DEFAULT_GUI_FONT, DeleteObject, GetStockObject, HFONT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::Dialogs::{
    CommDlgExtendedError, GetOpenFileNameW, OFN_EXPLORER, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR,
    OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows_sys::Win32::UI::Controls::{BST_CHECKED, EM_SETLIMITTEXT};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForSystem};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, BM_GETCHECK, BM_SETCHECK, BN_CLICKED, BS_AUTOCHECKBOX,
    BS_DEFPUSHBUTTON, CB_ADDSTRING, CB_GETCURSEL, CB_RESETCONTENT, CB_SETCURSEL, CBS_DROPDOWNLIST,
    CBS_HASSTRINGS, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, ES_AUTOHSCROLL, ES_NUMBER, FindWindowW, GetMessageW,
    GetWindowTextW, GetWindowThreadProcessId, IDC_ARROW, IsDialogMessageW, LB_ADDSTRING,
    LB_GETCURSEL, LB_RESETCONTENT, LB_SETCURSEL, LBS_NOINTEGRALHEIGHT, LBS_NOTIFY, LoadCursorW,
    LoadIconW, MB_ICONERROR, MB_OK, MSG, MessageBoxW, NONCLIENTMETRICSW, PostMessageW,
    PostQuitMessage, RegisterClassW, SPI_GETNONCLIENTMETRICS, SW_HIDE, SW_RESTORE,
    SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SendMessageW, SetForegroundWindow, SetProcessDPIAware,
    SetTimer, SetWindowTextW, ShowWindow, SystemParametersInfoW, TranslateMessage, WM_ACTIVATE,
    WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_SETFONT, WM_TIMER, WNDCLASSW, WS_BORDER,
    WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP,
    WS_VISIBLE, WS_VSCROLL,
};
use windows_sys::core::PCWSTR;
use windows_sys::w;

use super::{Engine, apps, autostart, last_error};
use crate::settings::{Settings, config_path, executable_name, insert_exclusion};

const SAVE: u16 = 1;
const REMOVE: u16 = 100;
const ADD: u16 = 101;
const REFRESH: u16 = 102;
const BROWSE: u16 = 103;
const EXCLUDED: u16 = 104;
const RUNNING: u16 = 105;
const STEP: u16 = 106;
const GLIDE: u16 = 107;
const INVERT: u16 = 108;
const STATUS: u16 = 109;
const AUTOSTART: u16 = 110;
const AUTOSTART_STATUS: u16 = 111;
const ENGINE_TIMER: usize = 1;
const SHOW_EXISTING: u32 = WM_APP + 2;
const WINDOW_CLASS: PCWSTR = w!("WheelGlideSettingsWindow");

thread_local! {
    static VIEW: RefCell<Option<View>> = const { RefCell::new(None) };
    static TRAY: RefCell<Option<tray::Tray>> = const { RefCell::new(None) };
}

pub fn run(
    step_mm: Option<u32>,
    glide_ms: Option<u32>,
    invert: bool,
    start_in_tray: bool,
) -> io::Result<()> {
    let path = config_path()?;
    let (settings, load_error) = match Settings::load(&path) {
        Ok(settings) => (settings, None),
        Err(error) => (Settings::default(), Some(error)),
    };
    let overrides = ScrollOverrides {
        step_mm,
        glide_ms,
        invert,
    };

    unsafe { SetProcessDPIAware() };
    let module = unsafe { GetModuleHandleW(null()) };
    if module.is_null() {
        return Err(last_error("GetModuleHandleW"));
    }
    let dpi = unsafe { GetDpiForSystem() } as i32;
    let window = create_window(module, dpi)?;
    let mut tray = tray::Tray::new(window.0, module)?;
    let tray_available = tray.ensure_registered().is_ok();
    let view = View::new(window.0, module, dpi, path, settings, load_error, overrides)?;
    let first = view.step;
    if !tray_available {
        view.set_status("Ожидание области уведомлений Windows.");
    }
    TRAY.with(|slot| slot.replace(Some(tray)));
    VIEW.with(|slot| slot.replace(Some(view)));
    let result = message_loop(window.0, first, start_in_tray && tray_available);
    drop(window);
    TRAY.with(|slot| slot.take());
    let mut view = VIEW
        .with(|slot| slot.take())
        .expect("settings window initialized");
    result.and(view.stop_engine())
}

pub fn show_running() -> bool {
    let window = unsafe { FindWindowW(WINDOW_CLASS, null()) };
    if window.is_null() {
        return false;
    }
    let mut pid = 0;
    unsafe {
        if GetWindowThreadProcessId(window, &mut pid) != 0 {
            AllowSetForegroundWindow(pid);
        }
        PostMessageW(window, SHOW_EXISTING, 0, 0) != 0
    }
}

fn message_loop(window: HWND, first: HWND, start_in_tray: bool) -> io::Result<()> {
    if unsafe { SetTimer(window, ENGINE_TIMER, 1000, None) } == 0 {
        return Err(last_error("SetTimer"));
    }
    if !start_in_tray {
        unsafe {
            ShowWindow(window, SW_SHOWNORMAL);
            SetFocus(first);
        }
    }
    let mut message = MSG::default();
    loop {
        match unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } {
            -1 => return Err(last_error("GetMessageW")),
            0 => return Ok(()),
            _ => {
                if unsafe { IsDialogMessageW(window, &message) } == 0 {
                    unsafe {
                        TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
        }
    }
}

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        unsafe { DestroyWindow(self.0) };
    }
}

fn create_window(module: HINSTANCE, dpi: i32) -> io::Result<Window> {
    let icon = unsafe { LoadIconW(module, tray::ICON_RESOURCE) };
    if icon.is_null() {
        return Err(last_error("LoadIconW (WheelGlide)"));
    }
    let class = WNDCLASSW {
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(window_proc),
        hInstance: module,
        hIcon: icon,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        hbrBackground: (COLOR_BTNFACE as usize + 1) as _,
        lpszClassName: WINDOW_CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassW(&class) } == 0 {
        return Err(last_error("RegisterClassW"));
    }
    let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
    let mut rect = RECT {
        right: scale(484, dpi),
        bottom: scale(476, dpi),
        ..Default::default()
    };
    if unsafe { AdjustWindowRectExForDpi(&mut rect, style, 0, 0, dpi as u32) } == 0 {
        return Err(last_error("AdjustWindowRectExForDpi"));
    }
    let window = unsafe {
        CreateWindowExW(
            0,
            WINDOW_CLASS,
            w!("WheelGlide"),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            rect.right - rect.left,
            rect.bottom - rect.top,
            null_mut(),
            null_mut(),
            module,
            null(),
        )
    };
    if window.is_null() {
        return Err(last_error("CreateWindowExW (WheelGlide)"));
    }
    Ok(Window(window))
}

unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        tray::CALLBACK => {
            let action = with_tray(|tray| tray.action(lparam)).flatten();
            match action {
                Some(tray::Action::Open) => reveal(window),
                Some(tray::Action::Menu) => {
                    if let Err(error) = tray::show_menu(window) {
                        reveal(window);
                        show_error(window, &error.to_string());
                    }
                }
                None => {}
            }
            return 0;
        }
        SHOW_EXISTING => {
            reveal(window);
            return 0;
        }
        WM_ACTIVATE if wparam as u16 != 0 => {
            with_view(|view| {
                view.refresh_autostart_status();
                true
            });
        }
        WM_CLOSE => {
            match with_tray(tray::Tray::ensure_registered) {
                Some(Ok(())) => {
                    unsafe { ShowWindow(window, SW_HIDE) };
                }
                Some(Err(error)) => {
                    show_error(window, &format!("WheelGlide завершит работу.\n\n{error}"));
                    unsafe { DestroyWindow(window) };
                }
                None => {}
            }
            return 0;
        }
        WM_COMMAND if lparam == 0 && wparam == tray::OPEN as usize => {
            reveal(window);
            return 0;
        }
        WM_COMMAND if lparam == 0 && wparam == tray::EXIT as usize => {
            unsafe { DestroyWindow(window) };
            return 0;
        }
        WM_COMMAND if (wparam >> 16) as u32 == BN_CLICKED => {
            if with_view(|view| view.command(wparam as u16)) {
                return 0;
            }
        }
        WM_TIMER if wparam == ENGINE_TIMER => {
            let recovered =
                with_tray(|tray| !tray.is_registered() && tray.ensure_registered().is_ok())
                    == Some(true);
            with_view(|view| {
                if recovered
                    && view
                        .engine
                        .as_ref()
                        .is_some_and(|engine| !engine.is_finished())
                {
                    view.set_status("Значок в области уведомлений восстановлен.");
                }
                view.check_engine();
                true
            });
            return 0;
        }
        WM_DESTROY => {
            with_tray(tray::Tray::remove);
            unsafe { PostQuitMessage(0) };
            return 0;
        }
        _ if message >= 0xc000 => {
            let restored =
                with_tray(|tray| tray.taskbar_restarted(message).then(|| tray.register()))
                    .flatten();
            if let Some(restored) = restored {
                if restored.is_err() {
                    unsafe { ShowWindow(window, SW_SHOWNOACTIVATE) };
                    with_view(|view| {
                        view.set_status("Значок в области уведомлений недоступен.");
                        true
                    });
                }
                return 0;
            }
        }
        _ => {}
    }
    unsafe { DefWindowProcW(window, message, wparam, lparam) }
}

fn with_view(action: impl FnOnce(&mut View) -> bool) -> bool {
    VIEW.with(|slot| {
        slot.try_borrow_mut()
            .ok()
            .is_some_and(|mut slot| slot.as_mut().is_some_and(action))
    })
}

fn with_tray<T>(action: impl FnOnce(&mut tray::Tray) -> T) -> Option<T> {
    TRAY.with(|slot| slot.try_borrow_mut().ok()?.as_mut().map(action))
}

fn reveal(window: HWND) {
    unsafe {
        ShowWindow(window, SW_RESTORE);
        SetForegroundWindow(window);
    }
}

struct ScrollOverrides {
    step_mm: Option<u32>,
    glide_ms: Option<u32>,
    invert: bool,
}

impl ScrollOverrides {
    fn applied(&self, saved: &Settings) -> Settings {
        Settings {
            step_mm: self.step_mm.unwrap_or(saved.step_mm),
            glide_ms: self.glide_ms.unwrap_or(saved.glide_ms),
            invert: self.invert || saved.invert,
            excluded: saved.excluded.clone(),
        }
    }

    fn accept_edits(&mut self, before: &Settings, after: &Settings) {
        if before.step_mm != after.step_mm {
            self.step_mm = None;
        }
        if before.glide_ms != after.glide_ms {
            self.glide_ms = None;
        }
        if before.invert != after.invert {
            self.invert = false;
        }
    }
}

struct View {
    window: HWND,
    step: HWND,
    glide: HWND,
    invert: HWND,
    autostart: HWND,
    autostart_registered: Option<bool>,
    autostart_status: HWND,
    excluded_list: HWND,
    running_list: HWND,
    status: HWND,
    add: HWND,
    running: Vec<apps::RunningApp>,
    excluded: Vec<String>,
    path: PathBuf,
    saved: Settings,
    overrides: ScrollOverrides,
    engine: Option<Engine>,
    _font: Font,
}

impl View {
    fn new(
        window: HWND,
        module: HINSTANCE,
        dpi: i32,
        path: PathBuf,
        settings: Settings,
        load_error: Option<io::Error>,
        overrides: ScrollOverrides,
    ) -> io::Result<Self> {
        let font = Font::system();
        let layout = Layout {
            window,
            module,
            dpi,
            font: font.handle,
        };
        layout.label(w!("Ход за щелчок, мм (3–20)"), [24, 27, 265, 20])?;
        let step = layout.edit(STEP, settings.step_mm, [313, 24, 145, 25])?;
        layout.label(w!("Затухание, мс (80–500)"), [24, 65, 265, 20])?;
        let glide = layout.edit(GLIDE, settings.glide_ms, [313, 62, 145, 25])?;
        let invert = layout.checkbox(
            INVERT,
            w!("Обратное направление"),
            [24, 101, 300, 24],
            settings.invert,
        )?;
        let autostart_registered = autostart::is_registered().ok();
        let autostart = layout.checkbox(
            AUTOSTART,
            w!("Запускать вместе с Windows"),
            [24, 129, 350, 24],
            autostart_registered.unwrap_or_default(),
        )?;
        if autostart_registered.is_none() {
            unsafe { EnableWindow(autostart, 0) };
        }
        let autostart_status = layout.control(
            w!("STATIC"),
            w!(""),
            AUTOSTART_STATUS,
            0,
            [24, 155, 434, 20],
        )?;

        layout.label(w!("Приложения без плавной прокрутки"), [24, 178, 420, 22])?;
        let excluded_list = layout.control(
            w!("LISTBOX"),
            w!(""),
            EXCLUDED,
            WS_BORDER | WS_VSCROLL | WS_TABSTOP | LBS_NOTIFY as u32 | LBS_NOINTEGRALHEIGHT as u32,
            [24, 205, 302, 102],
        )?;
        layout.button(w!("Удалить"), REMOVE, [340, 205, 118, 30])?;
        layout.label(w!("Запущенные приложения"), [24, 324, 302, 22])?;
        let running_list = layout.control(
            w!("COMBOBOX"),
            w!(""),
            RUNNING,
            WS_VSCROLL | WS_TABSTOP | CBS_DROPDOWNLIST as u32 | CBS_HASSTRINGS as u32,
            [24, 350, 302, 180],
        )?;
        let add = layout.button(w!("Добавить"), ADD, [340, 348, 118, 30])?;
        layout.button(w!("Обновить список"), REFRESH, [24, 384, 141, 28])?;
        layout.button(w!("Выбрать .exe…"), BROWSE, [175, 384, 151, 28])?;

        let status = layout.control(w!("STATIC"), w!(""), STATUS, 0, [24, 430, 302, 38])?;
        layout.control(
            w!("BUTTON"),
            w!("Сохранить"),
            SAVE,
            WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            [340, 428, 118, 31],
        )?;
        let excluded = settings.excluded.clone();
        let mut view = Self {
            window,
            step,
            glide,
            invert,
            autostart,
            autostart_registered,
            autostart_status,
            excluded_list,
            running_list,
            status,
            add,
            running: Vec::new(),
            excluded,
            path,
            saved: settings,
            overrides,
            engine: None,
            _font: font,
        };
        view.refresh_excluded(None);
        view.refresh_running();
        view.refresh_autostart_status();
        let status = if autostart_registered.is_some() {
            "Плавная прокрутка включена."
        } else {
            "Не удалось прочитать настройку автозапуска."
        };
        view.start_engine(status);
        if let Some(error) = load_error {
            show_error(
                window,
                &format!(
                    "Не удалось прочитать настройки. Использованы значения по умолчанию.\n\n{error}"
                ),
            );
        }
        Ok(view)
    }

    fn command(&mut self, id: u16) -> bool {
        match id {
            ADD => {
                if let Some(index) = selection(self.running_list, CB_GETCURSEL)
                    && let Some(app) = self.running.get(index)
                {
                    self.add_exclusion(app.name.clone());
                }
            }
            REMOVE => {
                if let Some(index) = selection(self.excluded_list, LB_GETCURSEL) {
                    if index < self.excluded.len() {
                        self.excluded.remove(index);
                        let selected =
                            (!self.excluded.is_empty()).then(|| index.min(self.excluded.len() - 1));
                        self.refresh_excluded(selected);
                        self.set_status("Есть несохранённые изменения.");
                    }
                } else {
                    self.set_status("Выберите приложение для удаления.");
                }
            }
            REFRESH => {
                self.refresh_running();
                if self.running.is_empty() {
                    self.set_status("Запустите приложение или выберите его .exe.");
                }
            }
            BROWSE => match pick_executable(self.window) {
                Ok(Some(name)) => self.add_exclusion(name),
                Ok(None) => {}
                Err(error) => show_error(self.window, &error.to_string()),
            },
            SAVE => self.save(),
            _ => return false,
        }
        true
    }

    fn add_exclusion(&mut self, name: String) {
        if !insert_exclusion(&mut self.excluded, name.clone()) {
            self.set_status("Это приложение уже в списке.");
            return;
        }
        self.refresh_excluded(self.excluded.binary_search(&name).ok());
        self.set_status("Есть несохранённые изменения.");
    }

    fn refresh_running(&mut self) {
        self.running = apps::running();
        unsafe { SendMessageW(self.running_list, CB_RESETCONTENT, 0, 0) };
        for app in &self.running {
            let label = wide(&app.label);
            unsafe { SendMessageW(self.running_list, CB_ADDSTRING, 0, label.as_ptr() as LPARAM) };
        }
        if !self.running.is_empty() {
            unsafe { SendMessageW(self.running_list, CB_SETCURSEL, 0, 0) };
        }
        unsafe { EnableWindow(self.add, i32::from(!self.running.is_empty())) };
    }

    fn refresh_excluded(&self, selected: Option<usize>) {
        unsafe { SendMessageW(self.excluded_list, LB_RESETCONTENT, 0, 0) };
        for name in &self.excluded {
            let name = wide(name);
            unsafe { SendMessageW(self.excluded_list, LB_ADDSTRING, 0, name.as_ptr() as LPARAM) };
        }
        if let Some(index) = selected {
            unsafe { SendMessageW(self.excluded_list, LB_SETCURSEL, index, 0) };
        }
    }

    fn save(&mut self) {
        let Some(step_mm) = Settings::step_mm(&edit_value(self.step)) else {
            self.set_status("Укажите ход от 3 до 20 мм.");
            unsafe { SetFocus(self.step) };
            return;
        };
        let Some(glide_ms) = Settings::glide_ms(&edit_value(self.glide)) else {
            self.set_status("Укажите затухание от 80 до 500 мс.");
            unsafe { SetFocus(self.glide) };
            return;
        };
        let settings = Settings {
            step_mm,
            glide_ms,
            invert: is_checked(self.invert),
            excluded: self.excluded.clone(),
        };
        if let Err(error) = settings.save(&self.path) {
            self.set_status("Настройки не сохранены.");
            show_error(
                self.window,
                &format!("Не удалось сохранить настройки.\n\n{error}"),
            );
            return;
        }
        self.overrides.accept_edits(&self.saved, &settings);
        self.saved = settings;
        let saved = match self.save_autostart() {
            Ok(()) => "Настройки сохранены.",
            Err(error) => {
                show_error(
                    self.window,
                    &format!("Не удалось изменить автозапуск.\n\n{error}"),
                );
                "Прокрутка сохранена. Автозапуск не изменён."
            }
        };
        self.refresh_autostart_status();
        if let Err(error) = self.request_engine_stop() {
            self.set_status("Настройки сохранены. Не удалось остановить прокрутку.");
            show_error(self.window, &error.to_string());
            return;
        }
        if let Err(error) = self.join_engine() {
            show_error(
                self.window,
                &format!("Предыдущий обработчик прокрутки завершился с ошибкой.\n\n{error}"),
            );
        }
        self.start_engine(saved);
    }

    fn save_autostart(&mut self) -> io::Result<()> {
        let enabled = is_checked(self.autostart);
        if self
            .autostart_registered
            .is_some_and(|registered| enabled || registered)
        {
            autostart::set_registered(enabled)?;
            self.autostart_registered = Some(enabled);
        }
        Ok(())
    }

    fn refresh_autostart_status(&self) {
        let message = if self.autostart_registered == Some(true) {
            match autostart::blocked_by_windows() {
                Some(true) => w!("Отключено в разделе «Автозагрузка» Windows."),
                Some(false) => w!(""),
                None => w!("Проверьте состояние в разделе «Автозагрузка» Windows."),
            }
        } else {
            w!("")
        };
        unsafe { SetWindowTextW(self.autostart_status, message) };
    }

    fn start_engine(&mut self, success: &str) {
        match Engine::start(self.overrides.applied(&self.saved)) {
            Ok(engine) => {
                self.engine = Some(engine);
                self.set_status(success);
            }
            Err(error) => {
                self.set_status("Плавная прокрутка выключена.");
                show_error(
                    self.window,
                    &format!("Не удалось запустить плавную прокрутку.\n\n{error}"),
                );
            }
        }
    }

    fn stop_engine(&mut self) -> io::Result<()> {
        self.request_engine_stop()?;
        self.join_engine()
    }

    fn request_engine_stop(&self) -> io::Result<()> {
        self.engine.as_ref().map_or(Ok(()), Engine::request_stop)
    }

    fn join_engine(&mut self) -> io::Result<()> {
        self.engine.take().map_or(Ok(()), Engine::join)
    }

    fn check_engine(&mut self) {
        if self.engine.as_ref().is_some_and(Engine::is_finished) {
            self.set_status("Плавная прокрутка остановлена.");
            if let Err(error) = self.join_engine() {
                show_error(self.window, &error.to_string());
            }
        }
    }

    fn set_status(&self, text: &str) {
        let text = wide(text);
        unsafe { SetWindowTextW(self.status, text.as_ptr()) };
    }
}

fn selection(control: HWND, message: u32) -> Option<usize> {
    let index = unsafe { SendMessageW(control, message, 0, 0) };
    usize::try_from(index).ok()
}

fn is_checked(checkbox: HWND) -> bool {
    (unsafe { SendMessageW(checkbox, BM_GETCHECK, 0, 0) }) == BST_CHECKED as LRESULT
}

fn edit_value(edit: HWND) -> String {
    let mut buf = [0u16; 8];
    let length = unsafe { GetWindowTextW(edit, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..length as usize])
}

fn pick_executable(window: HWND) -> io::Result<Option<String>> {
    let mut path = vec![0u16; 32_768];
    let mut dialog = OPENFILENAMEW {
        lStructSize: size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: window,
        lpstrFilter: w!("Программы (*.exe)\0*.exe\0"),
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrTitle: w!("Выбрать приложение для исключения"),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut dialog) } == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 {
            Ok(None)
        } else {
            Err(io::Error::other(format!(
                "Не удалось открыть выбор файла ({error:#x})."
            )))
        };
    }
    let path = String::from_utf16_lossy(
        &path[..path.iter().position(|&ch| ch == 0).unwrap_or(path.len())],
    );
    executable_name(&path)
        .map(Some)
        .ok_or_else(|| io::Error::other("Выберите исполняемый файл .exe."))
}

pub fn show_error(window: HWND, text: &str) {
    let text = wide(text);
    unsafe {
        MessageBoxW(
            window,
            text.as_ptr(),
            w!("WheelGlide"),
            MB_OK | MB_ICONERROR,
        )
    };
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn scale(value: i32, dpi: i32) -> i32 {
    (value * dpi + 48) / 96
}

struct Font {
    handle: HFONT,
    owned: bool,
}

impl Font {
    fn system() -> Self {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        if unsafe {
            SystemParametersInfoW(
                SPI_GETNONCLIENTMETRICS,
                metrics.cbSize,
                (&mut metrics as *mut NONCLIENTMETRICSW).cast(),
                0,
            )
        } != 0
        {
            let font = unsafe { CreateFontIndirectW(&metrics.lfMessageFont) };
            if !font.is_null() {
                return Self {
                    handle: font,
                    owned: true,
                };
            }
        }
        Self {
            handle: unsafe { GetStockObject(DEFAULT_GUI_FONT) },
            owned: false,
        }
    }
}

impl Drop for Font {
    fn drop(&mut self) {
        if self.owned {
            unsafe { DeleteObject(self.handle) };
        }
    }
}

struct Layout {
    window: HWND,
    module: HINSTANCE,
    dpi: i32,
    font: HFONT,
}

impl Layout {
    fn label(&self, text: PCWSTR, rect: [i32; 4]) -> io::Result<()> {
        self.control(w!("STATIC"), text, 0, 0, rect).map(|_| ())
    }

    fn button(&self, text: PCWSTR, id: u16, rect: [i32; 4]) -> io::Result<HWND> {
        self.control(w!("BUTTON"), text, id, WS_TABSTOP, rect)
    }

    fn checkbox(&self, id: u16, text: PCWSTR, rect: [i32; 4], checked: bool) -> io::Result<HWND> {
        let control = self.control(
            w!("BUTTON"),
            text,
            id,
            WS_TABSTOP | BS_AUTOCHECKBOX as u32,
            rect,
        )?;
        unsafe { SendMessageW(control, BM_SETCHECK, usize::from(checked), 0) };
        Ok(control)
    }

    fn edit(&self, id: u16, value: u32, rect: [i32; 4]) -> io::Result<HWND> {
        let text = wide(&value.to_string());
        let control = self.control(
            w!("EDIT"),
            text.as_ptr(),
            id,
            WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32 | ES_NUMBER as u32,
            rect,
        )?;
        unsafe { SendMessageW(control, EM_SETLIMITTEXT, 3, 0) };
        Ok(control)
    }

    fn control(
        &self,
        class: PCWSTR,
        text: PCWSTR,
        id: u16,
        style: u32,
        rect: [i32; 4],
    ) -> io::Result<HWND> {
        let [x, y, width, height] = rect.map(|value| scale(value, self.dpi));
        let control = unsafe {
            CreateWindowExW(
                0,
                class,
                text,
                WS_CHILD | WS_VISIBLE | style,
                x,
                y,
                width,
                height,
                self.window,
                usize::from(id) as _,
                self.module,
                null(),
            )
        };
        if control.is_null() {
            return Err(last_error("CreateWindowExW (control)"));
        }
        unsafe { SendMessageW(control, WM_SETFONT, self.font as WPARAM, 0) };
        Ok(control)
    }
}

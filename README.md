# WheelGlide

WheelGlide gives your mouse wheel the smooth feel of a two-finger touchpad gesture. Scrolling speeds up as you turn the wheel faster and gradually slows down when you stop.

You need Windows 11 with support for virtual touchpad input. A standard mouse works with the built-in Windows touchpad support. [How Windows handles virtual touchpad input](https://learn.microsoft.com/en-us/windows/win32/input-precisiontouchpad/precision-touchpad-guide#injecting-touchpad-input)

## Quick start

1. Double-click `wheelglide.exe`. If you only have the source code, [build WheelGlide](#build-from-source) first.
2. Once the settings window opens, try scrolling through a long page in your browser. Smooth scrolling is active as soon as WheelGlide starts.

The settings window and tray menu use Russian labels. The original labels are shown in parentheses below.

Closing the settings window sends WheelGlide to the system tray, where it keeps smoothing your scrolling. Click the mouse icon to reopen Settings. If the icon is hidden, look under the up arrow **˄** next to the clock. To quit, right-click the icon and choose **Exit** (**Выход**).

## Adjust scrolling

- **Distance per notch** (**Ход за щелчок**) controls how far you scroll with each notch of the wheel. By default, one notch corresponds to **7 mm** of movement on the virtual touchpad. Lower the value if pages scroll too far.
- **Glide duration** (**Затухание**) controls how quickly scrolling comes to a stop after the last notch. The default is **320 ms**. Raise it for more inertia.
- **Reverse direction** (**Обратное направление**) flips the scroll direction.

Click **Save** (**Сохранить**) to apply your changes.

### Turn off smooth scrolling for an app

1. Select the app under **Running apps** (**Запущенные приложения**) and click **Add** (**Добавить**). If the app is open and missing from the list, click **Refresh list** (**Обновить список**). If the app is closed, click **Choose .exe…** (**Выбрать .exe…**) and select its executable.
2. Make sure the app appears under **Apps without smooth scrolling** (**Приложения без плавной прокрутки**) and click **Save**.

To restore smooth scrolling, select the app in the exclusion list, click **Remove** (**Удалить**), and then click **Save**. The exclusion applies to every window from a process with the same `.exe` filename.

### Start WheelGlide with Windows

Check **Start with Windows** (**Запускать вместе с Windows**) and click **Save**. The next time you sign in, WheelGlide starts in the system tray. To turn off automatic startup, clear the checkbox and save again.

If Windows has disabled automatic startup for WheelGlide, turn it back on under **Settings → Apps → Startup**. If you move the `.exe` to another folder, open it from the new location and save again with the checkbox selected. [Windows startup settings](https://support.microsoft.com/en-us/windows/experience/startup-boot/configure-startup-applications-in-windows)

## Why scrolling can feel different across apps

How smooth scrolling feels depends on how each app handles touchpad gestures. WheelGlide smooths full notches of the vertical mouse wheel. Horizontal scrolling, partial steps from high-resolution wheels, and scrolling while holding **Ctrl**, **Shift**, or **Alt** go directly to the app.

## Build from source

To build on Windows, you need Rust and the MSVC build tools with the Windows SDK. [Rust setup on Windows](https://rust-lang.github.io/rustup/installation/windows-msvc.html)

Open PowerShell in the project folder and run the build command.

```powershell
cargo build --release --locked
```

Open the resulting `target\release\wheelglide.exe` in File Explorer.

### Diagnostics and tests

- `--check` checks whether WheelGlide can create a virtual touchpad. From the project folder, run `.\target\release\wheelglide.exe --check | Out-Host`. Use `--help` to see the available options.
- `--step-mm`, `--glide-ms`, and `--invert` set options for the current run. `--tray` starts WheelGlide in the system tray.
- WheelGlide stores scroll settings and app exclusions in `%APPDATA%\WheelGlide\settings.ini`.

The gesture test opens a window and needs an interactive Windows session with scrolling inactive windows on hover enabled. Keep the cursor still until the test finishes.

```powershell
cargo test --locked
cargo test --locked one_notch_reaches_a_win32_window_as_smooth_scroll -- --ignored --nocapture
```

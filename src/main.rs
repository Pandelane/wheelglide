#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod motion;
#[cfg(windows)]
mod platform;
mod settings;

use std::env;
use std::process::ExitCode;

use settings::Settings;

const START_IN_TRAY_ARG: &str = "--tray";

const USAGE: &str =
    "WheelGlide converts a standard vertical mouse wheel into a Precision Touchpad gesture.

Usage: wheelglide [--step-mm <3..20>] [--glide-ms <80..500>] [--invert] [--tray]
       wheelglide --check

  --step-mm    Finger travel per wheel notch (default: 7 mm)
  --glide-ms   Glide duration in milliseconds (default: 320)
  --invert     Reverse the wheel direction
  --tray       Start in the notification area
  --check      Check that Windows can create a synthetic touchpad
  -h, --help   Show this help

Launch without arguments to open Settings.";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Run {
        step_mm: Option<u32>,
        glide_ms: Option<u32>,
        invert: bool,
        start_in_tray: bool,
    },
    Check,
    Help,
}

impl Command {
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut args = args.into_iter();
        let mut step_mm = None;
        let mut glide_ms = None;
        let mut invert = false;
        let mut start_in_tray = false;

        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--step-mm" => {
                    step_mm = Some(
                        args.next()
                            .and_then(|value| Settings::step_mm(&value))
                            .ok_or("--step-mm expects an integer from 3 to 20")?,
                    );
                }
                "--glide-ms" => {
                    glide_ms = Some(
                        args.next()
                            .and_then(|value| Settings::glide_ms(&value))
                            .ok_or("--glide-ms expects an integer from 80 to 500")?,
                    );
                }
                "--invert" => invert = true,
                START_IN_TRAY_ARG => start_in_tray = true,
                "--check" => {
                    if args.next().is_some()
                        || invert
                        || step_mm.is_some()
                        || glide_ms.is_some()
                        || start_in_tray
                    {
                        return Err("--check must be used on its own".into());
                    }
                    return Ok(Self::Check);
                }
                "-h" | "--help" => return Ok(Self::Help),
                _ => return Err(format!("Unknown argument: {arg}")),
            }
        }
        Ok(Self::Run {
            step_mm,
            glide_ms,
            invert,
            start_in_tray,
        })
    }
}

fn main() -> ExitCode {
    let command = match Command::parse(env::args().skip(1)) {
        Ok(command) => command,
        Err(error) => {
            #[cfg(windows)]
            platform::attach_console();
            eprintln!("WheelGlide: {error}\n\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    if command == Command::Help {
        #[cfg(windows)]
        platform::attach_console();
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }

    #[cfg(windows)]
    let result = {
        let diagnostic = command == Command::Check;
        if diagnostic {
            platform::attach_console();
        }
        platform::execute(command).inspect_err(|error| {
            if !diagnostic {
                platform::show_startup_error(error);
            }
        })
    };
    #[cfg(not(windows))]
    let result: Result<(), Box<dyn std::error::Error>> =
        Err("WheelGlide requires Windows 11 with synthetic touchpad support".into());

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("WheelGlide: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_default_scroll_settings_without_arguments() {
        assert_eq!(
            Command::parse([]),
            Ok(Command::Run {
                step_mm: None,
                glide_ms: None,
                invert: false,
                start_in_tray: false,
            })
        );
        let settings = Settings::default();
        assert_eq!(settings.step_mm, 7);
        assert_eq!(settings.glide_ms, 320);
    }

    #[test]
    fn parses_scroll_options() {
        let args = ["--step-mm", "20", "--glide-ms", "180", "--invert"].map(str::to_owned);
        assert_eq!(
            Command::parse(args),
            Ok(Command::Run {
                step_mm: Some(20),
                glide_ms: Some(180),
                invert: true,
                start_in_tray: false,
            })
        );
    }

    #[test]
    fn rejects_an_out_of_range_step() {
        assert!(Command::parse(["--step-mm", "0"].map(str::to_owned)).is_err());
    }

    #[test]
    fn rejects_an_out_of_range_glide_duration() {
        assert!(Command::parse(["--glide-ms", "501"].map(str::to_owned)).is_err());
    }

    #[test]
    fn check_rejects_run_options_even_when_they_match_defaults() {
        let args = ["--glide-ms", "320", "--check"].map(str::to_owned);
        assert!(Command::parse(args).is_err());
    }

    #[test]
    fn tray_flag_starts_in_the_notification_area() {
        assert_eq!(
            Command::parse([START_IN_TRAY_ARG.to_owned()]),
            Ok(Command::Run {
                step_mm: None,
                glide_ms: None,
                invert: false,
                start_in_tray: true,
            })
        );
    }
}

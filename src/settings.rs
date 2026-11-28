use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub const DEFAULT_STEP_MM: u32 = 7;
pub const DEFAULT_GLIDE_MS: u32 = 320;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub step_mm: u32,
    pub glide_ms: u32,
    pub invert: bool,
    pub excluded: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            step_mm: DEFAULT_STEP_MM,
            glide_ms: DEFAULT_GLIDE_MS,
            invert: false,
            excluded: Vec::new(),
        }
    }
}

impl Settings {
    pub fn step_mm(value: &str) -> Option<u32> {
        value
            .trim()
            .parse()
            .ok()
            .filter(|value| (3..=20).contains(value))
    }

    pub fn glide_ms(value: &str) -> Option<u32> {
        value
            .trim()
            .parse()
            .ok()
            .filter(|value| (80..=500).contains(value))
    }

    pub fn parse(contents: &str) -> io::Result<Self> {
        let mut settings = Self::default();
        for (index, line) in contents.lines().enumerate() {
            let line = line.trim_start();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let invalid = || {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Invalid settings entry on line {}", index + 1),
                )
            };
            let (key, value) = line.split_once('=').ok_or_else(invalid)?;
            match key.trim() {
                "step_mm" => settings.step_mm = Self::step_mm(value).ok_or_else(invalid)?,
                "glide_ms" => settings.glide_ms = Self::glide_ms(value).ok_or_else(invalid)?,
                "invert" => settings.invert = value.trim().parse().map_err(|_| invalid())?,
                "exclude" => {
                    let name = executable_name(value.trim_end()).ok_or_else(invalid)?;
                    insert_exclusion(&mut settings.excluded, name);
                }
                _ => {}
            }
        }
        Ok(settings)
    }

    fn encode(&self) -> String {
        let mut text = format!(
            "step_mm={}\nglide_ms={}\ninvert={}\n",
            self.step_mm, self.glide_ms, self.invert
        );
        for name in &self.excluded {
            text.push_str("exclude=");
            text.push_str(name);
            text.push('\n');
        }
        text
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        match fs::read_to_string(path) {
            Ok(contents) => Self::parse(&contents),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let directory = path
            .parent()
            .ok_or_else(|| io::Error::other("The settings path has no parent folder"))?;
        fs::create_dir_all(directory)?;
        let pending = path.with_extension("tmp");
        fs::write(&pending, self.encode())?;
        fs::rename(pending, path)
    }
}

pub fn config_path() -> io::Result<PathBuf> {
    std::env::var_os("APPDATA")
        .filter(|path| !path.is_empty())
        .map(|base| PathBuf::from(base).join("WheelGlide").join("settings.ini"))
        .ok_or_else(|| io::Error::other("The Windows APPDATA environment variable is missing"))
}

pub fn executable_name(path: &str) -> Option<String> {
    let name = path.rsplit(['\\', '/']).next()?.to_lowercase();
    if !name.ends_with(".exe") || name.len() <= 4 || name.contains(['\r', '\n', '\0']) {
        return None;
    }
    Some(name)
}

pub fn insert_exclusion(excluded: &mut Vec<String>, name: String) -> bool {
    match excluded.binary_search(&name) {
        Ok(_) => false,
        Err(index) => {
            excluded.insert(index, name);
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_with_case_insensitive_exclusions() {
        let settings = Settings::parse(concat!(
            "step_mm=9\r\nglide_ms=400\ninvert=true\n",
            "exclude=Notepad.EXE\nexclude=notepad.exe\nexclude=Editor.exe\n",
        ))
        .unwrap();

        assert_eq!(settings.step_mm, 9);
        assert_eq!(settings.glide_ms, 400);
        assert!(settings.invert);
        assert_eq!(settings.excluded, ["editor.exe", "notepad.exe"]);
        assert_eq!(Settings::parse(&settings.encode()).unwrap(), settings);
    }

    #[test]
    fn rejects_invalid_persisted_scroll_values() {
        assert!(Settings::parse("step_mm=0").is_err());
        assert!(Settings::parse("glide_ms=501").is_err());
    }

    #[test]
    fn preserves_leading_whitespace_in_executable_names() {
        let settings = Settings::parse("exclude=\u{a0}editor.exe\n").unwrap();
        assert_eq!(settings.excluded, ["\u{a0}editor.exe"]);
        assert_eq!(Settings::parse(&settings.encode()).unwrap(), settings);
    }

    #[test]
    fn file_picker_and_process_paths_identify_the_same_app() {
        let picked = executable_name(r"C:\Program Files\Editor\Editor.EXE");
        let process = executable_name(r"C:\Program Files\Editor\editor.exe");
        assert_eq!(picked.as_deref(), Some("editor.exe"));
        assert_eq!(picked, process);
    }
}

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

use crate::devices::{read_if_there, write_atomic};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppEntry {
    pub name: String,
    /// A profile of the browser `name` (`profiles::Profile::id`): this entry
    /// opens links in that profile. `None`: the browser itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    pub hotkey: Option<String>,
    pub is_installed: bool,
    #[serde(default)]
    pub is_hidden: bool,
}

impl AppEntry {
    pub fn new(name: String, profile: Option<String>) -> AppEntry {
        AppEntry { name, profile, hotkey: None, is_installed: true, is_hidden: false }
    }

    /// Whether this is the entry for the browser `name` (in `profile`).
    pub fn is(&self, name: &str, profile: Option<&str>) -> bool {
        self.name == name && self.profile.as_deref() == profile
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    pub apps: Vec<AppEntry>,
    pub picker_height: u32,
    pub is_setup: bool,
    /// App links LinkLane catches (`app_links.rs`).
    #[serde(default)]
    pub link_prefixes: Vec<crate::app_links::LinkPrefix>,
    /// The file couldn't be read, so these are the defaults: saving them would
    /// lose the user's own. Only the windows ever get to see it.
    #[serde(skip_deserializing, skip_serializing_if = "std::ops::Not::not")]
    pub keep_file: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            apps: Vec::new(),
            picker_height: 300,
            is_setup: false,
            link_prefixes: Vec::new(),
            keep_file: false,
        }
    }
}

fn settings_path() -> PathBuf {
    let config_dir = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    let app_dir = config_dir.join("com.eliostruyf.linklane");
    fs::create_dir_all(&app_dir).ok();
    app_dir.join("settings.json")
}

/// The saved settings, or the defaults, and what went wrong, for the log: this
/// runs before there is one.
pub fn load_settings() -> (Settings, Option<String>) {
    load_from(&settings_path())
}

pub fn save_settings(settings: &Settings) {
    save_to(&settings_path(), settings);
}

/// A damaged file is kept as `settings.json.bad`. One that can't be read, or
/// kept that way, stays as it is (`keep_file`): it may well be fine.
fn load_from(path: &Path) -> (Settings, Option<String>) {
    let keep = |why: String| {
        let settings = Settings { keep_file: true, ..Settings::default() };
        (settings, Some(format!("{why}. Changes aren't saved until LinkLane starts again and can read it.")))
    };
    let data = match read_if_there(path) {
        Ok(Some(data)) => data,
        // The file or its folder is a link, such as to a drive that isn't there
        // yet when LinkLane starts.
        Ok(None) if path.is_symlink() || !path.parent().is_some_and(Path::is_dir) => {
            return keep(format!("{} links to something that isn't there", path.display()));
        }
        Ok(None) => return (Settings::default(), None),
        Err(e) => return keep(e.to_string()),
    };
    match serde_json::from_slice(&data) {
        Ok(settings) => (settings, None),
        Err(e) => {
            let damaged = format!("{} is damaged ({e})", path.display());
            let aside = path.with_extension("json.bad");
            match fs::rename(path, &aside) {
                Ok(()) => (Settings::default(), Some(format!("{damaged}, kept as {}", aside.display()))),
                Err(e) => keep(format!("{damaged} and can't be moved aside ({e})")),
            }
        }
    }
}

fn save_to(path: &Path, settings: &Settings) {
    if settings.keep_file {
        log::warn!("settings: not saved, {} couldn't be read at the start", path.display());
        return;
    }
    let Ok(json) = serde_json::to_string_pretty(settings) else {
        return;
    };
    // Through a link: it would be replaced by a file.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    if let Err(e) = write_atomic(&path, json.as_bytes()) {
        log::warn!("settings: can't save {}: {e}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("linklane-settings-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn with_safari() -> Settings {
        Settings { apps: vec![AppEntry::new("Safari".into(), None)], ..Settings::default() }
    }

    #[test]
    fn a_missing_file_gives_the_defaults() {
        let dir = temp_dir("missing");
        let path = dir.join("settings.json");
        let (settings, problem) = load_from(&path);
        assert!(settings.apps.is_empty() && !settings.keep_file && problem.is_none());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_damaged_file_is_kept_aside_not_overwritten() {
        let dir = temp_dir("damaged");
        let path = dir.join("settings.json");
        // Cut off, and not UTF-8.
        for damaged in [&b"{\"apps\":[{\"name\":\"Saf"[..], &b"{\"apps\":[],\"x\":\"\xff\"}"[..]] {
            fs::write(&path, damaged).unwrap();
            let (settings, problem) = load_from(&path);
            assert!(settings.apps.is_empty() && problem.is_some());
            // The next save works, and doesn't lose what was there.
            save_to(&path, &with_safari());
            assert_eq!(fs::read(dir.join("settings.json.bad")).unwrap(), damaged);
            assert!(load_from(&path).0.apps[0].is("Safari", None));
        }
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_file_that_cant_be_read_or_moved_aside_is_never_overwritten() {
        let dir = temp_dir("unreadable");
        // Reading a folder fails, on every system and as any user.
        let path = dir.join("settings.json");
        fs::create_dir(&path).unwrap();
        let (settings, problem) = load_from(&path);
        assert!(settings.keep_file && problem.is_some());

        // Damaged, and its place aside is taken.
        fs::remove_dir(&path).unwrap();
        fs::write(&path, "damaged").unwrap();
        fs::create_dir_all(dir.join("settings.json.bad/x")).unwrap();
        let (settings, problem) = load_from(&path);
        assert!(settings.keep_file && problem.is_some());
        save_to(&path, &settings);
        assert_eq!(fs::read_to_string(&path).unwrap(), "damaged");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_failed_save_leaves_the_file_as_it_was() {
        let dir = temp_dir("save");
        let path = dir.join("settings.json");
        save_to(&path, &with_safari());
        // The temporary file can't be made: nothing else may be touched.
        fs::create_dir(dir.join("settings.json.tmp")).unwrap();
        save_to(&path, &Settings::default());
        assert!(load_from(&path).0.apps[0].is("Safari", None));
        fs::remove_dir_all(&dir).ok();
    }

    #[cfg(unix)]
    #[test]
    fn saves_through_a_link() {
        let dir = temp_dir("link");
        let (path, real) = (dir.join("settings.json"), dir.join("real.json"));
        fs::write(&real, "{}").unwrap();
        std::os::unix::fs::symlink(&real, &path).unwrap();
        save_to(&path, &with_safari());
        assert!(path.is_symlink());
        assert!(load_from(&real).0.apps[0].is("Safari", None));

        // Gone when LinkLane starts, back before it saves.
        let away = dir.join("away.json");
        fs::rename(&real, &away).unwrap();
        let (settings, problem) = load_from(&path);
        assert!(problem.is_some());
        fs::rename(&away, &real).unwrap();
        save_to(&path, &settings);
        assert!(path.is_symlink() && load_from(&real).0.apps[0].is("Safari", None));

        // The same for the folder.
        assert!(load_from(&dir.join("no-folder/settings.json")).0.keep_file);
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn old_settings_load_and_plain_entries_stay_as_they_were() {
        let old = r#"{"apps":[{"name":"Safari","hotkey":"s","is_installed":true}],"picker_height":300,"is_setup":true}"#;
        let settings: Settings = serde_json::from_str(old).unwrap();
        assert!(settings.apps[0].is("Safari", None));
        // A plain entry is written without `profile`, so an older LinkLane reads it as before.
        assert!(!serde_json::to_string(&settings).unwrap().contains("profile"));
    }

    #[test]
    fn a_profile_entry_is_its_own_entry() {
        let entry = AppEntry::new("Google Chrome".into(), Some("Profile 2".into()));
        assert!(entry.is("Google Chrome", Some("Profile 2")));
        assert!(!entry.is("Google Chrome", None));
        assert!(serde_json::to_string(&entry).unwrap().contains(r#""profile":"Profile 2""#));
    }
}

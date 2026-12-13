use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// How many projects File > Recent Projects remembers.
pub const MAX_RECENT_PROJECTS: usize = 5;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    pub fullscreen: bool,
    /// Project files most recently loaded or saved, newest first, at most
    /// `MAX_RECENT_PROJECTS` — backs File > Recent Projects, defaults the directory shown in
    /// the Open / Save As dialogs, and names the project `open_last_project` reopens.
    #[serde(default)]
    pub recent_projects: Vec<PathBuf>,
    /// Whether startup reopens `recent_projects[0]` automatically (Settings dialog).
    #[serde(default)]
    pub open_last_project: bool,
    /// The single "last project" path older config files stored before `recent_projects`
    /// existed. Read only, to seed `recent_projects` on first load; never written back.
    #[serde(default, skip_serializing)]
    recent_path: Option<PathBuf>,
}

/// Moves `path` to the front of `list` (adding it if new), dropping any other entry for the
/// same file — compared case-insensitively, as Windows paths are — and trimming the list to
/// `MAX_RECENT_PROJECTS`.
pub fn push_recent(list: &mut Vec<PathBuf>, path: PathBuf) {
    remove_recent(list, &path);
    list.insert(0, path);
    list.truncate(MAX_RECENT_PROJECTS);
}

/// Removes every entry of `list` naming the same file as `path` (case-insensitively).
pub fn remove_recent(list: &mut Vec<PathBuf>, path: &Path) {
    list.retain(|entry| !same_path(entry, path));
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().to_string_lossy().to_lowercase() == b.as_os_str().to_string_lossy().to_lowercase()
}

/// The project startup should open automatically: the most recent one, only when the user
/// turned on "Open last project at startup".
pub fn startup_project(config: &AppConfig) -> Option<&Path> {
    if !config.open_last_project {
        return None;
    }
    config.recent_projects.first().map(PathBuf::as_path)
}

/// Config lives under `%APPDATA%\Tischer\PhotoMatic\config.json`. Resolved by hand (rather
/// than via the cross-platform `directories` crate) because that crate's `dirs-sys` dependency
/// pulls in `windows-sys`/`windows-targets`, which conflicts with native-windows-gui's `winapi`
/// import of `GetWindowSubclass` (exported by comctl32.dll only by ordinal, not by name) and
/// makes the app fail to start with an "Entry Point Not Found" error. PhotoMatic is
/// Windows-only, so the cross-platform abstraction wasn't earning its keep anyway.
pub fn config_path() -> PathBuf {
    let appdata = std::env::var("APPDATA").expect("%APPDATA% is not set");
    PathBuf::from(appdata)
        .join("Tischer")
        .join("PhotoMatic")
        .join("config.json")
}

pub fn load() -> AppConfig {
    load_from(&config_path())
}

pub fn save(config: &AppConfig) -> std::io::Result<()> {
    save_to(&config_path(), config)
}

fn load_from(path: &Path) -> AppConfig {
    let mut config: AppConfig = std::fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    if let Some(legacy) = config.recent_path.take() {
        if config.recent_projects.is_empty() {
            config.recent_projects.push(legacy);
        }
    }
    config
}

fn save_to(path: &Path, config: &AppConfig) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(config).expect("AppConfig always serializes");
    std::fs::write(path, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("photomatic-test-{}-{}", std::process::id(), name))
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn round_trips_through_json() {
        let path = temp_path("config-roundtrip.json");
        let config = AppConfig {
            fullscreen: true,
            recent_projects: paths(&[r"C:\projects\demo.json", r"D:\other.json"]),
            open_last_project: true,
            ..Default::default()
        };

        save_to(&path, &config).unwrap();
        let loaded = load_from(&path);

        assert_eq!(loaded, config);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn missing_file_falls_back_to_default() {
        let path = temp_path("config-missing.json");
        std::fs::remove_file(&path).ok();

        let loaded = load_from(&path);

        assert_eq!(loaded, AppConfig::default());
    }

    #[test]
    fn legacy_recent_path_seeds_the_recent_projects_list() {
        let path = temp_path("config-legacy.json");
        std::fs::write(&path, r#"{ "fullscreen": false, "recent_path": "C:\\projects\\old.json" }"#).unwrap();

        let loaded = load_from(&path);

        assert_eq!(loaded.recent_projects, paths(&[r"C:\projects\old.json"]));
        assert!(!loaded.open_last_project);
        assert!(!serde_json::to_string(&loaded).unwrap().contains("recent_path"));
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn push_recent_puts_the_newest_first() {
        let mut list = paths(&[r"C:\a.json"]);
        push_recent(&mut list, PathBuf::from(r"C:\b.json"));
        assert_eq!(list, paths(&[r"C:\b.json", r"C:\a.json"]));
    }

    #[test]
    fn push_recent_moves_an_existing_entry_instead_of_duplicating_it() {
        let mut list = paths(&[r"C:\a.json", r"C:\b.json", r"C:\c.json"]);
        push_recent(&mut list, PathBuf::from(r"c:\B.JSON"));
        assert_eq!(list, paths(&[r"c:\B.JSON", r"C:\a.json", r"C:\c.json"]));
    }

    #[test]
    fn push_recent_keeps_at_most_five() {
        let mut list = Vec::new();
        for i in 1..=7 {
            push_recent(&mut list, PathBuf::from(format!(r"C:\p{i}.json")));
        }
        assert_eq!(list, paths(&[r"C:\p7.json", r"C:\p6.json", r"C:\p5.json", r"C:\p4.json", r"C:\p3.json"]));
    }

    #[test]
    fn remove_recent_drops_the_entry_ignoring_case() {
        let mut list = paths(&[r"C:\a.json", r"C:\b.json"]);
        remove_recent(&mut list, Path::new(r"C:\A.json"));
        assert_eq!(list, paths(&[r"C:\b.json"]));
    }

    #[test]
    fn startup_project_requires_the_setting() {
        let mut config = AppConfig { recent_projects: paths(&[r"C:\a.json", r"C:\b.json"]), ..Default::default() };
        assert_eq!(startup_project(&config), None);

        config.open_last_project = true;
        assert_eq!(startup_project(&config), Some(Path::new(r"C:\a.json")));

        config.recent_projects.clear();
        assert_eq!(startup_project(&config), None);
    }
}

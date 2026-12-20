use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::db::DbError;
use crate::library::LibraryDb;

/// How many projects File > Recent Projects remembers.
pub const MAX_RECENT_PROJECTS: usize = 5;

/// The Snap distance setting's default (mm): what a 10 mm safe margin gave before it was a setting.
pub const DEFAULT_SNAP_DISTANCE_MM: f64 = 1.0;
/// The largest Snap distance the Settings dialog accepts (mm).
pub const MAX_SNAP_DISTANCE_MM: f64 = 20.0;

fn default_snap_distance() -> f64 {
    DEFAULT_SNAP_DISTANCE_MM
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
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
    /// The single "last project" path older `config.json` files stored before
    /// `recent_projects` existed. Read only by the one-time import, to seed `recent_projects`.
    #[serde(default)]
    recent_path: Option<PathBuf>,
    /// How close (mm) a photo or text area's edge must come to a line (page edge, margin,
    /// another area) to snap to it, in every album (Settings dialog); 0 turns snapping off.
    #[serde(default = "default_snap_distance")]
    pub snap_distance_mm: f64,
}

impl Default for AppConfig {
    fn default() -> AppConfig {
        AppConfig {
            fullscreen: false,
            recent_projects: Vec::new(),
            open_last_project: false,
            recent_path: None,
            snap_distance_mm: DEFAULT_SNAP_DISTANCE_MM,
        }
    }
}

/// The Settings dialog's Snap distance box: a number of mm from 0 to `MAX_SNAP_DISTANCE_MM`,
/// with a comma or a dot as the decimal separator.
pub fn parse_snap_distance(text: &str) -> Option<f64> {
    let value: f64 = text.trim().replace(',', ".").parse().ok()?;
    (value.is_finite() && (0.0..=MAX_SNAP_DISTANCE_MM).contains(&value)).then_some(value)
}

/// A snap distance as the Settings dialog shows it: whole numbers without decimals.
pub fn format_snap_distance(mm: f64) -> String {
    if mm.fract() == 0.0 {
        format!("{}", mm as i64)
    } else {
        format!("{mm}")
    }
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

/// Library keys for `AppConfig`'s settings.
const KEY_FULLSCREEN: &str = "fullscreen";
const KEY_OPEN_LAST_PROJECT: &str = "open_last_project";
const KEY_SNAP_DISTANCE: &str = "snap_distance_mm";

/// PhotoMatic's folder under `%APPDATA%` (`Tischer\PhotoMatic`). Resolved by hand (rather than
/// via the cross-platform `directories` crate) because that crate's `dirs-sys` dependency pulls
/// in `windows-sys`/`windows-targets`, which conflicts with native-windows-gui's `winapi` import
/// of `GetWindowSubclass` (exported by comctl32.dll only by ordinal, not by name) and makes the
/// app fail to start with an "Entry Point Not Found" error. PhotoMatic is Windows-only, so the
/// cross-platform abstraction wasn't earning its keep anyway.
fn app_data_dir() -> PathBuf {
    let appdata = std::env::var("APPDATA").expect("%APPDATA% is not set");
    PathBuf::from(appdata).join("Tischer").join("PhotoMatic")
}

/// The central library database (`library::LibraryDb`), where the settings are kept.
pub fn library_path() -> PathBuf {
    app_data_dir().join("photomatic.sqlite3")
}

/// Where settings were kept before the library database: imported once, then renamed
/// `config.json.imported`.
fn legacy_config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

/// Reads the settings from the library database, creating it on first run — and, on that first
/// run, importing an older `config.json` if there is one.
pub fn load() -> Result<AppConfig, DbError> {
    let mut db = LibraryDb::open(&library_path())?;
    if db.was_created() {
        import_legacy_config(&mut db, &legacy_config_path())?;
    }
    read(&db)
}

/// Writes the settings to the library database.
pub fn save(config: &AppConfig) -> Result<(), DbError> {
    write(&mut LibraryDb::open(&library_path())?, config)
}

fn read(db: &LibraryDb) -> Result<AppConfig, DbError> {
    Ok(AppConfig {
        fullscreen: db.get_bool(KEY_FULLSCREEN, false)?,
        open_last_project: db.get_bool(KEY_OPEN_LAST_PROJECT, false)?,
        recent_projects: db.recent_projects()?,
        snap_distance_mm: db.get_setting(KEY_SNAP_DISTANCE)?.and_then(|v| parse_snap_distance(&v)).unwrap_or(DEFAULT_SNAP_DISTANCE_MM),
        ..Default::default()
    })
}

fn write(db: &mut LibraryDb, config: &AppConfig) -> Result<(), DbError> {
    db.set_bool(KEY_FULLSCREEN, config.fullscreen)?;
    db.set_bool(KEY_OPEN_LAST_PROJECT, config.open_last_project)?;
    db.set_setting(KEY_SNAP_DISTANCE, &config.snap_distance_mm.to_string())?;
    db.set_recent_projects(&config.recent_projects)
}

/// Copies the settings from an older `config.json` at `json_path` into `db` and renames the
/// file `config.json.imported`, so it's imported once. Returns whether there was one.
fn import_legacy_config(db: &mut LibraryDb, json_path: &Path) -> Result<bool, DbError> {
    if !json_path.exists() {
        return Ok(false);
    }
    write(db, &load_json(json_path))?;
    let mut imported = json_path.as_os_str().to_owned();
    imported.push(".imported");
    std::fs::rename(json_path, imported)?;
    Ok(true)
}

/// Parses an older `config.json`; anything unreadable gives the defaults.
fn load_json(path: &Path) -> AppConfig {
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
    fn round_trips_through_the_library() {
        let mut db = LibraryDb::open_in_memory().unwrap();
        let config = AppConfig {
            fullscreen: true,
            recent_projects: paths(&[r"C:\projects\demo.json", r"D:\other.json"]),
            open_last_project: true,
            snap_distance_mm: 2.5,
            ..Default::default()
        };

        write(&mut db, &config).unwrap();

        assert_eq!(read(&db).unwrap(), config);
    }

    #[test]
    fn an_empty_library_gives_the_defaults() {
        let db = LibraryDb::open_in_memory().unwrap();
        assert_eq!(read(&db).unwrap(), AppConfig::default());
    }

    #[test]
    fn the_snap_distance_defaults_to_one_mm() {
        assert_eq!(AppConfig::default().snap_distance_mm, 1.0);
        // An unreadable stored value falls back to the default.
        let db = LibraryDb::open_in_memory().unwrap();
        db.set_setting(KEY_SNAP_DISTANCE, "lots").unwrap();
        assert_eq!(read(&db).unwrap().snap_distance_mm, 1.0);
    }

    #[test]
    fn the_snap_distance_box_accepts_0_to_20_mm() {
        assert_eq!(parse_snap_distance("1"), Some(1.0));
        assert_eq!(parse_snap_distance(" 2,5 "), Some(2.5));
        assert_eq!(parse_snap_distance("0"), Some(0.0));
        assert_eq!(parse_snap_distance("20"), Some(20.0));
        assert_eq!(parse_snap_distance("20.1"), None);
        assert_eq!(parse_snap_distance("-1"), None);
        assert_eq!(parse_snap_distance("abc"), None);
        assert_eq!(parse_snap_distance(""), None);
        assert_eq!(format_snap_distance(1.0), "1");
        assert_eq!(format_snap_distance(2.5), "2.5");
    }

    #[test]
    fn a_legacy_config_json_is_imported_once_and_renamed() {
        let path = temp_path("config-import.json");
        let imported = temp_path("config-import.json.imported");
        std::fs::remove_file(&imported).ok();
        std::fs::write(
            &path,
            r#"{ "fullscreen": true, "open_last_project": true, "recent_projects": ["C:\\a.json", "C:\\b.json"] }"#,
        )
        .unwrap();
        let mut db = LibraryDb::open_in_memory().unwrap();

        assert!(import_legacy_config(&mut db, &path).unwrap());

        let config = read(&db).unwrap();
        assert!(config.fullscreen);
        assert!(config.open_last_project);
        assert_eq!(config.recent_projects, paths(&[r"C:\a.json", r"C:\b.json"]));
        assert!(!path.exists());
        assert!(imported.exists());
        assert!(!import_legacy_config(&mut db, &path).unwrap(), "a second run finds nothing to import");
        std::fs::remove_file(&imported).ok();
    }

    #[test]
    fn a_legacy_recent_path_seeds_the_recent_projects_list() {
        let path = temp_path("config-legacy.json");
        std::fs::write(&path, r#"{ "fullscreen": false, "recent_path": "C:\\projects\\old.json" }"#).unwrap();

        let loaded = load_json(&path);

        assert_eq!(loaded.recent_projects, paths(&[r"C:\projects\old.json"]));
        assert!(!loaded.open_last_project);
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn an_unreadable_legacy_config_gives_the_defaults() {
        let path = temp_path("config-missing.json");
        std::fs::remove_file(&path).ok();
        assert_eq!(load_json(&path), AppConfig::default());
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

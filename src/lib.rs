//! PhotoMatic as a library, shared by its two programs: `photomatic` (the window, `run_gui`) and
//! `initialize_photomatic_settings_db` (`settings_db_path`, `reset_settings_db`). The modules stay
//! private; these few functions are the whole public surface.

mod about_modal;
mod album_designs;
mod album_export;
mod album_export_modal;
mod album_export_progress_modal;
mod album_layout;
mod album_pages;
mod album_pages_modal;
mod album_shortcuts;
mod album_text;
mod album_view;
mod app;
mod collection_modal;
mod collection_tree;
mod color_correction;
mod context_tabs;
mod dark_mode;
mod db;
mod docking;
mod exif;
mod explorer;
mod export;
mod export_modal;
mod export_progress_modal;
mod help;
mod image_cache;
mod image_viewer;
mod image_viewer_shortcuts;
mod keyboard;
mod library;
mod library_design_modal;
mod mnemonics;
mod nav_tree;
mod panel_background;
mod paper_defaults;
mod paper_sizes_modal;
mod pdf;
mod project;
mod properties_pane;
mod raw_linking;
mod scan;
mod settings;
mod settings_modal;
mod shortcuts;
mod text_background_modal;
mod thumbnails;
mod time_correction;
mod time_correction_modal;
mod time_links_modal;
mod tree_icons;
mod ui_labels;
mod ui_layout;
mod window_mode;

use std::path::{Path, PathBuf};

use native_windows_gui as nwg;
use nwg::NativeUi;

/// Runs the PhotoMatic window until it closes — the `photomatic` program.
pub fn run_gui() {
    // The File > Load / Save As dialogs use the Windows shell's IFileDialog (COM), which
    // requires COM to be initialized on the thread that uses it — native-windows-gui doesn't
    // do this itself. Without it, `nwg::FileDialog` fails (or crashes) when opened.
    unsafe {
        winapi::um::combaseapi::CoInitializeEx(
            std::ptr::null_mut(),
            winapi::um::objbase::COINIT_APARTMENTTHREADED,
        );
    }

    nwg::init().expect("Failed to init Native Windows GUI");
    // The system dialog font (normally Segoe UI 9pt), as every stock Windows dialog uses.
    ui_layout::set_system_message_font();

    // The settings live in the central library database. If it can't be opened (e.g. locked
    // or damaged), start with the defaults rather than not at all.
    let config = settings::load().unwrap_or_else(|err| {
        nwg::simple_message(
            "PhotoMatic",
            &format!("Could not open the PhotoMatic library ({}):\n{err}\n\nStarting with default settings.", settings::library_path().display()),
        );
        settings::AppConfig::default()
    });
    let app = app::App::build_ui(Default::default()).expect("Failed to build UI");
    app.init(config);

    keyboard::run_message_loop();
}

/// Where the central settings database (the library) lives.
pub fn settings_db_path() -> PathBuf {
    settings::library_path()
}

/// How many paper sizes `reset_settings_db` fills in.
pub const DEFAULT_PAPER_SIZE_COUNT: usize = paper_defaults::DEFAULT_PAPER_SIZES.len();

/// Deletes the central settings database at `path` (settings, Recent Projects, the design library,
/// paper sizes), creates it afresh and fills in the default paper sizes. Returns how many.
pub fn reset_settings_db(path: &Path) -> Result<usize, String> {
    let db = library::LibraryDb::reset(path).map_err(|err| err.to_string())?;
    db.seed_default_papers().map_err(|err| err.to_string())
}

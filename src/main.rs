#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod about_modal;
mod album_designs;
mod album_export;
mod album_export_modal;
mod album_export_progress_modal;
mod album_layout;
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
mod event_tree;
mod events;
mod exif;
mod explorer;
mod export;
mod export_modal;
mod export_progress_modal;
mod image_cache;
mod image_viewer;
mod image_viewer_shortcuts;
mod keyboard;
mod mnemonics;
mod nav_tree;
mod panel_background;
mod pdf;
mod project;
mod properties_pane;
mod raw_linking;
mod scan;
mod settings;
mod settings_modal;
mod shortcuts;
mod time_correction;
mod time_correction_modal;
mod tree_icons;
mod ui_labels;
mod ui_layout;
mod window_mode;

use native_windows_gui as nwg;
use nwg::NativeUi;

fn main() {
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

    let config = settings::load();
    let app = app::App::build_ui(Default::default()).expect("Failed to build UI");
    app.init(config);

    keyboard::run_message_loop();
}

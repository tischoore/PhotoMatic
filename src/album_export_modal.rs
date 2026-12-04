use std::cell::RefCell;
use std::path::PathBuf;
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;

use crate::album_export::{self, AlbumExportOptions, Quality};
use crate::ui_labels;

/// Opens the album's Export dialog on its own thread (the same dialog-per-thread pattern as
/// `export_modal.rs`, including its own COM initialization for the Browse button's
/// `nwg::FileDialog`). `suggested` prefills the file box. The handle's `join()` yields
/// `Some(AlbumExportOptions)` when Export was chosen, `None` on Cancel/Esc/close.
pub fn open(suggested: PathBuf, sender: nwg::NoticeSender) -> thread::JoinHandle<Option<AlbumExportOptions>> {
    thread::spawn(move || {
        unsafe {
            winapi::um::combaseapi::CoInitializeEx(std::ptr::null_mut(), winapi::um::objbase::COINIT_APARTMENTTHREADED);
        }

        let dialog = AlbumExportDialog::build_ui(Default::default()).expect("Failed to build the Export Album dialog");
        crate::dark_mode::apply_title_bar(&dialog.window, crate::dark_mode::apps_use_dark_theme());
        crate::ui_layout::fix_text_input_frames(&dialog.window.handle);
        dialog.file_input.set_text(&suggested.to_string_lossy());
        dialog.quality_low.set_check_state(nwg::RadioButtonState::Checked);
        bind_dialog_keys(&dialog.window, &dialog.export_btn);
        dialog.file_input.set_focus();

        nwg::dispatch_thread_events();

        unsafe {
            winapi::um::combaseapi::CoUninitialize();
        }

        sender.notice();
        dialog.result.take()
    })
}

/// Enter and Esc, as in any Windows dialog: `nwg::dispatch_thread_events` runs messages through
/// `IsDialogMessageW`, which turns Enter into `IDOK` and Esc into `IDCANCEL`. `IDOK` presses the
/// default button `default_btn` (also drawn as the default); `IDCANCEL` closes the window, which
/// the dialog treats as Cancel.
pub fn bind_dialog_keys(window: &nwg::Window, default_btn: &nwg::Button) {
    use winapi::um::winuser::{PostMessageW, SendMessageW, BM_CLICK, BM_SETSTYLE, BS_DEFPUSHBUTTON, IDCANCEL, IDOK, WM_CLOSE, WM_COMMAND};
    const DIALOG_KEYS_HANDLER_ID: usize = 0x5054_0031;
    let button = default_btn.handle.hwnd().map_or(0, |h| h as usize);
    if button != 0 {
        unsafe {
            SendMessageW(button as _, BM_SETSTYLE, BS_DEFPUSHBUTTON as usize, 1);
        }
    }
    let _ = nwg::bind_raw_event_handler(&window.handle, DIALOG_KEYS_HANDLER_ID, move |hwnd, msg, w, l| {
        if msg != WM_COMMAND || l != 0 {
            return None;
        }
        match (w & 0xFFFF) as i32 {
            IDOK if button != 0 => unsafe {
                PostMessageW(button as _, BM_CLICK, 0, 0);
                Some(0)
            },
            IDCANCEL => unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
                Some(0)
            },
            _ => None,
        }
    });
}

#[derive(Default, NwgUi)]
pub struct AlbumExportDialog {
    result: RefCell<Option<AlbumExportOptions>>,

    #[nwg_control(size: (440, 248), position: (560, 260), title: "Export Album", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [AlbumExportDialog::exit])]
    window: nwg::Window,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_FILE, position: (16, 16), size: (408, 20))]
    file_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (16, 38), size: (312, 24))]
    file_input: nwg::TextInput,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_BROWSE, position: (334, 37), size: (90, 26))]
    #[nwg_events(OnButtonClick: [AlbumExportDialog::browse])]
    browse_btn: nwg::Button,

    #[nwg_control(parent: window, text: "Resolution:", position: (16, 78), size: (408, 20))]
    quality_label: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_HIGH, position: (28, 100), size: (100, 22), flags: "VISIBLE|GROUP|TAB_STOP")]
    quality_high: nwg::RadioButton,

    #[nwg_control(parent: window, text: "Original pictures; edited ones lossless (PNG)", position: (132, 102), size: (292, 20))]
    quality_high_hint: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_MEDIUM, position: (28, 126), size: (100, 22), flags: "VISIBLE")]
    quality_medium: nwg::RadioButton,

    #[nwg_control(parent: window, text: "JPEG, 90% quality, up to 300 DPI", position: (132, 128), size: (292, 20))]
    quality_medium_hint: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_LOW, position: (28, 152), size: (100, 22), flags: "VISIBLE")]
    quality_low: nwg::RadioButton,

    #[nwg_control(parent: window, text: "JPEG, 75% quality, up to 150 DPI", position: (132, 154), size: (292, 20))]
    quality_low_hint: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_OK, position: (238, 202), size: (90, 30))]
    #[nwg_events(OnButtonClick: [AlbumExportDialog::export])]
    export_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_CANCEL, position: (334, 202), size: (90, 30))]
    #[nwg_events(OnButtonClick: [AlbumExportDialog::cancel])]
    cancel_btn: nwg::Button,
}

impl AlbumExportDialog {
    fn exit(&self) {
        nwg::stop_thread_dispatch();
    }

    fn selected_quality(&self) -> Quality {
        if self.quality_high.check_state() == nwg::RadioButtonState::Checked {
            Quality::High
        } else if self.quality_medium.check_state() == nwg::RadioButtonState::Checked {
            Quality::Medium
        } else {
            Quality::Low
        }
    }

    /// The standard Save As dialog, offering PDF only, opening in the folder of the file
    /// currently in the box. The chosen name goes through the same validation as a typed one
    /// (which adds ".pdf" if it was left off).
    fn browse(&self) {
        let mut dialog = nwg::FileDialog::default();
        let mut builder = nwg::FileDialog::builder()
            .title("Export Album")
            .action(nwg::FileDialogAction::Save)
            .filters("PDF Document (*.pdf)");
        let current = PathBuf::from(self.file_input.text().trim());
        if let Some(folder) = current.parent().filter(|p| p.is_dir()) {
            builder = builder.default_folder(folder.to_string_lossy().to_string());
        }
        if builder.build(&mut dialog).is_err() || !dialog.run(Some(&self.window)) {
            return;
        }
        let Ok(item) = dialog.get_selected_item() else { return };
        let chosen = item.to_string_lossy().to_string();
        let chosen = album_export::validate_output_path(&chosen).map(|p| p.to_string_lossy().to_string()).unwrap_or(chosen);
        self.file_input.set_text(&chosen);
    }

    /// Export: the file must be a PDF in an existing folder; an existing file is only replaced
    /// after a Yes.
    fn export(&self) {
        let output = match album_export::validate_output_path(&self.file_input.text()) {
            Ok(output) => output,
            Err(message) => {
                nwg::modal_error_message(&self.window, "PhotoMatic", &message);
                return;
            }
        };
        if output.parent().is_some_and(|p| !p.as_os_str().is_empty() && !p.is_dir()) {
            nwg::modal_error_message(&self.window, "PhotoMatic", "The folder doesn't exist. Please choose another file.");
            return;
        }
        if output.exists() {
            let choice = nwg::modal_message(
                &self.window,
                &nwg::MessageParams {
                    title: "PhotoMatic",
                    content: &format!("{} already exists.\nDo you want to replace it?", output.display()),
                    buttons: nwg::MessageButtons::YesNo,
                    icons: nwg::MessageIcons::Warning,
                },
            );
            if choice != nwg::MessageChoice::Yes {
                return;
            }
        }
        *self.result.borrow_mut() = Some(AlbumExportOptions { output, quality: self.selected_quality() });
        self.window.close();
    }

    fn cancel(&self) {
        self.window.close();
    }
}

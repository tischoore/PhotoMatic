use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;

use crate::album_export::{self, AlbumExportOptions, Quality};
use crate::ui_labels;

/// Opens the album's Export dialog on its own thread (the same dialog-per-thread pattern as
/// `export_modal.rs`, including its own COM initialization for the Browse button's
/// `nwg::FileDialog`). `suggested` prefills the file box; `album_mm` is the album's page size,
/// which the Paper size choices must share the aspect ratio of. The handle's `join()` yields
/// `Some(AlbumExportOptions)` when Export was chosen, `None` on Cancel/Esc/close.
pub fn open(
    suggested: PathBuf,
    album_mm: (f64, f64),
    papers: Vec<crate::album_layout::PaperChoice>,
    sender: nwg::NoticeSender,
) -> thread::JoinHandle<Option<AlbumExportOptions>> {
    thread::spawn(move || {
        unsafe {
            winapi::um::combaseapi::CoInitializeEx(std::ptr::null_mut(), winapi::um::objbase::COINIT_APARTMENTTHREADED);
        }

        let dialog = AlbumExportDialog::build_ui(Default::default()).expect("Failed to build the Export Album dialog");
        crate::dark_mode::apply_title_bar(&dialog.window, crate::dark_mode::apps_use_dark_theme());
        crate::ui_layout::fix_text_input_frames(&dialog.window.handle);
        crate::ui_layout::show_label_mnemonics(&[&dialog.file_label, &dialog.paper_label, &dialog.width_label, &dialog.height_label]);
        dialog.file_input.set_text(&suggested.to_string_lossy());
        dialog.quality_low.set_check_state(nwg::RadioButtonState::Checked);
        dialog.fill_paper_sizes(album_mm, &papers);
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
    /// The album's page size (mm).
    album_mm: Cell<(f64, f64)>,
    /// The Paper size combo's sizes (mm), in its order; the entry after them is Custom.
    paper_sizes: RefCell<Vec<(f64, f64)>>,
    /// Set while the dialog itself fills Width/Height, so the `OnTextInput` that fires isn't
    /// taken for typing (and bounced back to the other box).
    syncing: Cell<bool>,

    #[nwg_control(size: (440, 344), position: (560, 260), title: "Export Album", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [AlbumExportDialog::exit])]
    window: nwg::Window,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_FILE, position: (16, 16), size: (408, 20))]
    file_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (16, 38), size: (312, 24))]
    file_input: nwg::TextInput,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_BROWSE, position: (334, 37), size: (90, 26))]
    #[nwg_events(OnButtonClick: [AlbumExportDialog::browse])]
    browse_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_PAPER, position: (16, 78), size: (408, 20))]
    paper_label: nwg::Label,

    #[nwg_control(parent: window, position: (16, 100), size: (408, 24))]
    #[nwg_events(OnComboxBoxSelection: [AlbumExportDialog::paper_changed])]
    paper_combo: nwg::ComboBox<String>,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_WIDTH, position: (16, 137), size: (52, 20))]
    width_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (70, 134), size: (70, 24))]
    #[nwg_events(OnTextInput: [AlbumExportDialog::width_typed])]
    width_input: nwg::TextInput,

    #[nwg_control(parent: window, text: "mm", position: (144, 137), size: (30, 20))]
    width_unit: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_HEIGHT, position: (184, 137), size: (52, 20))]
    height_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (238, 134), size: (70, 24))]
    #[nwg_events(OnTextInput: [AlbumExportDialog::height_typed])]
    height_input: nwg::TextInput,

    #[nwg_control(parent: window, text: "mm", position: (312, 137), size: (30, 20))]
    height_unit: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (346, 137), size: (78, 20), h_align: nwg::HTextAlign::Right)]
    scale_label: nwg::Label,

    #[nwg_control(parent: window, text: "Resolution:", position: (16, 174), size: (408, 20))]
    quality_label: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_HIGH, position: (28, 196), size: (100, 22), flags: "VISIBLE|GROUP|TAB_STOP")]
    quality_high: nwg::RadioButton,

    #[nwg_control(parent: window, text: "Original pictures; edited ones lossless (PNG)", position: (132, 198), size: (292, 20))]
    quality_high_hint: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_MEDIUM, position: (28, 222), size: (100, 22), flags: "VISIBLE")]
    quality_medium: nwg::RadioButton,

    #[nwg_control(parent: window, text: "JPEG, 90% quality, up to 300 DPI", position: (132, 224), size: (292, 20))]
    quality_medium_hint: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_LOW, position: (28, 248), size: (100, 22), flags: "VISIBLE")]
    quality_low: nwg::RadioButton,

    #[nwg_control(parent: window, text: "JPEG, 75% quality, up to 150 DPI", position: (132, 250), size: (292, 20))]
    quality_low_hint: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_OK, position: (238, 298), size: (90, 30))]
    #[nwg_events(OnButtonClick: [AlbumExportDialog::export])]
    export_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_CANCEL, position: (334, 298), size: (90, 30))]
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

    /// Fills the Paper size combo with the sizes sharing `album_mm`'s aspect ratio (the album's
    /// own one marked and selected), then Custom.
    fn fill_paper_sizes(&self, album_mm: (f64, f64), papers: &[crate::album_layout::PaperChoice]) {
        self.album_mm.set(album_mm);
        let matches = album_export::matching_paper_sizes(album_mm, papers);
        let own = matches.iter().position(|(_, size)| close_to(*size, album_mm));
        let mut labels: Vec<String> = matches
            .iter()
            .enumerate()
            .map(|(i, (paper, size))| {
                let label = album_export::paper_choice_label(paper, *size);
                if Some(i) == own { format!("{label} {}", album_export::ALBUM_SIZE_SUFFIX) } else { label }
            })
            .collect();
        labels.push(album_export::CUSTOM_PAPER_LABEL.to_string());
        *self.paper_sizes.borrow_mut() = matches.iter().map(|(_, size)| *size).collect();
        let count = labels.len();
        self.paper_combo.set_collection(labels);
        show_every_item(&self.paper_combo, count);
        // An album always matches its own paper; Custom is the fallback should it not.
        self.paper_combo.set_selection(Some(own.unwrap_or(matches.len())));
        self.paper_changed();
    }

    /// The selected preset's size, or `None` when Custom is selected.
    fn selected_preset(&self) -> Option<(f64, f64)> {
        let index = self.paper_combo.selection()?;
        self.paper_sizes.borrow().get(index).copied()
    }

    /// A preset fills Width/Height with its size and locks them; Custom unlocks them, starting
    /// from the album's size.
    fn paper_changed(&self) {
        let preset = self.selected_preset();
        let size = preset.unwrap_or(self.album_mm.get());
        self.show_size(size);
        let custom = preset.is_none();
        for control in [&self.width_input, &self.height_input] {
            control.set_enabled(custom);
        }
        for label in [&self.width_label, &self.height_label, &self.width_unit, &self.height_unit] {
            label.set_enabled(custom);
        }
    }

    /// Writes `size` into both boxes and the scale line.
    fn show_size(&self, size: (f64, f64)) {
        self.syncing.set(true);
        self.width_input.set_text(&album_export::format_mm(size.0));
        self.height_input.set_text(&album_export::format_mm(size.1));
        self.syncing.set(false);
        self.scale_label.set_text(&album_export::scale_label(self.album_mm.get(), size));
    }

    /// Typing a Custom width sets the height that keeps the album's aspect ratio.
    fn width_typed(&self) {
        self.linked_typed(true);
    }

    /// Typing a Custom height sets the width that keeps the album's aspect ratio.
    fn height_typed(&self) {
        self.linked_typed(false);
    }

    fn linked_typed(&self, width: bool) {
        if self.syncing.get() || self.selected_preset().is_some() {
            return;
        }
        let album_mm = self.album_mm.get();
        let typed = if width { &self.width_input } else { &self.height_input };
        let Ok(value) = album_export::parse_custom_size(&typed.text()) else {
            self.scale_label.set_text("Scale: \u{2014}");
            return;
        };
        let size = if width { (value, album_export::locked_height(value, album_mm)) } else { (album_export::locked_width(value, album_mm), value) };
        let other = if width { &self.height_input } else { &self.width_input };
        self.syncing.set(true);
        other.set_text(&album_export::format_mm(if width { size.1 } else { size.0 }));
        self.syncing.set(false);
        self.scale_label.set_text(&album_export::scale_label(album_mm, size));
    }

    /// The paper size to export to: the selected preset, or Custom's Width with the height that
    /// keeps the album's aspect ratio (an invalid box is reported against it).
    fn chosen_paper(&self) -> Result<(f64, f64), String> {
        if let Some(size) = self.selected_preset() {
            return Ok(size);
        }
        let album_mm = self.album_mm.get();
        let width = album_export::parse_custom_size(&self.width_input.text())?;
        let size = (width, album_export::locked_height(width, album_mm));
        album_export::parse_custom_size(&album_export::format_mm(size.1))?;
        Ok(size)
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
        let page_mm = match self.chosen_paper() {
            Ok(size) => size,
            Err(message) => {
                nwg::modal_error_message(&self.window, "PhotoMatic", &message);
                self.width_input.set_focus();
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
        *self.result.borrow_mut() = Some(AlbumExportOptions { output, quality: self.selected_quality(), page_mm });
        self.window.close();
    }

    fn cancel(&self) {
        self.window.close();
    }
}

/// Whether two paper sizes are the same to within a hundredth of a mm.
fn close_to(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
}

/// Lets `combo`'s drop-down list show all `count` items (Windows clamps it to the screen). By
/// default it shows 30 and opens scrolled to the selected item, which would hide the larger
/// paper sizes (A0–A3 for an A4 album) above the album's own size.
fn show_every_item(combo: &nwg::ComboBox<String>, count: usize) {
    const CB_SETMINVISIBLE: u32 = 0x1701;
    if let Some(hwnd) = combo.handle.hwnd() {
        unsafe {
            winapi::um::winuser::SendMessageW(hwnd, CB_SETMINVISIBLE, count.max(1), 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winapi::um::winuser::{GetComboBoxInfo, SendMessageW, CB_SHOWDROPDOWN, COMBOBOXINFO, LB_GETTOPINDEX};

    #[test]
    fn the_paper_list_opens_showing_the_larger_sizes_too() {
        nwg::init().unwrap();
        let dialog = AlbumExportDialog::build_ui(Default::default()).unwrap();
        dialog.window.set_visible(false);
        let standard: Vec<_> = crate::paper_defaults::DEFAULT_PAPER_SIZES.iter().map(|p| p.to_paper()).collect();
        dialog.fill_paper_sizes((210.0, 297.0), &crate::album_layout::paper_choices(&standard, None));
        let items = dialog.paper_combo.collection().clone();
        assert!(items[3].starts_with("A3 "), "{items:?}");
        assert!(items[4].starts_with("A4 ") && items[4].ends_with(album_export::ALBUM_SIZE_SUFFIX));
        assert_eq!(dialog.paper_combo.selection(), Some(4));
        let hwnd = dialog.paper_combo.handle.hwnd().unwrap();
        unsafe {
            SendMessageW(hwnd, CB_SHOWDROPDOWN, 1, 0);
            let mut info: COMBOBOXINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<COMBOBOXINFO>() as u32;
            GetComboBoxInfo(hwnd, &mut info);
            let top = SendMessageW(info.hwndList, LB_GETTOPINDEX, 0, 0);
            SendMessageW(hwnd, CB_SHOWDROPDOWN, 0, 0);
            assert_eq!(top, 0, "the list opened scrolled past the larger sizes");
        }
    }
}

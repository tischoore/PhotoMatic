//! Edit > Paper Sizes...: lists every paper size in the central settings database — the standard
//! ones and the user's own, all equal — and adds or deletes them. Restore Standard Sizes puts back
//! any standard size that was deleted. Albums already on a deleted size keep their own copy of it.

use std::cell::{Cell, RefCell};
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;

use crate::album_layout;
use crate::db::models::PaperSize;
use crate::library::LibraryDb;
use crate::ui_labels;

/// The list's columns: title and width in pixels.
const COLUMNS: [(&str, i32); 3] = [("Name", 200), ("Width (mm)", 90), ("Height (mm)", 90)];

/// Opens the dialog on its own thread (NWG allows one message loop per thread — the same pattern
/// as `settings_modal`). `join()` yields whether any paper size was added or deleted.
pub fn open(sender: nwg::NoticeSender) -> thread::JoinHandle<bool> {
    thread::spawn(move || {
        let dialog = PaperSizesDialog::build_ui(Default::default()).expect("Failed to build the Paper Sizes dialog");
        let dark = crate::dark_mode::apps_use_dark_theme();
        crate::dark_mode::apply_title_bar(&dialog.window, dark);
        crate::dark_mode::apply_list(&dialog.list, dark);
        crate::ui_layout::fix_text_input_frames(&dialog.window.handle);
        crate::ui_layout::show_label_mnemonics(&[&dialog.list_label, &dialog.name_label, &dialog.width_label, &dialog.height_label]);
        for (index, (title, width)) in COLUMNS.iter().enumerate() {
            dialog.list.insert_column(nwg::InsertListViewColumn {
                index: Some(index as i32),
                text: Some((*title).to_string()),
                width: Some(*width),
                ..Default::default()
            });
        }
        dialog.list.set_headers_enabled(true);
        dialog.reload();
        dialog.name_input.set_focus();

        nwg::dispatch_thread_events();

        sender.notice();
        dialog.changed.get()
    })
}

/// A paper size's row: name, and portrait width and height in mm.
fn row(paper: &PaperSize) -> Vec<String> {
    vec![paper.name.clone(), album_layout::format_margin(paper.width_mm), album_layout::format_margin(paper.height_mm)]
}

#[derive(Default, NwgUi)]
pub struct PaperSizesDialog {
    /// The paper sizes listed, in row order.
    papers: RefCell<Vec<PaperSize>>,
    changed: Cell<bool>,

    #[nwg_control(size: (420, 400), position: (600, 240), title: "Paper Sizes", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [PaperSizesDialog::exit])]
    window: nwg::Window,

    #[nwg_control(parent: window, text: ui_labels::PAPER_SIZES_LIST, position: (12, 12), size: (396, 20))]
    list_label: nwg::Label,

    #[nwg_control(
        parent: window,
        list_style: nwg::ListViewStyle::Detailed,
        ex_flags: nwg::ListViewExFlags::FULL_ROW_SELECT,
        flags: "VISIBLE|TAB_STOP|SINGLE_SELECTION|ALWAYS_SHOW_SELECTION",
        position: (12, 34),
        size: (396, 160)
    )]
    #[nwg_events(OnListViewItemChanged: [PaperSizesDialog::refresh_delete])]
    list: nwg::ListView,

    #[nwg_control(parent: window, text: ui_labels::PAPER_SIZES_RESTORE, position: (12, 202), size: (160, 28))]
    #[nwg_events(OnButtonClick: [PaperSizesDialog::restore])]
    restore_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::PAPER_SIZES_DELETE, position: (318, 202), size: (90, 28))]
    #[nwg_events(OnButtonClick: [PaperSizesDialog::delete])]
    delete_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::PAPER_SIZES_NAME, position: (12, 252), size: (64, 20))]
    name_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (80, 248), size: (328, 24))]
    name_input: nwg::TextInput,

    #[nwg_control(parent: window, text: ui_labels::PAPER_SIZES_WIDTH, position: (12, 288), size: (64, 20))]
    width_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (80, 284), size: (80, 24))]
    width_input: nwg::TextInput,

    #[nwg_control(parent: window, text: "mm", position: (166, 288), size: (30, 20))]
    width_unit: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::PAPER_SIZES_HEIGHT, position: (212, 288), size: (60, 20))]
    height_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (276, 284), size: (80, 24))]
    height_input: nwg::TextInput,

    #[nwg_control(parent: window, text: "mm", position: (362, 288), size: (30, 20))]
    height_unit: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::PAPER_SIZES_ADD, position: (318, 318), size: (90, 28))]
    #[nwg_events(OnButtonClick: [PaperSizesDialog::add])]
    add_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::PAPER_SIZES_CLOSE, position: (318, 362), size: (90, 28))]
    #[nwg_events(OnButtonClick: [PaperSizesDialog::close])]
    close_btn: nwg::Button,
}

impl PaperSizesDialog {
    fn exit(&self) {
        nwg::stop_thread_dispatch();
    }

    fn close(&self) {
        self.window.close();
    }

    /// The settings database, or `None` after saying why it couldn't be opened.
    fn library(&self) -> Option<LibraryDb> {
        match LibraryDb::open(&crate::settings::library_path()) {
            Ok(db) => Some(db),
            Err(err) => {
                self.error(&format!("Failed to open the settings database: {err}"));
                None
            }
        }
    }

    /// Re-reads the paper sizes from the settings database into the list.
    fn reload(&self) {
        let papers = match self.library().map(|db| db.papers()) {
            Some(Ok(papers)) => papers,
            Some(Err(err)) => {
                self.error(&format!("Failed to read the paper sizes: {err}"));
                Vec::new()
            }
            None => Vec::new(),
        };
        self.list.clear();
        for paper in &papers {
            let items: Vec<nwg::InsertListViewItem> =
                row(paper).into_iter().map(|text| nwg::InsertListViewItem { text: Some(text), ..Default::default() }).collect();
            self.list.insert_items_row(None, &items);
        }
        *self.papers.borrow_mut() = papers;
        self.refresh_delete();
    }

    /// Delete is available while a paper size is selected.
    fn refresh_delete(&self) {
        self.delete_btn.set_enabled(self.list.selected_item().is_some());
    }

    /// Add: checks the Name, Width and Height (`album_layout::parse_paper_size`) and saves the
    /// new paper size, or says what's wrong.
    fn add(&self) {
        let taken: Vec<String> = self.papers.borrow().iter().map(|p| p.name.clone()).collect();
        let parsed = album_layout::parse_paper_size(&self.name_input.text(), &self.width_input.text(), &self.height_input.text(), &taken);
        let (name, width, height) = match parsed {
            Ok(paper) => paper,
            Err(message) => return self.error(&message),
        };
        let Some(db) = self.library() else { return };
        match db.add_paper(&name, width, height) {
            Ok(_) => {
                self.changed.set(true);
                for input in [&self.name_input, &self.width_input, &self.height_input] {
                    input.set_text("");
                }
                self.reload();
                self.name_input.set_focus();
            }
            Err(err) => self.error(&format!("Failed to save the paper size: {err}")),
        }
    }

    /// Delete: after confirming, removes the selected paper size from the settings database.
    fn delete(&self) {
        let selected = self.list.selected_item().and_then(|row| self.papers.borrow().get(row).cloned());
        let Some(paper) = selected else { return };
        let params = nwg::MessageParams {
            title: "Paper Sizes",
            content: &format!("Delete the paper size \"{}\"? Albums already on it keep it.", paper.name),
            buttons: nwg::MessageButtons::YesNo,
            icons: nwg::MessageIcons::Question,
        };
        if nwg::modal_message(&self.window, &params) != nwg::MessageChoice::Yes {
            return;
        }
        let Some(db) = self.library() else { return };
        match db.delete_paper(&paper.key) {
            Ok(()) => {
                self.changed.set(true);
                self.reload();
            }
            Err(err) => self.error(&format!("Failed to delete the paper size: {err}")),
        }
    }

    /// Restore Standard Sizes: puts back every standard paper size that's missing (yours stay).
    fn restore(&self) {
        let Some(db) = self.library() else { return };
        let before = self.papers.borrow().len();
        match db.seed_default_papers() {
            Ok(after) => {
                if after != before {
                    self.changed.set(true);
                }
                self.reload();
            }
            Err(err) => self.error(&format!("Failed to restore the standard paper sizes: {err}")),
        }
    }

    fn error(&self, message: &str) {
        nwg::modal_error_message(&self.window, "Paper Sizes", message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_shows_name_width_and_height() {
        let paper = PaperSize { key: "custom:1".into(), name: "Photo book".into(), width_mm: 200.0, height_mm: 250.5 };
        assert_eq!(row(&paper), ["Photo book", "200", "250.5"]);
        assert_eq!(row(&crate::paper_defaults::default_for_key("LETTER").unwrap()), ["Letter", "215.9", "279.4"]);
    }
}

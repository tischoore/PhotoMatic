//! The Album window's Add from Library dialog: lists the design library's designs the album can
//! use (`album_designs::usable_library_designs`) and returns the one picked.

use std::cell::RefCell;
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;

use crate::album_designs::{self, DesignKind};
use crate::db::models::PaperSize;
use crate::library::LibraryDesign;
use crate::ui_labels;

/// The list's columns: title and width in pixels.
const COLUMNS: [(&str, i32); 4] = [("Name", 170), ("Kind", 70), ("Made for", 120), ("Areas", 50)];

/// Opens the dialog on its own thread (NWG allows one message loop per thread — the same pattern
/// as `settings_modal`). `join()` yields the chosen library design's id, or `None` on Cancel.
/// `papers` (the settings database's paper sizes) name the paper each design was made for.
pub fn open(designs: Vec<LibraryDesign>, papers: Vec<PaperSize>, sender: nwg::NoticeSender) -> thread::JoinHandle<Option<i64>> {
    thread::spawn(move || {
        let dialog = LibraryDialog::build_ui(Default::default()).expect("Failed to build the Add from Library dialog");
        crate::ui_layout::show_label_mnemonics(&[&dialog.list_label]);
        let dark = crate::dark_mode::apps_use_dark_theme();
        crate::dark_mode::apply_title_bar(&dialog.window, dark);
        crate::dark_mode::apply_list(&dialog.list, dark);

        for (index, (title, width)) in COLUMNS.iter().enumerate() {
            dialog.list.insert_column(nwg::InsertListViewColumn {
                index: Some(index as i32),
                text: Some((*title).to_string()),
                width: Some(*width),
                ..Default::default()
            });
        }
        dialog.list.set_headers_enabled(true);
        for design in &designs {
            let items: Vec<nwg::InsertListViewItem> =
                row(design, &papers).into_iter().map(|text| nwg::InsertListViewItem { text: Some(text), ..Default::default() }).collect();
            dialog.list.insert_items_row(None, &items);
        }
        if !designs.is_empty() {
            dialog.list.select_item(0, true);
        }
        *dialog.ids.borrow_mut() = designs.iter().map(|d| d.id).collect();
        dialog.list.set_focus();

        nwg::dispatch_thread_events();

        sender.notice();
        dialog.result.take()
    })
}

/// A design's row: name, kind, the paper it was made on, and how many photo areas it has.
fn row(design: &LibraryDesign, papers: &[PaperSize]) -> Vec<String> {
    let kind = match DesignKind::from_key(&design.kind) {
        DesignKind::Page => "Page",
        DesignKind::Spread => "Spread",
    };
    vec![design.name.clone(), kind.to_string(), paper_description(design.page_mm, papers), design.area_count.to_string()]
}

/// The page a design was made for: the name and orientation of the first of `papers` that size
/// ("A4 portrait"), or its size ("200 × 250 mm").
fn paper_description(page_mm: (f64, f64), papers: &[PaperSize]) -> String {
    let same = |a: f64, b: f64| (a - b).abs() < 0.5;
    for paper in papers {
        let name = &paper.name;
        if same(page_mm.0, paper.width_mm) && same(page_mm.1, paper.height_mm) {
            return format!("{name} portrait");
        }
        if same(page_mm.0, paper.height_mm) && same(page_mm.1, paper.width_mm) {
            return format!("{name} landscape");
        }
    }
    format!("{} \u{d7} {} mm", album_designs::format_mm(page_mm.0), album_designs::format_mm(page_mm.1))
}

#[derive(Default, NwgUi)]
pub struct LibraryDialog {
    result: RefCell<Option<i64>>,
    /// The library design id of each list row.
    ids: RefCell<Vec<i64>>,

    #[nwg_control(size: (460, 330), position: (600, 260), title: "Add from Library", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [LibraryDialog::exit])]
    window: nwg::Window,

    #[nwg_control(parent: window, text: ui_labels::LIBRARY_DIALOG_DESIGNS, position: (12, 12), size: (436, 20))]
    list_label: nwg::Label,

    #[nwg_control(
        parent: window,
        list_style: nwg::ListViewStyle::Detailed,
        ex_flags: nwg::ListViewExFlags::FULL_ROW_SELECT,
        flags: "VISIBLE|TAB_STOP|SINGLE_SELECTION|ALWAYS_SHOW_SELECTION",
        position: (12, 34),
        size: (436, 236)
    )]
    #[nwg_events(OnListViewDoubleClick: [LibraryDialog::accept], OnListViewItemActivated: [LibraryDialog::accept])]
    list: nwg::ListView,

    #[nwg_control(parent: window, text: ui_labels::LIBRARY_DIALOG_ADD, position: (262, 284), size: (90, 30))]
    #[nwg_events(OnButtonClick: [LibraryDialog::accept])]
    add_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::LIBRARY_DIALOG_CANCEL, position: (358, 284), size: (90, 30))]
    #[nwg_events(OnButtonClick: [LibraryDialog::cancel])]
    cancel_btn: nwg::Button,
}

impl LibraryDialog {
    fn exit(&self) {
        nwg::stop_thread_dispatch();
    }

    /// Add (or a double-click / Enter on a row): returns the selected design.
    fn accept(&self) {
        let Some(row) = self.list.selected_item() else { return };
        *self.result.borrow_mut() = self.ids.borrow().get(row).copied();
        self.window.close();
    }

    fn cancel(&self) {
        self.window.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn standard() -> Vec<PaperSize> {
        crate::paper_defaults::DEFAULT_PAPER_SIZES.iter().map(|p| p.to_paper()).collect()
    }

    #[test]
    fn a_known_paper_is_named_with_its_orientation() {
        assert_eq!(paper_description((210.0, 297.0), &standard()), "A4 portrait");
        assert_eq!(paper_description((297.0, 210.0), &standard()), "A4 landscape");
        assert_eq!(paper_description((215.9, 279.4), &standard()), "Letter portrait");
    }

    #[test]
    fn another_page_shows_its_size() {
        assert_eq!(paper_description((200.0, 250.5), &standard()), "200 \u{d7} 250.5 mm");
        let book = PaperSize { key: "custom:1".into(), name: "Photo book".into(), width_mm: 200.0, height_mm: 250.5 };
        assert_eq!(paper_description((250.5, 200.0), &[book]), "Photo book landscape");
    }

    #[test]
    fn a_row_shows_name_kind_paper_and_area_count() {
        let design = LibraryDesign { id: 3, name: "Grid".into(), kind: "spread".into(), page_mm: (210.0, 297.0), area_count: 6 };
        assert_eq!(row(&design, &standard()), ["Grid", "Spread", "A4 portrait", "6"]);
    }
}

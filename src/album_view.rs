//! The Album window: a photo album's pages laid out at their real paper size, with the album's
//! settings in a Properties pane on the right. Built like the Image Viewer (`image_viewer.rs`)
//! — one reused, hidden, floating window that `App` docks into the main window or lets float,
//! reporting to `App` through `AlbumEvent`s — so it shares the viewer's docking, drag-to-dock
//! and keyboard plumbing. Every rule (paper sizes, spreads, page flipping, the canvas and ruler
//! geometry) lives in `album_layout`; this module only paints and wires controls to it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::stretch::geometry::{Rect, Size};
use nwg::stretch::style::{AlignItems, Dimension as D, FlexDirection};
use nwg::NativeUi;
use winapi::shared::windef::{HDC, HWND};

use crate::album_layout::{self, Forward, Orientation, PxRect, TickKind};
use crate::album_shortcuts::{self, AlbumAction};
use crate::db;
use crate::db::models::AlbumRecord;
use crate::keyboard;
use crate::panel_background;
use crate::ui_labels;
use crate::ui_layout::{after, below, full_row, set_status_bar_visible, system_face_color, uniform};

const TOOLBAR_HEIGHT: f32 = 36.0;
const TOOLBAR_BUTTON_HEIGHT: f32 = 26.0;
const TOOLBAR_GAP: f32 = 4.0;
const TOOLBAR_GROUP_GAP: f32 = 16.0;
/// Wide enough for the longest forward-control text ("+ Add Pages"), so the button never
/// changes width when it turns into the "+".
const FLIP_BUTTON_WIDTH: f32 = 100.0;
const PAGE_LABEL_WIDTH: f32 = 160.0;
const DOCK_BUTTON_WIDTH: f32 = 32.0;

const PROPERTIES_WIDTH: f32 = 260.0;
const PANE_PADDING: f32 = 8.0;
const HEADER_HEIGHT: f32 = 22.0;
const CAPTION_HEIGHT: f32 = 18.0;
const ROW_HEIGHT: f32 = 24.0;
const ROW_GAP: f32 = 8.0;
const SECTION_GAP: f32 = 14.0;
const INFO_HEIGHT: f32 = 36.0;

/// The safe-margin guides' colour: a thin red line, as layout programs draw margin guides.
const MARGIN_COLOR: (u8, u8, u8) = (220, 0, 0);
/// Ruler tick lengths in pixels, by tick kind.
const CM_TICK_PX: i32 = 10;
const HALF_CM_TICK_PX: i32 = 7;
const MM_TICK_PX: i32 = 4;

/// Everything one album session needs, handed to `AlbumView::load` by `App::open_album`.
pub struct AlbumSession {
    pub album: AlbumRecord,
    /// The name of the collection the album was made from, shown in the Properties pane.
    pub collection_name: String,
    /// The project database; settings changes are saved through a fresh, short-lived
    /// connection to it, the same way the Image Viewer saves its edits.
    pub db_path: PathBuf,
}

/// What the album tells its owner (`App`), which owns docking — the same contract as
/// `image_viewer::ViewerEvent`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumEvent {
    /// File > Close / Ctrl+W / the floating window's close box: the album has hidden itself.
    Closed,
    /// The Pop Out / Dock button, the Album menu's Pop Out, or View > Dock.
    ToggleDock,
    /// The floating window is being dragged (`WM_MOVING`).
    Moving,
    /// The drag ended (`WM_EXITSIZEMOVE`).
    MoveEnded,
    /// A Ctrl key the album has no use for (e.g. Ctrl+S), for the main window's accelerators.
    UnhandledKey(u32),
    /// The status line changed (the main window shows it while docked).
    StatusChanged,
    /// A setting was saved — the Library tree's label and the window title may need updating.
    SettingsChanged,
}

pub type AlbumListener = Rc<dyn Fn(AlbumEvent)>;

/// The name Create Album gives a new album made from the collection `collection_name`.
pub fn default_album_name(collection_name: &str) -> String {
    format!("{} Album", collection_name.trim())
}

pub use album_view_ui::AlbumViewUi;

thread_local! {
    /// The album window's handle once `create` has built it — read by the main message loop
    /// (`keyboard::run_message_loop`) to scope dialog navigation to the album.
    static ALBUM_HWND: Cell<usize> = const { Cell::new(0) };
}

/// The album window, if it has been created on this thread.
pub fn album_hwnd() -> Option<HWND> {
    let raw = ALBUM_HWND.with(|cell| cell.get());
    (raw != 0).then_some(raw as HWND)
}

/// Builds the (single, reused) Album window on the calling (main) thread, hidden and floating,
/// owned by `owner` — see `image_viewer::create` for why it shares the main thread.
pub fn create(owner: &nwg::Window, listener: AlbumListener) -> Rc<AlbumViewUi> {
    let album = Rc::new(AlbumView::build_ui(Default::default()).expect("Failed to build the Album window"));
    *album.listener.borrow_mut() = Some(listener);
    if let (Some(hwnd), Some(owner)) = (album.window.handle.hwnd(), owner.handle.hwnd()) {
        unsafe {
            winapi::um::winuser::SetWindowLongPtrW(hwnd, winapi::um::winuser::GWLP_HWNDPARENT, owner as isize);
        }
        ALBUM_HWND.with(|cell| cell.set(hwnd as usize));
    }
    AlbumView::setup(&album);
    album
}

#[derive(Default, NwgUi)]
pub struct AlbumView {
    /// The album being shown — `None` until the first `load`. Every change is applied to this
    /// copy and saved straight away (`apply`).
    album: RefCell<Option<AlbumRecord>>,
    collection_name: RefCell<String>,
    db_path: RefCell<PathBuf>,
    listener: RefCell<Option<AlbumListener>>,
    self_weak: RefCell<std::rc::Weak<AlbumViewUi>>,
    /// Set by `App` via `set_docked`.
    docked: Cell<bool>,
    /// Set while `refresh_properties` fills the controls, so the notifications that fires
    /// aren't taken for user edits.
    filling: Cell<bool>,
    icon_font: RefCell<Option<nwg::Font>>,
    status_line: RefCell<String>,
    key_press_handler: RefCell<Option<nwg::EventHandler>>,

    #[nwg_resource(family: "Segoe UI", size: 15, weight: 700)]
    header_font: nwg::Font,

    /// Declared before `window`: see the same note on `ImageViewer::tooltip`.
    #[nwg_control]
    tooltip: nwg::Tooltip,

    #[nwg_control(size: (1100, 780), position: (220, 100), title: "", flags: "MAIN_WINDOW")]
    #[nwg_events(OnWindowClose: [AlbumView::close], OnResize: [AlbumView::invalidate_canvas])]
    pub(crate) window: nwg::Window,

    // ---- Menu bar (floating only; docked, the main window's Album menu stands in) ----
    #[nwg_control(parent: window, text: ui_labels::ALBUM_FILE_MENU)]
    file_menu: nwg::Menu,

    #[nwg_control(parent: file_menu, text: ui_labels::ALBUM_FILE_CLOSE)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::close])]
    file_close: nwg::MenuItem,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_VIEW_MENU)]
    view_menu: nwg::Menu,

    /// Page Up/Page Down are already wired (`album_shortcuts::resolve`); the labels name them.
    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_PREVIOUS)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::previous_pages])]
    view_previous: nwg::MenuItem,

    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_NEXT)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::next_pages])]
    view_next: nwg::MenuItem,

    #[nwg_control(parent: view_menu)]
    view_menu_sep: nwg::MenuSeparator,

    /// Mnemonic only — Windows has no standard accelerator for an application's own panes.
    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_PROPERTIES_PANE, check: true)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::toggle_properties_pane])]
    view_properties_pane: nwg::MenuItem,

    #[nwg_control(parent: view_menu)]
    view_menu_dock_sep: nwg::MenuSeparator,

    /// Mnemonic only: Windows has no standard accelerator for docking.
    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_DOCK)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::request_dock_toggle])]
    view_dock: nwg::MenuItem,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_HELP_MENU)]
    help_menu: nwg::Menu,

    #[nwg_control(parent: help_menu, text: ui_labels::ALBUM_HELP_ABOUT)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::show_about])]
    help_about: nwg::MenuItem,

    // ---- Toolbar row: the page-flip controls and the position ----
    /// The left page-flip control; greyed out on the first spread.
    #[nwg_control(parent: window, text: ui_labels::ALBUM_PREVIOUS)]
    #[nwg_events(OnButtonClick: [AlbumView::previous_pages])]
    previous_button: nwg::Button,

    /// The right page-flip control: Next while there is a next spread; on the last spread the
    /// "+" (`ALBUM_ADD_PAGES`) for an album without a page limit, greyed out for one with a
    /// limit (`album_layout::forward_action`).
    #[nwg_control(parent: window, text: ui_labels::ALBUM_NEXT)]
    #[nwg_events(OnButtonClick: [AlbumView::next_pages])]
    next_button: nwg::Button,

    #[nwg_control(parent: window, text: "", v_align: nwg::VTextAlign::Center)]
    page_label: nwg::Label,

    #[nwg_control(parent: window, text: "")]
    toolbar_spacer: nwg::Label,

    /// Pop Out / Dock, a glyph from the system icon font like the viewer's
    /// (`image_viewer::dock_button_text`); its menu twins carry the keyboard access.
    #[nwg_control(parent: window, text: "")]
    #[nwg_events(OnButtonClick: [AlbumView::request_dock_toggle])]
    dock_button: nwg::Button,

    // ---- Body: pages | Properties pane ----
    #[nwg_control(parent: window, flags: "VISIBLE")]
    body_frame: nwg::Frame,

    /// The pages, rulers and safe-margin guides, painted by hand (`paint_canvas`).
    #[nwg_control(parent: body_frame, flags: "VISIBLE")]
    canvas_frame: nwg::Frame,

    #[nwg_control(parent: body_frame, flags: "VISIBLE")]
    properties_frame: nwg::Frame,

    #[nwg_control(parent: properties_frame, text: "ALBUM", font: Some(&data.header_font))]
    album_header: nwg::Label,

    // Field captions are plain text without mnemonics, like the Image Viewer's "Image Nr:"
    // (Win32 mnemonics apply to buttons, check boxes and menu items); the boxes are reached
    // by Tab.
    #[nwg_control(parent: properties_frame, text: "Name:")]
    name_caption: nwg::Label,

    /// Saved on Enter or when focus leaves it (`commit_text_box`); an empty name reverts.
    #[nwg_control(parent: properties_frame, text: "")]
    name_input: nwg::TextInput,

    #[nwg_control(parent: properties_frame, text: "Paper size:")]
    paper_caption: nwg::Label,

    #[nwg_control(parent: properties_frame)]
    #[nwg_events(OnComboxBoxSelection: [AlbumView::paper_changed])]
    paper_combo: nwg::ComboBox<String>,

    #[nwg_control(parent: properties_frame, text: "Orientation:")]
    orientation_caption: nwg::Label,

    #[nwg_control(parent: properties_frame, text: ui_labels::ALBUM_PORTRAIT, flags: "VISIBLE|GROUP|TAB_STOP")]
    #[nwg_events(OnButtonClick: [AlbumView::portrait_clicked])]
    portrait_radio: nwg::RadioButton,

    #[nwg_control(parent: properties_frame, text: ui_labels::ALBUM_LANDSCAPE, flags: "VISIBLE")]
    #[nwg_events(OnButtonClick: [AlbumView::landscape_clicked])]
    landscape_radio: nwg::RadioButton,

    #[nwg_control(parent: properties_frame, text: "Safe margin (mm):")]
    margin_caption: nwg::Label,

    #[nwg_control(parent: properties_frame, text: "")]
    margin_input: nwg::TextInput,

    #[nwg_control(parent: properties_frame, text: "Pages (* = no limit):")]
    pages_caption: nwg::Label,

    #[nwg_control(parent: properties_frame, text: "")]
    pages_input: nwg::TextInput,

    #[nwg_control(parent: properties_frame, text: ui_labels::ALBUM_DOUBLE_SIDED, flags: "VISIBLE|TAB_STOP")]
    #[nwg_events(OnButtonClick: [AlbumView::double_sided_clicked])]
    double_sided_check: nwg::CheckBox,

    /// The album's collection and current page count, read-only.
    #[nwg_control(parent: properties_frame, text: "", v_align: nwg::VTextAlign::Top)]
    info_label: nwg::Label,

    /// Shown only while floating; docked, the main window's status bar shows `status_line`.
    #[nwg_control(parent: window)]
    status_bar: nwg::StatusBar,

    toolbar_layout: nwg::FlexboxLayout,
    orientation_row_layout: nwg::FlexboxLayout,
    properties_layout: nwg::FlexboxLayout,
    body_layout: nwg::FlexboxLayout,
    root_layout: nwg::FlexboxLayout,
}

impl AlbumView {
    fn setup(album: &Rc<AlbumViewUi>) {
        crate::dark_mode::apply_title_bar(&album.window, crate::dark_mode::apps_use_dark_theme());
        crate::ui_layout::fix_text_input_frames(&album.window.handle);
        *album.self_weak.borrow_mut() = Rc::downgrade(album);
        album.paper_combo.set_collection(album_layout::PAPER_SIZES.iter().map(|p| p.label.to_string()).collect());
        album.build_layout();
        album.setup_dock_button();
        panel_background::paint(&album.properties_frame, system_face_color());
        album.bind_canvas_painting();
        album.bind_text_box_commit();
        album.bind_key_handler();
        album.bind_drag_handler();
    }

    /// Shows `session`'s album, starting on the spread its `current_page` is on. Doesn't show
    /// the window: `App` docks or raises it.
    pub fn load(&self, session: AlbumSession) {
        self.window.set_text(&session.album.name);
        *self.collection_name.borrow_mut() = session.collection_name;
        *self.db_path.borrow_mut() = session.db_path;
        *self.album.borrow_mut() = Some(session.album);
        self.refresh();
    }

    /// The album as last saved, while one is loaded — `App` reads it to keep the Library tree
    /// in step and to tell whether the album still exists after the tree is rebuilt.
    pub fn album(&self) -> Option<AlbumRecord> {
        self.album.borrow().clone()
    }

    pub fn set_docked(&self, docked: bool) {
        self.docked.set(docked);
        set_status_bar_visible(&self.status_bar, !docked);
        self.rebuild_root_layout();
        self.dock_button.set_text(crate::image_viewer::dock_button_text(docked, self.icon_font.borrow().is_some()));
        self.tooltip.set_text(&self.dock_button.handle, crate::image_viewer::dock_button_tooltip(docked));
        self.view_dock.set_enabled(!docked);
    }

    pub fn status_line(&self) -> String {
        self.status_line.borrow().clone()
    }

    pub fn properties_pane_shown(&self) -> bool {
        self.view_properties_pane.checked()
    }

    pub fn request_dock_toggle(&self) {
        self.emit(AlbumEvent::ToggleDock);
    }

    pub fn focus(&self) {
        self.window.set_focus();
    }

    /// Hides the album and tells the owner; the window itself is kept for the next album.
    pub fn close(&self) {
        self.window.set_visible(false);
        self.emit(AlbumEvent::Closed);
    }

    /// Focuses the Name box with its text selected — the Albums tree node's Rename.
    pub fn focus_name(&self) {
        self.name_input.set_focus();
        self.name_input.set_selection(0..self.name_input.len());
    }

    // ---- Page flipping ----

    /// The left page-flip control, View > Previous Pages and Page Up.
    pub fn previous_pages(&self) {
        self.apply(album_layout::with_back);
    }

    /// The right page-flip control, View > Next Pages and Page Down: the next spread, or the
    /// "+" that adds pages on the last spread of an album without a page limit.
    pub fn next_pages(&self) {
        self.apply(album_layout::with_forward);
    }

    // ---- Settings ----

    fn paper_changed(&self) {
        if self.filling.get() {
            return;
        }
        let Some(index) = self.paper_combo.selection() else { return };
        let key = album_layout::PAPER_SIZES[index].key;
        self.apply(|a| album_layout::with_paper(a, key));
    }

    fn portrait_clicked(&self) {
        if !self.filling.get() {
            self.apply(|a| album_layout::with_orientation(a, Orientation::Portrait));
        }
    }

    fn landscape_clicked(&self) {
        if !self.filling.get() {
            self.apply(|a| album_layout::with_orientation(a, Orientation::Landscape));
        }
    }

    fn double_sided_clicked(&self) {
        if self.filling.get() {
            return;
        }
        let checked = self.double_sided_check.check_state() == nwg::CheckBoxState::Checked;
        self.apply(|a| album_layout::with_double_sided(a, checked));
    }

    /// Commits whichever text box `hwnd` is (on Enter or when it loses focus): a valid value is
    /// saved, an invalid one is put back to the saved value (`refresh_properties`).
    fn commit_text_box(&self, hwnd: HWND) {
        if self.filling.get() {
            return;
        }
        let Some(current) = self.album.borrow().clone() else { return };
        let is = |input: &nwg::TextInput| input.handle.hwnd() == Some(hwnd);
        let updated = if is(&self.name_input) {
            let name = self.name_input.text().trim().to_string();
            (!name.is_empty()).then(|| AlbumRecord { name, ..current.clone() })
        } else if is(&self.margin_input) {
            album_layout::parse_margin(&self.margin_input.text(), album_layout::album_page_mm(&current))
                .ok()
                .map(|mm| album_layout::with_margin(&current, mm))
        } else if is(&self.pages_input) {
            album_layout::parse_page_limit(&self.pages_input.text()).ok().map(|limit| album_layout::with_page_limit(&current, limit))
        } else {
            return;
        };
        match updated {
            Some(album) if album != current => self.apply(|_| album.clone()),
            _ => self.refresh_properties(),
        }
    }

    /// Applies `change` to the album, saves it, and redraws everything. Unchanged albums
    /// aren't saved.
    fn apply(&self, change: impl FnOnce(&AlbumRecord) -> AlbumRecord) {
        let Some(current) = self.album.borrow().clone() else { return };
        let updated = change(&current);
        if updated == current {
            self.refresh();
            return;
        }
        if let Err(err) = self.save(&updated) {
            nwg::simple_message("PhotoMatic", &format!("Failed to save the album: {err}"));
            self.refresh();
            return;
        }
        let renamed = updated.name != current.name;
        *self.album.borrow_mut() = Some(updated);
        if renamed {
            self.window.set_text(&self.album.borrow().as_ref().map(|a| a.name.clone()).unwrap_or_default());
        }
        self.refresh();
        self.emit(AlbumEvent::SettingsChanged);
    }

    /// Saves through a fresh, short-lived connection, like the Image Viewer's edits.
    fn save(&self, album: &AlbumRecord) -> Result<(), db::DbError> {
        let db = db::ProjectDb::open(&self.db_path.borrow())?;
        db.update_album(album)
    }

    // ---- Refreshing the controls ----

    fn refresh(&self) {
        self.refresh_properties();
        self.refresh_toolbar();
        self.invalidate_canvas();
    }

    fn refresh_properties(&self) {
        let Some(album) = self.album.borrow().clone() else { return };
        self.filling.set(true);
        self.name_input.set_text(&album.name);
        self.paper_combo.set_selection(album_layout::paper_index(&album.paper_size));
        let landscape = Orientation::from_key(&album.orientation) == Orientation::Landscape;
        let radio = |on: bool| if on { nwg::RadioButtonState::Checked } else { nwg::RadioButtonState::Unchecked };
        self.portrait_radio.set_check_state(radio(!landscape));
        self.landscape_radio.set_check_state(radio(landscape));
        self.margin_input.set_text(&album_layout::format_margin(album.margin_mm));
        self.pages_input.set_text(&album_layout::format_page_limit(album.page_limit));
        self.double_sided_check.set_check_state(if album.double_sided {
            nwg::CheckBoxState::Checked
        } else {
            nwg::CheckBoxState::Unchecked
        });
        let pages = if album.page_count == 1 { "1 page".to_string() } else { format!("{} pages", album.page_count) };
        let info = format!("Collection: {}\r\nThe album has {pages}.", self.collection_name.borrow());
        crate::ui_layout::set_multiline_text(&self.info_label, &info);
        self.filling.set(false);
    }

    fn refresh_toolbar(&self) {
        let Some(album) = self.album.borrow().clone() else { return };
        let index = album_layout::album_spread_index(&album);
        let spread = album_layout::spread_at(index, album.page_count, album.double_sided);
        let back = album_layout::can_flip_back(index);
        let forward = album_layout::forward_action(index, album.page_count, album.page_limit, album.double_sided);

        self.previous_button.set_enabled(back);
        self.view_previous.set_enabled(back);
        self.next_button.set_text(if matches!(forward, Forward::AddPages(_)) {
            ui_labels::ALBUM_ADD_PAGES
        } else {
            ui_labels::ALBUM_NEXT
        });
        self.next_button.set_enabled(forward != Forward::Disabled);
        self.view_next.set_enabled(forward != Forward::Disabled);

        let position = album_layout::spread_label(spread, album.page_count);
        self.page_label.set_text(&position);
        let paper = album_layout::paper_size(&album.paper_size);
        let status = format!("{} \u{2014} {position} \u{2014} {} {}", album.name, paper.key, album.orientation);
        self.status_bar.set_text(0, &status);
        *self.status_line.borrow_mut() = status;
        self.emit(AlbumEvent::StatusChanged);
    }

    fn invalidate_canvas(&self) {
        if let Some(hwnd) = self.canvas_frame.handle.hwnd() {
            unsafe {
                winapi::um::winuser::InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
    }

    // ---- Layout ----

    fn build_layout(&self) {
        let button = |width: f32| Size { width: D::Points(width), height: D::Points(TOOLBAR_BUTTON_HEIGHT) };
        nwg::FlexboxLayout::builder()
            .parent(&self.window)
            .flex_direction(FlexDirection::Row)
            .align_items(AlignItems::Center)
            .padding(Rect { start: D::Points(6.0), end: D::Points(6.0), top: D::Points(0.0), bottom: D::Points(0.0) })
            .child(&self.previous_button)
            .child_size(button(FLIP_BUTTON_WIDTH))
            .child_margin(after(TOOLBAR_GAP))
            .child(&self.next_button)
            .child_size(button(FLIP_BUTTON_WIDTH))
            .child_margin(after(TOOLBAR_GROUP_GAP))
            .child(&self.page_label)
            .child_size(button(PAGE_LABEL_WIDTH))
            .child(&self.toolbar_spacer)
            .child_size(Size { width: D::Auto, height: D::Points(TOOLBAR_BUTTON_HEIGHT) })
            .child_flex_grow(1.0)
            .child(&self.dock_button)
            .child_size(button(DOCK_BUTTON_WIDTH))
            .child_flex_shrink(0.0)
            .build_partial(&self.toolbar_layout)
            .expect("Failed to build the Album's toolbar layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.properties_frame)
            .flex_direction(FlexDirection::Row)
            .padding(uniform(0.0))
            .child(&self.portrait_radio)
            .child_size(Size { width: D::Percent(0.5), height: D::Points(ROW_HEIGHT) })
            .child(&self.landscape_radio)
            .child_size(Size { width: D::Percent(0.5), height: D::Points(ROW_HEIGHT) })
            .build_partial(&self.orientation_row_layout)
            .expect("Failed to build the Album's Orientation row layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.properties_frame)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(PANE_PADDING))
            .child(&self.album_header)
            .child_size(full_row(HEADER_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.name_caption)
            .child_size(full_row(CAPTION_HEIGHT))
            .child(&self.name_input)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.paper_caption)
            .child_size(full_row(CAPTION_HEIGHT))
            .child(&self.paper_combo)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.orientation_caption)
            .child_size(full_row(CAPTION_HEIGHT))
            .child_layout(&self.orientation_row_layout)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.margin_caption)
            .child_size(full_row(CAPTION_HEIGHT))
            .child(&self.margin_input)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.pages_caption)
            .child_size(full_row(CAPTION_HEIGHT))
            .child(&self.pages_input)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.double_sided_check)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(SECTION_GAP))
            .child(&self.info_label)
            .child_size(full_row(INFO_HEIGHT))
            .build(&self.properties_layout)
            .expect("Failed to build the Album's Properties pane layout");

        self.rebuild_body_layout();
        self.rebuild_root_layout();
    }

    /// Toolbar row, then the body; the status bar's height is reserved only while floating.
    fn rebuild_root_layout(&self) {
        let status_height = if self.docked.get() {
            0.0
        } else {
            self.status_bar
                .handle
                .hwnd()
                .map(|h| {
                    let r = crate::docking::window_rect(h);
                    (r.bottom - r.top).max(0) as f32
                })
                .unwrap_or(0.0)
        };
        nwg::FlexboxLayout::builder()
            .parent(&self.window)
            .flex_direction(FlexDirection::Column)
            .padding(Rect { start: D::Points(0.0), end: D::Points(0.0), top: D::Points(0.0), bottom: D::Points(status_height) })
            .child_layout(&self.toolbar_layout)
            .child_size(Size { width: D::Percent(1.0), height: D::Points(TOOLBAR_HEIGHT) })
            .child(&self.body_frame)
            .child_size(Size { width: D::Percent(1.0), height: D::Auto })
            .child_flex_grow(1.0)
            .build(&self.root_layout)
            .expect("Failed to build the Album's root layout");
    }

    /// The pages, flex-growing, beside the fixed-width Properties pane (or alone without it).
    fn rebuild_body_layout(&self) {
        let show_properties = self.view_properties_pane.checked();
        self.properties_frame.set_visible(show_properties);
        let mut builder = nwg::FlexboxLayout::builder()
            .parent(&self.body_frame)
            .flex_direction(FlexDirection::Row)
            .padding(uniform(0.0))
            .child(&self.canvas_frame)
            .child_size(Size { width: D::Auto, height: D::Auto })
            .child_flex_grow(1.0);
        if show_properties {
            builder = builder
                .child(&self.properties_frame)
                .child_size(Size { width: D::Points(PROPERTIES_WIDTH), height: D::Auto })
                .child_flex_shrink(0.0);
        }
        builder.build(&self.body_layout).expect("Failed to build the Album's body layout");
    }

    pub fn toggle_properties_pane(&self) {
        self.view_properties_pane.set_checked(!self.view_properties_pane.checked());
        self.rebuild_body_layout();
        self.invalidate_canvas();
    }

    fn setup_dock_button(&self) {
        let families = nwg::Font::families();
        if let Some(family) = crate::image_viewer::icon_font_family(&families) {
            let mut font = nwg::Font::default();
            if nwg::Font::builder().family(family).size_absolute(12).build(&mut font).is_ok() {
                self.dock_button.set_font(Some(&font));
                *self.icon_font.borrow_mut() = Some(font);
            }
        }
        self.tooltip.register(&self.dock_button, crate::image_viewer::dock_button_tooltip(false));
        self.set_docked(false);
    }

    // ---- Hooks ----

    /// Paints the canvas by hand on `WM_PAINT` (double-buffered, so resizing doesn't flicker),
    /// skips the background erase it would otherwise flash, and repaints on every resize.
    fn bind_canvas_painting(&self) {
        use winapi::um::winuser::{WM_ERASEBKGND, WM_PAINT, WM_SIZE};
        const CANVAS_HANDLER_ID: usize = 0x5054_0011;
        let weak = self.self_weak.borrow().clone();
        let _ = nwg::bind_raw_event_handler(&self.canvas_frame.handle, CANVAS_HANDLER_ID, move |hwnd, msg, _w, _l| match msg {
            WM_PAINT => {
                if let Some(album) = weak.upgrade() {
                    album.paint_canvas(hwnd);
                    Some(0)
                } else {
                    None
                }
            }
            WM_ERASEBKGND => Some(1),
            WM_SIZE => {
                unsafe {
                    winapi::um::winuser::InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                None
            }
            _ => None,
        });
    }

    /// NWG has no "lost focus" event for a text box, so the Properties pane's `EN_KILLFOCUS`
    /// notifications (sent to the pane, the boxes' parent) commit them instead.
    fn bind_text_box_commit(&self) {
        use winapi::shared::minwindef::HIWORD;
        use winapi::um::winuser::{EN_KILLFOCUS, WM_COMMAND};
        const COMMIT_HANDLER_ID: usize = 0x5054_0012;
        let weak = self.self_weak.borrow().clone();
        let _ = nwg::bind_raw_event_handler(&self.properties_frame.handle, COMMIT_HANDLER_ID, move |_hwnd, msg, w, l| {
            if msg == WM_COMMAND && HIWORD(w as u32) == EN_KILLFOCUS && l != 0 {
                if let Some(album) = weak.upgrade() {
                    album.commit_text_box(l as HWND);
                }
            }
            None
        });
    }

    /// Page Up/Page Down/Ctrl+W, and Enter in a text box, wherever focus is in the window.
    fn bind_key_handler(&self) {
        let weak = self.self_weak.borrow().clone();
        let handler = nwg::full_bind_event_handler(&self.window.handle, move |evt, evt_data, handle| {
            if evt == nwg::Event::OnKeyPress {
                if let Some(album) = weak.upgrade() {
                    album.on_key_press(&evt_data, handle);
                }
            }
        });
        *self.key_press_handler.borrow_mut() = Some(handler);
    }

    fn on_key_press(&self, data: &nwg::EventData, handle: nwg::ControlHandle) {
        let key = data.on_key();
        let text_box = [&self.name_input, &self.margin_input, &self.pages_input].into_iter().find(|i| i.handle == handle);
        if let (Some(input), nwg::keys::RETURN) = (text_box, key) {
            if let Some(hwnd) = input.handle.hwnd() {
                self.commit_text_box(hwnd);
            }
            return;
        }
        let ctrl = keyboard::key_down(winapi::um::winuser::VK_CONTROL);
        match album_shortcuts::resolve(key, ctrl) {
            Some(AlbumAction::Close) => self.close(),
            Some(AlbumAction::PreviousPages) => self.previous_pages(),
            Some(AlbumAction::NextPages) => self.next_pages(),
            None if ctrl => self.emit(AlbumEvent::UnhandledKey(key)),
            None => {}
        }
    }

    fn bind_drag_handler(&self) {
        use winapi::um::winuser::{WM_EXITSIZEMOVE, WM_MOVING};
        const DRAG_HANDLER_ID: usize = 0x5054_0013;
        let weak = self.self_weak.borrow().clone();
        let _ = nwg::bind_raw_event_handler(&self.window.handle, DRAG_HANDLER_ID, move |_hwnd, msg, _w, _l| {
            let event = match msg {
                WM_MOVING => AlbumEvent::Moving,
                WM_EXITSIZEMOVE => AlbumEvent::MoveEnded,
                _ => return None,
            };
            if let Some(album) = weak.upgrade() {
                if !album.docked.get() {
                    album.emit(event);
                }
            }
            None
        });
    }

    fn emit(&self, event: AlbumEvent) {
        let listener = self.listener.borrow().clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }

    fn show_about(&self) {
        nwg::simple_message("About PhotoMatic Album", "PhotoMatic photo album. Tischer 2026");
    }

    // ---- Painting ----

    fn paint_canvas(&self, hwnd: HWND) {
        use winapi::um::wingdi::{BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, SelectObject, SRCCOPY};
        use winapi::um::winuser::{BeginPaint, EndPaint, GetClientRect, PAINTSTRUCT};
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut client: winapi::shared::windef::RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut client);
            let (w, h) = (client.right.max(1), client.bottom.max(1));
            let mem = CreateCompatibleDC(hdc);
            let bitmap = CreateCompatibleBitmap(hdc, w, h);
            let old = SelectObject(mem, bitmap as _);
            self.draw(mem, w, h);
            BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            DeleteObject(bitmap as _);
            DeleteDC(mem);
            EndPaint(hwnd, &ps);
        }
    }

    /// Draws the workspace backdrop, the spread's white pages with a thin border, each page's
    /// red safe-margin guides (full-length horizontal and vertical lines, as a layout program's
    /// margin guides), and the metric rulers along the left and bottom edges.
    fn draw(&self, dc: HDC, w: i32, h: i32) {
        use winapi::um::winuser::{COLOR_APPWORKSPACE, COLOR_BTNFACE, COLOR_BTNSHADOW, COLOR_WINDOW};
        fill(dc, PxRect { left: 0, top: 0, right: w, bottom: h }, sys_brush(COLOR_APPWORKSPACE));
        let Some(album) = self.album.borrow().clone() else { return };

        let page_mm = album_layout::album_page_mm(&album);
        let index = album_layout::album_spread_index(&album);
        let spread = album_layout::spread_at(index, album.page_count, album.double_sided);
        let layout = album_layout::canvas_layout((w, h), page_mm, spread, album.double_sided);

        for (_, page) in &layout.pages {
            fill(dc, *page, sys_brush(COLOR_WINDOW));
            frame(dc, *page, sys_brush(COLOR_BTNSHADOW));
            let safe = album_layout::margin_rect(*page, album.margin_mm, layout.scale);
            with_pen(dc, MARGIN_COLOR, || {
                line(dc, (page.left, safe.top), (page.right, safe.top));
                line(dc, (page.left, safe.bottom), (page.right, safe.bottom));
                line(dc, (safe.left, page.top), (safe.left, page.bottom));
                line(dc, (safe.right, page.top), (safe.right, page.bottom));
            });
        }

        // Rulers: a face-coloured band, with the stretch the spread covers in the window colour
        // (as Word marks the page on its rulers), measured in mm from the spread's top-left.
        let (bottom, left) = (layout.bottom_ruler, layout.left_ruler);
        fill(dc, bottom, sys_brush(COLOR_BTNFACE));
        fill(dc, left, sys_brush(COLOR_BTNFACE));
        fill(dc, PxRect { left: 0, top: bottom.top, right: left.right, bottom: h }, sys_brush(COLOR_BTNFACE));
        fill(dc, PxRect { left: layout.spread.left.max(bottom.left), right: layout.spread.right, ..bottom }, sys_brush(COLOR_WINDOW));
        fill(dc, PxRect { top: layout.spread.top, bottom: layout.spread.bottom.min(left.bottom), ..left }, sys_brush(COLOR_WINDOW));

        let text_color = unsafe { winapi::um::winuser::GetSysColor(winapi::um::winuser::COLOR_BTNTEXT) };
        let pen_rgb = ((text_color & 0xFF) as u8, ((text_color >> 8) & 0xFF) as u8, ((text_color >> 16) & 0xFF) as u8);
        let slots = if album.double_sided { 2.0 } else { 1.0 };
        let font = unsafe { winapi::um::wingdi::GetStockObject(winapi::um::wingdi::DEFAULT_GUI_FONT as i32) };
        unsafe {
            winapi::um::wingdi::SelectObject(dc, font);
            winapi::um::wingdi::SetBkMode(dc, winapi::um::wingdi::TRANSPARENT as i32);
            winapi::um::wingdi::SetTextColor(dc, text_color);
        }
        with_pen(dc, pen_rgb, || {
            line(dc, (bottom.left, bottom.top), (bottom.right, bottom.top));
            line(dc, (left.right - 1, left.top), (left.right - 1, left.bottom));
            for tick in album_layout::ruler_ticks(page_mm.0 * slots, layout.scale) {
                let x = layout.spread.left + tick.offset_px;
                line(dc, (x, bottom.top), (x, bottom.top + tick_length(tick.kind)));
                if let Some(label) = &tick.label {
                    text(dc, x + 2, bottom.top + CM_TICK_PX - 2, label);
                }
            }
            for tick in album_layout::ruler_ticks(page_mm.1, layout.scale) {
                let y = layout.spread.top + tick.offset_px;
                if y >= left.bottom {
                    break;
                }
                line(dc, (left.right - 1 - tick_length(tick.kind), y), (left.right - 1, y));
                if let Some(label) = &tick.label {
                    text(dc, left.left + 2, y + 1, label);
                }
            }
        });
    }
}

fn tick_length(kind: TickKind) -> i32 {
    match kind {
        TickKind::Centimetre => CM_TICK_PX,
        TickKind::HalfCentimetre => HALF_CM_TICK_PX,
        TickKind::Millimetre => MM_TICK_PX,
    }
}

fn win_rect(r: PxRect) -> winapi::shared::windef::RECT {
    winapi::shared::windef::RECT { left: r.left, top: r.top, right: r.right, bottom: r.bottom }
}

/// A system colour's shared brush (never deleted, per `GetSysColorBrush`'s documentation).
fn sys_brush(index: i32) -> winapi::shared::windef::HBRUSH {
    unsafe { winapi::um::winuser::GetSysColorBrush(index) }
}

fn fill(dc: HDC, r: PxRect, brush: winapi::shared::windef::HBRUSH) {
    unsafe {
        winapi::um::winuser::FillRect(dc, &win_rect(r), brush);
    }
}

fn frame(dc: HDC, r: PxRect, brush: winapi::shared::windef::HBRUSH) {
    unsafe {
        winapi::um::winuser::FrameRect(dc, &win_rect(r), brush);
    }
}

/// Runs `draw` with a 1-pixel solid pen of `color` selected, then restores and frees it.
fn with_pen(dc: HDC, color: (u8, u8, u8), draw: impl FnOnce()) {
    use winapi::um::wingdi::{CreatePen, DeleteObject, SelectObject, PS_SOLID, RGB};
    unsafe {
        let pen = CreatePen(PS_SOLID as i32, 1, RGB(color.0, color.1, color.2));
        let old = SelectObject(dc, pen as _);
        draw();
        SelectObject(dc, old);
        DeleteObject(pen as _);
    }
}

fn line(dc: HDC, from: (i32, i32), to: (i32, i32)) {
    unsafe {
        winapi::um::wingdi::MoveToEx(dc, from.0, from.1, std::ptr::null_mut());
        winapi::um::wingdi::LineTo(dc, to.0, to.1);
    }
}

fn text(dc: HDC, x: i32, y: i32, s: &str) {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        winapi::um::wingdi::TextOutW(dc, x, y, wide.as_ptr(), wide.len() as i32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_album_is_named_after_its_collection() {
        assert_eq!(default_album_name("Trip to Rome"), "Trip to Rome Album");
        assert_eq!(default_album_name(" Rome "), "Rome Album");
    }

    #[test]
    fn every_ruler_tick_kind_has_a_distinct_length() {
        assert!(tick_length(TickKind::Centimetre) > tick_length(TickKind::HalfCentimetre));
        assert!(tick_length(TickKind::HalfCentimetre) > tick_length(TickKind::Millimetre));
    }
}

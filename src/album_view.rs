//! The Album window: a photo album's pages laid out at their real paper size, with the album's
//! settings in a Properties pane on the right. Built like the Image Viewer (`image_viewer.rs`)
//! — one reused, hidden, floating window that `App` docks into the main window or lets float,
//! reporting to `App` through `AlbumEvent`s — so it shares the viewer's docking, drag-to-dock
//! and keyboard plumbing. Every rule (paper sizes, spreads, page flipping, the canvas and ruler
//! geometry) lives in `album_layout`; this module only paints and wires controls to it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::stretch::geometry::{Rect, Size};
use nwg::stretch::style::{AlignItems, Dimension as D, FlexDirection};
use nwg::NativeUi;
use winapi::shared::windef::{HDC, HWND};

use crate::album_export;
use crate::album_export_modal;
use crate::album_export_progress_modal;
use crate::album_designs::{self, AlbumMode, CanvasLayer, Context, DesignForward, DesignKind, Effect, Geom, Tool};
use crate::album_pages::{self, Slot};
use crate::album_pages_modal;
use crate::album_layout::{self, CanvasLayout, Forward, Orientation, PxRect, Spread, TickKind};
use crate::album_shortcuts::{self, AlbumAction};
use crate::album_text::{self, TextAlign, TextCommand};
use crate::text_background_modal;
use crate::db;
use crate::db::models::{AlbumRecord, AreaPhotoRecord, DesignAreaRecord, DesignRecord, ImageRecord, TextAreaRecord};
use crate::keyboard;
use crate::library;
use crate::library_design_modal;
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
const ADD_AREA_WIDTH: f32 = 120.0;
const MODE_BUTTON_WIDTH: f32 = 110.0;
const PAGES_BUTTON_WIDTH: f32 = 76.0;
const INSERT_PAGE_WIDTH: f32 = 96.0;
const DOCK_BUTTON_WIDTH: f32 = 32.0;

const PROPERTIES_WIDTH: f32 = 260.0;
const PANE_PADDING: f32 = 8.0;
/// The padlock button (width, height) at the right of the ALBUM header row; wide enough for
/// "Unlocked" when there is no icon font.
const LOCK_BUTTON_SIZE: (f32, f32) = (32.0, 26.0);
const LOCK_BUTTON_TEXT_WIDTH: f32 = 72.0;
const CAPTION_HEIGHT: f32 = 18.0;
const ROW_HEIGHT: f32 = 24.0;
const ROW_GAP: f32 = 8.0;
const SECTION_GAP: f32 = 14.0;
const INFO_HEIGHT: f32 = 36.0;
/// A resize handle's size on the canvas, in pixels (odd, so it centres on its point).
const HANDLE_PX: i32 = 7;
/// How far (pixels) from a handle's centre a press still grabs it.
const HANDLE_GRAB_PX: f64 = 5.0;
/// The snap guides' colour: the full-length lines where an area lines up with another, and the
/// dashed outline on the areas whose width or height a resized area matches.
const SNAP_GUIDE_COLOR: (u8, u8, u8) = (0, 120, 215);

/// The Designs strip never shrinks below about one row of thumbnails.
const DESIGNS_MIN_HEIGHT: f32 = 110.0;

/// The Designs strip's thumbnail size in pixels.
const THUMB_W: i32 = 100;
const THUMB_H: i32 = 72;

/// The safe-margin guides' colour: a thin red line, as layout programs draw margin guides.
const MARGIN_COLOR: (u8, u8, u8) = (220, 0, 0);
/// Photo areas' outline colour: a green frame line, like the red margin guides but distinct.
const AREA_COLOR: (u8, u8, u8) = (0, 160, 0);
/// Text areas' dotted outline: a neutral grey, so it reads as a guide rather than content.
const TEXT_GUIDE_COLOR: (u8, u8, u8) = (128, 128, 128);
/// Posted to an in-place edit box when it has lost focus, with the edited text area's id: the
/// edit ends then, once the focus change has settled (see `bind_text_edit`).
const WM_END_TEXT_EDIT: u32 = winapi::um::winuser::WM_APP + 0x16;
/// The text area menu's Export item (clear of `album_text::menu_id`'s ids).
const EXPORT_MENU_ID: u32 = 0x300;
/// The text-area menu's Remove Page... (beside Export).
const REMOVE_PAGE_MENU_ID: u32 = 0x301;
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
    /// The project's source directory, which the placed photos' paths are relative to.
    pub source_dir: PathBuf,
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
    /// Album mode: a photo area was clicked — open the Image Viewer on the album's collection
    /// for picking its photo (`pending_pick`, `pick_label`), then call `place_photo`.
    PickPhoto,
    /// The pending photo pick was dropped (mode switch, close, another album) — the viewer's
    /// Select should be switched off.
    PickCancelled,
}

pub type AlbumListener = Rc<dyn Fn(AlbumEvent)>;

/// The name Create Album gives a new album made from the collection `collection_name`.
pub fn default_album_name(collection_name: &str) -> String {
    format!("{} Album", collection_name.trim())
}

/// Segoe MDL2 Assets / Segoe Fluent Icons glyphs for the padlock button.
const LOCK_GLYPH: &str = "\u{E72E}";
const UNLOCK_GLYPH: &str = "\u{E785}";

/// The padlock button's face: a closed padlock while the settings are locked, an open one while
/// they can be changed, or the words when no icon font is installed.
pub fn lock_button_text(locked: bool, has_icon_font: bool) -> &'static str {
    match (locked, has_icon_font) {
        (true, true) => LOCK_GLYPH,
        (false, true) => UNLOCK_GLYPH,
        (true, false) => "Locked",
        (false, false) => "Unlocked",
    }
}

/// The padlock button's tooltip: the state and what a click does.
pub fn lock_button_tooltip(locked: bool) -> &'static str {
    if locked {
        "The album's settings are locked. Click to unlock them (Lock Settings in the menu)."
    } else {
        "Lock the album's settings so they can't be changed by mistake (Lock Settings in the menu)."
    }
}

/// The warning shown before the settings are unlocked.
pub const UNLOCK_WARNING: &str = "Unlocking lets you change the album's paper size, orientation, safe margin, \
pages, double-sided setting and photo-area defaults.\n\nChanging them can change the designs: photo areas are rescaled with a new \
page size, and designs chosen for pages can be dropped. This may damage the album's layout.\n\n\
Do you want to unlock the settings?";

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

    /// The album's designs and which page/spread selects which (`(first_page, design_id)`).
    designs: RefCell<Vec<DesignRecord>>,
    selections: RefCell<Vec<(i64, i64)>>,
    /// Every photo area of every design of the album (for the thumbnails).
    album_areas: RefCell<Vec<DesignAreaRecord>>,
    /// The photo areas of the design the shown page/spread uses (empty without one).
    areas: RefCell<Vec<DesignAreaRecord>>,
    /// What the canvas's mouse is doing (`album_designs::Tool`).
    tool: Cell<Tool>,
    /// The photo area whose popup is open.
    popup_area: Cell<Option<i64>>,
    /// The selected photo area (Design mode), which shows its 8 resize handles. Set when its
    /// popup opens and, unlike `popup_area`, kept when the popup closes (it closes on the very
    /// click that grabs a handle); cleared by a click on empty canvas, Esc, or a change of mode,
    /// design or album.
    selected_area: Cell<Option<i64>>,
    /// The Designs strip's items in order: a design's id, or `None` for New Design.
    strip_items: RefCell<Vec<Option<i64>>>,
    /// The strip's current image list (`HIMAGELIST`), replaced on every rebuild.
    strip_images: Cell<usize>,
    /// The design the strip's context menu was opened on.
    strip_context: Cell<Option<i64>>,
    /// Set while the canvas releases its own mouse capture, so `WM_CAPTURECHANGED` isn't taken
    /// for a lost capture (which cancels the drag).
    releasing_capture: Cell<bool>,

    /// Design mode (making designs) or Album mode (filling the pages); always Album on `load`.
    mode: Cell<AlbumMode>,
    /// Design mode: which of the album's designs (`designs`, by position) is shown.
    design_index: Cell<usize>,
    /// The photos placed in the album's areas, and their image rows (by key).
    photos: RefCell<Vec<AreaPhotoRecord>>,
    photo_images: RefCell<HashMap<String, ImageRecord>>,
    source_dir: RefCell<PathBuf>,
    /// Decoded photos for the canvas, by (image key, `album_designs::decode_bucket` size);
    /// `None` for a photo that can't be decoded (e.g. RAW), so it isn't retried every paint.
    photo_cache: RefCell<HashMap<(String, u32), Option<nwg::Bitmap>>>,
    decoder: RefCell<Option<nwg::ImageDecoder>>,
    /// Album mode: the photo area (and page/spread, by first page) waiting for a photo from the
    /// Image Viewer's Select.
    pending_pick: Cell<Option<(i64, i64)>>,
    /// How close (mm) an edge must come to a line to snap: the global Snap distance setting
    /// (`set_snap_distance`; `App` sets it when the window is built and when Settings changes).
    snap_mm: Cell<f64>,
    /// Set by an Alt+click on the canvas, so releasing Alt afterwards doesn't open the menu bar.
    alt_clicked: Cell<bool>,
    /// The filled photo area the canvas's context menu (Remove Photo) was opened on.
    area_context: Cell<Option<i64>>,
    /// Set while the popup's colour dialog is open, so the popup stays open behind it.
    choosing_color: Cell<bool>,
    /// The colour dialog's 16 custom colours (COLORREFs), kept for the session.
    custom_colors: RefCell<[u32; 16]>,
    /// The brush painting the popup's colour swatch, with the 0xRRGGBB colour it was made for.
    swatch_brush: Cell<Option<(u32, winapi::shared::windef::HBRUSH)>>,
    /// Album mode: a Ctrl+drag moving a placed photo inside its area (the live crop is kept in
    /// `photos`; `start` is put back on Esc).
    photo_pan: Cell<Option<PhotoPan>>,

    /// Album mode: every text area of the album, on every page/spread.
    text_areas: RefCell<Vec<TextAreaRecord>>,
    /// Album mode: what the canvas's mouse is doing with text areas (Add Text Area, a Ctrl+drag
    /// move, a Shift+drag turn) — the same state machine as Design mode's photo areas.
    text_tool: Cell<Tool>,
    /// The text area last clicked, right-clicked or being edited on the shown page/spread:
    /// the one the formatting keys, the context menu and Delete act on.
    selected_text: Cell<Option<i64>>,
    /// The text area open in an in-place edit box.
    editing_text: Cell<Option<i64>>,
    /// The in-place edit boxes (raw multi-line EDIT controls on the canvas), one per
    /// `TextAlign`, since an edit box only takes its alignment when it is created.
    text_edits: Cell<[usize; 3]>,
    /// The font (`HFONT`) the open edit box shows its text in; replaced as the text is formatted.
    edit_font: Cell<usize>,
    /// Set while the Font or Color dialog is open over the text, so the edit stays open.
    text_dialog_open: Cell<bool>,
    /// The brush the open edit box's background is painted with (a text area with a
    /// background), with the 0xRRGGBB colour it was made for.
    edit_bk_brush: Cell<Option<(u32, winapi::shared::windef::HBRUSH)>>,
    /// The Background dialog's thread and the text area it is for, while it's open.
    background_dialog: RefCell<Option<(std::thread::JoinHandle<text_background_modal::Outcome>, i64)>>,

    /// Export: the Export dialog's thread and the album as it was when the dialog opened, then
    /// the export's own thread (with its progress window) — at most one export at a time.
    export_dialog: RefCell<Option<(std::thread::JoinHandle<Option<album_export::AlbumExportOptions>>, album_export::AlbumSnapshot)>>,
    /// The Paper size combo's entries: the built-in sizes, the user's own from the central library,
    /// and the album's own custom paper (`album_layout::paper_choices`).
    paper_choices: RefCell<Vec<album_layout::PaperChoice>>,
    /// The Add from Library dialog's thread, while it's open.
    library_dialog: RefCell<Option<std::thread::JoinHandle<Option<i64>>>>,
    /// The Pages overview's thread, and the album as it was when it opened, while it's open.
    pages_dialog: RefCell<Option<(std::thread::JoinHandle<Option<Vec<Slot>>>, AlbumRecord)>>,
    export_run: RefCell<Option<std::thread::JoinHandle<album_export::AlbumExportOutcome>>>,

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

    /// The menu twin of the toolbar's Add Photo Area toggle (mnemonic only: no standard key).
    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_ADD_PHOTO_AREA)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::toggle_add_area])]
    view_add_area: nwg::MenuItem,

    /// The menu twin of the toolbar's Add Text Area toggle (Album mode; mnemonic only).
    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_ADD_TEXT_AREA)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::toggle_add_text])]
    view_add_text: nwg::MenuItem,

    /// The menu twin of the toolbar's Design Mode toggle (checked in Design mode).
    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_DESIGN_MODE, check: true)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::toggle_mode])]
    view_mode: nwg::MenuItem,

    /// The toolbar's Pages... and Insert Page (mnemonic only: no standard keys).
    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_PAGES)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::open_pages])]
    view_pages: nwg::MenuItem,

    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_INSERT_PAGE)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::insert_page])]
    view_insert_page: nwg::MenuItem,

    #[nwg_control(parent: view_menu)]
    view_menu_sep: nwg::MenuSeparator,

    /// Mnemonic only — Windows has no standard accelerator for an application's own panes.
    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_PROPERTIES_PANE, check: true)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::toggle_properties_pane])]
    view_properties_pane: nwg::MenuItem,

    /// The Properties pane padlock's menu twin, checked while the settings are locked
    /// (mnemonic only: Windows has no standard accelerator for it).
    #[nwg_control(parent: view_menu, text: ui_labels::ALBUM_VIEW_LOCK_SETTINGS, check: true)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::toggle_settings_lock])]
    view_lock_settings: nwg::MenuItem,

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

    /// Opens the Pages overview (Album mode).
    #[nwg_control(parent: window, text: ui_labels::ALBUM_PAGES)]
    #[nwg_events(OnButtonClick: [AlbumView::open_pages])]
    pages_button: nwg::Button,

    /// Inserts a blank page (double-sided: spread) after the one shown (Album mode).
    #[nwg_control(parent: window, text: ui_labels::ALBUM_INSERT_PAGE)]
    #[nwg_events(OnButtonClick: [AlbumView::insert_page])]
    insert_page_button: nwg::Button,

    /// Design Mode: a push-button-style toggle, down in Design mode (making designs), up in
    /// Album mode (filling the pages).
    #[nwg_control(parent: window, text: ui_labels::ALBUM_DESIGN_MODE, flags: "VISIBLE|TAB_STOP|PUSHLIKE", check_state: nwg::CheckBoxState::Unchecked)]
    #[nwg_events(OnButtonClick: [AlbumView::mode_clicked])]
    mode_button: nwg::CheckBox,

    /// Add Photo Area (Design mode) / Add Text Area (Album mode): a push-button-style toggle
    /// (like the viewer's Auto Correct) that stays down while new areas are drawn, two clicks
    /// each.
    #[nwg_control(parent: window, text: ui_labels::ALBUM_ADD_PHOTO_AREA, flags: "VISIBLE|TAB_STOP|PUSHLIKE", check_state: nwg::CheckBoxState::Unchecked)]
    #[nwg_events(OnButtonClick: [AlbumView::add_area_clicked])]
    add_area_button: nwg::CheckBox,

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

    #[nwg_control(parent: properties_frame, text: "ALBUM", font: Some(&data.header_font), v_align: nwg::VTextAlign::Center)]
    album_header: nwg::Label,

    /// The padlock, right of the header: a closed padlock while the settings are locked, an open
    /// one while they can be changed (`lock_button_text`). Unlocking asks first.
    #[nwg_control(parent: properties_frame, text: "")]
    #[nwg_events(OnButtonClick: [AlbumView::toggle_settings_lock])]
    lock_button: nwg::Button,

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

    /// The border width (mm) newly drawn photo areas start with (existing areas keep theirs).
    #[nwg_control(parent: properties_frame, text: "Default border width (mm):")]
    border_default_caption: nwg::Label,

    #[nwg_control(parent: properties_frame, text: "")]
    border_default_input: nwg::TextInput,

    /// The corner radius (mm) newly drawn photo areas start with (existing areas keep theirs).
    #[nwg_control(parent: properties_frame, text: "Default corner radius (mm):")]
    radius_default_caption: nwg::Label,

    #[nwg_control(parent: properties_frame, text: "")]
    radius_default_input: nwg::TextInput,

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

    #[nwg_control(parent: properties_frame, text: "Designs:")]
    designs_caption: nwg::Label,

    /// The album's designs that fit the shown page/spread, as thumbnails, plus New Design; the
    /// design the page/spread uses is the selected item. A click (or Enter) applies an item. In
    /// Design mode a design's name can be edited in place (`LVS_EDITLABELS`, set in `create`):
    /// F2, the context menu's Rename, a double-click on the name, or a click on the selected
    /// design's name.
    #[nwg_control(
        parent: properties_frame,
        list_style: nwg::ListViewStyle::Icon,
        flags: "VISIBLE|TAB_STOP|SINGLE_SELECTION|ALWAYS_SHOW_SELECTION"
    )]
    #[nwg_events(
        OnListViewClick: [AlbumView::designs_clicked(SELF, EVT_DATA)],
        OnListViewItemActivated: [AlbumView::designs_activated],
        OnListViewDoubleClick: [AlbumView::designs_double_clicked(SELF, EVT_DATA)],
        OnListViewRightClick: [AlbumView::designs_right_clicked(SELF, EVT_DATA)]
    )]
    designs_list: nwg::ListView,

    #[nwg_control(parent: window, popup: true)]
    design_menu: nwg::Menu,

    #[nwg_control(parent: design_menu, text: ui_labels::ALBUM_DESIGN_RENAME)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::rename_context_design])]
    design_menu_rename: nwg::MenuItem,

    #[nwg_control(parent: design_menu, text: ui_labels::ALBUM_DESIGN_DELETE)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::delete_context_design])]
    design_menu_delete: nwg::MenuItem,

    #[nwg_control(parent: design_menu)]
    design_menu_sep_library: nwg::MenuSeparator,

    #[nwg_control(parent: design_menu, text: ui_labels::ALBUM_DESIGN_SAVE_TO_LIBRARY)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::save_context_design_to_library])]
    design_menu_save_to_library: nwg::MenuItem,

    #[nwg_control(parent: design_menu, text: ui_labels::ALBUM_DESIGN_ADD_FROM_LIBRARY)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::add_design_from_library])]
    design_menu_add_from_library: nwg::MenuItem,

    /// Design mode's "+ New Design" (and the strip's New Design) in a double-sided album: which
    /// kind of design to add.
    #[nwg_control(parent: window, popup: true)]
    kind_menu: nwg::Menu,

    #[nwg_control(parent: kind_menu, text: ui_labels::ALBUM_NEW_PAGE_DESIGN)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::add_page_design])]
    kind_menu_page: nwg::MenuItem,

    #[nwg_control(parent: kind_menu, text: ui_labels::ALBUM_NEW_SPREAD_DESIGN)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::add_spread_design])]
    kind_menu_spread: nwg::MenuItem,

    /// Album mode: right-clicking a filled photo area.
    #[nwg_control(parent: window, popup: true)]
    area_menu: nwg::Menu,

    #[nwg_control(parent: area_menu, text: ui_labels::ALBUM_REMOVE_PHOTO)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::remove_context_photo])]
    area_menu_remove: nwg::MenuItem,

    #[nwg_control(parent: area_menu)]
    area_menu_sep: nwg::MenuSeparator,

    #[nwg_control(parent: area_menu, text: ui_labels::ALBUM_INSERT_PAGE)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::insert_page])]
    area_menu_insert_page: nwg::MenuItem,

    #[nwg_control(parent: area_menu, text: ui_labels::ALBUM_REMOVE_PAGE)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::remove_shown_pages])]
    area_menu_remove_page: nwg::MenuItem,

    #[nwg_control(parent: area_menu, text: ui_labels::ALBUM_VIEW_PAGES)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::open_pages])]
    area_menu_pages: nwg::MenuItem,

    #[nwg_control(parent: area_menu, text: ui_labels::ALBUM_EXPORT)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::export_album])]
    area_menu_export: nwg::MenuItem,

    /// Album mode: right-clicking the canvas anywhere else.
    #[nwg_control(parent: window, popup: true)]
    canvas_menu: nwg::Menu,

    #[nwg_control(parent: canvas_menu, text: ui_labels::ALBUM_INSERT_PAGE)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::insert_page])]
    canvas_menu_insert_page: nwg::MenuItem,

    #[nwg_control(parent: canvas_menu, text: ui_labels::ALBUM_REMOVE_PAGE)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::remove_shown_pages])]
    canvas_menu_remove_page: nwg::MenuItem,

    #[nwg_control(parent: canvas_menu, text: ui_labels::ALBUM_VIEW_PAGES)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::open_pages])]
    canvas_menu_pages: nwg::MenuItem,

    #[nwg_control(parent: canvas_menu, text: ui_labels::ALBUM_EXPORT)]
    #[nwg_events(OnMenuItemSelected: [AlbumView::export_album])]
    canvas_menu_export: nwg::MenuItem,

    /// Fired when the Export dialog closes, and when the export's progress window closes.
    #[nwg_control]
    #[nwg_events(OnNotice: [AlbumView::export_options_closed])]
    export_options_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [AlbumView::export_finished])]
    export_done_notice: nwg::Notice,

    /// Fired when the Add from Library dialog closes.
    #[nwg_control]
    #[nwg_events(OnNotice: [AlbumView::library_dialog_closed])]
    library_notice: nwg::Notice,

    /// Fired when the Pages overview closes.
    #[nwg_control]
    #[nwg_events(OnNotice: [AlbumView::pages_dialog_closed])]
    pages_notice: nwg::Notice,

    /// Fired when a text area's Background dialog closes.
    #[nwg_control]
    #[nwg_events(OnNotice: [AlbumView::text_background_closed])]
    background_notice: nwg::Notice,

    // ---- The photo-area popup: a small tool window shown beside a clicked area ----
    #[nwg_control(
        parent: Some(&data.window),
        size: (292, 344),
        position: (0, 0),
        title: "Photo Area",
        flags: "WINDOW",
        ex_flags: winapi::um::winuser::WS_EX_TOOLWINDOW
    )]
    #[nwg_events(OnWindowClose: [AlbumView::hide_popup])]
    area_popup: nwg::Window,

    #[nwg_control(parent: area_popup, text: "", position: (12, 10), size: (250, 22), font: Some(&data.header_font))]
    popup_title: nwg::Label,

    #[nwg_control(parent: area_popup, text: "Letter order:", position: (12, 44), size: (128, 22))]
    popup_letter_caption: nwg::Label,

    #[nwg_control(parent: area_popup, position: (144, 41), size: (120, 24))]
    #[nwg_events(OnComboxBoxSelection: [AlbumView::popup_letter_changed])]
    popup_letter_combo: nwg::ComboBox<String>,

    #[nwg_control(parent: area_popup, text: "Layer (1\u{2013}100):", position: (12, 76), size: (128, 22))]
    popup_layer_caption: nwg::Label,

    /// Saved on Enter or when focus leaves it (`commit_layer`); an invalid layer reverts.
    #[nwg_control(parent: area_popup, text: "", position: (144, 73), size: (120, 24))]
    popup_layer_input: nwg::TextInput,

    #[nwg_control(parent: area_popup, text: "Width (mm):", position: (12, 108), size: (128, 22))]
    popup_width_caption: nwg::Label,

    /// The area's width; saved on Enter or when focus leaves it (`commit_size`), keeping its
    /// top-left corner where it is; an invalid width, or one that won't fit the pages, reverts.
    #[nwg_control(parent: area_popup, text: "", position: (144, 105), size: (120, 24))]
    popup_width_input: nwg::TextInput,

    #[nwg_control(parent: area_popup, text: "Height (mm):", position: (12, 140), size: (128, 22))]
    popup_height_caption: nwg::Label,

    /// The area's height; as Width.
    #[nwg_control(parent: area_popup, text: "", position: (144, 137), size: (120, 24))]
    popup_height_input: nwg::TextInput,

    #[nwg_control(parent: area_popup, text: "Corner radius (mm):", position: (12, 172), size: (128, 22))]
    popup_radius_caption: nwg::Label,

    /// Rounds the area's corners; saved on Enter or when focus leaves it
    /// (`commit_corner_radius`); an invalid radius reverts.
    #[nwg_control(parent: area_popup, text: "", position: (144, 169), size: (120, 24))]
    popup_radius_input: nwg::TextInput,

    #[nwg_control(parent: area_popup, text: "Border width (mm):", position: (12, 204), size: (128, 22))]
    popup_border_caption: nwg::Label,

    /// The border's width, drawn inside the area's edge; saved on Enter or when focus leaves
    /// it (`commit_border_width`); an invalid width reverts.
    #[nwg_control(parent: area_popup, text: "", position: (144, 201), size: (120, 24))]
    popup_border_input: nwg::TextInput,

    #[nwg_control(parent: area_popup, text: "Border color:", position: (12, 238), size: (128, 22))]
    popup_color_caption: nwg::Label,

    /// The border color, painted through `WM_CTLCOLORSTATIC` in the popup's handler.
    #[nwg_control(parent: area_popup, text: "", position: (144, 235), size: (36, 24), ex_flags: winapi::um::winuser::WS_EX_STATICEDGE)]
    popup_color_swatch: nwg::Label,

    #[nwg_control(parent: area_popup, text: ui_labels::ALBUM_POPUP_BORDER_COLOR, position: (186, 233), size: (78, 28))]
    #[nwg_events(OnButtonClick: [AlbumView::choose_border_color])]
    popup_color_button: nwg::Button,

    #[nwg_control(parent: area_popup, text: ui_labels::ALBUM_POPUP_DELETE, position: (154, 272), size: (110, 28))]
    #[nwg_events(OnButtonClick: [AlbumView::delete_popup_area])]
    popup_delete_button: nwg::Button,

    /// Shown only while floating; docked, the main window's status bar shows `status_line`.
    #[nwg_control(parent: window)]
    status_bar: nwg::StatusBar,

    toolbar_layout: nwg::FlexboxLayout,
    header_row_layout: nwg::FlexboxLayout,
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
        album.build_layout();
        album.setup_dock_button();
        panel_background::paint(&album.properties_frame, system_face_color());
        album.bind_canvas_painting();
        album.bind_text_box_commit();
        album.bind_key_handler();
        // After the key handler, so NWG's key handling stays out of the typing.
        album.create_text_edits();
        album.bind_drag_handler();
        album.bind_cancel_command();
        album.bind_popup_handler();
        album.bind_strip_label_edit();
        album.designs_list.set_icon_spacing((THUMB_W + 20) as u16, (THUMB_H + 30) as u16);
        // The Explorer look: a selection frame around the thumbnail instead of a tinted image.
        if let Some(hwnd) = album.designs_list.handle.hwnd() {
            let theme: Vec<u16> = "Explorer\0".encode_utf16().collect();
            unsafe {
                winapi::um::uxtheme::SetWindowTheme(hwnd, theme.as_ptr(), std::ptr::null());
                use winapi::um::winuser::{GetWindowLongW, SetWindowLongW, GWL_STYLE};
                let style = GetWindowLongW(hwnd, GWL_STYLE);
                SetWindowLongW(hwnd, GWL_STYLE, style | winapi::um::commctrl::LVS_EDITLABELS as i32);
            }
        }
    }

    /// Shows `session`'s album, starting on the spread its `current_page` is on. Doesn't show
    /// the window: `App` docks or raises it.
    pub fn load(&self, session: AlbumSession) {
        self.window.set_text(&session.album.name);
        *self.collection_name.borrow_mut() = session.collection_name;
        *self.db_path.borrow_mut() = session.db_path;
        *self.source_dir.borrow_mut() = session.source_dir;
        *self.album.borrow_mut() = Some(session.album);
        self.selected_area.set(None);
        self.photo_cache.borrow_mut().clear();
        self.end_text_edit();
        self.selected_text.set(None);
        self.selected_area.set(None);
        self.text_tool.set(Tool::Idle);
        self.tool.set(Tool::Idle);
        self.mode.set(AlbumMode::Album);
        self.design_index.set(0);
        self.drop_pick(true);
        self.hide_popup();
        // The album's paper goes (back) into the settings database if it isn't there.
        if let Some(album) = self.album.borrow().as_ref() {
            library::ensure_album_paper(&album_layout::album_paper(album));
        }
        self.fill_paper_combo();
        self.refresh();
    }

    /// Rebuilds the Paper size combo from the settings database's paper sizes and the album's own
    /// paper.
    fn fill_paper_combo(&self) {
        let choices = album_layout::paper_choices(&library::load_papers(), self.album.borrow().as_ref());
        self.filling.set(true);
        self.paper_combo.set_collection(choices.iter().map(|c| c.label.clone()).collect());
        self.filling.set(false);
        *self.paper_choices.borrow_mut() = choices;
    }

    /// Edit > Paper Sizes... changed the paper sizes: lists them in the Paper size combo.
    pub fn paper_sizes_changed(&self) {
        self.fill_paper_combo();
        self.refresh_properties();
    }

    /// The album as last saved, while one is loaded — `App` reads it to keep the Library tree
    /// in step and to tell whether the album still exists after the tree is rebuilt.
    pub fn album(&self) -> Option<AlbumRecord> {
        self.album.borrow().clone()
    }

    pub fn set_snap_distance(&self, mm: f64) {
        self.snap_mm.set(mm.max(0.0));
        self.invalidate_canvas();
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
        self.end_text_edit();
        self.hide_popup();
        // Closing ends Design mode: the album reopens (always) in Album mode.
        self.tool.set(Tool::Idle);
        self.mode.set(AlbumMode::Album);
        self.drop_pick(true);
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
        if self.mode.get() == AlbumMode::Design {
            self.show_design(self.design_index.get().saturating_sub(1));
            return;
        }
        self.apply(album_layout::with_back);
    }

    /// The right page-flip control, View > Next Pages and Page Down: the next spread, or the
    /// "+" that adds pages on the last spread of an album without a page limit.
    pub fn next_pages(&self) {
        if self.mode.get() == AlbumMode::Design {
            let count = self.designs.borrow().len();
            match album_designs::design_forward(self.design_index.get(), count) {
                DesignForward::Next => self.show_design(self.design_index.get() + 1),
                DesignForward::AddDesign => self.offer_new_design(false),
            }
            return;
        }
        self.apply(album_layout::with_forward);
    }

    // ---- Settings ----

    fn paper_changed(&self) {
        if self.filling.get() {
            return;
        }
        let Some(index) = self.paper_combo.selection() else { return };
        let Some(paper) = self.paper_choices.borrow().get(index).map(|c| c.paper.clone()) else { return };
        self.apply(|a| album_layout::with_paper(a, &paper));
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
        } else if is(&self.border_default_input) {
            album_layout::parse_area_default(&self.border_default_input.text(), album_layout::album_page_mm(&current))
                .ok()
                .map(|mm| album_layout::with_default_border_width(&current, mm))
        } else if is(&self.radius_default_input) {
            album_layout::parse_area_default(&self.radius_default_input.text(), album_layout::album_page_mm(&current))
                .ok()
                .map(|mm| album_layout::with_default_corner_radius(&current, mm))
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
        // The padlock: a locked setting never changes, whatever asked for it.
        if updated == current || !album_layout::locked_change_allowed(&current, &updated) {
            self.refresh();
            return;
        }
        if let Err(err) = self.save(&updated).and_then(|()| self.adapt_designs(&current, &updated)) {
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
        self.open_db()?.update_album(album)
    }

    fn open_db(&self) -> Result<db::ProjectDb, db::DbError> {
        db::ProjectDb::open(&self.db_path.borrow())
    }

    /// Keeps the album's designs in step with a settings change from `before` to `after`: a new
    /// page size scales every photo area with its page, a Pages or Double-sided change drops
    /// the selections that no longer fit a page/spread (the designs themselves are kept), and
    /// every page/spread left without a design gets its default.
    fn adapt_designs(&self, before: &AlbumRecord, after: &AlbumRecord) -> Result<(), db::DbError> {
        let (old_mm, new_mm) = (album_layout::album_page_mm(before), album_layout::album_page_mm(after));
        let db = self.open_db()?;
        if old_mm != new_mm {
            let designs = db.list_designs(after.id)?;
            let kind_of = |id: i64| designs.iter().find(|d| d.id == id).map_or(DesignKind::Page, |d| DesignKind::from_key(&d.kind));
            let scaled: Vec<DesignAreaRecord> = db
                .list_album_areas(after.id)?
                .iter()
                .map(|a| album_designs::rescale(a, kind_of(a.design_id), old_mm, new_mm))
                .collect();
            db.update_areas(&scaled)?;
            let texts: Vec<TextAreaRecord> = db
                .list_text_areas(after.id)?
                .iter()
                .map(|t| album_text::rescale_text(t, album_text::kind_on(after, t.first_page), old_mm, new_mm))
                .collect();
            db.update_text_areas(&texts)?;
        }
        if before.page_count != after.page_count || before.double_sided != after.double_sided {
            let stale = album_designs::stale_selections(
                after.page_count,
                after.double_sided,
                &db.spread_designs(after.id)?,
                &db.list_designs(after.id)?,
            );
            if !stale.is_empty() {
                db.clear_selections(after.id, &stale)?;
            }
        }
        // New pages/spreads, and those whose selection just went stale, use the default design
        // of their kind (a Double-sided switch creates Default Spread first).
        db.ensure_default_designs(after)
    }

    // ---- Designs and photo areas ----

    /// The shown page/spread: its album, spread, design kind, first page and page size, and the
    /// design it uses (if any).
    fn here(&self) -> Option<Here> {
        let album = self.album.borrow().clone()?;
        if self.mode.get() == AlbumMode::Design {
            let design = self.designs.borrow().get(self.design_index.get()).cloned();
            let kind = design.as_ref().map_or(DesignKind::Page, |d| DesignKind::from_key(&d.kind));
            let (spread, double_sided) = album_designs::design_canvas_spread(kind);
            let page_mm = album_layout::album_page_mm(&album);
            return Some(Here { album, spread, double_sided, kind, first_page: 0, page_mm, design });
        }
        let double_sided = album.double_sided;
        let index = album_layout::album_spread_index(&album);
        let spread = album_layout::spread_at(index, album.page_count, album.double_sided);
        let kind = album_designs::kind_for(spread, album.double_sided);
        let first_page = album_layout::first_page(spread);
        let design =
            album_designs::selected_design(first_page, kind, &self.selections.borrow(), &self.designs.borrow()).cloned();
        let page_mm = album_layout::album_page_mm(&album);
        Some(Here { album, spread, double_sided, kind, first_page, page_mm, design })
    }

    /// Re-reads the album's designs, selections and photo areas from the database.
    fn reload_designs(&self) {
        let Some(album) = self.album.borrow().clone() else { return };
        let loaded = self.open_db().and_then(|db| {
            let photos = db.area_photos(album.id)?;
            let keys: Vec<String> = photos.iter().map(|p| p.image_key.clone()).collect();
            let images = db.list_images_by_keys(&keys)?;
            let texts = db.list_text_areas(album.id)?;
            Ok((db.list_designs(album.id)?, db.spread_designs(album.id)?, db.list_album_areas(album.id)?, photos, images, texts))
        });
        let (designs, selections, all_areas, photos, images, texts) = match loaded {
            Ok(v) => v,
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to read the album's designs: {err}"));
                (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new())
            }
        };
        *self.text_areas.borrow_mut() = texts;
        self.design_index.set(self.design_index.get().min(designs.len().saturating_sub(1)));
        *self.photos.borrow_mut() = photos;
        *self.photo_images.borrow_mut() = images.into_iter().map(|i| (i.key.clone(), i)).collect();
        *self.designs.borrow_mut() = designs;
        *self.selections.borrow_mut() = selections;
        *self.album_areas.borrow_mut() = all_areas;
        let design = self.here().and_then(|h| h.design).map(|d| d.id);
        let areas = self.album_areas.borrow().iter().filter(|a| Some(a.design_id) == design).cloned().collect();
        *self.areas.borrow_mut() = areas;
        if let Some(id) = self.popup_area.get() {
            if !self.areas.borrow().iter().any(|a| a.id == id) {
                self.hide_popup();
            }
        }
    }

    /// Runs a database change, then re-reads the designs and redraws the canvas, the strip and
    /// the status line; a failure is reported.
    fn change_designs(&self, change: impl FnOnce(&db::ProjectDb, &Here) -> Result<(), db::DbError>) {
        let Some(here) = self.here() else { return };
        if let Err(err) = self.open_db().and_then(|db| change(&db, &here)) {
            nwg::simple_message("PhotoMatic", &format!("Failed to save the album's design: {err}"));
        }
        self.reload_designs();
        self.rebuild_strip();
        self.refresh_toolbar();
        self.invalidate_canvas();
        if let Some(id) = self.popup_area.get() {
            self.fill_popup(id);
        }
    }

    /// Adds a photo area drawn on the canvas, on top of the design's others and lettered after
    /// them. A page/spread without a design gets a new one of its kind first.
    fn create_area(&self, g: Geom) {
        self.change_designs(|db, here| {
            let design_id = match &here.design {
                Some(design) => design.id,
                None if self.mode.get() == AlbumMode::Design => return Ok(()),
                None => {
                    let id = db.create_design(here.album.id, here.kind.key())?;
                    db.select_design(here.album.id, here.first_page, id)?;
                    id
                }
            };
            let others = db.list_design_areas(design_id)?;
            let blank = DesignAreaRecord {
                id: 0,
                guid: String::new(),
                design_id,
                center_x_mm: 0.0,
                center_y_mm: 0.0,
                width_mm: 0.0,
                height_mm: 0.0,
                rotation_deg: 0.0,
                layer: album_designs::next_layer(&others),
                letter_order: album_designs::next_letter(&others),
                // The album's defaults, capped to the area's size; editable in its popup.
                corner_radius_mm: album_layout::area_default_for(here.album.default_corner_radius_mm, g.size),
                border_width_mm: album_layout::area_default_for(here.album.default_border_width_mm, g.size),
                border_color: 0,
            };
            db.create_area(&album_designs::with_geom(&blank, g)).map(|_| ())
        });
    }

    /// Saves a moved or rotated area's new geometry.
    fn commit_area(&self, id: i64, g: Geom) {
        let Some(area) = self.areas.borrow().iter().find(|a| a.id == id).cloned() else { return };
        self.change_designs(|db, _| db.update_area(&album_designs::with_geom(&area, g)));
    }

    /// Carries out what the canvas's state machine asked for.
    fn apply_effect(&self, effect: Effect) {
        match effect {
            Effect::None => return,
            Effect::Preview | Effect::Cancel => self.invalidate_canvas(),
            Effect::Create(g) => self.create_area(g),
            Effect::Commit(id, g) => self.commit_area(id, g),
            Effect::OpenPopup(id) => {
                self.selected_area.set(Some(id));
                self.show_popup(id);
            }
            Effect::Disarm => self.invalidate_canvas(),
            Effect::Deselect => self.deselect_area(),
        }
        self.refresh_add_area();
    }

    /// Hides the selected area's handles.
    fn deselect_area(&self) {
        if self.selected_area.take().is_some() {
            self.invalidate_canvas();
        }
    }

    /// The toolbar's Add Photo Area / Add Text Area toggle was clicked.
    fn add_area_clicked(&self) {
        let on = self.add_area_button.check_state() == nwg::CheckBoxState::Checked;
        self.set_add_area(on);
    }

    /// View > Add Photo Area and the merged Album menu's Add Photo Area (Design mode): flips
    /// the toggle.
    pub fn toggle_add_area(&self) {
        if self.mode.get() == AlbumMode::Design {
            self.set_add_area(!album_designs::is_armed(self.tool.get()));
        }
    }

    /// View > Add Text Area and the merged Album menu's Add Text Area (Album mode): flips the
    /// toggle.
    pub fn toggle_add_text(&self) {
        if self.mode.get() == AlbumMode::Album {
            self.set_add_area(!album_designs::is_armed(self.text_tool.get()));
        }
    }

    /// The tool the toolbar's toggle arms: photo areas in Design mode, text areas in Album mode.
    fn add_tool(&self) -> &Cell<Tool> {
        match self.mode.get() {
            AlbumMode::Design => &self.tool,
            AlbumMode::Album => &self.text_tool,
        }
    }

    /// Whether the toggle can be switched on: in Design mode on a design, in Album mode on any
    /// page/spread.
    fn can_add(&self) -> bool {
        match self.mode.get() {
            AlbumMode::Design => self.can_edit_design(),
            AlbumMode::Album => self.here().is_some(),
        }
    }

    fn set_add_area(&self, on: bool) {
        let on = on && self.can_add();
        if self.mode.get() == AlbumMode::Album {
            self.end_text_edit();
        }
        let tool = self.add_tool();
        tool.set(album_designs::set_armed(tool.get(), on));
        self.refresh_add_area();
        self.invalidate_canvas();
    }

    /// Keeps the toggle button and the status line in step with the tool.
    fn refresh_add_area(&self) {
        let armed = album_designs::is_armed(self.add_tool().get());
        self.add_area_button.set_check_state(if armed { nwg::CheckBoxState::Checked } else { nwg::CheckBoxState::Unchecked });
        self.refresh_toolbar();
    }

    /// Esc anywhere in the window (the dialog manager's `IDCANCEL`, or the key itself): abandons
    /// a draw/move/rotate, else switches Add Photo Area off, else closes the popup.
    fn cancel(&self) {
        if self.photo_pan.get().is_some() {
            self.end_photo_pan(false);
            return;
        }
        if self.cancel_text() {
            return;
        }
        let tool = self.tool.get();
        if tool == Tool::Idle {
            self.hide_popup();
            self.deselect_area();
            return;
        }
        let (next, effect) = album_designs::escape(tool);
        if album_designs::is_dragging(tool) {
            self.release_capture();
        }
        self.tool.set(next);
        self.apply_effect(effect);
    }

    fn release_capture(&self) {
        self.releasing_capture.set(true);
        unsafe {
            winapi::um::winuser::ReleaseCapture();
        }
        self.releasing_capture.set(false);
    }

    // ---- Canvas mouse ----

    /// The canvas's current layout and the shown page/spread.
    fn canvas_geometry(&self) -> Option<(CanvasLayout, Here)> {
        let here = self.here()?;
        let hwnd = self.canvas_frame.handle.hwnd()?;
        let mut client: winapi::shared::windef::RECT = unsafe { std::mem::zeroed() };
        unsafe {
            winapi::um::winuser::GetClientRect(hwnd, &mut client);
        }
        let layout = album_layout::canvas_layout((client.right, client.bottom), here.page_mm, here.spread, here.double_sided);
        Some((layout, here))
    }

    /// Runs one state-machine step for the canvas pixel `(x, y)`.
    fn canvas_step(&self, x: i32, y: i32, step: impl FnOnce(Tool, &Context, album_designs::Point) -> (Tool, Effect)) {
        let Some((layout, here)) = self.canvas_geometry() else { return };
        let p = album_designs::px_to_mm(album_designs::design_origin_px(&layout), layout.scale, (x as f64, y as f64));
        let selected = self.selected_area.get().filter(|_| self.mode.get() == AlbumMode::Design);
        let ctx = Context::for_areas(here.kind, here.page_mm, here.album.margin_mm, self.snap_mm.get(), &self.areas.borrow())
            .with_selection(selected, HANDLE_GRAB_PX / layout.scale.max(1e-9));
        let (tool, effect) = step(self.tool.get(), &ctx, p);
        self.tool.set(tool);
        self.apply_effect(effect);
    }

    fn canvas_mouse_down(&self, hwnd: HWND, x: i32, y: i32, ctrl: bool, shift: bool, alt: bool) {
        unsafe {
            winapi::um::winuser::SetFocus(hwnd);
        }
        if self.mode.get() == AlbumMode::Album {
            // A click on the canvas (outside the edit box) ends any text editing first.
            self.end_text_edit();
            // Text areas lie on top of the photos, so they get the click first.
            if self.text_mouse_down(hwnd, x, y, ctrl, shift) {
                return;
            }
            self.select_text(None);
            if alt {
                self.alt_clicked.set(true);
            }
            let Some((id, here)) = self.area_at(x, y) else { return };
            let filled = self.photo_on(id, here.first_page).is_some();
            match album_designs::album_click(ctrl, alt, filled) {
                // Ctrl+press on a filled area moves its photo.
                album_designs::AlbumClick::PanPhoto => {
                    let crop = album_designs::photo_crop(&self.photo_on(id, here.first_page).expect("filled"));
                    self.photo_pan.set(Some(PhotoPan { area: id, first_page: here.first_page, start_px: (x, y), start: crop }));
                    unsafe {
                        winapi::um::winuser::SetCapture(hwnd);
                    }
                }
                // Alt+press on an area chooses its photo in the Image Viewer.
                album_designs::AlbumClick::PickPhoto => {
                    self.pending_pick.set(Some((id, here.first_page)));
                    self.invalidate_canvas();
                    self.refresh_toolbar();
                    self.emit(AlbumEvent::PickPhoto);
                }
                album_designs::AlbumClick::Nothing => {}
            }
            return;
        }
        self.canvas_step(x, y, |tool, ctx, p| album_designs::press(tool, ctx, p, ctrl, shift));
        if album_designs::is_dragging(self.tool.get()) {
            unsafe {
                winapi::um::winuser::SetCapture(hwnd);
            }
        }
    }

    fn canvas_mouse_move(&self, x: i32, y: i32) {
        if let Some(pan) = self.photo_pan.get() {
            if let Some((g, scale, image)) = self.photo_frame(pan.area, pan.first_page) {
                let delta = ((x - pan.start_px.0) as f64, (y - pan.start_px.1) as f64);
                let crop = album_designs::pan_crop(image, g.size, g.size.0 * scale, g.rotation_deg, pan.start, delta);
                self.set_live_crop(pan.area, pan.first_page, crop);
            }
            return;
        }
        if matches!(self.text_tool.get(), Tool::Drawing { .. } | Tool::Moving { .. } | Tool::Rotating { .. }) {
            self.text_step(x, y, album_designs::drag);
            return;
        }
        let tool = self.tool.get();
        if matches!(tool, Tool::Drawing { .. }) || album_designs::is_dragging(tool) {
            self.canvas_step(x, y, album_designs::drag);
        }
    }

    fn canvas_mouse_up(&self) {
        if self.photo_pan.get().is_some() {
            self.end_photo_pan(true);
            return;
        }
        let text_tool = self.text_tool.get();
        if album_designs::is_dragging(text_tool) {
            self.release_capture();
            let (next, effect) = album_designs::release(text_tool);
            self.text_tool.set(next);
            self.apply_text_effect(effect, (0, 0));
            return;
        }
        let tool = self.tool.get();
        if album_designs::is_dragging(tool) {
            self.release_capture();
            let (next, effect) = album_designs::release(tool);
            self.tool.set(next);
            self.apply_effect(effect);
        }
    }

    /// Another window took the mouse mid-drag: the drag is abandoned, as with Esc.
    fn canvas_capture_lost(&self) {
        if !self.releasing_capture.get() && self.photo_pan.get().is_some() {
            self.end_photo_pan(false);
            return;
        }
        if !self.releasing_capture.get() && album_designs::is_dragging(self.text_tool.get()) {
            let (next, effect) = album_designs::escape(self.text_tool.get());
            self.text_tool.set(next);
            self.apply_text_effect(effect, (0, 0));
            return;
        }
        if !self.releasing_capture.get() && album_designs::is_dragging(self.tool.get()) {
            let (next, effect) = album_designs::escape(self.tool.get());
            self.tool.set(next);
            self.apply_effect(effect);
        }
    }

    /// The selected area's handle under the mouse pointer (Design mode), with the area's rotation.
    fn handle_under_cursor(&self, hwnd: HWND) -> Option<(album_designs::ResizeHandle, f64)> {
        let id = self.selected_area.get()?;
        let area = self.areas.borrow().iter().find(|a| a.id == id).cloned()?;
        let (layout, _) = self.canvas_geometry()?;
        let mut pt = winapi::shared::windef::POINT { x: 0, y: 0 };
        unsafe {
            winapi::um::winuser::GetCursorPos(&mut pt);
            winapi::um::winuser::ScreenToClient(hwnd, &mut pt);
        }
        let p = album_designs::px_to_mm(album_designs::design_origin_px(&layout), layout.scale, (pt.x as f64, pt.y as f64));
        let g = album_designs::geom(&area);
        album_designs::handle_at(&g, p, HANDLE_GRAB_PX / layout.scale.max(1e-9)).map(|h| (h, g.rotation_deg))
    }

    /// The canvas's cursor: a cross-hair while adding areas, the move cursor while moving or
    /// rotating (or with Ctrl over an area), the arrow otherwise.
    fn canvas_cursor(&self, hwnd: HWND) -> bool {
        use winapi::um::winuser::{GetCursorPos, LoadCursorW, ScreenToClient, SetCursor, IDC_CROSS, IDC_SIZEALL};
        let tool = self.tool.get();
        if self.mode.get() == AlbumMode::Album {
            let mut pt = winapi::shared::windef::POINT { x: 0, y: 0 };
            unsafe {
                GetCursorPos(&mut pt);
                ScreenToClient(hwnd, &mut pt);
            }
            let ctrl = keyboard::key_down(winapi::um::winuser::VK_CONTROL);
            let shift = keyboard::key_down(winapi::um::winuser::VK_SHIFT);
            let text_tool = self.text_tool.get();
            let on_text = self.text_at(pt.x, pt.y).is_some();
            let cursor = if album_designs::is_dragging(text_tool) {
                IDC_SIZEALL
            } else if album_designs::is_armed(text_tool) {
                IDC_CROSS
            } else if on_text && (ctrl || shift) {
                IDC_SIZEALL
            } else if on_text {
                winapi::um::winuser::IDC_IBEAM
            } else if self.photo_pan.get().is_some() || (ctrl && self.filled_area_at(pt.x, pt.y).is_some()) {
                IDC_SIZEALL
            } else if keyboard::key_down(winapi::um::winuser::VK_MENU) && self.area_at(pt.x, pt.y).is_some() {
                winapi::um::winuser::IDC_HAND
            } else {
                return false;
            };
            unsafe {
                SetCursor(LoadCursorW(std::ptr::null_mut(), cursor));
            }
            return true;
        }
        let handle = match tool {
            Tool::Resizing { handle, current, .. } => Some((handle, current.rotation_deg)),
            Tool::Idle | Tool::AddArmed => self.handle_under_cursor(hwnd),
            _ => None,
        };
        let cursor = if let Some((handle, rotation)) = handle {
            Some(match album_designs::handle_cursor(handle, rotation) {
                album_designs::HandleCursor::NS => winapi::um::winuser::IDC_SIZENS,
                album_designs::HandleCursor::EW => winapi::um::winuser::IDC_SIZEWE,
                album_designs::HandleCursor::NWSE => winapi::um::winuser::IDC_SIZENWSE,
                album_designs::HandleCursor::NESW => winapi::um::winuser::IDC_SIZENESW,
            })
        } else if album_designs::is_dragging(tool) {
            Some(IDC_SIZEALL)
        } else if album_designs::is_armed(tool) {
            Some(IDC_CROSS)
        } else if keyboard::key_down(winapi::um::winuser::VK_CONTROL) {
            let mut pt = winapi::shared::windef::POINT { x: 0, y: 0 };
            unsafe {
                GetCursorPos(&mut pt);
                ScreenToClient(hwnd, &mut pt);
            }
            self.canvas_geometry().and_then(|(layout, _)| {
                let p = album_designs::px_to_mm(album_designs::design_origin_px(&layout), layout.scale, (pt.x as f64, pt.y as f64));
                album_designs::hit_test(&self.areas.borrow(), p).map(|_| IDC_SIZEALL)
            })
        } else {
            None
        };
        match cursor {
            Some(id) => {
                unsafe {
                    SetCursor(LoadCursorW(std::ptr::null_mut(), id));
                }
                true
            }
            None => false,
        }
    }

    // ---- The photo-area popup ----

    /// Opens the popup for area `id` beside the mouse pointer.
    fn show_popup(&self, id: i64) {
        use winapi::um::winuser::{GetCursorPos, GetMonitorInfoW, MonitorFromPoint, SetWindowPos, MONITORINFO, MONITOR_DEFAULTTONEAREST, SWP_NOSIZE, SWP_NOZORDER};
        self.popup_area.set(Some(id));
        self.fill_popup(id);
        let Some(popup) = self.area_popup.handle.hwnd() else { return };
        let size = crate::docking::window_rect(popup);
        let (w, h) = (size.right - size.left, size.bottom - size.top);
        unsafe {
            let mut pt = winapi::shared::windef::POINT { x: 0, y: 0 };
            GetCursorPos(&mut pt);
            let mut info: MONITORINFO = std::mem::zeroed();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            GetMonitorInfoW(MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST), &mut info);
            let work = info.rcWork;
            let x = (pt.x + 16).min(work.right - w).max(work.left);
            let y = (pt.y + 16).min(work.bottom - h).max(work.top);
            SetWindowPos(popup, std::ptr::null_mut(), x, y, 0, 0, SWP_NOSIZE | SWP_NOZORDER);
        }
        self.area_popup.set_visible(true);
        self.popup_letter_combo.set_focus();
        self.invalidate_canvas();
    }

    /// Fills the popup's controls from area `id`.
    fn fill_popup(&self, id: i64) {
        let areas = self.areas.borrow().clone();
        let Some(area) = areas.iter().find(|a| a.id == id) else { return };
        self.filling.set(true);
        let letter = album_designs::order_letter(area.letter_order);
        self.popup_title.set_text(&format!("Photo area {letter}"));
        self.popup_letter_combo.set_collection((0..areas.len() as i64).map(album_designs::order_letter).collect());
        self.popup_letter_combo.set_selection(Some(area.letter_order as usize));
        self.popup_layer_input.set_text(&area.layer.to_string());
        self.popup_width_input.set_text(&album_designs::format_mm(area.width_mm));
        self.popup_height_input.set_text(&album_designs::format_mm(area.height_mm));
        self.popup_radius_input.set_text(&album_designs::format_mm(area.corner_radius_mm));
        self.popup_border_input.set_text(&album_designs::format_mm(area.border_width_mm));
        if let Some(swatch) = self.popup_color_swatch.handle.hwnd() {
            unsafe {
                winapi::um::winuser::InvalidateRect(swatch, std::ptr::null(), 1);
            }
        }
        self.filling.set(false);
    }

    /// Hides the popup (Esc, its close box, losing activation, or its area going away). While
    /// the popup is the active window, activation is first handed back to the album's top-level
    /// window — hiding an active window otherwise leaves Windows to pick one, which can be
    /// another application's.
    fn hide_popup(&self) {
        use winapi::um::winuser::{GetActiveWindow, GetAncestor, SetActiveWindow, GA_ROOT};
        if self.popup_area.take().is_some() {
            self.invalidate_canvas();
        }
        if let (Some(popup), Some(album)) = (self.area_popup.handle.hwnd(), self.window.handle.hwnd()) {
            unsafe {
                if GetActiveWindow() == popup {
                    SetActiveWindow(GetAncestor(album, GA_ROOT));
                }
            }
        }
        self.area_popup.set_visible(false);
    }

    /// The popup's Letter order list: gives the area that letter, swapping with its holder.
    fn popup_letter_changed(&self) {
        let (Some(id), Some(letter)) = (self.popup_area.get(), self.popup_letter_combo.selection()) else { return };
        if self.filling.get() {
            return;
        }
        let changed = album_designs::swap_letter(&self.areas.borrow(), id, letter as i64);
        if !changed.is_empty() {
            self.change_designs(|db, _| db.update_areas(&changed));
        }
    }

    /// Commits the popup's Layer box (Enter, or focus leaving it): 1–100 is saved, anything
    /// else is put back.
    fn commit_layer(&self) {
        let Some(id) = self.popup_area.get() else { return };
        if self.filling.get() {
            return;
        }
        let Some(area) = self.areas.borrow().iter().find(|a| a.id == id).cloned() else { return };
        match album_designs::parse_layer(&self.popup_layer_input.text()) {
            Ok(layer) if layer != area.layer => {
                let changed = album_designs::set_layer(&self.areas.borrow(), id, layer);
                self.change_designs(|db, _| db.update_areas(&changed));
            }
            _ => self.popup_layer_input.set_text(&area.layer.to_string()),
        }
    }

    /// Commits the popup's Width (`width`) or Height box (Enter, or focus leaving it): a size of
    /// at least `MIN_AREA_MM` is saved with the area's own top-left corner kept where it is
    /// (`resized_keeping_top_left`), if the area still fits the pages; anything else is put back.
    fn commit_size(&self, width: bool) {
        let Some(id) = self.popup_area.get() else { return };
        if self.filling.get() {
            return;
        }
        let Some(area) = self.areas.borrow().iter().find(|a| a.id == id).cloned() else { return };
        let Some(here) = self.here() else { return };
        let (input, old) = if width { (&self.popup_width_input, area.width_mm) } else { (&self.popup_height_input, area.height_mm) };
        let g = album_designs::geom(&area);
        let resized = album_designs::parse_area_size(&input.text()).ok().filter(|v| (v - old).abs() > 1e-9).map(|v| {
            let size = if width { (v, g.size.1) } else { (g.size.0, v) };
            album_designs::resized_keeping_top_left(&g, size)
        });
        match resized {
            Some(r) if album_designs::fits(&r, album_designs::design_extent(here.kind, here.page_mm)) => self.commit_area(id, r),
            _ => input.set_text(&album_designs::format_mm(old)),
        }
    }

    /// Commits the popup's Corner radius box (Enter, or focus leaving it): a radius of 0 mm or
    /// more is saved (capped at half the area's shorter side), anything else is put back.
    fn commit_corner_radius(&self) {
        let Some(id) = self.popup_area.get() else { return };
        if self.filling.get() {
            return;
        }
        let Some(area) = self.areas.borrow().iter().find(|a| a.id == id).cloned() else { return };
        let size = (area.width_mm, area.height_mm);
        match album_designs::parse_corner_radius(&self.popup_radius_input.text(), size) {
            Ok(radius) if (radius - area.corner_radius_mm).abs() > 1e-9 => {
                self.change_designs(|db, _| db.update_area(&DesignAreaRecord { corner_radius_mm: radius, ..area.clone() }));
            }
            _ => self.popup_radius_input.set_text(&album_designs::format_mm(area.corner_radius_mm)),
        }
    }

    /// Commits the popup's Border width box (Enter, or focus leaving it): a width of 0 mm or
    /// more is saved (capped at half the area's shorter side), anything else is put back.
    fn commit_border_width(&self) {
        let Some(id) = self.popup_area.get() else { return };
        if self.filling.get() {
            return;
        }
        let Some(area) = self.areas.borrow().iter().find(|a| a.id == id).cloned() else { return };
        let size = (area.width_mm, area.height_mm);
        match album_designs::parse_border_width(&self.popup_border_input.text(), size) {
            Ok(width) if (width - area.border_width_mm).abs() > 1e-9 => {
                self.change_designs(|db, _| db.update_area(&DesignAreaRecord { border_width_mm: width, ..area.clone() }));
            }
            _ => self.popup_border_input.set_text(&album_designs::format_mm(area.border_width_mm)),
        }
    }

    /// Enter in the popup, or the popup losing activation: all its boxes are committed. Saving
    /// one refills the popup from the saved area, so every box's text is read first and put
    /// back before its own commit.
    fn commit_popup_boxes(&self) {
        if self.filling.get() {
            return;
        }
        let (width, height) = (self.popup_width_input.text(), self.popup_height_input.text());
        let (radius, border) = (self.popup_radius_input.text(), self.popup_border_input.text());
        self.commit_layer();
        self.popup_width_input.set_text(&width);
        self.commit_size(true);
        self.popup_height_input.set_text(&height);
        self.commit_size(false);
        self.popup_radius_input.set_text(&radius);
        self.commit_corner_radius();
        self.popup_border_input.set_text(&border);
        self.commit_border_width();
    }

    /// The popup's Colour... button: the standard Windows colour dialog, starting at the area's
    /// border colour; OK saves the chosen colour.
    fn choose_border_color(&self) {
        use winapi::um::commdlg::{ChooseColorW, CHOOSECOLORW, CC_FULLOPEN, CC_RGBINIT};
        let Some(id) = self.popup_area.get() else { return };
        let Some(area) = self.areas.borrow().iter().find(|a| a.id == id).cloned() else { return };
        self.commit_popup_boxes();
        let mut custom = *self.custom_colors.borrow();
        let mut cc: CHOOSECOLORW = unsafe { std::mem::zeroed() };
        cc.lStructSize = std::mem::size_of::<CHOOSECOLORW>() as u32;
        cc.hwndOwner = self.area_popup.handle.hwnd().unwrap_or(std::ptr::null_mut());
        cc.rgbResult = album_designs::rgb_to_colorref(area.border_color);
        cc.lpCustColors = custom.as_mut_ptr();
        cc.Flags = CC_RGBINIT | CC_FULLOPEN;
        self.choosing_color.set(true);
        let chosen = unsafe { ChooseColorW(&mut cc) } != 0;
        self.choosing_color.set(false);
        *self.custom_colors.borrow_mut() = custom;
        if chosen {
            self.set_border_color(id, album_designs::colorref_to_rgb(cc.rgbResult));
        }
        self.popup_color_button.set_focus();
    }

    /// Saves `rgb` (0xRRGGBB) as area `id`'s border colour.
    fn set_border_color(&self, id: i64, rgb: u32) {
        let Some(area) = self.areas.borrow().iter().find(|a| a.id == id).cloned() else { return };
        if area.border_color != rgb {
            self.change_designs(|db, _| db.update_area(&DesignAreaRecord { border_color: rgb, ..area.clone() }));
        }
        self.fill_popup(id);
    }

    /// The brush for the popup's colour swatch: the popup's area's border colour.
    fn swatch_brush(&self) -> Option<winapi::shared::windef::HBRUSH> {
        let id = self.popup_area.get()?;
        let rgb = self.areas.borrow().iter().find(|a| a.id == id)?.border_color;
        if let Some((made_for, brush)) = self.swatch_brush.get() {
            if made_for == rgb {
                return Some(brush);
            }
            unsafe {
                winapi::um::wingdi::DeleteObject(brush as _);
            }
        }
        let brush = unsafe { winapi::um::wingdi::CreateSolidBrush(album_designs::rgb_to_colorref(rgb)) };
        self.swatch_brush.set(Some((rgb, brush)));
        Some(brush)
    }

    /// The popup's Delete button (and the Delete key while the popup is open): deletes the area
    /// and re-letters the design's others to close the gap.
    fn delete_popup_area(&self) {
        let Some(id) = self.popup_area.get() else { return };
        self.hide_popup();
        self.selected_area.set(None);
        self.change_designs(|db, _| {
            db.delete_area(id)?;
            let rest: Vec<DesignAreaRecord> = self.areas.borrow().iter().filter(|a| a.id != id).cloned().collect();
            db.update_areas(&album_designs::renumber_letters(&rest))
        });
    }

    // ---- The Designs strip ----

    /// Rebuilds the strip for the shown page/spread: a thumbnail per design of its kind, then
    /// New Design, with the design it uses selected.
    fn rebuild_strip(&self) {
        use winapi::um::commctrl::{ImageList_Add, ImageList_Create, ImageList_Destroy, ILC_COLOR24, LVM_SETIMAGELIST, LVSIL_NORMAL};
        let Some(here) = self.here() else { return };
        let designs = self.designs.borrow().clone();
        let design_mode = self.mode.get() == AlbumMode::Design;
        // Design mode: every design, then New Design. Album mode: the designs that fit this
        // page/spread (designs are made only in Design mode).
        let mut items: Vec<Option<i64>> = if design_mode {
            designs.iter().map(|d| Some(d.id)).collect()
        } else {
            album_designs::offered_designs(here.kind, &designs).into_iter().map(|d| Some(d.id)).collect()
        };
        if design_mode {
            items.push(None);
        }
        let kind_of = |id: i64| designs.iter().find(|d| d.id == id).map_or(DesignKind::Page, |d| DesignKind::from_key(&d.kind));

        let all_areas = self.album_areas.borrow().clone();
        let images = unsafe { ImageList_Create(THUMB_W, THUMB_H, ILC_COLOR24, items.len().max(1) as i32, 1) };
        for item in &items {
            let areas: Vec<DesignAreaRecord> = all_areas.iter().filter(|a| Some(a.design_id) == *item).cloned().collect();
            let kind = item.map_or(here.kind, kind_of);
            let bitmap = render_thumbnail(kind, here.page_mm, here.album.margin_mm, &areas, item.is_none());
            unsafe {
                ImageList_Add(images, bitmap, std::ptr::null_mut());
                winapi::um::wingdi::DeleteObject(bitmap as _);
            }
        }

        let list = &self.designs_list;
        list.set_redraw(false);
        list.clear();
        if let Some(hwnd) = list.handle.hwnd() {
            unsafe {
                let old = winapi::um::winuser::SendMessageW(hwnd, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, images as isize);
                if old != 0 {
                    ImageList_Destroy(old as _);
                }
            }
            self.strip_images.set(images as usize);
        }
        for (index, item) in items.iter().enumerate() {
            let text = match item {
                Some(id) => design_label(&designs, *id),
                None => "New Design".to_string(),
            };
            list.insert_item(nwg::InsertListViewItem {
                index: Some(index as i32),
                column_index: 0,
                text: Some(text),
                image: Some(index as i32),
            });
        }
        if let Some(index) = here.design.and_then(|d| items.iter().position(|i| *i == Some(d.id))) {
            list.select_item(index, true);
        }
        list.set_redraw(true);
        *self.strip_items.borrow_mut() = items;
    }

    fn designs_clicked(&self, data: &nwg::EventData) {
        let (row, _) = data.on_list_view_item_index();
        self.apply_strip_item(row);
    }

    fn designs_activated(&self) {
        if let Some(row) = self.designs_list.selected_item() {
            self.apply_strip_item(row);
        }
    }

    /// Makes the shown page/spread use strip item `row` (New Design: a new, empty design). A
    /// click on empty space just restores the selection.
    fn apply_strip_item(&self, row: usize) {
        let item = self.strip_items.borrow().get(row).copied();
        let current = self.here().and_then(|h| h.design).map(|d| d.id);
        if self.mode.get() == AlbumMode::Design {
            match item {
                Some(Some(id)) if Some(id) == current => {}
                Some(Some(id)) => {
                    let index = self.designs.borrow().iter().position(|d| d.id == id).unwrap_or(0);
                    self.show_design(index);
                }
                Some(None) => {
                    self.rebuild_strip();
                    self.offer_new_design(true);
                }
                None => self.rebuild_strip(),
            }
            return;
        }
        match item {
            Some(Some(id)) if Some(id) != current => {
                self.change_designs(|db, here| db.select_design(here.album.id, here.first_page, id));
            }
            Some(None) => self.change_designs(|db, here| {
                let id = db.create_design(here.album.id, here.kind.key())?;
                db.select_design(here.album.id, here.first_page, id)
            }),
            _ => self.rebuild_strip(),
        }
    }

    /// The strip's context menu, in both modes (`album_designs::strip_menu_state` decides which
    /// commands are available).
    fn designs_right_clicked(&self, data: &nwg::EventData) {
        let (row, _) = data.on_list_view_item_index();
        let item = self.strip_items.borrow().get(row).copied().flatten();
        self.strip_context.set(item);
        let is_default = item.is_some_and(|id| self.designs.borrow().iter().any(|d| d.id == id && d.is_default));
        let state = album_designs::strip_menu_state(self.mode.get() == AlbumMode::Design, item.is_some(), is_default);
        self.design_menu_rename.set_enabled(state.rename);
        self.design_menu_delete.set_enabled(state.delete);
        self.design_menu_save_to_library.set_enabled(state.save_to_library);
        let (x, y) = nwg::GlobalCursor::position();
        self.design_menu.popup(x, y);
    }

    // ---- The design library ----

    /// The strip's Save to Library: copies the design (its name, kind, the album's page size and
    /// its photo areas) into the central design library, asking first before replacing a library
    /// design with the same name and kind.
    fn save_context_design_to_library(&self) {
        let Some(id) = self.strip_context.take() else { return };
        let Some(design) = self.designs.borrow().iter().find(|d| d.id == id).cloned() else { return };
        let Some(album) = self.album.borrow().clone() else { return };
        let saved = (|| -> Result<bool, db::DbError> {
            let areas = self.open_db()?.list_design_areas(id)?;
            let library = library::LibraryDb::open(&crate::settings::library_path())?;
            if library.find_design(&design.name, &design.kind)?.is_some() && !self.confirm_replace_in_library(&design.name) {
                return Ok(false);
            }
            library.save_design(&design.name, &design.kind, album_layout::album_page_mm(&album), &areas)?;
            Ok(true)
        })();
        match saved {
            Ok(true) => {
                nwg::modal_info_message(&self.window, "Save to Library", &format!("\"{}\" is saved in the design library.", design.name));
            }
            Ok(false) => {}
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to save the design to the library: {err}"));
            }
        }
    }

    fn confirm_replace_in_library(&self, name: &str) -> bool {
        let params = nwg::MessageParams {
            title: "Save to Library",
            content: &format!("The design library already has a design called \"{name}\". Replace it?"),
            buttons: nwg::MessageButtons::YesNo,
            icons: nwg::MessageIcons::Question,
        };
        nwg::modal_message(&self.window, &params) == nwg::MessageChoice::Yes
    }

    /// The strip's Add from Library...: opens the dialog listing the library designs this album
    /// can use (a single-sided album has no spreads). One dialog at a time.
    fn add_design_from_library(&self) {
        self.strip_context.set(None);
        if self.library_dialog.borrow().is_some() {
            return;
        }
        let Some(album) = self.album.borrow().clone() else { return };
        let designs = match library::LibraryDb::open(&crate::settings::library_path()).and_then(|lib| lib.list_designs()) {
            Ok(designs) => album_designs::usable_library_designs(&designs, album.double_sided),
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to read the design library: {err}"));
                return;
            }
        };
        if designs.is_empty() {
            nwg::modal_info_message(
                &self.window,
                "Add from Library",
                "The design library has no designs this album can use yet. Right-click a design and choose Save to Library to add one.",
            );
            return;
        }
        *self.library_dialog.borrow_mut() = Some(library_design_modal::open(designs, library::load_papers(), self.library_notice.sender()));
    }

    /// The Add from Library dialog closed: copies the chosen design into the album, scaled from
    /// the page it was saved on to the album's (`album_designs::from_library`), and shows it.
    fn library_dialog_closed(&self) {
        let Some(handle) = self.library_dialog.borrow_mut().take() else { return };
        let Ok(Some(library_id)) = handle.join() else { return };
        let Some(album) = self.album.borrow().clone() else { return };
        let added = (|| -> Result<Option<i64>, db::DbError> {
            let library = library::LibraryDb::open(&crate::settings::library_path())?;
            let Some((design, areas)) = library.design(library_id)? else { return Ok(None) };
            let kind = DesignKind::from_key(&design.kind);
            let areas = album_designs::from_library(&areas, kind, design.page_mm, album_layout::album_page_mm(&album), 0);
            self.open_db()?.create_design_with_areas(album.id, kind.key(), &design.name, &areas).map(Some)
        })();
        match added {
            Ok(Some(id)) => {
                self.reload_designs();
                let index = self.designs.borrow().iter().position(|d| d.id == id).unwrap_or(0);
                self.show_design(index);
            }
            Ok(None) => {}
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to add the design from the library: {err}"));
            }
        }
    }

    /// The strip's Rename: edits the design's name in place.
    fn rename_context_design(&self) {
        if let Some(id) = self.strip_context.take() {
            self.start_rename(id);
        }
    }

    /// A double-click on a design's name (not its thumbnail) renames it.
    fn designs_double_clicked(&self, data: &nwg::EventData) {
        if self.mode.get() != AlbumMode::Design {
            return;
        }
        let (row, _) = data.on_list_view_item_index();
        let Some(id) = self.strip_items.borrow().get(row).copied().flatten() else { return };
        if self.strip_label_under_cursor() == Some(row) {
            self.start_rename(id);
        }
    }

    /// The strip row whose name (label) is under the mouse pointer, if any.
    fn strip_label_under_cursor(&self) -> Option<usize> {
        use winapi::um::commctrl::{LVHITTESTINFO, LVHT_ONITEMLABEL, LVM_HITTEST};
        let hwnd = self.designs_list.handle.hwnd()?;
        let mut info: LVHITTESTINFO = unsafe { std::mem::zeroed() };
        unsafe {
            winapi::um::winuser::GetCursorPos(&mut info.pt);
            winapi::um::winuser::ScreenToClient(hwnd, &mut info.pt);
            let row = winapi::um::winuser::SendMessageW(hwnd, LVM_HITTEST, 0, &mut info as *mut _ as isize);
            (row >= 0 && info.flags & LVHT_ONITEMLABEL != 0).then_some(row as usize)
        }
    }

    /// F2: renames the design shown (Design mode; not while a text area is being edited).
    fn rename_shown_design(&self) {
        if self.mode.get() != AlbumMode::Design || self.editing_text.get().is_some() {
            return;
        }
        if let Some(design) = self.here().and_then(|h| h.design) {
            self.start_rename(design.id);
        }
    }

    /// Starts editing design `id`'s name in the strip (Design mode only): selects it, gives the
    /// strip focus and opens the in-place edit box. Enter saves, Esc cancels.
    fn start_rename(&self, id: i64) {
        if self.mode.get() != AlbumMode::Design {
            return;
        }
        let Some(row) = self.strip_items.borrow().iter().position(|i| *i == Some(id)) else { return };
        let Some(hwnd) = self.designs_list.handle.hwnd() else { return };
        self.designs_list.select_item(row, true);
        unsafe {
            winapi::um::winuser::SetFocus(hwnd);
            winapi::um::winuser::SendMessageW(hwnd, winapi::um::commctrl::LVM_EDITLABELW, row, 0);
        }
    }

    /// Whether strip row `row` may have its name edited: a design (not New Design), in Design
    /// mode.
    fn strip_row_renamable(&self, row: usize) -> bool {
        self.mode.get() == AlbumMode::Design && self.strip_items.borrow().get(row).copied().flatten().is_some()
    }

    /// Saves the name typed for strip row `row` (`None`: the edit was cancelled). An empty name
    /// keeps the old one. Returns the name the row now shows.
    fn finish_rename(&self, row: usize, typed: Option<String>) -> Option<String> {
        let id = self.strip_items.borrow().get(row).copied().flatten()?;
        let name = album_designs::parse_design_name(&typed?)?;
        if let Err(err) = self.open_db().and_then(|db| db.rename_design(id, &name)) {
            nwg::simple_message("PhotoMatic", &format!("Failed to rename the design: {err}"));
            return None;
        }
        // Not `rebuild_strip`: the list is still inside its end-of-edit notification.
        self.reload_designs();
        self.refresh_toolbar();
        Some(name)
    }

    /// The strip's in-place name editing, handled where the list's notifications arrive (the
    /// Properties pane): `LVN_BEGINLABELEDITW` allows it only on a design in Design mode and makes
    /// the edit box keep Enter and Esc (the Album window runs `IsDialogMessageW`, which would
    /// otherwise turn them into OK/Cancel); `LVN_ENDLABELEDITW` saves the name.
    fn bind_strip_label_edit(&self) {
        use winapi::um::commctrl::{LVM_GETEDITCONTROL, LVN_BEGINLABELEDITW, LVN_ENDLABELEDITW, NMLVDISPINFOW};
        use winapi::um::winuser::{DLGC_WANTALLKEYS, WM_GETDLGCODE, WM_NOTIFY};
        const STRIP_EDIT_HANDLER_ID: usize = 0x5054_0016;
        const LABEL_EDIT_HANDLER_ID: usize = 0x5054_0017;
        let weak = self.self_weak.borrow().clone();
        let list = self.designs_list.handle.hwnd().map_or(0, |h| h as usize);
        let _ = nwg::bind_raw_event_handler(&self.properties_frame.handle, STRIP_EDIT_HANDLER_ID, move |_hwnd, msg, _w, l| {
            if msg != WM_NOTIFY || l == 0 {
                return None;
            }
            let info = unsafe { &*(l as *const NMLVDISPINFOW) };
            if info.hdr.hwndFrom as usize != list {
                return None;
            }
            let album = weak.upgrade()?;
            let row = info.item.iItem.max(0) as usize;
            match info.hdr.code {
                LVN_BEGINLABELEDITW => {
                    if !album.strip_row_renamable(row) {
                        return Some(1);
                    }
                    let edit = unsafe { winapi::um::winuser::SendMessageW(list as _, LVM_GETEDITCONTROL, 0, 0) };
                    if edit != 0 {
                        let _ = nwg::bind_raw_event_handler(&nwg::ControlHandle::Hwnd(edit as _), LABEL_EDIT_HANDLER_ID, |_h, msg, _w, _l| {
                            (msg == WM_GETDLGCODE).then_some(DLGC_WANTALLKEYS as isize)
                        });
                    }
                    Some(0)
                }
                LVN_ENDLABELEDITW => {
                    let typed = (!info.item.pszText.is_null()).then(|| unsafe { wide_to_string(info.item.pszText) });
                    if let Some(name) = album.finish_rename(row, typed) {
                        album.designs_list.update_item(row, nwg::InsertListViewItem { index: Some(row as i32), column_index: 0, text: Some(name), image: None });
                    }
                    // The row's text is set above (trimmed), so the list keeps its own.
                    Some(0)
                }
                _ => None,
            }
        });
    }

    /// The strip's Delete Design: after confirming (naming how many pages/spreads use it),
    /// deletes the design with its areas; those pages/spreads switch to the default design of
    /// their kind. A default design can't be deleted (its menu item is greyed out).
    fn delete_context_design(&self) {
        let Some(id) = self.strip_context.take() else { return };
        let Some(design) = self.designs.borrow().iter().find(|d| d.id == id).cloned() else { return };
        if design.is_default {
            return;
        }
        let kind = DesignKind::from_key(&design.kind);
        let uses = album_designs::usage_count(id, &self.selections.borrow());
        let params = nwg::MessageParams {
            title: "Delete Design",
            content: &delete_design_prompt(&design.name, uses, album_designs::default_name(kind)),
            buttons: nwg::MessageButtons::YesNo,
            icons: nwg::MessageIcons::Warning,
        };
        if nwg::modal_message(&self.window, &params) == nwg::MessageChoice::Yes {
            self.change_designs(|db, here| {
                db.delete_design(id)?;
                db.ensure_default_designs(&here.album)
            });
        }
    }

    // ---- Refreshing the controls ----

    fn refresh(&self) {
        if matches!(self.tool.get(), Tool::Drawing { .. }) {
            self.tool.set(Tool::AddArmed);
        }
        if matches!(self.text_tool.get(), Tool::Drawing { .. }) {
            self.text_tool.set(Tool::AddArmed);
        }
        self.reload_designs();
        self.drop_text_off_page();
        self.refresh_properties();
        self.rebuild_strip();
        self.refresh_add_area();
        self.invalidate_canvas();
    }

    fn refresh_properties(&self) {
        let Some(album) = self.album.borrow().clone() else { return };
        self.filling.set(true);
        self.name_input.set_text(&album.name);
        let paper = self.paper_choices.borrow().iter().position(|c| c.paper.key == album.paper_size);
        self.paper_combo.set_selection(paper);
        let landscape = Orientation::from_key(&album.orientation) == Orientation::Landscape;
        let radio = |on: bool| if on { nwg::RadioButtonState::Checked } else { nwg::RadioButtonState::Unchecked };
        self.portrait_radio.set_check_state(radio(!landscape));
        self.landscape_radio.set_check_state(radio(landscape));
        self.margin_input.set_text(&album_layout::format_margin(album.margin_mm));
        self.border_default_input.set_text(&album_designs::format_mm(album.default_border_width_mm));
        self.radius_default_input.set_text(&album_designs::format_mm(album.default_corner_radius_mm));
        self.pages_input.set_text(&album_layout::format_page_limit(album.page_limit));
        self.double_sided_check.set_check_state(if album.double_sided {
            nwg::CheckBoxState::Checked
        } else {
            nwg::CheckBoxState::Unchecked
        });
        let pages = if album.page_count == 1 { "1 page".to_string() } else { format!("{} pages", album.page_count) };
        let info = format!("Collection: {}\r\nThe album has {pages}.", self.collection_name.borrow());
        crate::ui_layout::set_multiline_text(&self.info_label, &info);
        self.show_settings_lock(album.settings_locked);
        self.filling.set(false);
    }

    /// The padlock's state on screen: the settings it guards (and their captions, including the
    /// photo-area defaults) greyed out
    /// while locked, the button's face and tooltip, and the View menu's check. Name and the
    /// Designs strip are never locked.
    fn show_settings_lock(&self, locked: bool) {
        let enabled = !locked;
        self.paper_caption.set_enabled(enabled);
        self.paper_combo.set_enabled(enabled);
        self.orientation_caption.set_enabled(enabled);
        self.portrait_radio.set_enabled(enabled);
        self.landscape_radio.set_enabled(enabled);
        self.margin_caption.set_enabled(enabled);
        self.margin_input.set_enabled(enabled);
        self.border_default_caption.set_enabled(enabled);
        self.border_default_input.set_enabled(enabled);
        self.radius_default_caption.set_enabled(enabled);
        self.radius_default_input.set_enabled(enabled);
        self.pages_caption.set_enabled(enabled);
        self.pages_input.set_enabled(enabled);
        self.double_sided_check.set_enabled(enabled);
        self.lock_button.set_text(lock_button_text(locked, self.icon_font.borrow().is_some()));
        self.tooltip.set_text(&self.lock_button.handle, lock_button_tooltip(locked));
        self.view_lock_settings.set_checked(locked);
    }

    /// Whether the album's settings are locked — `App` keeps its docked Album menu's check in step.
    pub fn settings_locked(&self) -> bool {
        self.album.borrow().as_ref().is_some_and(|a| a.settings_locked)
    }

    /// The padlock button and Lock Settings: locks at once; unlocking first warns that changing
    /// the settings can change the designs, and only goes ahead on Yes (No is the default).
    pub fn toggle_settings_lock(&self) {
        let Some(album) = self.album.borrow().clone() else { return };
        if !album.settings_locked {
            self.apply(|a| album_layout::with_settings_locked(a, true));
            return;
        }
        if self.confirm_unlock() {
            self.apply(|a| album_layout::with_settings_locked(a, false));
        } else {
            self.refresh_properties();
        }
    }

    /// The unlock warning: a standard Yes/No message box with a warning icon and No as the
    /// default button (`nwg::modal_message` can't choose the default button).
    fn confirm_unlock(&self) -> bool {
        self.confirm_warning(UNLOCK_WARNING)
    }

    /// A standard Yes/No warning box over the album asking `question`, with No as the default
    /// button; true on Yes.
    fn confirm_warning(&self, question: &str) -> bool {
        use winapi::um::winuser::{MessageBoxW, IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO};
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (text, title) = (wide(question), wide("PhotoMatic"));
        let owner = self.window.handle.hwnd().unwrap_or(std::ptr::null_mut());
        unsafe { MessageBoxW(owner, text.as_ptr(), title.as_ptr(), MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES }
    }

    fn refresh_toolbar(&self) {
        let Some(album) = self.album.borrow().clone() else { return };
        let design_mode = self.mode.get() == AlbumMode::Design;
        let check = |on: bool| if on { nwg::CheckBoxState::Checked } else { nwg::CheckBoxState::Unchecked };
        self.mode_button.set_check_state(check(design_mode));
        self.view_mode.set_checked(design_mode);
        let can_edit = self.can_edit_design();
        self.add_area_button.set_text(if design_mode { ui_labels::ALBUM_ADD_PHOTO_AREA } else { ui_labels::ALBUM_ADD_TEXT_AREA });
        self.add_area_button.set_enabled(self.can_add());
        self.view_add_area.set_enabled(can_edit);
        self.view_add_text.set_enabled(!design_mode);
        let can_insert = self.can_insert_page();
        for (button, enabled) in [(&self.pages_button, !design_mode), (&self.insert_page_button, can_insert)] {
            button.set_enabled(enabled);
        }
        self.view_pages.set_enabled(!design_mode);
        self.view_insert_page.set_enabled(can_insert);
        if design_mode {
            let designs = self.designs.borrow().clone();
            let index = self.design_index.get();
            let back = index > 0;
            let forward = album_designs::design_forward(index, designs.len());
            self.previous_button.set_enabled(back);
            self.view_previous.set_enabled(back);
            self.next_button.set_text(if forward == DesignForward::AddDesign { ui_labels::ALBUM_ADD_DESIGN } else { ui_labels::ALBUM_NEXT });
            self.next_button.set_enabled(true);
            self.view_next.set_enabled(true);
            let position = album_designs::design_position_label(index, &designs);
            self.page_label.set_text(&position);
            let status = format!("{} \u{2014} Design mode \u{2014} {position} \u{2014} {}", album.name, self.design_status());
            self.status_bar.set_text(0, &status);
            *self.status_line.borrow_mut() = status;
            self.emit(AlbumEvent::StatusChanged);
            return;
        }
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
        let paper = album_layout::album_paper(&album);
        let design = self.design_status();
        let status = format!("{} \u{2014} {position} \u{2014} {} {} \u{2014} {design}", album.name, paper.name, album.orientation);
        self.status_bar.set_text(0, &status);
        *self.status_line.borrow_mut() = status;
        self.emit(AlbumEvent::StatusChanged);
    }

    /// The status line's design part: the drawing hint while adding areas, else the design the
    /// page/spread uses, its areas and how many pages/spreads share it.
    fn design_status(&self) -> String {
        if album_designs::is_armed(self.tool.get()) {
            return "Click two corners to add a photo area (Esc to stop)".to_string();
        }
        let Some(here) = self.here() else { return String::new() };
        if self.mode.get() == AlbumMode::Album && album_designs::is_armed(self.text_tool.get()) {
            return "Click two corners to add a text area (Esc to stop)".to_string();
        }
        if self.mode.get() == AlbumMode::Album && self.selected_text.get().is_some() {
            return "Text area: click to type; Ctrl+drag moves it, Shift+drag turns it, right-click formats it".to_string();
        }
        if self.mode.get() == AlbumMode::Album {
            if let Some((area, _)) = self.pending_pick.get() {
                return format!("Choose a photo for {} in the Image Viewer, then press Select", self.area_letter(area));
            }
            let label = here.design.as_ref().map(|d| design_label(&self.designs.borrow(), d.id));
            let areas = self.areas.borrow();
            let filled = album_designs::filled_count(&areas, &self.photos.borrow(), here.first_page);
            let text = album_designs::fill_status_text(label.as_deref(), areas.len(), filled);
            return if filled > 0 {
                format!("{text} \u{2014} Alt+click chooses a photo, Ctrl+drag moves it, Ctrl+wheel zooms it")
            } else if areas.is_empty() {
                text
            } else {
                format!("{text} \u{2014} Alt+click an area to choose its photo")
            };
        }
        match here.design {
            None => "Click \u{201C}+ New Design\u{201D} to add a design".to_string(),
            Some(design) => design_status_text(
                &design_label(&self.designs.borrow(), design.id),
                self.areas.borrow().len(),
                album_designs::usage_count(design.id, &self.selections.borrow()),
            ),
        }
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
        // The padlock is a glyph when the icon font is there (as `setup_dock_button` finds),
        // else a word.
        let has_icon_font = crate::image_viewer::icon_font_family(&nwg::Font::families()).is_some();
        let lock_button_width = if has_icon_font { LOCK_BUTTON_SIZE.0 } else { LOCK_BUTTON_TEXT_WIDTH };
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
            .child_margin(after(TOOLBAR_GROUP_GAP))
            .child(&self.pages_button)
            .child_size(button(PAGES_BUTTON_WIDTH))
            .child_margin(after(TOOLBAR_GAP))
            .child(&self.insert_page_button)
            .child_size(button(INSERT_PAGE_WIDTH))
            .child_margin(after(TOOLBAR_GROUP_GAP))
            .child(&self.mode_button)
            .child_size(button(MODE_BUTTON_WIDTH))
            .child_margin(after(TOOLBAR_GAP))
            .child(&self.add_area_button)
            .child_size(button(ADD_AREA_WIDTH))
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
            .align_items(AlignItems::Center)
            .padding(uniform(0.0))
            .child(&self.album_header)
            .child_size(Size { width: D::Auto, height: D::Points(LOCK_BUTTON_SIZE.1) })
            .child_flex_grow(1.0)
            .child(&self.lock_button)
            .child_size(Size { width: D::Points(lock_button_width), height: D::Points(LOCK_BUTTON_SIZE.1) })
            .child_flex_shrink(0.0)
            .build_partial(&self.header_row_layout)
            .expect("Failed to build the Album's header row layout");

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
            .child_layout(&self.header_row_layout)
            .child_size(full_row(LOCK_BUTTON_SIZE.1))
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
            .child(&self.border_default_caption)
            .child_size(full_row(CAPTION_HEIGHT))
            .child(&self.border_default_input)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.radius_default_caption)
            .child_size(full_row(CAPTION_HEIGHT))
            .child(&self.radius_default_input)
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
            .child_margin(below(ROW_GAP))
            .child(&self.designs_caption)
            .child_size(full_row(CAPTION_HEIGHT))
            .child(&self.designs_list)
            .child_size(Size { width: D::Percent(1.0), height: D::Auto })
            .child_min_size(Size { width: D::Auto, height: D::Points(DESIGNS_MIN_HEIGHT) })
            .child_flex_grow(1.0)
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
        if let Some(font) = self.icon_font.borrow().as_ref() {
            self.lock_button.set_font(Some(font));
        }
        self.tooltip.register(&self.lock_button, lock_button_tooltip(false));
        self.set_docked(false);
    }

    // ---- Hooks ----

    /// Paints the canvas by hand on `WM_PAINT` (double-buffered, so resizing doesn't flicker),
    /// skips the background erase it would otherwise flash, and repaints on every resize.
    fn bind_canvas_painting(&self) {
        use winapi::um::winuser::{
            HTCLIENT, MK_CONTROL, MK_SHIFT, WM_CAPTURECHANGED, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
            WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONUP, WM_SETCURSOR, WM_SIZE,
        };
        const CANVAS_HANDLER_ID: usize = 0x5054_0011;
        let weak = self.self_weak.borrow().clone();
        let _ = nwg::bind_raw_event_handler(&self.canvas_frame.handle, CANVAS_HANDLER_ID, move |hwnd, msg, w, l| match msg {
            WM_PAINT => {
                if let Some(album) = weak.upgrade() {
                    album.paint_canvas(hwnd);
                    Some(0)
                } else {
                    None
                }
            }
            // The in-place edit box: the text area's colour on the page's white, or on its
            // background as it shows over the page.
            winapi::um::winuser::WM_CTLCOLOREDIT => {
                let album = weak.upgrade()?;
                if !album.text_edits.get().contains(&(l as usize)) {
                    return None;
                }
                let area = album.editing_text.get().and_then(|id| album.text_area(id));
                let rgb = area.as_ref().map_or(0, |a| a.color);
                unsafe {
                    use winapi::um::winuser::{GetSysColor, GetSysColorBrush, COLOR_WINDOW};
                    winapi::um::wingdi::SetTextColor(w as HDC, album_designs::rgb_to_colorref(rgb));
                    let page = GetSysColor(COLOR_WINDOW);
                    match area.filter(album_text::has_background) {
                        Some(area) => {
                            let shown = album_text::blend_over(area.background_color, area.background_alpha, album_designs::colorref_to_rgb(page));
                            winapi::um::wingdi::SetBkColor(w as HDC, album_designs::rgb_to_colorref(shown));
                            Some(album.edit_background_brush(shown) as isize)
                        }
                        None => {
                            winapi::um::wingdi::SetBkColor(w as HDC, page);
                            Some(GetSysColorBrush(COLOR_WINDOW) as isize)
                        }
                    }
                }
            }
            WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP | WM_RBUTTONUP | WM_CAPTURECHANGED | WM_SETCURSOR | WM_KEYDOWN => {
                let album = weak.upgrade()?;
                let (x, y) = ((l & 0xFFFF) as u16 as i16 as i32, ((l >> 16) & 0xFFFF) as u16 as i16 as i32);
                match msg {
                    WM_LBUTTONDOWN => {
                        let alt = keyboard::key_down(winapi::um::winuser::VK_MENU);
                        album.canvas_mouse_down(hwnd, x, y, w & MK_CONTROL != 0, w & MK_SHIFT != 0, alt)
                    }
                    WM_MOUSEMOVE => album.canvas_mouse_move(x, y),
                    WM_LBUTTONUP => album.canvas_mouse_up(),
                    WM_RBUTTONUP => album.canvas_context_menu(x, y),
                    WM_CAPTURECHANGED => album.canvas_capture_lost(),
                    WM_SETCURSOR => {
                        return ((l & 0xFFFF) as isize == HTCLIENT && album.canvas_cursor(hwnd)).then_some(1);
                    }
                    _ => {
                        // The canvas has focus after a click: the album's keys still apply.
                        let ctrl = keyboard::key_down(winapi::um::winuser::VK_CONTROL);
                        if album.text_key(w as u32, ctrl) {
                            return Some(0);
                        }
                        match album_shortcuts::resolve(w as u32, ctrl) {
                            Some(AlbumAction::Close) => album.close(),
                            Some(AlbumAction::PreviousPages) => album.previous_pages(),
                            Some(AlbumAction::NextPages) => album.next_pages(),
                            Some(AlbumAction::Cancel) => album.cancel(),
                            Some(AlbumAction::DeleteArea) => album.delete_popup_area(),
                            Some(AlbumAction::RenameDesign) => album.rename_shown_design(),
                            None if ctrl || w as u32 == nwg::keys::F1 => album.emit(AlbumEvent::UnhandledKey(w as u32)),
                            None => return None,
                        }
                    }
                }
                Some(0)
            }
            // Releasing Alt after an Alt+click picked a photo: swallowed, so the menu bar doesn't
            // take the keyboard as it would after a lone press of Alt.
            winapi::um::winuser::WM_SYSKEYUP if w as i32 == winapi::um::winuser::VK_MENU => {
                let album = weak.upgrade()?;
                album.alt_clicked.replace(false).then_some(0)
            }
            // Ctrl+wheel zooms the photo under the pointer (Album mode); anything else scrolls on.
            WM_MOUSEWHEEL => {
                let album = weak.upgrade()?;
                let delta = ((w >> 16) & 0xFFFF) as u16 as i16 as i32;
                let (x, y) = ((l & 0xFFFF) as u16 as i16 as i32, ((l >> 16) & 0xFFFF) as u16 as i16 as i32);
                (w & MK_CONTROL != 0 && album.wheel_zoom(hwnd, (x, y), delta)).then_some(0)
            }
            WM_ERASEBKGND => Some(1),
            WM_SIZE => {
                unsafe {
                    winapi::um::winuser::InvalidateRect(hwnd, std::ptr::null(), 0);
                }
                // The page's scale changed: the open edit box follows its text area.
                if let Some(album) = weak.upgrade() {
                    album.refresh_text_edit();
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
        let text_box = [&self.name_input, &self.margin_input, &self.border_default_input, &self.radius_default_input, &self.pages_input].into_iter().find(|i| i.handle == handle);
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
            Some(AlbumAction::Cancel) => self.cancel(),
            // In a text box Delete edits the text; elsewhere it deletes the open popup's area.
            Some(AlbumAction::DeleteArea) if text_box.is_none() => self.delete_popup_area(),
            Some(AlbumAction::DeleteArea) => {}
            // F2 renames the design shown (Design mode), as in Explorer.
            Some(AlbumAction::RenameDesign) if text_box.is_none() => self.rename_shown_design(),
            Some(AlbumAction::RenameDesign) => {}
            None if ctrl || key == nwg::keys::F1 => self.emit(AlbumEvent::UnhandledKey(key)),
            None => {}
        }
    }

    /// Esc reaches the window as the dialog manager's `IDCANCEL` (`keyboard::run_message_loop`
    /// runs `IsDialogMessageW` on the album) wherever focus is: it cancels (`cancel`).
    fn bind_cancel_command(&self) {
        use winapi::um::winuser::{IDCANCEL, WM_COMMAND};
        const CANCEL_HANDLER_ID: usize = 0x5054_0014;
        let weak = self.self_weak.borrow().clone();
        let _ = nwg::bind_raw_event_handler(&self.window.handle, CANCEL_HANDLER_ID, move |_hwnd, msg, w, l| {
            if msg == WM_COMMAND && l == 0 && (w & 0xFFFF) as i32 == IDCANCEL {
                weak.upgrade()?.cancel();
                return Some(0);
            }
            None
        });
    }

    /// The popup: Esc (`IDCANCEL`) closes it, Enter (`IDOK`) and leaving the Layer box commit
    /// the layer, and it closes (committing first) as soon as another window is activated —
    /// a flyout, gone when you click elsewhere.
    fn bind_popup_handler(&self) {
        use winapi::shared::minwindef::{HIWORD, LOWORD};
        use winapi::um::winuser::{EN_KILLFOCUS, IDCANCEL, IDOK, WA_INACTIVE, WM_ACTIVATE, WM_COMMAND};
        const POPUP_HANDLER_ID: usize = 0x5054_0015;
        const WM_HIDE_POPUP: u32 = winapi::um::winuser::WM_APP + 0x15;
        let weak = self.self_weak.borrow().clone();
        let _ = nwg::bind_raw_event_handler(&self.area_popup.handle, POPUP_HANDLER_ID, move |_hwnd, msg, w, l| {
            let album = weak.upgrade()?;
            match msg {
                WM_COMMAND if l == 0 && LOWORD(w as u32) as i32 == IDCANCEL => album.hide_popup(),
                WM_COMMAND if l == 0 && LOWORD(w as u32) as i32 == IDOK => album.commit_popup_boxes(),
                WM_COMMAND if HIWORD(w as u32) == EN_KILLFOCUS && album.popup_layer_input.handle.hwnd() == Some(l as HWND) => {
                    album.commit_layer();
                    return None;
                }
                WM_COMMAND if HIWORD(w as u32) == EN_KILLFOCUS && album.popup_width_input.handle.hwnd() == Some(l as HWND) => {
                    album.commit_size(true);
                    return None;
                }
                WM_COMMAND if HIWORD(w as u32) == EN_KILLFOCUS && album.popup_height_input.handle.hwnd() == Some(l as HWND) => {
                    album.commit_size(false);
                    return None;
                }
                WM_COMMAND if HIWORD(w as u32) == EN_KILLFOCUS && album.popup_radius_input.handle.hwnd() == Some(l as HWND) => {
                    album.commit_corner_radius();
                    return None;
                }
                WM_COMMAND if HIWORD(w as u32) == EN_KILLFOCUS && album.popup_border_input.handle.hwnd() == Some(l as HWND) => {
                    album.commit_border_width();
                    return None;
                }
                winapi::um::winuser::WM_CTLCOLORSTATIC if album.popup_color_swatch.handle.hwnd() == Some(l as HWND) => {
                    return album.swatch_brush().map(|brush| brush as isize);
                }
                // Losing activation (a click elsewhere) closes the popup, but not from inside
                // WM_ACTIVATE: hiding the window that is still active mid-switch cancels the
                // switch and leaves no window of the app active, sending it behind the others.
                // The hide is posted, and skipped if the popup is active again by then (the
                // click reopened it on another area).
                // The colour dialog taking activation keeps the popup open behind it.
                WM_ACTIVATE if LOWORD(w as u32) == WA_INACTIVE && album.choosing_color.get() => return None,
                WM_ACTIVATE if LOWORD(w as u32) == WA_INACTIVE => {
                    album.commit_popup_boxes();
                    if let Some(popup) = album.area_popup.handle.hwnd() {
                        unsafe {
                            winapi::um::winuser::PostMessageW(popup, WM_HIDE_POPUP, 0, 0);
                        }
                    }
                    return None;
                }
                WM_HIDE_POPUP => {
                    let active = unsafe { winapi::um::winuser::GetActiveWindow() };
                    if album.area_popup.handle.hwnd() != Some(active) {
                        album.hide_popup();
                    }
                }
                _ => return None,
            }
            Some(0)
        });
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
        let Some(here) = self.here() else { return };
        let album = here.album.clone();
        let design_mode = self.mode.get() == AlbumMode::Design;
        if design_mode && here.design.is_none() {
            // Design mode without any design: nothing to show but the way to make one.
            draw_hint(dc, w, h / 2, "Click \u{201C}+ New Design\u{201D} to add the album's first design");
            return;
        }

        let page_mm = here.page_mm;
        let layout = album_layout::canvas_layout((w, h), page_mm, here.spread, here.double_sided);

        for layer in album_designs::CANVAS_PAINT_ORDER {
            match layer {
                CanvasLayer::Pages => {
                    for (_, page) in &layout.pages {
                        fill(dc, *page, sys_brush(COLOR_WINDOW));
                        frame(dc, *page, sys_brush(COLOR_BTNSHADOW));
                    }
                }
                CanvasLayer::Areas => self.draw_areas(dc, &layout, (!design_mode).then_some(here.first_page)),
                CanvasLayer::Text if !design_mode => self.draw_text_areas(dc, &layout, here.first_page),
                CanvasLayer::Text => {}
                CanvasLayer::SafeMargin => {
                    for (_, page) in &layout.pages {
                        let safe = album_layout::margin_rect(*page, album.margin_mm, layout.scale);
                        with_pen(dc, MARGIN_COLOR, || {
                            line(dc, (page.left, safe.top), (page.right, safe.top));
                            line(dc, (page.left, safe.bottom), (page.right, safe.bottom));
                            line(dc, (safe.left, page.top), (safe.left, page.bottom));
                            line(dc, (safe.right, page.top), (safe.right, page.bottom));
                        });
                    }
                }
            }
        }
        if !design_mode {
            draw_page_numbers(dc, &layout, here.double_sided);
            if here.design.is_none() {
                draw_hint(dc, w, (layout.spread.top / 2).max(8), "Choose a design for these pages in the Designs strip");
            }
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
        let slots = if here.double_sided { 2.0 } else { 1.0 };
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

impl AlbumView {
    /// The design's photo areas as green outlines (furthest back first), each lettered inside
    /// its top-left corner; the area being moved/rotated shows its live geometry, and it and
    /// the popup's area are drawn thicker. While drawing, the rubber band; while rotating, the
    /// centre and a dotted guide line to the cursor.
    fn draw_areas(&self, dc: HDC, layout: &CanvasLayout, fill_page: Option<i64>) {
        use winapi::um::wingdi::{PS_DOT, PS_SOLID, RGB};
        let origin = album_designs::design_origin_px(layout);
        let to_px = |p: album_designs::Point| {
            let (x, y) = album_designs::mm_to_px(origin, layout.scale, p);
            (x.round() as i32, y.round() as i32)
        };
        let tool = self.tool.get();
        let live = album_designs::live_geom(tool);
        let font = unsafe { winapi::um::wingdi::GetStockObject(winapi::um::wingdi::DEFAULT_GUI_FONT as i32) };
        let areas = self.areas.borrow();
        // Every area's geometry as drawn (a moving or turning one where it is now), for
        // squaring the corners where areas touch.
        let geoms: Vec<(i64, Geom)> = areas
            .iter()
            .map(|a| match live {
                Some((id, current)) if id == a.id => (a.id, current),
                _ => (a.id, album_designs::geom(a)),
            })
            .collect();
        // Each area as drawn: its geometry, whether it is the one being edited, and its radii.
        let drawn: Vec<(&DesignAreaRecord, Geom, bool, album_designs::Radii)> = album_designs::paint_order(&areas)
            .into_iter()
            .map(|area| {
                let (g, editing) = match live {
                    Some((id, current)) if id == area.id => (current, true),
                    _ => (album_designs::geom(area), false),
                };
                (area, g, editing, design_radii(&geoms, area, &g))
            })
            .collect();
        // Each area's photo and then its border, furthest back first, so an area on a higher
        // layer covers a lower one's border; then the green outlines and letters on top.
        for (area, g, _, radii) in &drawn {
            if let Some(page) = fill_page {
                if let Some(photo) = album_designs::photo_for(&self.photos.borrow(), page, area.id).cloned() {
                    self.draw_photo(dc, &photo, g, *radii, origin, layout.scale);
                }
            }
            fill_border(dc, g, area, *radii, &to_px);
        }
        for (area, g, editing, radii) in drawn {
            unsafe {
                winapi::um::wingdi::SelectObject(dc, font);
                winapi::um::wingdi::SetBkMode(dc, winapi::um::wingdi::TRANSPARENT as i32);
                winapi::um::wingdi::SetTextColor(dc, RGB(AREA_COLOR.0, AREA_COLOR.1, AREA_COLOR.2));
            }
            let picking = self.pending_pick.get().map(|(id, _)| id) == Some(area.id);
            let width = if editing || picking || self.popup_area.get() == Some(area.id) { 2 } else { 1 };
            let outline: Vec<(i32, i32)> = album_designs::rounded_outline(&g, radii).into_iter().map(to_px).collect();
            with_pen_style(dc, AREA_COLOR, width, PS_SOLID as i32, || polygon(dc, &outline));
            let (cx, cy) = to_px(g.center);
            let (x0, y0) = to_px(g.corners()[0]);
            let dist = (((cx - x0).pow(2) + (cy - y0).pow(2)) as f64).sqrt().max(1.0);
            // The letter sits inside the top-left corner, further in when the corner is rounded
            // or there is a border (only its inside half lies within the area).
            let radius_px = radii[0].min(album_designs::max_corner_radius(g.size)) * layout.scale;
            let border_px = area.border_width_mm.min(album_designs::max_corner_radius(g.size)) / 2.0 * layout.scale;
            let t = ((14.0 + radius_px * 0.45 + border_px * std::f64::consts::SQRT_2) / dist).min(0.5);
            let label = album_designs::order_letter(area.letter_order);
            let at = (x0 as f64 + (cx - x0) as f64 * t, y0 as f64 + (cy - y0) as f64 * t);
            text(dc, at.0.round() as i32 - 3, at.1.round() as i32 - 7, &label);
        }
        match tool {
            Tool::Drawing { anchor, corner } => {
                let (a, b) = (to_px(anchor), to_px(corner));
                with_pen_style(dc, AREA_COLOR, 1, PS_DOT as i32, || polygon(dc, &[a, (b.0, a.1), b, (a.0, b.1)]));
            }
            Tool::Rotating { current, cursor, .. } => {
                let (c, p) = (to_px(current.center), to_px(cursor));
                with_pen_style(dc, AREA_COLOR, 1, PS_DOT as i32, || line(dc, c, p));
                with_pen_style(dc, AREA_COLOR, 2, PS_SOLID as i32, || polygon(dc, &[(c.0 - 2, c.1 - 2), (c.0 + 2, c.1 - 2), (c.0 + 2, c.1 + 2), (c.0 - 2, c.1 + 2)]));
            }
            Tool::Resizing { id, current, .. } => {
                // The areas whose width or height the resized one now matches, dashed.
                let shapes: Vec<album_designs::Shape> = album_designs::area_shapes(&areas);
                for other in album_designs::size_matches(&current, &shapes, id) {
                    if let Some(g) = geoms.iter().find(|(gid, _)| *gid == other).map(|(_, g)| *g) {
                        let outline: Vec<(i32, i32)> = g.corners().into_iter().map(to_px).collect();
                        with_pen_style(dc, SNAP_GUIDE_COLOR, 1, PS_DOT as i32, || polygon(dc, &outline));
                    }
                }
            }
            _ => {}
        }
        // Snap guides (Design mode): full-length blue lines, like the red safe-margin lines,
        // where the area being drawn, moved or resized lines up with another photo area —
        // horizontal ones across every shown page, so on a spread they cross both.
        if self.mode.get() == AlbumMode::Design {
            if let Some(here) = self.here() {
                let ctx = Context::for_areas(here.kind, here.page_mm, here.album.margin_mm, self.snap_mm.get(), &areas);
                let guides = ctx.guides(tool);
                let left = layout.pages.iter().map(|(_, r)| r.left).min().unwrap_or(layout.spread.left);
                let right = layout.pages.iter().map(|(_, r)| r.right).max().unwrap_or(layout.spread.right);
                let top = layout.pages.iter().map(|(_, r)| r.top).min().unwrap_or(layout.spread.top);
                let bottom = layout.pages.iter().map(|(_, r)| r.bottom).max().unwrap_or(layout.spread.bottom);
                with_pen(dc, SNAP_GUIDE_COLOR, || {
                    for &x in &guides.xs {
                        let (px, _) = to_px((x, 0.0));
                        line(dc, (px, top), (px, bottom));
                    }
                    for &y in &guides.ys {
                        let (_, py) = to_px((0.0, y));
                        line(dc, (left, py), (right, py));
                    }
                });
            }
        }
        // The selected area's resize handles (Design mode), where it is drawn now.
        if self.mode.get() == AlbumMode::Design {
            if let Some((_, g)) = self.selected_area.get().and_then(|id| geoms.iter().find(|(gid, _)| *gid == id)) {
                for (_, p) in album_designs::handle_points(g) {
                    draw_handle(dc, to_px(p));
                }
            }
        }
    }
}

impl AlbumView {
    // ---- Design mode / Album mode ----

    /// The toolbar's Design Mode toggle was clicked.
    fn mode_clicked(&self) {
        let design = self.mode_button.check_state() == nwg::CheckBoxState::Checked;
        self.set_mode(if design { AlbumMode::Design } else { AlbumMode::Album });
    }

    /// View > Design Mode and the merged Album menu's Design Mode: flips the mode.
    pub fn toggle_mode(&self) {
        self.set_mode(match self.mode.get() {
            AlbumMode::Design => AlbumMode::Album,
            AlbumMode::Album => AlbumMode::Design,
        });
    }

    /// Whether the album is in Design mode — `App` mirrors it in the merged Album menu.
    pub fn design_mode(&self) -> bool {
        self.mode.get() == AlbumMode::Design
    }

    /// Switches mode: any drawing, popup and pending photo pick end. Design mode opens on the
    /// design the shown page/spread uses (or the first one).
    fn set_mode(&self, mode: AlbumMode) {
        if self.album.borrow().is_none() {
            return;
        }
        if mode == self.mode.get() {
            self.refresh_toolbar();
            return;
        }
        if album_designs::is_dragging(self.tool.get()) || album_designs::is_dragging(self.text_tool.get()) {
            self.release_capture();
        }
        self.end_text_edit();
        self.selected_text.set(None);
        self.text_tool.set(Tool::Idle);
        self.tool.set(Tool::Idle);
        self.hide_popup();
        self.drop_pick(true);
        if mode == AlbumMode::Design {
            let current = self.here().and_then(|h| h.design).map(|d| d.id);
            let index = current.and_then(|id| self.designs.borrow().iter().position(|d| d.id == id)).unwrap_or(0);
            self.design_index.set(index);
        }
        self.mode.set(mode);
        self.refresh();
    }

    /// Whether photo areas can be drawn and edited: only in Design mode, on a design.
    fn can_edit_design(&self) -> bool {
        self.mode.get() == AlbumMode::Design && self.here().is_some_and(|h| h.design.is_some())
    }

    /// Design mode: shows design `index` (by position in the album's designs).
    fn show_design(&self, index: usize) {
        if matches!(self.tool.get(), Tool::Drawing { .. }) {
            self.tool.set(Tool::AddArmed);
        }
        self.hide_popup();
        self.selected_area.set(None);
        self.design_index.set(index);
        self.refresh();
    }

    /// Design mode's "+ New Design" / the strip's New Design: a single-sided album only has
    /// page designs, so one is added straight away; otherwise the kind menu asks which kind.
    fn offer_new_design(&self, from_strip: bool) {
        let Some(album) = self.album.borrow().clone() else { return };
        let kinds = album_designs::design_kinds_offered(album.double_sided);
        if kinds.len() == 1 {
            self.add_design(kinds[0]);
            return;
        }
        let (x, y) = match self.next_button.handle.hwnd() {
            Some(hwnd) if !from_strip => {
                let r = crate::docking::window_rect(hwnd);
                (r.left, r.bottom)
            }
            _ => nwg::GlobalCursor::position(),
        };
        self.kind_menu.popup(x, y);
    }

    fn add_page_design(&self) {
        self.add_design(DesignKind::Page);
    }

    fn add_spread_design(&self) {
        self.add_design(DesignKind::Spread);
    }

    /// Adds an empty `kind` design to the album and shows it.
    fn add_design(&self, kind: DesignKind) {
        let Some(album) = self.album.borrow().clone() else { return };
        match self.open_db().and_then(|db| db.create_design(album.id, kind.key())) {
            Ok(id) => {
                self.reload_designs();
                let index = self.designs.borrow().iter().position(|d| d.id == id).unwrap_or(0);
                self.show_design(index);
            }
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to add the design: {err}"));
            }
        }
    }

    // ---- Album mode: picking and placing photos ----

    /// The topmost photo area under canvas pixel `(x, y)` on the shown page/spread.
    fn area_at(&self, x: i32, y: i32) -> Option<(i64, Here)> {
        let (layout, here) = self.canvas_geometry()?;
        here.design.as_ref()?;
        let p = album_designs::px_to_mm(album_designs::design_origin_px(&layout), layout.scale, (x as f64, y as f64));
        let id = album_designs::fill_press(&self.areas.borrow(), p)?;
        Some((id, here))
    }

    /// Area `id`'s letter, e.g. "photo area B".
    fn area_letter(&self, id: i64) -> String {
        let letter = self.areas.borrow().iter().find(|a| a.id == id).map(|a| album_designs::order_letter(a.letter_order)).unwrap_or_default();
        format!("photo area {letter}")
    }

    /// The pending pick for the viewer's status line, e.g. "photo area B on pages 2–3".
    pub fn pick_label(&self) -> String {
        let Some((area, first_page)) = self.pending_pick.get() else { return String::new() };
        let Some(album) = self.album.borrow().clone() else { return String::new() };
        let index = album_layout::spread_index_for_page(first_page, album.page_count, album.double_sided);
        let spread = album_layout::spread_at(index, album.page_count, album.double_sided);
        pick_label_text(&self.area_letter(area), spread)
    }

    /// The collection the album was made from, whose photos fill it.
    pub fn collection_id(&self) -> Option<i64> {
        self.album.borrow().as_ref().map(|a| a.collection_id)
    }

    /// Ends the pending pick without placing a photo (`App` calls this when the viewer goes).
    pub fn cancel_pick(&self) {
        self.drop_pick(false);
    }

    /// Clears the pending pick; `notify` tells `App` so the viewer's Select goes off.
    fn drop_pick(&self, notify: bool) {
        if self.pending_pick.take().is_some() {
            self.invalidate_canvas();
            self.refresh_toolbar();
            if notify {
                self.emit(AlbumEvent::PickCancelled);
            }
        }
    }

    /// The viewer's Select: places photo `image_key` in the pending area on its page/spread.
    pub fn place_photo(&self, image_key: &str) {
        let Some((area, first_page)) = self.pending_pick.take() else { return };
        let Some(album) = self.album.borrow().clone() else { return };
        if let Err(err) = self.open_db().and_then(|db| db.place_photo(album.id, first_page, area, image_key)) {
            nwg::simple_message("PhotoMatic", &format!("Failed to place the photo: {err}"));
        }
        self.refresh();
    }

    /// Album mode: right-clicking a filled photo area offers Remove Photo, a text area its
    /// formatting menu, and anywhere else on the canvas just Export; all three end with Export.
    fn canvas_context_menu(&self, x: i32, y: i32) {
        if self.mode.get() != AlbumMode::Album {
            return;
        }
        if let Some(id) = self.text_at(x, y) {
            if self.editing_text.get() != Some(id) {
                self.end_text_edit();
            }
            self.show_text_menu(id);
            return;
        }
        let (sx, sy) = nwg::GlobalCursor::position();
        let can_remove = self.removable_pages().is_some();
        self.area_menu_remove_page.set_enabled(can_remove);
        self.canvas_menu_remove_page.set_enabled(can_remove);
        let can_insert = self.can_insert_page();
        self.area_menu_insert_page.set_enabled(can_insert);
        self.canvas_menu_insert_page.set_enabled(can_insert);
        match self.area_at(x, y) {
            Some((id, here)) if album_designs::photo_for(&self.photos.borrow(), here.first_page, id).is_some() => {
                self.area_context.set(Some(id));
                self.area_menu.popup(sx, sy);
            }
            _ => self.canvas_menu.popup(sx, sy),
        }
    }

    /// The canvas menu's Remove Photo: empties the area on this page/spread again.
    fn remove_context_photo(&self) {
        let Some(area) = self.area_context.take() else { return };
        let Some(here) = self.here() else { return };
        if let Err(err) = self.open_db().and_then(|db| db.remove_photo(here.album.id, here.first_page, area)) {
            nwg::simple_message("PhotoMatic", &format!("Failed to remove the photo: {err}"));
        }
        self.refresh();
    }

    // ---- Remove Page ----

    /// The pages Remove Page would take out of the album shown (Album mode only).
    fn removable_pages(&self) -> Option<(i64, i64)> {
        if self.mode.get() != AlbumMode::Album {
            return None;
        }
        self.album.borrow().as_ref().and_then(album_layout::removable_pages)
    }

    /// The canvas menus' Remove Page...: after a Yes (No is the default), takes the shown page
    /// out of the album — the whole spread when double-sided — with its photos and text, moves
    /// the later pages up, and lowers a fixed page count with it (`album_layout::removable_pages`,
    /// `with_pages_removed`).
    fn remove_shown_pages(&self) {
        self.end_text_edit();
        let Some(removed) = self.removable_pages() else { return };
        let Some(album) = self.album.borrow().clone() else { return };
        if !self.confirm_warning(&album_layout::remove_pages_question(removed)) {
            return;
        }
        self.drop_pick(true);
        self.selected_text.set(None);
        let updated = album_layout::with_pages_removed(&album, removed);
        if let Err(err) = self.open_db().and_then(|db| db.remove_pages(&updated, removed)) {
            nwg::simple_message("PhotoMatic", &format!("Failed to remove the page: {err}"));
            self.refresh();
            return;
        }
        *self.album.borrow_mut() = Some(updated);
        self.refresh();
        self.emit(AlbumEvent::SettingsChanged);
    }

    // ---- Pages overview and Insert Page ----

    /// Whether Insert Page can insert after the page/spread shown (Album mode, no fixed page
    /// count, not after a lone last page: `album_pages::insert_after_shown`).
    pub fn can_insert_page(&self) -> bool {
        self.mode.get() == AlbumMode::Album && self.album.borrow().as_ref().is_some_and(|a| album_pages::insert_after_shown(a).is_some())
    }

    /// Insert Page: a blank page (double-sided, a blank spread) right after the one shown, which
    /// it then shows; the later pages move up.
    pub fn insert_page(&self) {
        if !self.can_insert_page() {
            return;
        }
        let Some(album) = self.album.borrow().clone() else { return };
        let Some((order, new_first)) = album_pages::insert_after_shown(&album) else { return };
        self.end_text_edit();
        self.apply_page_order(&album, &order, Some(new_first));
    }

    /// Saves `order` (`album_pages::page_mapping`, `db::albums::rearrange_pages`) and shows the
    /// album afterwards: `show_first_page`, or the page/spread it showed, where it now is.
    fn apply_page_order(&self, album: &AlbumRecord, order: &[Slot], show_first_page: Option<i64>) {
        self.drop_pick(true);
        self.selected_text.set(None);
        let mapping = album_pages::page_mapping(album, order);
        let updated = album_pages::album_after(album, &mapping, show_first_page);
        let new_designs = album_pages::new_designs(album, order);
        if let Err(err) = self.open_db().and_then(|db| db.rearrange_pages(&updated, &mapping.moves, &new_designs)) {
            nwg::simple_message("PhotoMatic", &format!("Failed to change the pages: {err}"));
            return;
        }
        *self.album.borrow_mut() = Some(updated);
        self.reload_designs();
        self.refresh();
        self.emit(AlbumEvent::SettingsChanged);
    }

    /// Pages...: opens the Pages overview on thumbnails of the album as it is (Album mode; one
    /// at a time).
    pub fn open_pages(&self) {
        if self.mode.get() != AlbumMode::Album || self.pages_dialog.borrow().is_some() {
            return;
        }
        self.end_text_edit();
        let Some(album) = self.album.borrow().clone() else { return };
        // An inserted unit is a spread when double-sided, a page when single-sided: those designs.
        let new_kind = if album.double_sided { DesignKind::Spread } else { DesignKind::Page };
        let designs: Vec<DesignRecord> = album_designs::offered_designs(new_kind, &self.designs.borrow()).into_iter().cloned().collect();
        let units = album_pages::units(&album)
            .iter()
            .map(|unit| {
                let kind = if album.double_sided && unit.last_page > unit.first_page { DesignKind::Spread } else { DesignKind::Page };
                let design = album_designs::selected_design(unit.first_page, kind, &self.selections.borrow(), &self.designs.borrow()).map(|d| d.id);
                self.render_page_thumbnail(&album, kind, Some(unit.first_page), design) as usize
            })
            .collect();
        let thumbnails = album_pages_modal::Thumbnails {
            units,
            blank: self.render_page_thumbnail(&album, new_kind, None, None) as usize,
            designs: designs.iter().map(|d| (d.id, d.name.clone(), self.render_page_thumbnail(&album, new_kind, None, Some(d.id)) as usize)).collect(),
        };
        let handle = album_pages_modal::open(album.clone(), thumbnails, self.pages_notice.sender());
        *self.pages_dialog.borrow_mut() = Some((handle, album));
    }

    /// The Pages overview closed: on Apply, carries out the new order — unless the album changed
    /// meanwhile (pages added or removed in this window), which the order no longer fits.
    fn pages_dialog_closed(&self) {
        let Some((handle, opened_on)) = self.pages_dialog.borrow_mut().take() else { return };
        let Ok(Some(order)) = handle.join() else { return };
        let Some(album) = self.album.borrow().clone() else { return };
        if album.page_count != opened_on.page_count || album.double_sided != opened_on.double_sided || album.id != opened_on.id {
            nwg::simple_message("PhotoMatic", "The album's pages changed while the Pages window was open, so its changes weren't applied.");
            return;
        }
        self.apply_page_order(&album, &order, None);
    }

    /// A Pages overview thumbnail of a `kind` page/spread as the canvas shows it: `design`'s areas
    /// with the photos placed on the page/spread starting at `first_page` (`None`: an inserted,
    /// empty one), borders, empty areas as outlines, and the text.
    fn render_page_thumbnail(&self, album: &AlbumRecord, kind: DesignKind, first_page: Option<i64>, design: Option<i64>) -> winapi::shared::windef::HBITMAP {
        use winapi::um::wingdi::{CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, SelectObject, PS_SOLID};
        use winapi::um::winuser::{GetDC, ReleaseDC, COLOR_APPWORKSPACE, COLOR_BTNSHADOW, COLOR_WINDOW};
        let (w, h) = album_pages_modal::THUMB_SIZE;
        let page_mm = album_layout::album_page_mm(album);
        let areas: Vec<DesignAreaRecord> = self.album_areas.borrow().iter().filter(|a| Some(a.design_id) == design).cloned().collect();
        let geoms: Vec<(i64, Geom)> = areas.iter().map(|a| (a.id, album_designs::geom(a))).collect();
        unsafe {
            let screen = GetDC(std::ptr::null_mut());
            let mem = CreateCompatibleDC(screen);
            let bitmap = CreateCompatibleBitmap(screen, w, h);
            ReleaseDC(std::ptr::null_mut(), screen);
            let old = SelectObject(mem, bitmap as _);
            fill(mem, PxRect { left: 0, top: 0, right: w, bottom: h }, sys_brush(COLOR_APPWORKSPACE));
            let (scale, pages) = album_designs::thumbnail_layout(kind, page_mm, (w, h));
            for page in &pages {
                fill(mem, *page, sys_brush(COLOR_WINDOW));
            }
            let origin = pages.first().map_or((0.0, 0.0), |p| (p.left as f64, p.top as f64));
            let to_px = |p: album_designs::Point| {
                let (x, y) = album_designs::mm_to_px(origin, scale, p);
                (x.round() as i32, y.round() as i32)
            };
            let photos = self.photos.borrow();
            let drawn: Vec<(&DesignAreaRecord, Geom, album_designs::Radii)> = album_designs::paint_order(&areas)
                .into_iter()
                .map(|area| {
                    let g = album_designs::geom(area);
                    (area, g, design_radii(&geoms, area, &g))
                })
                .collect();
            for (area, g, radii) in &drawn {
                match first_page.and_then(|page| album_designs::photo_for(&photos, page, area.id)) {
                    Some(photo) => self.draw_photo(mem, photo, g, *radii, origin, scale),
                    None => {
                        let outline: Vec<(i32, i32)> = album_designs::rounded_outline(g, *radii).into_iter().map(to_px).collect();
                        with_pen_style(mem, AREA_COLOR, 1, PS_SOLID as i32, || polygon(mem, &outline));
                    }
                }
                fill_border(mem, g, area, *radii, &to_px);
            }
            if let Some(page) = first_page {
                for text in album_text::text_on_page(&self.text_areas.borrow(), page) {
                    if !text.text.is_empty() {
                        draw_turned_text(mem, text, &album_text::text_geom(text), origin, scale);
                    }
                }
            }
            for page in &pages {
                frame(mem, *page, sys_brush(COLOR_BTNSHADOW));
            }
            SelectObject(mem, old);
            DeleteDC(mem);
            bitmap
        }
    }

    // ---- Export ----

    /// The canvas menus' Export...: opens the Export dialog for the album as it is now. One
    /// export at a time — while one is open or running, this does nothing.
    fn export_album(&self) {
        if self.export_dialog.borrow().is_some() || self.export_run.borrow().is_some() {
            return;
        }
        self.end_text_edit();
        let Some(snapshot) = self.export_snapshot() else { return };
        let suggested = album_export::default_output_path(&snapshot.source_dir, &snapshot.album.name);
        let papers = album_layout::paper_choices(&library::load_papers(), Some(&snapshot.album));
        let handle = album_export_modal::open(suggested, album_layout::album_page_mm(&snapshot.album), papers, self.export_options_notice.sender());
        *self.export_dialog.borrow_mut() = Some((handle, snapshot));
    }

    /// Everything the export needs, read fresh from the database (`album_export::load_snapshot`).
    fn export_snapshot(&self) -> Option<album_export::AlbumSnapshot> {
        let album = self.album.borrow().clone()?;
        let loaded = self.open_db().and_then(|db| album_export::load_snapshot(&db, &album, &self.source_dir.borrow()));
        match loaded {
            Ok(snapshot) => Some(snapshot),
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to read the album: {err}"));
                None
            }
        }
    }

    /// The Export dialog closed: Export starts the export (with its progress window); Cancel
    /// does nothing.
    fn export_options_closed(&self) {
        let Some((handle, snapshot)) = self.export_dialog.borrow_mut().take() else { return };
        let Ok(Some(options)) = handle.join() else { return };
        let run = album_export_progress_modal::open(snapshot, options, self.export_done_notice.sender());
        *self.export_run.borrow_mut() = Some(run);
    }

    /// The export ended: a clean export stays silent (as the collection export does); a
    /// cancelled or failed one, or one that skipped pictures, says so.
    fn export_finished(&self) {
        let Some(handle) = self.export_run.borrow_mut().take() else { return };
        let Ok(outcome) = handle.join() else { return };
        if outcome.cancelled || outcome.failed || !outcome.errors.is_empty() {
            nwg::simple_message("PhotoMatic", &album_export::summary_message(&outcome));
        }
    }

    /// The photo placed in area `area` on the page/spread starting at `first_page`.
    fn photo_on(&self, area: i64, first_page: i64) -> Option<AreaPhotoRecord> {
        album_designs::photo_for(&self.photos.borrow(), first_page, area).cloned()
    }

    /// The photo area under canvas pixel `(x, y)`, if it holds a photo on this page/spread.
    fn filled_area_at(&self, x: i32, y: i32) -> Option<(i64, Here)> {
        let (id, here) = self.area_at(x, y)?;
        self.photo_on(id, here.first_page)?;
        Some((id, here))
    }

    /// What panning/zooming area `area`'s photo needs: the area's geometry, the canvas scale
    /// (pixels per mm) and the decoded photo's size in pixels (its aspect ratio is the photo's).
    fn photo_frame(&self, area: i64, first_page: i64) -> Option<(Geom, f64, (u32, u32))> {
        let (layout, _) = self.canvas_geometry()?;
        let g = self.areas.borrow().iter().find(|a| a.id == area).map(album_designs::geom)?;
        let photo = self.photo_on(area, first_page)?;
        let bucket = album_designs::decode_bucket((g.size.0 * layout.scale, g.size.1 * layout.scale));
        let bitmap = self.photo_bitmap(&photo.image_key, bucket)?;
        let mut info: winapi::um::wingdi::BITMAP = unsafe { std::mem::zeroed() };
        unsafe {
            winapi::um::wingdi::GetObjectW(bitmap as _, std::mem::size_of::<winapi::um::wingdi::BITMAP>() as i32, &mut info as *mut _ as _);
        }
        Some((g, layout.scale, (info.bmWidth.max(1) as u32, info.bmHeight.max(1) as u32)))
    }

    /// Shows `crop` for the photo in `area` on `first_page` (not saved yet).
    fn set_live_crop(&self, area: i64, first_page: i64, crop: album_designs::Crop) {
        if let Some(photo) = self.photos.borrow_mut().iter_mut().find(|p| p.area_id == area && p.first_page == first_page) {
            photo.crop_zoom = crop.zoom;
            photo.crop_x = crop.center.0;
            photo.crop_y = crop.center.1;
        }
        self.invalidate_canvas();
    }

    /// Saves the crop now shown for the photo in `area` on `first_page`.
    fn save_crop(&self, area: i64, first_page: i64) {
        let (Some(photo), Some(album)) = (self.photo_on(area, first_page), self.album.borrow().clone()) else { return };
        if let Err(err) = self.open_db().and_then(|db| db.set_photo_crop(album.id, first_page, area, photo.crop_zoom, photo.crop_x, photo.crop_y)) {
            nwg::simple_message("PhotoMatic", &format!("Failed to save the photo's position: {err}"));
        }
    }

    /// Ends a Ctrl+drag of a photo: `keep` saves where it was moved to, otherwise (Esc, lost
    /// capture) it goes back to where it was.
    fn end_photo_pan(&self, keep: bool) {
        let Some(pan) = self.photo_pan.take() else { return };
        self.release_capture();
        if keep {
            self.save_crop(pan.area, pan.first_page);
        } else {
            self.set_live_crop(pan.area, pan.first_page, pan.start);
        }
    }

    /// Ctrl+wheel at screen point `screen`: zooms the photo under it (in by `delta` > 0),
    /// keeping the photo point under the pointer still. Returns whether a photo was zoomed.
    fn wheel_zoom(&self, hwnd: HWND, screen: (i32, i32), delta: i32) -> bool {
        if self.mode.get() != AlbumMode::Album || self.photo_pan.get().is_some() {
            return false;
        }
        let mut pt = winapi::shared::windef::POINT { x: screen.0, y: screen.1 };
        unsafe {
            winapi::um::winuser::ScreenToClient(hwnd, &mut pt);
        }
        let Some((area, here)) = self.filled_area_at(pt.x, pt.y) else { return false };
        let (Some((g, _, image)), Some((layout, _)), Some(photo)) =
            (self.photo_frame(area, here.first_page), self.canvas_geometry(), self.photo_on(area, here.first_page))
        else {
            return false;
        };
        let p = album_designs::px_to_mm(album_designs::design_origin_px(&layout), layout.scale, (pt.x as f64, pt.y as f64));
        let factor = 1.15f64.powf(delta as f64 / 120.0);
        let crop = album_designs::zoom_crop(image, g.size, album_designs::photo_crop(&photo), factor, album_designs::area_uv(&g, p));
        self.set_live_crop(area, here.first_page, crop);
        self.save_crop(area, here.first_page);
        true
    }

    /// The Image Viewer just saved a new rotation or color correction for photo `key`: re-reads
    /// its record and drops its decoded bitmaps, so the canvas redraws it corrected. Ignored for
    /// a photo this album doesn't use.
    pub fn image_edited(&self, key: &str) {
        if !self.photo_images.borrow().contains_key(key) {
            return;
        }
        match self.open_db().and_then(|db| db.list_images_by_keys(&[key.to_string()])) {
            Ok(records) => {
                let mut images = self.photo_images.borrow_mut();
                for record in records {
                    images.insert(record.key.clone(), record);
                }
            }
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to read the edited photo: {err}"));
                return;
            }
        }
        forget_photo(&mut self.photo_cache.borrow_mut(), key);
        self.invalidate_canvas();
    }

    /// The decoded photo `key` at `bucket` pixels (longest side), decoding it on first use.
    fn photo_bitmap(&self, key: &str, bucket: u32) -> Option<winapi::shared::windef::HBITMAP> {
        let cache_key = (key.to_string(), bucket);
        if !self.photo_cache.borrow().contains_key(&cache_key) {
            let record = self.photo_images.borrow().get(key).cloned();
            let decoded = record.and_then(|record| {
                let mut decoder = self.decoder.borrow_mut();
                if decoder.is_none() {
                    *decoder = nwg::ImageDecoder::new().ok();
                }
                let path = crate::explorer::resolve_path(self.source_dir.borrow().as_path(), &record.path);
                // The same rotation and Auto Correct color balance the export prints with.
                let (rotation, color) = crate::image_viewer::render_corrections(&record);
                crate::image_viewer::decode_and_fit(decoder.as_ref()?, &path, (bucket, bucket), rotation, color.as_ref())
            });
            self.photo_cache.borrow_mut().insert(cache_key.clone(), decoded);
        }
        self.photo_cache.borrow().get(&cache_key).and_then(|b| b.as_ref()).map(|b| b.handle as winapi::shared::windef::HBITMAP)
    }

    /// Draws photo `key` into area `g` (cropped to fill it, turned with it); a photo that can't
    /// be decoded (e.g. RAW) shows as a grey hatch with its file name instead.
    fn draw_photo(&self, dc: HDC, photo: &AreaPhotoRecord, g: &Geom, radii: album_designs::Radii, origin: album_designs::Point, scale: f64) {
        let key = photo.image_key.as_str();
        use winapi::um::wingdi::{CreateCompatibleDC, DeleteDC, GetObjectW, PlgBlt, SelectObject, SetBrushOrgEx, SetStretchBltMode, BITMAP, HALFTONE};
        let to_px = |p: album_designs::Point| {
            let (x, y) = album_designs::mm_to_px(origin, scale, p);
            winapi::shared::windef::POINT { x: x.round() as i32, y: y.round() as i32 }
        };
        let bucket = album_designs::decode_bucket((g.size.0 * scale, g.size.1 * scale));
        match self.photo_bitmap(key, bucket) {
            Some(bitmap) => unsafe {
                let mut info: BITMAP = std::mem::zeroed();
                GetObjectW(bitmap as _, std::mem::size_of::<BITMAP>() as i32, &mut info as *mut _ as _);
                let image = (info.bmWidth.max(1) as u32, info.bmHeight.max(1) as u32);
                let (sx, sy, sw, sh) = album_designs::crop_rect(image, g.size, album_designs::photo_crop(photo));
                let points = album_designs::placed_corners(g).map(to_px);
                // Clipped to the area's (possibly rounded) outline.
                let outline: Vec<winapi::shared::windef::POINT> = album_designs::rounded_outline(g, radii).into_iter().map(to_px).collect();
                let region = winapi::um::wingdi::CreatePolygonRgn(outline.as_ptr(), outline.len() as i32, winapi::um::wingdi::WINDING as i32);
                winapi::um::wingdi::SelectClipRgn(dc, region);
                let src = CreateCompatibleDC(dc);
                let old = SelectObject(src, bitmap as _);
                SetStretchBltMode(dc, HALFTONE as i32);
                SetBrushOrgEx(dc, 0, 0, std::ptr::null_mut());
                PlgBlt(dc, points.as_ptr(), src, sx, sy, sw, sh, std::ptr::null_mut(), 0, 0);
                SelectObject(src, old);
                DeleteDC(src);
                winapi::um::wingdi::SelectClipRgn(dc, std::ptr::null_mut());
                winapi::um::wingdi::DeleteObject(region as _);
            },
            None => {
                let outline: Vec<winapi::shared::windef::POINT> = album_designs::rounded_outline(g, radii).into_iter().map(to_px).collect();
                fill_polygon_hatched(dc, &outline);
                let name = self.photo_images.borrow().get(key).map(|r| file_name(&r.path)).unwrap_or_else(|| key.to_string());
                let c = to_px(g.center);
                draw_centered_text(dc, c.x, c.y, &name);
            }
        }
    }
}

/// `area`'s corner radii as drawn at geometry `g`: its radius, except where a corner touches
/// another area of `geoms` (the design's areas as drawn), which stays square.
fn design_radii(geoms: &[(i64, Geom)], area: &DesignAreaRecord, g: &Geom) -> album_designs::Radii {
    let others: Vec<Geom> = geoms.iter().filter(|(id, _)| *id != area.id).map(|(_, g)| *g).collect();
    album_designs::corner_radii(g, area.corner_radius_mm, &others)
}

/// Fills `area`'s border (if it has one) in its colour, centred on geometry `g`'s edge and following
/// its corners rounded by `radii`; `to_px` maps design mm to `dc`'s pixels.
fn fill_border(dc: HDC, g: &Geom, area: &DesignAreaRecord, radii: album_designs::Radii, to_px: &dyn Fn(album_designs::Point) -> (i32, i32)) {
    use winapi::um::wingdi::{CombineRgn, CreatePolygonRgn, CreateSolidBrush, DeleteObject, FillRgn, RGN_DIFF, WINDING};
    let Some((outer, inner)) = album_designs::border_rings(g, radii, area.border_width_mm) else { return };
    let points = |ring: Vec<album_designs::Point>| -> Vec<winapi::shared::windef::POINT> {
        ring.into_iter()
            .map(|p| {
                let (x, y) = to_px(p);
                winapi::shared::windef::POINT { x, y }
            })
            .collect()
    };
    unsafe {
        let outer = points(outer);
        let region = CreatePolygonRgn(outer.as_ptr(), outer.len() as i32, WINDING as i32);
        if let Some(inner) = inner {
            let inner = points(inner);
            let hole = CreatePolygonRgn(inner.as_ptr(), inner.len() as i32, WINDING as i32);
            CombineRgn(region, region, hole, RGN_DIFF);
            DeleteObject(hole as _);
        }
        let brush = CreateSolidBrush(album_designs::rgb_to_colorref(area.border_color));
        FillRgn(dc, region, brush);
        DeleteObject(brush as _);
        DeleteObject(region as _);
    }
}

/// The pending pick as the viewer shows it: "photo area B on pages 2–3" / "… on page 1".
pub fn pick_label_text(area: &str, spread: Spread) -> String {
    match (spread.left, spread.right) {
        (Some(l), Some(r)) => format!("{area} on pages {l}\u{2013}{r}"),
        (Some(p), None) | (None, Some(p)) => format!("{area} on page {p}"),
        (None, None) => area.to_string(),
    }
}

/// The last part of a stored image path (either separator).
fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

/// A line of text centred on the canvas at height `y`, in the window-text colour.
fn draw_hint(dc: HDC, w: i32, y: i32, s: &str) {
    draw_centered_text(dc, w / 2, y, s);
}

fn draw_centered_text(dc: HDC, x: i32, y: i32, s: &str) {
    use winapi::um::wingdi::{GetStockObject, SelectObject, SetBkMode, SetTextAlign, SetTextColor, DEFAULT_GUI_FONT, TA_BASELINE, TA_CENTER, TRANSPARENT};
    unsafe {
        SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT as i32));
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, winapi::um::winuser::GetSysColor(winapi::um::winuser::COLOR_WINDOWTEXT));
        let old = SetTextAlign(dc, TA_CENTER | TA_BASELINE);
        text(dc, x, y, s);
        SetTextAlign(dc, old);
    }
}

/// Fills a polygon with a grey diagonal hatch (a photo that can't be shown).
fn fill_polygon_hatched(dc: HDC, points: &[winapi::shared::windef::POINT]) {
    use winapi::um::wingdi::{CreateHatchBrush, DeleteObject, GetStockObject, Polygon, SelectObject, HS_BDIAGONAL, NULL_PEN, RGB};
    unsafe {
        let brush = CreateHatchBrush(HS_BDIAGONAL as i32, RGB(150, 150, 150));
        let old_brush = SelectObject(dc, brush as _);
        let old_pen = SelectObject(dc, GetStockObject(NULL_PEN as i32));
        Polygon(dc, points.as_ptr(), points.len() as i32);
        SelectObject(dc, old_pen);
        SelectObject(dc, old_brush);
        DeleteObject(brush as _);
    }
}

impl AlbumView {
    // ---- Album mode: text areas ----

    /// Builds the in-place edit boxes on the canvas: hidden multi-line EDIT controls, one per
    /// alignment (an edit box only takes its alignment when it is created). Made after
    /// `bind_key_handler`, so NWG's key handling (Page Up/Down, Delete) stays out of the
    /// typing; `bind_text_edit` gives them the keys they need.
    fn create_text_edits(&self) {
        use winapi::um::winuser::{
            CreateWindowExW, GetWindowLongPtrW, SetWindowLongPtrW, ES_AUTOVSCROLL, ES_MULTILINE, ES_WANTRETURN, GWL_STYLE,
            WS_CHILD, WS_CLIPCHILDREN,
        };
        let Some(canvas) = self.canvas_frame.handle.hwnd() else { return };
        let class: Vec<u16> = "EDIT\0".encode_utf16().collect();
        let empty = [0u16];
        let instance = unsafe { winapi::um::libloaderapi::GetModuleHandleW(std::ptr::null()) };
        let mut edits = [0usize; 3];
        for (index, align) in TextAlign::ALL.into_iter().enumerate() {
            let style = WS_CHILD | ES_MULTILINE | ES_WANTRETURN | ES_AUTOVSCROLL | album_text::edit_align_style(align);
            let edit = unsafe {
                CreateWindowExW(0, class.as_ptr(), empty.as_ptr(), style, 0, 0, 10, 10, canvas, std::ptr::null_mut(), instance, std::ptr::null_mut())
            };
            if !edit.is_null() {
                self.bind_text_edit(edit, index);
                edits[index] = edit as usize;
            }
        }
        self.text_edits.set(edits);
        // The canvas paints itself by hand; it must leave the edit box's pixels alone.
        unsafe {
            let style = GetWindowLongPtrW(canvas, GWL_STYLE);
            SetWindowLongPtrW(canvas, GWL_STYLE, style | WS_CLIPCHILDREN as isize);
        }
    }

    /// An edit box's own keys and focus: Esc ends the edit, the formatting keys
    /// (`album_shortcuts::resolve_text`) format the text, Ctrl+W still closes the album, and the
    /// edit ends once focus has moved to another control of the album (not when the whole
    /// application is switched away from, nor while the Font or Color dialog is open).
    fn bind_text_edit(&self, edit: HWND, index: usize) {
        use winapi::um::winuser::{GetFocus, PostMessageW, VK_CONTROL, VK_ESCAPE, WM_CHAR, WM_CONTEXTMENU, WM_KEYDOWN, WM_KILLFOCUS};
        const TEXT_EDIT_HANDLER_ID: usize = 0x5054_0020;
        let weak = self.self_weak.borrow().clone();
        let _ = nwg::bind_raw_event_handler(&nwg::ControlHandle::Hwnd(edit), TEXT_EDIT_HANDLER_ID + index, move |hwnd, msg, w, _l| {
            let album = weak.upgrade()?;
            match msg {
                WM_KEYDOWN => {
                    let ctrl = keyboard::key_down(VK_CONTROL);
                    if w as i32 == VK_ESCAPE {
                        album.end_text_edit();
                        return Some(0);
                    }
                    if let Some(command) = album_shortcuts::resolve_text(w as u32, ctrl) {
                        album.text_command(command);
                        return Some(0);
                    }
                    if album_shortcuts::resolve(w as u32, ctrl) == Some(AlbumAction::Close) {
                        album.close();
                        return Some(0);
                    }
                    None
                }
                WM_CHAR if album_text::swallows_char(w as u32) => Some(0),
                WM_KILLFOCUS => {
                    if w != 0 && !album.text_dialog_open.get() {
                        if let Some(id) = album.editing_text.get() {
                            unsafe {
                                PostMessageW(hwnd, WM_END_TEXT_EDIT, id as usize, 0);
                            }
                        }
                    }
                    None
                }
                WM_END_TEXT_EDIT => {
                    // Focus may have come back, or moved to the box of another alignment.
                    let focus = unsafe { GetFocus() } as usize;
                    if album.editing_text.get() == Some(w as i64) && !album.text_edits.get().contains(&focus) {
                        album.end_text_edit();
                    }
                    Some(0)
                }
                WM_CONTEXTMENU => {
                    if let Some(id) = album.editing_text.get() {
                        album.show_text_menu(id);
                    }
                    Some(0)
                }
                _ => None,
            }
        });
    }

    /// Text area `id` as last saved (or as being edited, but for its text).
    fn text_area(&self, id: i64) -> Option<TextAreaRecord> {
        self.text_areas.borrow().iter().find(|a| a.id == id).cloned()
    }

    /// The edit box for `align`.
    fn edit_for(&self, align: TextAlign) -> Option<HWND> {
        let index = TextAlign::ALL.iter().position(|a| *a == align)?;
        let edit = self.text_edits.get()[index];
        (edit != 0).then_some(edit as HWND)
    }

    /// The edit box being shown, if any.
    fn shown_edit(&self) -> Option<HWND> {
        self.text_edits
            .get()
            .into_iter()
            .find(|e| *e != 0 && unsafe { winapi::um::winuser::IsWindowVisible(*e as HWND) } != 0)
            .map(|e| e as HWND)
    }

    /// The canvas state machine's view of the shown page/spread's text areas: they are the
    /// shapes, and they also snap to the design's photo areas.
    fn text_context(&self) -> Option<(Context, CanvasLayout, Here)> {
        let (layout, here) = self.canvas_geometry()?;
        let shapes = album_text::text_shapes(&self.text_areas.borrow(), here.first_page);
        let snap_boxes = self.areas.borrow().iter().map(|a| album_designs::geom(a).bounding_box()).collect();
        let ctx = Context { kind: here.kind, page_mm: here.page_mm, margin_mm: here.album.margin_mm, shapes,
            snap_boxes,
            selected: None,
            handle_tolerance_mm: 0.0,
            snap_mm: self.snap_mm.get(),
        };
        Some((ctx, layout, here))
    }

    /// The topmost text area under canvas pixel `(x, y)` (Album mode).
    fn text_at(&self, x: i32, y: i32) -> Option<i64> {
        if self.mode.get() != AlbumMode::Album {
            return None;
        }
        let (ctx, layout, _) = self.text_context()?;
        let p = album_designs::px_to_mm(album_designs::design_origin_px(&layout), layout.scale, (x as f64, y as f64));
        album_designs::hit_test_shapes(&ctx.shapes, p)
    }

    /// Album mode's mouse press for the text areas: Add Text Area's drawing, a Ctrl+drag move,
    /// a Shift+drag turn, or a plain click that starts typing. Returns whether the press was
    /// theirs (otherwise it goes on to the photo areas).
    fn text_mouse_down(&self, hwnd: HWND, x: i32, y: i32, ctrl: bool, shift: bool) -> bool {
        let Some((ctx, layout, _)) = self.text_context() else { return false };
        let p = album_designs::px_to_mm(album_designs::design_origin_px(&layout), layout.scale, (x as f64, y as f64));
        let tool = self.text_tool.get();
        let hit = album_designs::hit_test_shapes(&ctx.shapes, p);
        if hit.is_none() && !album_designs::is_armed(tool) {
            return false;
        }
        if let Some(id) = hit {
            self.select_text(Some(id));
        }
        let (next, effect) = album_designs::press(tool, &ctx, p, ctrl, shift);
        self.text_tool.set(next);
        if album_designs::is_dragging(next) {
            unsafe {
                winapi::um::winuser::SetCapture(hwnd);
            }
        }
        self.apply_text_effect(effect, (x, y));
        true
    }

    /// Runs one text-area state-machine step for the canvas pixel `(x, y)`.
    fn text_step(&self, x: i32, y: i32, step: impl FnOnce(Tool, &Context, album_designs::Point) -> (Tool, Effect)) {
        let Some((ctx, layout, _)) = self.text_context() else { return };
        let p = album_designs::px_to_mm(album_designs::design_origin_px(&layout), layout.scale, (x as f64, y as f64));
        let (tool, effect) = step(self.text_tool.get(), &ctx, p);
        self.text_tool.set(tool);
        self.apply_text_effect(effect, (x, y));
    }

    /// Carries out what the text areas' state machine asked for; `click` is where the mouse is.
    fn apply_text_effect(&self, effect: Effect, click: (i32, i32)) {
        match effect {
            Effect::None | Effect::Deselect => return,
            Effect::Preview | Effect::Cancel | Effect::Disarm => self.invalidate_canvas(),
            Effect::Create(g) => {
                // One text area per Add Text Area: typing starts in it straight away.
                self.text_tool.set(Tool::Idle);
                self.create_text_area(g);
            }
            Effect::Commit(id, g) => {
                if let Some(area) = self.text_area(id) {
                    self.save_text_area(album_text::with_text_geom(&area, g));
                }
            }
            Effect::OpenPopup(id) => self.start_text_edit(id, Some(click)),
        }
        self.refresh_add_area();
    }

    /// Selects text area `id` (or none), for the formatting keys, Delete and the status line.
    fn select_text(&self, id: Option<i64>) {
        if self.selected_text.replace(id) != id {
            self.invalidate_canvas();
            self.refresh_toolbar();
        }
    }

    /// Esc for the text areas: ends typing, else abandons a draw/move/turn or switches Add Text
    /// Area off, else deselects. Returns whether there was anything to cancel.
    fn cancel_text(&self) -> bool {
        if self.editing_text.get().is_some() {
            self.end_text_edit();
            return true;
        }
        let tool = self.text_tool.get();
        if tool != Tool::Idle {
            if album_designs::is_dragging(tool) {
                self.release_capture();
            }
            let (next, effect) = album_designs::escape(tool);
            self.text_tool.set(next);
            self.apply_text_effect(effect, (0, 0));
            return true;
        }
        if self.selected_text.get().is_some() {
            self.select_text(None);
            return true;
        }
        false
    }

    /// The canvas's keys for the selected text area (not being typed in): the formatting keys,
    /// and Delete, which deletes it. Returns whether the key was used.
    fn text_key(&self, key: u32, ctrl: bool) -> bool {
        if self.mode.get() != AlbumMode::Album {
            return false;
        }
        let Some(id) = self.selected_text.get() else { return false };
        match album_shortcuts::resolve_text(key, ctrl) {
            Some(TextCommand::SelectAll) => false,
            Some(command) => {
                self.text_command(command);
                true
            }
            None if album_shortcuts::resolve(key, ctrl) == Some(AlbumAction::DeleteArea) => {
                self.delete_text_area(id);
                true
            }
            None => false,
        }
    }

    /// After a page flip or a reload: ends typing in, and deselects, a text area that is no
    /// longer on the shown page/spread (or in Album mode at all).
    fn drop_text_off_page(&self) {
        let page = self.here().filter(|_| self.mode.get() == AlbumMode::Album).map(|h| h.first_page);
        let on_page = |id: i64| self.text_area(id).is_some_and(|a| Some(a.first_page) == page);
        if self.editing_text.get().is_some_and(|id| !on_page(id)) {
            self.end_text_edit();
        }
        if self.selected_text.get().is_some_and(|id| !on_page(id)) {
            self.selected_text.set(None);
        }
    }

    /// Adds a text area drawn as `g` on the shown page/spread and starts typing in it.
    fn create_text_area(&self, g: Geom) {
        let Some(here) = self.here() else { return };
        let area = album_text::new_text_area(here.album.id, here.first_page, g, &self.text_areas.borrow());
        match self.open_db().and_then(|db| db.create_text_area(&area)) {
            Ok(id) => {
                self.text_areas.borrow_mut().push(TextAreaRecord { id, ..area });
                self.start_text_edit(id, None);
            }
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to add the text area: {err}"));
            }
        }
    }

    /// Saves `area` and redraws it.
    fn save_text_area(&self, area: TextAreaRecord) {
        if let Err(err) = self.open_db().and_then(|db| db.update_text_area(&area)) {
            nwg::simple_message("PhotoMatic", &format!("Failed to save the text area: {err}"));
            return;
        }
        if let Some(slot) = self.text_areas.borrow_mut().iter_mut().find(|a| a.id == area.id) {
            *slot = area;
        }
        self.invalidate_canvas();
    }

    /// Deletes text area `id` (the context menu's Delete Text Area, or Delete).
    fn delete_text_area(&self, id: i64) {
        if self.editing_text.get() == Some(id) {
            self.editing_text.set(None);
            self.hide_text_edits();
        }
        if let Err(err) = self.open_db().and_then(|db| db.delete_text_area(id)) {
            nwg::simple_message("PhotoMatic", &format!("Failed to delete the text area: {err}"));
            return;
        }
        self.text_areas.borrow_mut().retain(|a| a.id != id);
        if self.selected_text.get() == Some(id) {
            self.selected_text.set(None);
        }
        self.refresh_toolbar();
        self.invalidate_canvas();
    }

    /// Opens text area `id` for typing: the edit box for its alignment goes over it (upright,
    /// for a turned one) in its font, with the caret where `click` (canvas pixels) is, or at
    /// the end of the text.
    fn start_text_edit(&self, id: i64, click: Option<(i32, i32)>) {
        use winapi::um::winuser::{SendMessageW, SetFocus, EM_SETSEL};
        if self.editing_text.get() != Some(id) {
            self.end_text_edit();
        }
        let Some(area) = self.text_area(id) else { return };
        self.selected_text.set(Some(id));
        self.editing_text.set(Some(id));
        let Some(edit) = self.place_text_edit(&area) else {
            self.editing_text.set(None);
            return;
        };
        set_window_text(edit, &album_text::to_edit_text(&area.text));
        let caret = click.and_then(|(x, y)| self.caret_at(edit, &area, x, y)).unwrap_or_else(|| window_text(edit).encode_utf16().count());
        unsafe {
            SetFocus(edit);
            SendMessageW(edit, EM_SETSEL as u32, caret, caret as isize);
        }
        self.refresh_toolbar();
        self.invalidate_canvas();
    }

    /// Puts the edit box for `area`'s alignment over it, in its font at the canvas's scale, and
    /// hides the others. Returns that box.
    fn place_text_edit(&self, area: &TextAreaRecord) -> Option<HWND> {
        use winapi::um::winuser::{SendMessageW, SetWindowPos, ShowWindow, EC_LEFTMARGIN, EC_RIGHTMARGIN, EM_SETMARGINS, HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WM_SETFONT};
        let (layout, _) = self.canvas_geometry()?;
        let edit = self.edit_for(TextAlign::from_key(&area.align))?;
        let r = album_text::text_edit_rect_px(area, &album_text::text_geom(area), album_designs::design_origin_px(&layout), layout.scale);
        let font = album_text::create_font(area, layout.scale);
        unsafe {
            SendMessageW(edit, WM_SETFONT, font as usize, 1);
            let old = self.edit_font.replace(font as usize);
            if old != 0 {
                winapi::um::wingdi::DeleteObject(old as _);
            }
            SendMessageW(edit, EM_SETMARGINS as u32, (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize, 0);
            SetWindowPos(edit, HWND_TOP, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_SHOWWINDOW | SWP_NOACTIVATE);
            for other in self.text_edits.get() {
                if other != 0 && other != edit as usize {
                    ShowWindow(other as HWND, SW_HIDE);
                }
            }
        }
        Some(edit)
    }

    /// The character the caret goes before for a click at canvas pixel `(x, y)` on `area`
    /// (taken in the area's own, unturned frame, where the edit box shows its text).
    fn caret_at(&self, edit: HWND, area: &TextAreaRecord, x: i32, y: i32) -> Option<usize> {
        use winapi::um::winuser::{SendMessageW, EM_CHARFROMPOS};
        let (layout, _) = self.canvas_geometry()?;
        let origin = album_designs::design_origin_px(&layout);
        let g = album_text::text_inner_geom(area);
        let (u, v) = album_designs::area_uv(&g, album_designs::px_to_mm(origin, layout.scale, (x as f64, y as f64)));
        let r = album_text::edit_rect_px(&g, origin, layout.scale);
        let ex = (u.clamp(0.0, 1.0) * (r.right - r.left) as f64).round() as u16;
        let ey = (v.clamp(0.0, 1.0) * (r.bottom - r.top) as f64).round() as u16;
        let result = unsafe { SendMessageW(edit, EM_CHARFROMPOS as u32, 0, ((ey as isize) << 16) | ex as isize) };
        Some((result & 0xFFFF) as usize)
    }

    /// Ends typing: the text is saved (if it changed) and the edit box hidden; the canvas draws
    /// the text again.
    fn end_text_edit(&self) {
        let Some(id) = self.editing_text.take() else { return };
        let Some(edit) = self.shown_edit() else { return };
        let text = window_text(edit);
        let had_focus = unsafe { winapi::um::winuser::GetFocus() } == edit;
        self.hide_text_edits();
        if had_focus {
            if let Some(canvas) = self.canvas_frame.handle.hwnd() {
                unsafe {
                    winapi::um::winuser::SetFocus(canvas);
                }
            }
        }
        if let Some(area) = self.text_area(id) {
            if area.text != text {
                self.save_text_area(TextAreaRecord { text, ..area });
            }
        }
        self.refresh_toolbar();
        self.invalidate_canvas();
    }

    fn hide_text_edits(&self) {
        for edit in self.text_edits.get() {
            if edit != 0 {
                unsafe {
                    winapi::um::winuser::ShowWindow(edit as HWND, winapi::um::winuser::SW_HIDE);
                }
            }
        }
    }

    /// Re-lays the open edit box after its text area's format or the canvas's size changed,
    /// keeping what has been typed and the selection (moving them over to the box for the
    /// new alignment if that changed).
    fn refresh_text_edit(&self) {
        use winapi::um::winuser::{InvalidateRect, SendMessageW, SetFocus, EM_GETSEL, EM_SETSEL};
        let Some(id) = self.editing_text.get() else { return };
        let (Some(area), Some(old)) = (self.text_area(id), self.shown_edit()) else { return };
        let text = window_text(old);
        let (mut start, mut end) = (0u32, 0u32);
        unsafe {
            SendMessageW(old, EM_GETSEL as u32, &mut start as *mut u32 as usize, &mut end as *mut u32 as isize);
        }
        let had_focus = unsafe { winapi::um::winuser::GetFocus() } == old;
        let Some(edit) = self.place_text_edit(&area) else { return };
        unsafe {
            if edit != old {
                set_window_text(edit, &text);
                SendMessageW(edit, EM_SETSEL as u32, start as usize, end as isize);
                if had_focus {
                    SetFocus(edit);
                }
            }
            InvalidateRect(edit, std::ptr::null(), 1);
        }
    }

    /// Puts the focus back in the open edit box (after a dialog or the context menu).
    fn refocus_text_edit(&self) {
        if self.editing_text.get().is_some() {
            if let Some(edit) = self.shown_edit() {
                unsafe {
                    winapi::um::winuser::SetFocus(edit);
                }
            }
        }
    }

    /// The text area's context menu, at the mouse pointer: Font..., Size, Alignment, Bold,
    /// Italic, Underline, Text Color..., the clipboard commands while typing, and Delete Text
    /// Area. A standard Win32 popup menu, built afresh so its checks and greyed items match the
    /// text area.
    fn show_text_menu(&self, id: i64) {
        use winapi::um::winuser::{
            AppendMenuW, CheckMenuRadioItem, CreatePopupMenu, DestroyMenu, IsClipboardFormatAvailable, SendMessageW, TrackPopupMenu,
            CF_UNICODETEXT, EM_GETSEL, MF_BYCOMMAND, MF_CHECKED, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, TPM_RETURNCMD,
            TPM_RIGHTBUTTON,
        };
        let Some(area) = self.text_area(id) else { return };
        self.select_text(Some(id));
        let edit = self.shown_edit().filter(|_| self.editing_text.get() == Some(id));
        let has_selection = edit.is_some_and(|e| {
            let (mut start, mut end) = (0u32, 0u32);
            unsafe {
                SendMessageW(e, EM_GETSEL as u32, &mut start as *mut u32 as usize, &mut end as *mut u32 as isize);
            }
            start != end
        });
        let can_paste = edit.is_some() && unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT) } != 0;
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let item = |menu, flags: u32, command: TextCommand, label: &str| unsafe {
            AppendMenuW(menu, MF_STRING | flags, album_text::menu_id(command) as usize, wide(label).as_ptr());
        };
        let enabled = |on: bool| if on { 0 } else { MF_GRAYED };
        let checked = |on: bool| if on { MF_CHECKED } else { 0 };
        let command = unsafe {
            let menu = CreatePopupMenu();
            item(menu, 0, TextCommand::Font, ui_labels::TEXT_MENU_FONT);
            let sizes = CreatePopupMenu();
            let current = album_text::size_index(area.font_size_pt);
            for (i, pt) in album_text::FONT_SIZES.iter().enumerate() {
                item(sizes, checked(current == Some(i)), TextCommand::Size(i), &album_text::format_size(*pt));
            }
            AppendMenuW(menu, MF_STRING | MF_POPUP, sizes as usize, wide(ui_labels::TEXT_MENU_SIZE).as_ptr());
            let aligns = CreatePopupMenu();
            item(aligns, 0, TextCommand::Align(TextAlign::Left), ui_labels::TEXT_MENU_ALIGN_LEFT);
            item(aligns, 0, TextCommand::Align(TextAlign::Center), ui_labels::TEXT_MENU_ALIGN_CENTER);
            item(aligns, 0, TextCommand::Align(TextAlign::Right), ui_labels::TEXT_MENU_ALIGN_RIGHT);
            CheckMenuRadioItem(
                aligns,
                album_text::menu_id(TextCommand::Align(TextAlign::Left)),
                album_text::menu_id(TextCommand::Align(TextAlign::Right)),
                album_text::menu_id(TextCommand::Align(TextAlign::from_key(&area.align))),
                MF_BYCOMMAND,
            );
            AppendMenuW(menu, MF_STRING | MF_POPUP, aligns as usize, wide(ui_labels::TEXT_MENU_ALIGNMENT).as_ptr());
            item(menu, checked(area.bold), TextCommand::Bold, ui_labels::TEXT_MENU_BOLD);
            item(menu, checked(area.italic), TextCommand::Italic, ui_labels::TEXT_MENU_ITALIC);
            item(menu, checked(area.underline), TextCommand::Underline, ui_labels::TEXT_MENU_UNDERLINE);
            item(menu, 0, TextCommand::Color, ui_labels::TEXT_MENU_COLOR);
            item(menu, 0, TextCommand::Background, ui_labels::TEXT_MENU_BACKGROUND);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(menu, enabled(has_selection), TextCommand::Cut, ui_labels::TEXT_MENU_CUT);
            item(menu, enabled(has_selection), TextCommand::Copy, ui_labels::TEXT_MENU_COPY);
            item(menu, enabled(can_paste), TextCommand::Paste, ui_labels::TEXT_MENU_PASTE);
            item(menu, enabled(edit.is_some()), TextCommand::SelectAll, ui_labels::TEXT_MENU_SELECT_ALL);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            item(menu, 0, TextCommand::Delete, ui_labels::TEXT_MENU_DELETE);
            AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());
            let can_remove = self.removable_pages().is_some();
            AppendMenuW(menu, MF_STRING | enabled(can_remove), REMOVE_PAGE_MENU_ID as usize, wide(ui_labels::ALBUM_REMOVE_PAGE).as_ptr());
            AppendMenuW(menu, MF_STRING, EXPORT_MENU_ID as usize, wide(ui_labels::ALBUM_EXPORT).as_ptr());
            let (x, y) = nwg::GlobalCursor::position();
            let owner = self.canvas_frame.handle.hwnd().unwrap_or(std::ptr::null_mut());
            let chosen = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, x, y, 0, owner, std::ptr::null());
            // Destroys the submenus with it.
            DestroyMenu(menu);
            chosen as u32
        };
        self.refocus_text_edit();
        if command == EXPORT_MENU_ID {
            self.export_album();
        } else if command == REMOVE_PAGE_MENU_ID {
            self.remove_shown_pages();
        } else if let Some(command) = album_text::command_for_id(command) {
            self.text_command(command);
        }
    }

    /// Carries out a context-menu command or formatting key on the selected text area.
    fn text_command(&self, command: TextCommand) {
        use winapi::um::winuser::{SendMessageW, EM_SETSEL, WM_COPY, WM_CUT, WM_PASTE};
        let Some(id) = self.selected_text.get() else { return };
        let edit = self.shown_edit().filter(|_| self.editing_text.get() == Some(id));
        let send = |msg: u32, w: usize, l: isize| {
            if let Some(edit) = edit {
                unsafe {
                    SendMessageW(edit, msg, w, l);
                }
            }
        };
        match command {
            TextCommand::Font => self.choose_text_font(id),
            TextCommand::Color => self.choose_text_color(id),
            TextCommand::Background => self.choose_text_background(id),
            TextCommand::Cut => send(WM_CUT, 0, 0),
            TextCommand::Copy => send(WM_COPY, 0, 0),
            TextCommand::Paste => send(WM_PASTE, 0, 0),
            TextCommand::SelectAll => send(EM_SETSEL as u32, 0, -1),
            TextCommand::Delete => self.delete_text_area(id),
            TextCommand::Size(_) | TextCommand::Align(_) | TextCommand::Bold | TextCommand::Italic | TextCommand::Underline => {
                let Some(area) = self.text_area(id) else { return };
                self.save_text_area(album_text::apply_format(&area, command));
                self.refresh_text_edit();
            }
        }
    }

    /// Font...: the standard Windows Font dialog, starting at the text area's font, size,
    /// style, underline and colour; OK saves what was chosen.
    fn choose_text_font(&self, id: i64) {
        use winapi::um::commdlg::{ChooseFontW, CF_EFFECTS, CF_INITTOLOGFONTSTRUCT, CF_NOVERTFONTS, CF_SCREENFONTS, CHOOSEFONTW};
        use winapi::um::wingdi::{GetDeviceCaps, FW_BOLD, FW_NORMAL, FW_SEMIBOLD, LOGFONTW, LOGPIXELSY};
        let Some(area) = self.text_area(id) else { return };
        let dpi = unsafe {
            let dc = winapi::um::winuser::GetDC(std::ptr::null_mut());
            let dpi = GetDeviceCaps(dc, LOGPIXELSY);
            winapi::um::winuser::ReleaseDC(std::ptr::null_mut(), dc);
            dpi.max(1)
        };
        let mut lf: LOGFONTW = unsafe { std::mem::zeroed() };
        lf.lfHeight = -((area.font_size_pt * dpi as f64 / 72.0).round() as i32);
        lf.lfWeight = if area.bold { FW_BOLD } else { FW_NORMAL };
        lf.lfItalic = area.italic as u8;
        lf.lfUnderline = area.underline as u8;
        for (to, from) in lf.lfFaceName.iter_mut().zip(area.font_face.encode_utf16().take(31)) {
            *to = from;
        }
        let mut cf: CHOOSEFONTW = unsafe { std::mem::zeroed() };
        cf.lStructSize = std::mem::size_of::<CHOOSEFONTW>() as u32;
        cf.hwndOwner = self.window.handle.hwnd().unwrap_or(std::ptr::null_mut());
        cf.lpLogFont = &mut lf;
        cf.Flags = CF_SCREENFONTS | CF_INITTOLOGFONTSTRUCT | CF_EFFECTS | CF_NOVERTFONTS;
        cf.rgbColors = album_designs::rgb_to_colorref(area.color);
        self.text_dialog_open.set(true);
        let chosen = unsafe { ChooseFontW(&mut cf) } != 0;
        self.text_dialog_open.set(false);
        if chosen {
            let face_len = lf.lfFaceName.iter().position(|c| *c == 0).unwrap_or(lf.lfFaceName.len());
            let face = String::from_utf16_lossy(&lf.lfFaceName[..face_len]);
            self.save_text_area(TextAreaRecord {
                font_face: if face.is_empty() { area.font_face.clone() } else { face },
                font_size_pt: album_text::points_from_tenths(cf.iPointSize),
                bold: lf.lfWeight >= FW_SEMIBOLD,
                italic: lf.lfItalic != 0,
                underline: lf.lfUnderline != 0,
                color: album_designs::colorref_to_rgb(cf.rgbColors),
                ..area
            });
            self.refresh_text_edit();
        }
        self.refocus_text_edit();
    }

    /// Text Color...: the standard Windows colour dialog, starting at the text's colour.
    fn choose_text_color(&self, id: i64) {
        use winapi::um::commdlg::{ChooseColorW, CHOOSECOLORW, CC_FULLOPEN, CC_RGBINIT};
        let Some(area) = self.text_area(id) else { return };
        let mut custom = *self.custom_colors.borrow();
        let mut cc: CHOOSECOLORW = unsafe { std::mem::zeroed() };
        cc.lStructSize = std::mem::size_of::<CHOOSECOLORW>() as u32;
        cc.hwndOwner = self.window.handle.hwnd().unwrap_or(std::ptr::null_mut());
        cc.rgbResult = album_designs::rgb_to_colorref(area.color);
        cc.lpCustColors = custom.as_mut_ptr();
        cc.Flags = CC_RGBINIT | CC_FULLOPEN;
        self.text_dialog_open.set(true);
        let chosen = unsafe { ChooseColorW(&mut cc) } != 0;
        self.text_dialog_open.set(false);
        *self.custom_colors.borrow_mut() = custom;
        if chosen {
            self.save_text_area(TextAreaRecord { color: album_designs::colorref_to_rgb(cc.rgbResult), ..area });
            self.refresh_text_edit();
        }
        self.refocus_text_edit();
    }

    /// Background...: the Background dialog (colour, opacity and margin) for text area `id`,
    /// centred on the album window. Typing ends first, as for Export; one dialog at a time.
    fn choose_text_background(&self, id: i64) {
        if self.background_dialog.borrow().is_some() {
            return;
        }
        self.end_text_edit();
        let Some(area) = self.text_area(id) else { return };
        let initial = text_background_modal::TextBackground { color: area.background_color, alpha: area.background_alpha, margin_mm: area.margin_mm };
        let (x, y) = self.window.position();
        let (w, h) = self.window.size();
        let center = (x + w as i32 / 2, y + h as i32 / 2);
        let handle = text_background_modal::open(initial, (area.width_mm, area.height_mm), *self.custom_colors.borrow(), center, self.background_notice.sender());
        *self.background_dialog.borrow_mut() = Some((handle, id));
    }

    /// The Background dialog closed: OK saves the background and margin on the text area (as
    /// it is now); either way the Color dialog's custom colours are kept.
    fn text_background_closed(&self) {
        let Some((handle, id)) = self.background_dialog.borrow_mut().take() else { return };
        let Ok((choice, custom)) = handle.join() else { return };
        *self.custom_colors.borrow_mut() = custom;
        let Some(choice) = choice else { return };
        let Some(area) = self.text_area(id) else { return };
        self.save_text_area(TextAreaRecord { background_color: choice.color, background_alpha: choice.alpha, margin_mm: choice.margin_mm, ..area });
    }

    /// A brush of `rgb` for the open edit box's background, made once per colour.
    fn edit_background_brush(&self, rgb: u32) -> winapi::shared::windef::HBRUSH {
        if let Some((made_for, brush)) = self.edit_bk_brush.get() {
            if made_for == rgb {
                return brush;
            }
            unsafe {
                winapi::um::wingdi::DeleteObject(brush as _);
            }
        }
        let brush = unsafe { winapi::um::wingdi::CreateSolidBrush(album_designs::rgb_to_colorref(rgb)) };
        self.edit_bk_brush.set(Some((rgb, brush)));
        brush
    }

    /// The shown page/spread's text areas, furthest back first: each one's text in its font,
    /// turned with the area, inside a dotted guide outline (solid while selected); the one being
    /// typed in is left to its edit box. While Add Text Area draws, the rubber band; while
    /// turning, the centre and a dotted guide line to the cursor.
    fn draw_text_areas(&self, dc: HDC, layout: &CanvasLayout, first_page: i64) {
        use winapi::um::wingdi::{PS_DOT, PS_SOLID};
        let origin = album_designs::design_origin_px(layout);
        let to_px = |p: album_designs::Point| {
            let (x, y) = album_designs::mm_to_px(origin, layout.scale, p);
            (x.round() as i32, y.round() as i32)
        };
        let tool = self.text_tool.get();
        let live = match tool {
            Tool::Moving { id, current, .. } | Tool::Rotating { id, current, .. } => Some((id, current)),
            _ => None,
        };
        let areas = self.text_areas.borrow();
        for area in album_text::text_on_page(&areas, first_page) {
            let g = match live {
                Some((id, current)) if id == area.id => current,
                _ => album_text::text_geom(area),
            };
            if album_text::has_background(area) {
                let corners: Vec<(i32, i32)> = g.corners().into_iter().map(to_px).collect();
                fill_polygon_alpha(dc, &corners, area.background_color, area.background_alpha);
            }
            // The one being typed in shows its text in the edit box.
            if self.editing_text.get() == Some(area.id) {
                continue;
            }
            if !area.text.is_empty() {
                draw_turned_text(dc, area, &g, origin, layout.scale);
            }
            let outline: Vec<(i32, i32)> = g.corners().into_iter().map(to_px).collect();
            let selected = self.selected_text.get() == Some(area.id) || live.is_some_and(|(id, _)| id == area.id);
            let style = if selected { PS_SOLID } else { PS_DOT };
            with_pen_style(dc, TEXT_GUIDE_COLOR, 1, style as i32, || polygon(dc, &outline));
        }
        match tool {
            Tool::Drawing { anchor, corner } => {
                let (a, b) = (to_px(anchor), to_px(corner));
                with_pen_style(dc, TEXT_GUIDE_COLOR, 1, PS_DOT as i32, || polygon(dc, &[a, (b.0, a.1), b, (a.0, b.1)]));
            }
            Tool::Rotating { current, cursor, .. } => {
                let (c, p) = (to_px(current.center), to_px(cursor));
                with_pen_style(dc, TEXT_GUIDE_COLOR, 1, PS_DOT as i32, || line(dc, c, p));
                with_pen_style(dc, TEXT_GUIDE_COLOR, 2, PS_SOLID as i32, || polygon(dc, &[(c.0 - 2, c.1 - 2), (c.0 + 2, c.1 - 2), (c.0 + 2, c.1 + 2), (c.0 - 2, c.1 + 2)]));
            }
            _ => {}
        }
    }
}

/// Fills the polygon `points` (canvas pixels) with `rgb` at opacity `alpha` (0–255). GDI fills
/// are opaque, so a see-through fill copies the part of `dc` under the polygon to a bitmap,
/// fills the polygon there, and blends the bitmap back at `alpha`: outside the polygon the
/// copy is what is already there, so only the polygon changes. Needs a memory DC (the canvas
/// paints into one).
fn fill_polygon_alpha(dc: HDC, points: &[(i32, i32)], rgb: u32, alpha: u8) {
    use winapi::um::wingdi::{AlphaBlend, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreatePolygonRgn, CreateSolidBrush, DeleteDC, DeleteObject, FillRgn, SelectObject, ALTERNATE, BLENDFUNCTION, SRCCOPY};
    if alpha == 0 || points.len() < 3 {
        return;
    }
    let left = points.iter().map(|p| p.0).min().unwrap_or(0);
    let top = points.iter().map(|p| p.1).min().unwrap_or(0);
    let right = points.iter().map(|p| p.0).max().unwrap_or(0) + 1;
    let bottom = points.iter().map(|p| p.1).max().unwrap_or(0) + 1;
    let (w, h) = (right - left, bottom - top);
    if w <= 0 || h <= 0 {
        return;
    }
    unsafe {
        let brush = CreateSolidBrush(album_designs::rgb_to_colorref(rgb));
        if alpha == 255 {
            let pts: Vec<winapi::shared::windef::POINT> = points.iter().map(|p| winapi::shared::windef::POINT { x: p.0, y: p.1 }).collect();
            let region = CreatePolygonRgn(pts.as_ptr(), pts.len() as i32, ALTERNATE as i32);
            FillRgn(dc, region, brush);
            DeleteObject(region as _);
        } else {
            let mem = CreateCompatibleDC(dc);
            let bitmap = CreateCompatibleBitmap(dc, w, h);
            let old = SelectObject(mem, bitmap as _);
            BitBlt(mem, 0, 0, w, h, dc, left, top, SRCCOPY);
            let pts: Vec<winapi::shared::windef::POINT> = points.iter().map(|p| winapi::shared::windef::POINT { x: p.0 - left, y: p.1 - top }).collect();
            let region = CreatePolygonRgn(pts.as_ptr(), pts.len() as i32, ALTERNATE as i32);
            FillRgn(mem, region, brush);
            DeleteObject(region as _);
            let blend = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: 0 };
            AlphaBlend(dc, left, top, w, h, mem, 0, 0, w, h, blend);
            SelectObject(mem, old);
            DeleteObject(bitmap as _);
            DeleteDC(mem);
        }
        DeleteObject(brush as _);
    }
}

/// Draws `area`'s text inside its geometry `g` (turned with it), laid out as the edit box lays
/// it out — inside its margin — in its font and colour.
fn draw_turned_text(dc: HDC, area: &TextAreaRecord, g: &Geom, origin: album_designs::Point, scale: f64) {
    use winapi::um::wingdi::{DeleteObject, ModifyWorldTransform, SelectObject, SetBkMode, SetGraphicsMode, SetTextColor, SetWorldTransform, GM_ADVANCED, MWT_IDENTITY, TRANSPARENT, XFORM};
    let (cx, cy) = album_designs::mm_to_px(origin, scale, g.center);
    let (w, h) = (g.size.0 * scale, g.size.1 * scale);
    let (sin, cos) = g.rotation_deg.to_radians().sin_cos();
    let wide: Vec<u16> = album_text::to_edit_text(&area.text).encode_utf16().collect();
    let font = album_text::create_font(area, scale);
    unsafe {
        let old_mode = SetGraphicsMode(dc, GM_ADVANCED as i32);
        // Turn about the area's centre, clockwise on screen (as `Geom::corners`).
        let turn = XFORM {
            eM11: cos as f32,
            eM12: sin as f32,
            eM21: -sin as f32,
            eM22: cos as f32,
            eDx: (cx - cx * cos + cy * sin) as f32,
            eDy: (cy - cx * sin - cy * cos) as f32,
        };
        SetWorldTransform(dc, &turn);
        let old_font = SelectObject(dc, font as _);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, album_designs::rgb_to_colorref(area.color));
        let (bx, by, bw, bh) = album_text::text_box_mm(&album_text::with_text_geom(area, *g));
        let left = (cx - w / 2.0 + bx * scale).round() as i32;
        let top = (cy - h / 2.0 + by * scale).round() as i32;
        let mut rect = winapi::shared::windef::RECT { left, top, right: left + (bw * scale).round() as i32, bottom: top + (bh * scale).round() as i32 };
        winapi::um::winuser::DrawTextW(dc, wide.as_ptr(), wide.len() as i32, &mut rect, album_text::draw_text_flags(TextAlign::from_key(&area.align)));
        SelectObject(dc, old_font);
        DeleteObject(font as _);
        ModifyWorldTransform(dc, std::ptr::null(), MWT_IDENTITY as u32);
        SetGraphicsMode(dc, old_mode);
    }
}

/// A window's text.
fn window_text(hwnd: HWND) -> String {
    use winapi::um::winuser::{GetWindowTextLengthW, GetWindowTextW};
    unsafe {
        let len = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut buffer = vec![0u16; len + 1];
        let copied = GetWindowTextW(hwnd, buffer.as_mut_ptr(), buffer.len() as i32).max(0) as usize;
        String::from_utf16_lossy(&buffer[..copied])
    }
}

fn set_window_text(hwnd: HWND, text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        winapi::um::winuser::SetWindowTextW(hwnd, wide.as_ptr());
    }
}

/// A Ctrl+drag of a placed photo: its area and page/spread, where the drag began (canvas
/// pixels) and the crop it began with.
#[derive(Debug, Clone, Copy, PartialEq)]
struct PhotoPan {
    area: i64,
    first_page: i64,
    start_px: (i32, i32),
    start: album_designs::Crop,
}

/// The shown page/spread, as `AlbumView::here` works it out.
struct Here {
    album: AlbumRecord,
    spread: Spread,
    /// Whether the canvas lays out two page slots (as `canvas_layout`'s `double_sided`).
    double_sided: bool,
    kind: DesignKind,
    first_page: i64,
    page_mm: (f64, f64),
    design: Option<DesignRecord>,
}

/// A design's name in the strip and the status line (its stored, renamable name).
pub fn design_label(designs: &[DesignRecord], id: i64) -> String {
    designs.iter().find(|d| d.id == id).map(|d| d.name.clone()).unwrap_or_default()
}

/// Reads a NUL-terminated UTF-16 string.
///
/// # Safety
/// `text` must point to a NUL-terminated UTF-16 string.
unsafe fn wide_to_string(text: *const u16) -> String {
    let mut len = 0;
    while *text.add(len) != 0 {
        len += 1;
    }
    String::from_utf16_lossy(std::slice::from_raw_parts(text, len))
}

/// The status line's description of the design in use.
pub fn design_status_text(label: &str, areas: usize, uses: usize) -> String {
    let areas = if areas == 1 { "1 photo area".to_string() } else { format!("{areas} photo areas") };
    let uses = if uses == 1 { "1 page/spread".to_string() } else { format!("{uses} pages/spreads") };
    format!("{label}: {areas}, used by {uses}")
}

/// Delete Design's confirmation: a design shared by several pages/spreads is gone from all,
/// and they switch to `default_label`, the default design of its kind.
pub fn delete_design_prompt(label: &str, uses: usize, default_label: &str) -> String {
    match uses {
        0 => format!("Delete {label} and its photo areas? No page or spread uses it."),
        1 => format!("Delete {label} and its photo areas? The page/spread that uses it will use {default_label} instead."),
        n => format!("Delete {label} and its photo areas? The {n} pages/spreads that use it will use {default_label} instead."),
    }
}

/// Draws a design's thumbnail for the Designs strip: its pages (white, red margin guides) on
/// the workspace colour, with its photo areas as green outlines — or, for New Design, a "+".
/// The caller owns (and deletes) the returned bitmap.
fn render_thumbnail(kind: DesignKind, page_mm: (f64, f64), margin_mm: f64, areas: &[DesignAreaRecord], is_new: bool) -> winapi::shared::windef::HBITMAP {
    use winapi::um::wingdi::{CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, SelectObject, PS_SOLID};
    use winapi::um::winuser::{GetDC, ReleaseDC, COLOR_APPWORKSPACE, COLOR_BTNSHADOW, COLOR_WINDOW};
    unsafe {
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let bitmap = CreateCompatibleBitmap(screen, THUMB_W, THUMB_H);
        ReleaseDC(std::ptr::null_mut(), screen);
        let old = SelectObject(mem, bitmap as _);
        fill(mem, PxRect { left: 0, top: 0, right: THUMB_W, bottom: THUMB_H }, sys_brush(COLOR_APPWORKSPACE));
        let (scale, pages) = album_designs::thumbnail_layout(kind, page_mm, (THUMB_W, THUMB_H));
        let origin = pages.first().map_or((0.0, 0.0), |p| (p.left as f64, p.top as f64));
        for layer in album_designs::CANVAS_PAINT_ORDER {
            match layer {
                CanvasLayer::Pages => {
                    for page in &pages {
                        fill(mem, *page, sys_brush(COLOR_WINDOW));
                        frame(mem, *page, sys_brush(COLOR_BTNSHADOW));
                    }
                }
                CanvasLayer::Areas => draw_thumbnail_areas(mem, origin, scale, areas, is_new),
                // Text areas belong to the album's pages, not to its designs.
                CanvasLayer::Text => {}
                CanvasLayer::SafeMargin => {
                    for page in &pages {
                        let safe = album_layout::margin_rect(*page, margin_mm, scale);
                        with_pen_style(mem, MARGIN_COLOR, 1, PS_SOLID as i32, || {
                            line(mem, (page.left, safe.top), (page.right, safe.top));
                            line(mem, (page.left, safe.bottom - 1), (page.right, safe.bottom - 1));
                            line(mem, (safe.left, page.top), (safe.left, page.bottom));
                            line(mem, (safe.right - 1, page.top), (safe.right - 1, page.bottom));
                        });
                    }
                }
            }
        }
        SelectObject(mem, old);
        DeleteDC(mem);
        bitmap
    }
}

/// A thumbnail's areas (borders and outlines), or the "+" of New Design.
fn draw_thumbnail_areas(mem: HDC, origin: album_designs::Point, scale: f64, areas: &[DesignAreaRecord], is_new: bool) {
    use winapi::um::wingdi::PS_SOLID;
    unsafe {
        if is_new {
            let (cx, cy) = (THUMB_W / 2, THUMB_H / 2);
            let text_color = winapi::um::winuser::GetSysColor(winapi::um::winuser::COLOR_BTNTEXT);
            let rgb = ((text_color & 0xFF) as u8, ((text_color >> 8) & 0xFF) as u8, ((text_color >> 16) & 0xFF) as u8);
            with_pen_style(mem, rgb, 2, PS_SOLID as i32, || {
                line(mem, (cx - 10, cy), (cx + 11, cy));
                line(mem, (cx, cy - 10), (cx, cy + 11));
            });
        } else {
            let to_px = |p: album_designs::Point| {
                let (x, y) = album_designs::mm_to_px(origin, scale, p);
                (x.round() as i32, y.round() as i32)
            };
            let geoms: Vec<(i64, Geom)> = areas.iter().map(|a| (a.id, album_designs::geom(a))).collect();
            let radii = |area: &DesignAreaRecord| design_radii(&geoms, area, &album_designs::geom(area));
            for area in album_designs::paint_order(areas) {
                fill_border(mem, &album_designs::geom(area), area, radii(area), &to_px);
            }
            with_pen_style(mem, AREA_COLOR, 1, PS_SOLID as i32, || {
                for area in album_designs::paint_order(areas) {
                    let outline: Vec<(i32, i32)> = album_designs::rounded_outline(&album_designs::geom(area), radii(area))
                        .into_iter()
                        .map(|p| {
                            let (x, y) = album_designs::mm_to_px(origin, scale, p);
                            (x.round() as i32, y.round() as i32)
                        })
                        .collect();
                    polygon(mem, &outline);
                }
            });
        }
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
    with_pen_style(dc, color, 1, winapi::um::wingdi::PS_SOLID as i32, draw)
}

/// Like `with_pen`, with a given width and pen style (`PS_DOT` needs a width of 1).
fn with_pen_style(dc: HDC, color: (u8, u8, u8), width: i32, style: i32, draw: impl FnOnce()) {
    use winapi::um::wingdi::{CreatePen, DeleteObject, SelectObject, RGB};
    unsafe {
        let pen = CreatePen(style, width, RGB(color.0, color.1, color.2));
        let old = SelectObject(dc, pen as _);
        draw();
        SelectObject(dc, old);
        DeleteObject(pen as _);
    }
}

/// One resize handle centred on `at`: a `HANDLE_PX` square, white with a dark frame.
fn draw_handle(dc: HDC, at: (i32, i32)) {
    use winapi::um::wingdi::{CreateSolidBrush, DeleteObject, RGB};
    let half = HANDLE_PX / 2;
    let rect = winapi::shared::windef::RECT { left: at.0 - half, top: at.1 - half, right: at.0 - half + HANDLE_PX, bottom: at.1 - half + HANDLE_PX };
    unsafe {
        let fill = CreateSolidBrush(RGB(255, 255, 255));
        let frame = CreateSolidBrush(RGB(64, 64, 64));
        winapi::um::winuser::FillRect(dc, &rect, fill);
        winapi::um::winuser::FrameRect(dc, &rect, frame);
        DeleteObject(fill as _);
        DeleteObject(frame as _);
    }
}

fn line(dc: HDC, from: (i32, i32), to: (i32, i32)) {
    unsafe {
        winapi::um::wingdi::MoveToEx(dc, from.0, from.1, std::ptr::null_mut());
        winapi::um::wingdi::LineTo(dc, to.0, to.1);
    }
}

/// Each page's number in the workspace beside it (outside a left page, outside a right page),
/// level with the page's bottom edge, in the window-text colour.
fn draw_page_numbers(dc: HDC, layout: &CanvasLayout, double_sided: bool) {
    use winapi::um::wingdi::{GetStockObject, SelectObject, SetBkMode, SetTextAlign, SetTextColor, DEFAULT_GUI_FONT, TA_BOTTOM, TA_LEFT, TA_RIGHT, TRANSPARENT};
    unsafe {
        SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT as i32));
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, winapi::um::winuser::GetSysColor(winapi::um::winuser::COLOR_WINDOWTEXT));
        for label in album_layout::page_number_labels(layout, double_sided) {
            let horizontal = match label.side {
                album_layout::NumberSide::Left => TA_RIGHT,
                album_layout::NumberSide::Right => TA_LEFT,
            };
            let old = SetTextAlign(dc, horizontal | TA_BOTTOM);
            text(dc, label.x, label.bottom, &label.text);
            SetTextAlign(dc, old);
        }
    }
}

/// A closed outline through `points`.
fn polygon(dc: HDC, points: &[(i32, i32)]) {
    for (i, from) in points.iter().enumerate() {
        line(dc, *from, points[(i + 1) % points.len()]);
    }
}

fn text(dc: HDC, x: i32, y: i32, s: &str) {
    let wide: Vec<u16> = s.encode_utf16().collect();
    unsafe {
        winapi::um::wingdi::TextOutW(dc, x, y, wide.as_ptr(), wide.len() as i32);
    }
}

/// Drops every cached decode of photo `key` (one per size bucket), keeping other photos'.
fn forget_photo<T>(cache: &mut HashMap<(String, u32), T>, key: &str) {
    cache.retain(|(cached, _), _| cached != key);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forget_photo_drops_only_that_photos_decodes() {
        let mut cache: HashMap<(String, u32), u8> = HashMap::new();
        cache.insert(("a".into(), 256), 1);
        cache.insert(("a".into(), 1024), 2);
        cache.insert(("b".into(), 256), 3);

        forget_photo(&mut cache, "a");

        assert_eq!(cache.len(), 1);
        assert!(cache.contains_key(&("b".to_string(), 256)));
    }

    #[test]
    fn a_new_album_is_named_after_its_collection() {
        assert_eq!(default_album_name("Trip to Rome"), "Trip to Rome Album");
        assert_eq!(default_album_name(" Rome "), "Rome Album");
    }

    #[test]
    fn the_padlock_shows_a_closed_or_open_lock_or_words_without_the_icon_font() {
        assert_eq!(lock_button_text(true, true), "\u{E72E}");
        assert_eq!(lock_button_text(false, true), "\u{E785}");
        assert_eq!(lock_button_text(true, false), "Locked");
        assert_eq!(lock_button_text(false, false), "Unlocked");
        assert!(lock_button_tooltip(true).contains("unlock"));
        assert!(lock_button_tooltip(false).starts_with("Lock"));
    }

    #[test]
    fn the_unlock_warning_names_the_risk_and_asks() {
        assert!(UNLOCK_WARNING.contains("designs"));
        assert!(UNLOCK_WARNING.contains("damage"));
        assert!(UNLOCK_WARNING.ends_with('?'));
    }

    fn design(id: i64, kind: &str, name: &str) -> DesignRecord {
        DesignRecord { id, album_id: 1, kind: kind.into(), name: name.into(), ..Default::default() }
    }

    #[test]
    fn a_design_is_labelled_with_its_name() {
        let designs = vec![design(4, "spread", "Default Spread"), design(9, "page", "Beach"), design(12, "spread", "Design 3")];
        assert_eq!(design_label(&designs, 9), "Beach");
        assert_eq!(design_label(&designs, 12), "Design 3");
        assert_eq!(design_label(&designs, 99), "");
    }

    #[test]
    fn the_design_status_counts_areas_and_uses() {
        assert_eq!(design_status_text("Design 2", 1, 1), "Design 2: 1 photo area, used by 1 page/spread");
        assert_eq!(design_status_text("Design 2", 3, 2), "Design 2: 3 photo areas, used by 2 pages/spreads");
    }

    #[test]
    fn delete_design_says_how_many_pages_lose_it() {
        assert!(delete_design_prompt("Design 1", 0, "Default Page").contains("No page or spread uses it"));
        assert!(delete_design_prompt("Design 1", 1, "Default Page").contains("The page/spread that uses it will use Default Page instead"));
        assert!(delete_design_prompt("Beach", 3, "Default Spread").contains("The 3 pages/spreads that use it will use Default Spread instead"));
    }

    #[test]
    fn the_pick_label_names_the_area_and_its_pages() {
        assert_eq!(pick_label_text("photo area B", Spread { left: Some(2), right: Some(3) }), "photo area B on pages 2\u{2013}3");
        assert_eq!(pick_label_text("photo area A", Spread { left: None, right: Some(1) }), "photo area A on page 1");
    }

    #[test]
    fn file_names_are_taken_from_either_separator() {
        assert_eq!(file_name("2024\\Rome\\IMG_1.CR2"), "IMG_1.CR2");
        assert_eq!(file_name("a/b.jpg"), "b.jpg");
        assert_eq!(file_name("c.jpg"), "c.jpg");
    }

    #[test]
    fn every_ruler_tick_kind_has_a_distinct_length() {
        assert!(tick_length(TickKind::Centimetre) > tick_length(TickKind::HalfCentimetre));
        assert!(tick_length(TickKind::HalfCentimetre) > tick_length(TickKind::Millimetre));
    }
}

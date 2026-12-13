use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::stretch::geometry::{Rect, Size};
use nwg::stretch::style::{AlignItems, Dimension as D, FlexDirection};
use nwg::NativeUi;

use crate::color_correction;
use crate::context_tabs;
use crate::db;
use crate::db::models::{CollectionRecord, ImageRecord};
use crate::explorer;
use crate::image_cache::ImageCache;
use crate::image_viewer_shortcuts::{self, ViewerAction};
use crate::keyboard;
use crate::panel_background;
use crate::ui_labels;
use crate::ui_layout::{after, below, set_multiline_text, set_status_bar_visible, system_face_color, uniform};

/// How many decoded/fitted bitmaps the Image Viewer keeps around at once: the current photo
/// plus every photo `prefetch_targets` looks ahead/behind to. Sized to exactly fit that set (see
/// `prefetch_targets`) so a normal Prev/Next sequence never evicts a photo the user is about to
/// land on.
const IMAGE_CACHE_CAPACITY: usize = 5;

/// Height of the toolbar row along the top, and of the buttons inside it.
const TOOLBAR_HEIGHT: f32 = 36.0;
const TOOLBAR_BUTTON_HEIGHT: f32 = 26.0;
/// Gap between two toolbar controls, and the wider gap separating groups of them.
const TOOLBAR_GAP: f32 = 4.0;
const TOOLBAR_GROUP_GAP: f32 = 16.0;
/// Width of the Prev/Next buttons.
const NAV_BUTTON_WIDTH: f32 = 70.0;
/// Width of the Toggle RAW button, wider than Prev/Next since its label is longer.
const TOGGLE_RAW_BUTTON_WIDTH: f32 = 100.0;
/// Width of the Rotate and Delete buttons.
const COMMAND_BUTTON_WIDTH: f32 = 80.0;
/// Width of the "Image Nr:" label, next to Prev/Next.
const IMAGE_NR_LABEL_WIDTH: f32 = 80.0;
/// Width of the square-ish Pop Out/Dock icon button at the toolbar's right end.
const DOCK_BUTTON_WIDTH: f32 = 32.0;
/// Width of the Image Nr input box — just enough digits for a large project's photo count.
const IMAGE_NR_INPUT_WIDTH: f32 = 56.0;

/// Fixed width of the right-hand Properties pane, and its inner padding.
const PROPERTIES_WIDTH: f32 = 260.0;
const PANE_PADDING: f32 = 8.0;
/// Height of a section header ("PHOTO"/"ADJUST"/"COLLECTIONS"), of one control row, the gap
/// between rows, and the larger gap separating two sections.
const HEADER_HEIGHT: f32 = 22.0;
const ROW_HEIGHT: f32 = 26.0;
const ROW_GAP: f32 = 4.0;
const SECTION_GAP: f32 = 14.0;
/// Height of the PHOTO section's multi-line details label (`photo_summary`'s lines).
const PHOTO_INFO_HEIGHT: f32 = 140.0;
/// Width of the "Blend:" label and of the percentage readout after the trackbar.
const BLEND_LABEL_WIDTH: f32 = 42.0;
const BLEND_VALUE_LABEL_WIDTH: f32 = 40.0;

/// Everything one viewing session needs, preloaded by `App::open_viewer_with_images` and handed
/// to `ImageViewer::load`. `linked_images` maps a displayed photo's own `key` to its linked
/// RAW/compressed counterpart (the Toggle RAW button's data source, see `record_to_display`);
/// `collections` is every collection in the project (one toggle button each) and `membership`
/// maps a displayed photo's `key` to the collection ids it belongs to. `db_path` is used only
/// when a collection toggle is clicked (see `toggle_collection`). `viewing_collection` is
/// `Some(collection_id)` for a collection-scoped session (`App::open_collection_viewer`), which
/// gates `persist_current_image`.
pub struct ViewerSession {
    pub title: String,
    pub images: Vec<ImageRecord>,
    pub linked_images: HashMap<String, ImageRecord>,
    pub start_index: usize,
    pub source_dir: PathBuf,
    pub collections: Vec<CollectionRecord>,
    pub membership: HashMap<String, HashSet<i64>>,
    pub db_path: PathBuf,
    pub viewing_collection: Option<i64>,
}

/// What the viewer tells its owner (`App`), which owns docking: the viewer only reports, and
/// `App` moves it in or out of the main window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewerEvent {
    /// File > Close / Ctrl+W / the floating window's close box: the viewer has hidden itself.
    Closed,
    /// The Pop Out / Dock button, or the Image menu's Pop Out / the viewer's View > Dock.
    ToggleDock,
    /// The floating window is being dragged (`WM_MOVING`) — time to show/hide the dock preview.
    Moving,
    /// The drag ended (`WM_EXITSIZEMOVE`) — dock if it was released over the dock area.
    MoveEnded,
    /// A key the viewer has no use for (e.g. Ctrl+S), forwarded so the main window's own
    /// accelerators still work while the docked viewer has focus.
    UnhandledKey(u32),
    /// Select (only enabled while picking a photo for the album): the shown photo
    /// (`current_image_key`) goes into the album's pending photo area.
    Selected,
    /// The status line (`status_line`) changed — a docked viewer has no status bar of its own,
    /// so the main window shows it instead.
    StatusChanged,
    /// A photo's stored rotation or color correction (Auto Correct / Blend) was just saved —
    /// carries its image key, so an open album can redraw that photo.
    ImageEdited(String),
}

/// The callback `create` installs; an `Rc` so it can be cloned out of its `RefCell` before
/// being called (the owner may call straight back into the viewer).
pub type ViewerListener = Rc<dyn Fn(ViewerEvent)>;

pub use image_viewer_ui::ImageViewerUi;

thread_local! {
    /// The viewer window's handle once `create` has built it — read by the main message loop
    /// (`keyboard::run_message_loop`) to scope dialog navigation to the viewer.
    static VIEWER_HWND: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The viewer's window, if it has been created on this thread.
pub fn viewer_hwnd() -> Option<winapi::shared::windef::HWND> {
    let raw = VIEWER_HWND.with(|cell| cell.get());
    (raw != 0).then_some(raw as winapi::shared::windef::HWND)
}

/// Builds the (single, reused) Image Viewer on the calling (main) thread, hidden and floating.
/// `App` then docks it and `load`s a session into it. `owner` becomes its owner window, so a
/// floating viewer stays above the main window and minimizes with it.
///
/// Runs on the main thread, not its own: a docked viewer is a child window of the main window,
/// which a cross-thread parent/child pair would make fragile (attached input queues). The
/// viewer's own message-loop needs (Left/Right/Enter reaching `OnKeyPress`) are handled by the
/// shared `keyboard::run_message_loop`.
pub fn create(owner: &nwg::Window, listener: ViewerListener) -> Rc<ImageViewerUi> {
    let viewer = Rc::new(ImageViewer::build_ui(Default::default()).expect("Failed to build the Image Viewer window"));
    *viewer.listener.borrow_mut() = Some(listener);
    if let (Some(hwnd), Some(owner)) = (viewer.window.handle.hwnd(), owner.handle.hwnd()) {
        unsafe {
            winapi::um::winuser::SetWindowLongPtrW(hwnd, winapi::um::winuser::GWLP_HWNDPARENT, owner as isize);
        }
        VIEWER_HWND.with(|cell| cell.set(hwnd as usize));
    }
    ImageViewer::setup(&viewer);
    viewer
}

#[derive(Default, NwgUi)]
pub struct ImageViewer {
    images: RefCell<Vec<ImageRecord>>,
    /// While the album is picking a photo for one of its photo areas (`set_pick_mode`): what
    /// for, e.g. "photo area B on pages 2–3". Select is enabled only then.
    pick_for: RefCell<Option<String>>,
    /// Every displayed photo's linked RAW/compressed counterpart, keyed by the photo's own
    /// `key` (`images[i].key`) — populated once at open time by `App::open_image_viewer`. See
    /// `record_to_display`.
    linked_images: RefCell<HashMap<String, ImageRecord>>,
    source_dir: RefCell<PathBuf>,
    current_index: RefCell<usize>,
    /// Whether the Toggle RAW button's counterpart view is active for `current_index`. Reset to
    /// `false` on every Prev/Next, so a toggled RAW view never silently carries over to the
    /// next photo.
    showing_counterpart: RefCell<bool>,
    /// Decoded/fitted bitmaps for recently-shown photos, keyed by `(index, showing_counterpart)`
    /// — capped at `IMAGE_CACHE_CAPACITY` (see `prefetch_targets`). `ImageFrame::set_bitmap`
    /// doesn't take ownership, it just points the control at whatever `Bitmap` is passed in, so
    /// the entry displayed right now must stay alive in here for as long as it's on screen; since
    /// `get` promotes it to most-recently-used on every `show_current_image` call, a plain
    /// Prev/Next sequence never evicts it.
    image_cache: RefCell<ImageCache<(usize, bool), nwg::Bitmap>>,
    /// Indices currently being decoded by a `schedule_prefetch` background thread, so a second
    /// thread is never spawned for the same photo while the first one is still running.
    prefetch_in_flight: RefCell<HashSet<usize>>,
    /// Sending half of the prefetch result channel, cloned into every background prefetch
    /// thread `schedule_prefetch` spawns. `None` until `setup` creates the channel.
    prefetch_tx: RefCell<Option<mpsc::Sender<PrefetchResult>>>,
    /// Receiving half of the same channel, drained by `apply_prefetch_results` on `OnNotice`.
    prefetch_rx: RefCell<Option<mpsc::Receiver<PrefetchResult>>>,
    /// The key of the photo `toggle_auto_correct`'s background thread is currently computing a
    /// correction for, if any — `None` when nothing is in flight. Per-key rather than a bool so
    /// navigating to a different photo while one computation is still running doesn't leave
    /// *that* photo's checkbox incorrectly disabled; see `refresh_auto_correct_button`.
    auto_correct_in_flight: RefCell<Option<String>>,
    /// Sending half of the auto-correct result channel, cloned into every
    /// `toggle_auto_correct` background thread. `None` until `setup` creates the channel.
    auto_correct_tx: RefCell<Option<mpsc::Sender<AutoCorrectResult>>>,
    /// Receiving half of the same channel, drained by `apply_auto_correct_results` on `OnNotice`.
    auto_correct_rx: RefCell<Option<mpsc::Receiver<AutoCorrectResult>>>,
    /// Keeps the `OnKeyPress`/`OnButtonClick` subclass hook from `setup` alive for the
    /// window's lifetime. See that method's doc comment for why a plain
    /// `#[nwg_events(OnKeyPress: ...)]` on `window` wouldn't be enough.
    key_press_handler: RefCell<Option<nwg::EventHandler>>,
    /// Every collection in the project, preloaded once at open time — the source list
    /// `build_collection_buttons` builds one toggle button from.
    collections: RefCell<Vec<CollectionRecord>>,
    /// A displayed photo's own `key` -> the collection ids it currently belongs to, preloaded
    /// once at open time and kept in sync locally by `toggle_collection` on every click (so a
    /// button's state never needs a fresh database read to redraw). Membership is a property
    /// of the *photo*, unlike `showing_counterpart` — it must never be reset on Prev/Next.
    membership: RefCell<HashMap<String, HashSet<i64>>>,
    /// The project database's absolute path — opened fresh (and briefly) by
    /// `toggle_collection` each time a collection button is actually clicked; nothing else in
    /// this viewer touches the database.
    db_path: RefCell<PathBuf>,
    /// `Some(collection_id)` when this session was opened on one particular collection
    /// (`App::open_collection_viewer`), `None` for an event-scoped session. Gates
    /// `persist_current_image`, since `collections.current_img` only applies to a
    /// collection-scoped session.
    viewing_collection: RefCell<Option<i64>>,
    /// One `(checkbox, collection_id)` pair per collection, built once by
    /// `build_collection_buttons` — `setup`'s click dispatch matches a clicked handle against
    /// this to know which collection to toggle, and `refresh_collection_buttons` iterates it
    /// to redraw checked state for the current photo.
    collection_buttons: RefCell<Vec<(nwg::CheckBox, i64)>>,
    /// The owner's callback (see `ViewerEvent`), installed once by `create`.
    listener: RefCell<Option<ViewerListener>>,
    /// The viewer's own UI wrapper, weakly — what `bind_key_handler`'s closure captures, so the
    /// hook can be re-bound by `load` (whose `&self` has no `Rc` to clone).
    self_weak: RefCell<std::rc::Weak<ImageViewerUi>>,
    /// Whether the viewer is currently docked in the main window (set by `App` via
    /// `set_docked`) — picks the Pop Out/Dock button's glyph and tooltip.
    docked: std::cell::Cell<bool>,
    /// The system icon font for `dock_button`'s glyph (`icon_font_family`), when installed.
    icon_font: RefCell<Option<nwg::Font>>,
    /// The current photo's status line (`status_text`) — shown in the viewer's own status bar
    /// while floating, and in the main window's while docked (`status_line`).
    status_line: RefCell<String>,

    #[nwg_resource]
    decoder: nwg::ImageDecoder,

    #[nwg_resource(family: "Segoe UI", size: 15, weight: 700)]
    header_font: nwg::Font,

    /// Declared before `window`: native-windows-derive would otherwise pass `window` as a
    /// `.parent(...)`, which `TooltipBuilder` doesn't have (see `App::tooltip`).
    #[nwg_control]
    tooltip: nwg::Tooltip,

    /// Built hidden and floating; `App` docks it into the main window and shows it. Its
    /// `WM_MOVING`/`WM_EXITSIZEMOVE` are watched by `bind_drag_handler` for drag-to-dock.
    #[nwg_control(size: (1000, 750), position: (250, 120), title: "", flags: "MAIN_WINDOW")]
    #[nwg_events(
        OnWindowClose: [ImageViewer::close],
        OnResize: [ImageViewer::on_resize],
    )]
    pub(crate) window: nwg::Window,

    /// Fires once per background prefetch decode that lands — see `schedule_prefetch`/
    /// `apply_prefetch_results`. Must be declared after `window`: native-windows-derive's
    /// auto-parent detection only looks *backward* through already-declared controls for one
    /// that can parent a child (see `AUTO_PARENT` in native-windows-derive's `ui.rs`), and a
    /// `Notice` with no parent found fails to build at all — `create`'s `.expect(...)` on
    /// `build_ui` would then panic the first time the viewer is opened.
    #[nwg_control]
    #[nwg_events(OnNotice: [ImageViewer::apply_prefetch_results])]
    prefetch_notice: nwg::Notice,

    /// Fires once per `toggle_auto_correct` background computation that lands — see
    /// `apply_auto_correct_results`. Same "declared after `window`" requirement as
    /// `prefetch_notice` above.
    #[nwg_control]
    #[nwg_events(OnNotice: [ImageViewer::apply_auto_correct_results])]
    auto_correct_notice: nwg::Notice,

    #[nwg_control(parent: window, text: ui_labels::VIEWER_FILE_MENU)]
    file_menu: nwg::Menu,

    #[nwg_control(parent: file_menu, text: ui_labels::VIEWER_FILE_CLOSE)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::close])]
    file_close: nwg::MenuItem,

    #[nwg_control(parent: window, text: ui_labels::VIEWER_EDIT_MENU)]
    edit_menu: nwg::Menu,

    #[nwg_control(parent: edit_menu, text: ui_labels::VIEWER_EDIT_METADATA)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::show_metadata])]
    edit_metadata: nwg::MenuItem,

    /// Resets the displayed photo's `corrected_date_taken` back to `date_taken`, undoing any
    /// per-directory shift a Set Time Correction run applied to it (`clear_time_correction`).
    /// No accelerator per `CLAUDE.md`: no Windows-standard key combination exists for this
    /// action, so mnemonic only.
    #[nwg_control(parent: edit_menu, text: ui_labels::VIEWER_EDIT_CLEAR_TIME_CORRECTION)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::clear_time_correction])]
    edit_clear_time_correction: nwg::MenuItem,

    #[nwg_control(parent: edit_menu)]
    edit_menu_sep: nwg::MenuSeparator,

    /// Menu twin of the toolbar's Rotate button. Mnemonic only — no Windows-standard
    /// accelerator exists for rotating.
    #[nwg_control(parent: edit_menu, text: ui_labels::VIEWER_EDIT_ROTATE)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::rotate_current_image])]
    edit_rotate: nwg::MenuItem,

    /// Menu twin of the toolbar's Delete button; the Delete key (the Windows-standard key for
    /// deleting the selection) already triggers it via `image_viewer_shortcuts::resolve`.
    #[nwg_control(parent: edit_menu, text: ui_labels::VIEWER_EDIT_DELETE)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::delete_current_image])]
    edit_delete: nwg::MenuItem,

    #[nwg_control(parent: edit_menu)]
    edit_menu_select_sep: nwg::MenuSeparator,

    /// Menu twin of the toolbar's Select; greyed out unless picking a photo for the album.
    #[nwg_control(parent: edit_menu, text: ui_labels::VIEWER_EDIT_SELECT, disabled: true)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::select])]
    edit_select: nwg::MenuItem,

    #[nwg_control(parent: window, text: ui_labels::VIEWER_VIEW_MENU)]
    view_menu: nwg::Menu,

    /// Menu twins of Prev/Next; Left/Right already navigate (`image_viewer_shortcuts::resolve`).
    #[nwg_control(parent: view_menu, text: ui_labels::VIEWER_VIEW_PREVIOUS)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::prev])]
    view_previous: nwg::MenuItem,

    #[nwg_control(parent: view_menu, text: ui_labels::VIEWER_VIEW_NEXT)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::next])]
    view_next: nwg::MenuItem,

    /// Focuses the Image Nr box with its text selected, ready to type a photo number — Ctrl+G
    /// is the Windows-standard "Go To" accelerator (e.g. Notepad's Edit > Go To).
    #[nwg_control(parent: view_menu, text: ui_labels::VIEWER_VIEW_GO_TO)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::go_to_image])]
    view_go_to: nwg::MenuItem,

    #[nwg_control(parent: view_menu)]
    view_menu_sep: nwg::MenuSeparator,

    /// Shows/hides the right-hand Properties pane, giving the photo the full window width.
    /// Mnemonic only — Windows has no standard accelerator for an application's own panes.
    #[nwg_control(parent: view_menu, text: ui_labels::VIEWER_VIEW_PROPERTIES_PANE, check: true)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::toggle_properties_pane])]
    view_properties_pane: nwg::MenuItem,

    #[nwg_control(parent: view_menu)]
    view_menu_dock_sep: nwg::MenuSeparator,

    /// Docks the floating viewer back into the main window — the menu twin of the Dock button,
    /// for keyboard access. Only reachable while floating, since a docked viewer has no menu bar
    /// (its commands then live in the main window's Image menu, which has Pop Out instead).
    /// Mnemonic only: Windows has no standard accelerator for docking.
    #[nwg_control(parent: view_menu, text: ui_labels::VIEWER_VIEW_DOCK)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::request_dock_toggle])]
    view_dock: nwg::MenuItem,

    #[nwg_control(parent: window, text: ui_labels::VIEWER_HELP_MENU)]
    help_menu: nwg::Menu,

    #[nwg_control(parent: help_menu, text: ui_labels::VIEWER_HELP_ABOUT)]
    #[nwg_events(OnMenuItemSelected: [ImageViewer::show_about])]
    help_about: nwg::MenuItem,

    // ---- Toolbar row: navigation and the per-photo commands ----
    #[nwg_control(parent: window, text: ui_labels::VIEWER_PREV)]
    #[nwg_events(OnButtonClick: [ImageViewer::prev])]
    prev_button: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::VIEWER_NEXT)]
    #[nwg_events(OnButtonClick: [ImageViewer::next])]
    next_button: nwg::Button,

    /// Plain descriptive text, no mnemonic — Win32 mnemonics only apply to buttons/menu
    /// items/checkboxes, not text fields; the box itself is reachable with Ctrl+G (View > Go To
    /// Image) and by Tab.
    #[nwg_control(parent: window, text: "Image Nr:")]
    image_nr_label: nwg::Label,

    /// Jumping straight to a photo by its 1-based position, for quickly reaching the start or
    /// end of a long list without holding Prev/Next. Committed on Enter (`jump_to_image_number`,
    /// wired via `handle`-checked `OnKeyPress` in `setup` so Left/Right/Delete/collection-letter
    /// shortcuts don't fire while typing here); kept in sync with the current photo by
    /// `show_current_image` on every navigation, so an invalid or abandoned entry snaps back
    /// rather than sitting there unresolved.
    #[nwg_control(parent: window)]
    image_nr_input: nwg::TextInput,

    /// Enabled only when the current photo has a linked RAW/compressed counterpart. A static
    /// label rather than state-describing text ("Show RAW"/"Show JPG") so its mnemonic never
    /// needs to change on toggle. No accelerator per `CLAUDE.md`: there's no Windows-standard
    /// key combination for this action, so none is invented — mnemonic only. Mnemonic is `W`
    /// (`Toggle RA&W`), not `R` — `R` is reserved for the Rotate button's Alt+R below.
    #[nwg_control(parent: window, text: ui_labels::VIEWER_TOGGLE_RAW)]
    #[nwg_events(OnButtonClick: [ImageViewer::toggle_raw_compressed])]
    toggle_raw_button: nwg::Button,

    /// Rotates the current photo 90° clockwise, wrapping past 270° back to 0°, and persists
    /// the new value to the database (`rotate_current_image`). Mnemonic only (Alt+R) — no
    /// Windows-standard accelerator exists for rotating.
    #[nwg_control(parent: window, text: ui_labels::VIEWER_ROTATE)]
    #[nwg_events(OnButtonClick: [ImageViewer::rotate_current_image])]
    rotate_button: nwg::Button,

    /// Removes the current photo (and its linked RAW/compressed counterpart, if any) from
    /// every collection and event via `delete_current_image` — the underlying `images` row
    /// and file on disk are untouched. Mnemonic is `L` (`De&lete`), not `D` — `&Delete` would
    /// collide with the default collection's fixed `"d"` shortcut, which every project's
    /// collection checkbox renders as its own `&d`-style mnemonic. Also reachable via the
    /// Delete key (see `on_key_press`/`image_viewer_shortcuts::ViewerAction::Delete`).
    #[nwg_control(parent: window, text: ui_labels::VIEWER_DELETE)]
    #[nwg_events(OnButtonClick: [ImageViewer::delete_current_image])]
    delete_button: nwg::Button,

    /// Puts the shown photo into the album's photo area that asked for one (`set_pick_mode`);
    /// enabled only while the viewer was opened from the album for that. Mnemonic only.
    #[nwg_control(parent: window, text: ui_labels::VIEWER_SELECT, enabled: false)]
    #[nwg_events(OnButtonClick: [ImageViewer::select])]
    select_button: nwg::Button,

    /// Pops the docked viewer out into its own window, or docks the floating one back — a
    /// full-screen glyph while docked, a back-to-window glyph while floating, from the system
    /// icon font (`dock_button_text`). No mnemonic, like a toolbar button: its menu twins
    /// (Image > Pop Out while docked, View > Dock while floating) carry the keyboard access,
    /// and its tooltip names the action.
    #[nwg_control(parent: window, text: "")]
    #[nwg_events(OnButtonClick: [ImageViewer::request_dock_toggle])]
    dock_button: nwg::Button,

    /// Fills the toolbar row's free space so `dock_button` sits at its right end.
    #[nwg_control(parent: window, text: "")]
    toolbar_spacer: nwg::Label,

    // ---- Body: photo | Properties pane ----
    #[nwg_control(parent: window, flags: "VISIBLE")]
    body_frame: nwg::Frame,

    #[nwg_control(parent: body_frame, flags: "VISIBLE", background_color: Some([0, 0, 0]))]
    image_frame: nwg::ImageFrame,

    #[nwg_control(parent: body_frame, flags: "VISIBLE")]
    properties_frame: nwg::Frame,

    #[nwg_control(parent: properties_frame, text: "PHOTO", font: Some(&data.header_font))]
    photo_header: nwg::Label,

    /// The current photo's file name, dates, dimensions, exposure and location
    /// (`photo_summary`) — the everyday subset of the Meta Data dialog's full field list.
    #[nwg_control(parent: properties_frame, text: "", v_align: nwg::VTextAlign::Top)]
    photo_info: nwg::Label,

    #[nwg_control(parent: properties_frame, text: "ADJUST", font: Some(&data.header_font))]
    adjust_header: nwg::Label,

    /// A push-button-style toggle (`BS_PUSHLIKE`, so it visually stays depressed while checked)
    /// for the current photo's Simplest Color Balance brightness/contrast correction. Checking it
    /// computes and persists a correction non-destructively, the same way Rotate persists
    /// rotation — except on a background thread, since accurate clip points need a
    /// full-resolution decode, which `decode_and_fit`'s own doc comment measured at up to several
    /// seconds for a real photo. Unchecking it deletes the stored correction immediately
    /// (`toggle_auto_correct`, `clear_auto_correct`). No accelerator per `CLAUDE.md`: no
    /// Windows-standard key combination exists for this action, so mnemonic only (Alt+C).
    #[nwg_control(parent: properties_frame, text: ui_labels::VIEWER_AUTO_CORRECT, flags: "VISIBLE|TAB_STOP|PUSHLIKE", check_state: nwg::CheckBoxState::Unchecked)]
    #[nwg_events(OnButtonClick: [ImageViewer::toggle_auto_correct])]
    auto_correct_button: nwg::CheckBox,

    /// Plain descriptive text, no mnemonic — Win32 mnemonics don't apply to trackbars, and no
    /// Windows-standard accelerator exists for a blend slider, so per `CLAUDE.md` the trackbar
    /// is reached by Tab.
    #[nwg_control(parent: properties_frame, text: "Blend:")]
    blend_label: nwg::Label,

    /// Scales the current photo's Auto Correct strength from 0% (original pixels) to 100% (the
    /// full computed correction). Enabled and set to the photo's stored blend only while it has
    /// an active correction (`color_correction::from_record` is `Some`); disabled and reset to
    /// the 50% position — the default a *new* correction would start at — otherwise. Moving it
    /// is cheap and synchronous (`on_blend_changed`): unlike computing the correction itself, no
    /// decode/histogram pass is needed, just a re-blend of the already-known clip points. See
    /// `refresh_blend_slider`.
    #[nwg_control(parent: properties_frame, flags: "VISIBLE|HORIZONTAL|TAB_STOP", range: Some(0..100), pos: Some(50))]
    #[nwg_events(OnHorizontalScroll: [ImageViewer::on_blend_changed])]
    blend_trackbar: nwg::TrackBar,

    /// The current blend as a percentage (e.g. "50%"), kept in sync with `blend_trackbar` by
    /// `refresh_blend_slider` and `on_blend_changed`.
    #[nwg_control(parent: properties_frame, text: "50%")]
    blend_value_label: nwg::Label,

    #[nwg_control(parent: properties_frame, text: "COLLECTIONS", font: Some(&data.header_font))]
    collections_header: nwg::Label,

    /// Position and path of the current photo (`status_text`), along the window's bottom edge.
    #[nwg_control(parent: window)]
    status_bar: nwg::StatusBar,

    toolbar_layout: nwg::FlexboxLayout,
    blend_row_layout: nwg::FlexboxLayout,
    properties_layout: nwg::FlexboxLayout,
    body_layout: nwg::FlexboxLayout,
    root_layout: nwg::FlexboxLayout,
}

impl ImageViewer {
    /// One-time setup right after `create` builds the (hidden) window: layout, the Pop Out/Dock
    /// button, the background-result channels, and the subclass hooks. Data arrives later, per
    /// session, through `load`.
    fn setup(viewer: &Rc<ImageViewerUi>) {
        crate::dark_mode::apply_title_bar(&viewer.window, crate::dark_mode::apps_use_dark_theme());
        crate::ui_layout::fix_text_input_frames(&viewer.window.handle);
        *viewer.self_weak.borrow_mut() = Rc::downgrade(viewer);
        // Layout first: `setup_dock_button` -> `set_docked` rebuilds the root layout, which
        // nests the toolbar row `build_layout` creates.
        viewer.build_layout();
        viewer.setup_dock_button();
        panel_background::paint(&viewer.properties_frame, system_face_color());

        viewer.reset_prefetch_channel();
        let (auto_correct_tx, auto_correct_rx) = mpsc::channel();
        *viewer.auto_correct_tx.borrow_mut() = Some(auto_correct_tx);
        *viewer.auto_correct_rx.borrow_mut() = Some(auto_correct_rx);

        viewer.bind_key_handler();
        viewer.bind_drag_handler();
    }

    /// Starts a viewing session: replaces every photo/collection the previous session had,
    /// rebuilds the COLLECTIONS checkboxes, and shows `session.start_index`. The single viewer
    /// is reused for every session (docked or floating), so everything per-session is reset
    /// here. Doesn't show the window: `App` docks or raises it.
    pub fn load(&self, session: ViewerSession) {
        // A new session is never a pick for the album until `set_pick_mode` says so.
        *self.pick_for.borrow_mut() = None;
        self.select_button.set_enabled(false);
        self.edit_select.set_enabled(false);
        // Unhook before the old checkboxes are destroyed: NWG's `unbind_event_handler` panics
        // on a handle that no longer exists.
        self.unbind_key_handler();
        self.collection_buttons.borrow_mut().clear();

        self.window.set_text(&session.title);
        *self.images.borrow_mut() = session.images;
        *self.linked_images.borrow_mut() = session.linked_images;
        *self.source_dir.borrow_mut() = session.source_dir;
        *self.current_index.borrow_mut() = session.start_index;
        *self.collections.borrow_mut() = session.collections;
        *self.membership.borrow_mut() = session.membership;
        *self.db_path.borrow_mut() = session.db_path;
        *self.viewing_collection.borrow_mut() = session.viewing_collection;
        *self.showing_counterpart.borrow_mut() = false;
        *self.image_cache.borrow_mut() = ImageCache::new(IMAGE_CACHE_CAPACITY);
        self.prefetch_in_flight.borrow_mut().clear();
        // A decode still in flight from the previous session sends into the dropped receiver
        // and is discarded, so it can never land in this session's cache under a stale index.
        self.reset_prefetch_channel();

        self.build_collection_buttons();
        self.build_properties_layout();
        self.bind_key_handler();
        self.show_current_image();
    }

    /// A fresh prefetch result channel (see `load` for why it's replaced per session).
    fn reset_prefetch_channel(&self) {
        let (tx, rx) = mpsc::channel();
        *self.prefetch_tx.borrow_mut() = Some(tx);
        *self.prefetch_rx.borrow_mut() = Some(rx);
    }

    /// The one hook that makes Left/Right/Ctrl+W, and each collection's shortcut letter, work no
    /// matter which control has keyboard focus, and that dispatches the collection checkboxes'
    /// clicks. A plain `#[nwg_events(OnKeyPress: ...)]` on `window` only fires while `window`'s
    /// own `HWND` has focus, so `full_bind_event_handler` subclasses `window` and every control
    /// under it instead. The collection checkboxes are built at runtime (invisible to
    /// native-windows-derive's one-time dispatch), so this is re-bound by `load` after it
    /// rebuilds them: `full_bind_event_handler` only hooks the children existing at bind time.
    fn bind_key_handler(&self) {
        let weak = self.self_weak.borrow().clone();
        let handler = nwg::full_bind_event_handler(&self.window.handle, move |evt, evt_data, handle| {
            let Some(viewer) = weak.upgrade() else { return };
            match evt {
                nwg::Event::OnKeyPress => viewer.on_key_press(&evt_data, handle),
                nwg::Event::OnButtonClick => {
                    let collection_id =
                        viewer.collection_buttons.borrow().iter().find(|(cb, _)| cb.handle == handle).map(|(_, id)| *id);
                    if let Some(collection_id) = collection_id {
                        viewer.toggle_collection(collection_id);
                    }
                }
                _ => {}
            }
        });
        *self.key_press_handler.borrow_mut() = Some(handler);
    }

    fn unbind_key_handler(&self) {
        if let Some(handler) = self.key_press_handler.borrow_mut().take() {
            nwg::unbind_event_handler(&handler);
        }
    }

    /// Reports a floating viewer's drag (`WM_MOVING`) and its end (`WM_EXITSIZEMOVE`) to the
    /// owner, which shows the dock preview and docks on release (`docking::is_dock_target`).
    /// A docked viewer has no caption to drag, so these only ever fire while floating.
    fn bind_drag_handler(&self) {
        use winapi::um::winuser::{WM_EXITSIZEMOVE, WM_MOVING};
        const DRAG_HANDLER_ID: usize = 0x5054_0002;

        let weak = self.self_weak.borrow().clone();
        let _ = nwg::bind_raw_event_handler(&self.window.handle, DRAG_HANDLER_ID, move |_hwnd, msg, _w, _l| {
            let event = match msg {
                WM_MOVING => ViewerEvent::Moving,
                WM_EXITSIZEMOVE => ViewerEvent::MoveEnded,
                _ => return None,
            };
            if let Some(viewer) = weak.upgrade() {
                if !viewer.docked.get() {
                    viewer.emit(event);
                }
            }
            None
        });
    }

    /// Calls the owner's listener. The `Rc` is cloned out first so the listener may call
    /// straight back into the viewer.
    fn emit(&self, event: ViewerEvent) {
        let listener = self.listener.borrow().clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }

    /// Picks the system icon font for the Pop Out/Dock button (falling back to plain text if
    /// neither icon font is installed) and registers its tooltip.
    fn setup_dock_button(&self) {
        let families = nwg::Font::families();
        if let Some(family) = icon_font_family(&families) {
            let mut font = nwg::Font::default();
            if nwg::Font::builder().family(family).size_absolute(12).build(&mut font).is_ok() {
                self.dock_button.set_font(Some(&font));
                *self.icon_font.borrow_mut() = Some(font);
            }
        }
        self.tooltip.register(&self.dock_button, dock_button_tooltip(false));
        self.set_docked(false);
    }

    /// Called by `App` whenever it docks or floats the viewer: updates the Pop Out/Dock button's
    /// glyph and tooltip, View > Dock (meaningless while already docked), and its own status bar
    /// (hidden while docked, where the main window's status bar shows `status_line` instead).
    /// Starts (`Some(what for)`) or ends (`None`) picking a photo for the album: Select is
    /// enabled only meanwhile, and the status line says what the photo is for.
    pub fn set_pick_mode(&self, pick_for: Option<String>) {
        let on = pick_for.is_some();
        *self.pick_for.borrow_mut() = pick_for;
        self.select_button.set_enabled(on);
        self.edit_select.set_enabled(on);
        if !self.images.borrow().is_empty() {
            self.show_current_image();
        }
    }

    /// Whether the viewer is picking a photo for the album.
    pub fn picking(&self) -> bool {
        self.pick_for.borrow().is_some()
    }

    /// Select (the toolbar button, Edit > Select for Album, or the merged Image menu's).
    pub fn select(&self) {
        if self.picking() && self.current_image_key().is_some() {
            self.emit(ViewerEvent::Selected);
        }
    }

    /// The key of the photo shown (the photo itself, not a toggled RAW/compressed counterpart).
    pub fn current_image_key(&self) -> Option<String> {
        let images = self.images.borrow();
        images.get(*self.current_index.borrow()).map(|i| i.key.clone())
    }

    /// The collection this session shows (`ViewerSession::viewing_collection`).
    pub fn viewing_collection(&self) -> Option<i64> {
        *self.viewing_collection.borrow()
    }

    pub fn set_docked(&self, docked: bool) {
        self.docked.set(docked);
        set_status_bar_visible(&self.status_bar, !docked);
        self.rebuild_root_layout();
        self.dock_button.set_text(dock_button_text(docked, self.icon_font.borrow().is_some()));
        self.tooltip.set_text(&self.dock_button.handle, dock_button_tooltip(docked));
        self.view_dock.set_enabled(!docked);
    }

    /// The current photo's position and path, for the main window's status bar while docked.
    pub fn status_line(&self) -> String {
        self.status_line.borrow().clone()
    }

    /// Whether View > Properties Pane is on (mirrored by the main window's Image menu).
    pub fn properties_pane_shown(&self) -> bool {
        self.view_properties_pane.checked()
    }

    /// The Pop Out/Dock button, Image > Pop Out, and View > Dock: asks the owner to switch.
    pub fn request_dock_toggle(&self) {
        self.emit(ViewerEvent::ToggleDock);
    }

    /// Gives the viewer keyboard focus (after docking or raising it), so its shortcuts work.
    pub fn focus(&self) {
        self.window.set_focus();
    }

    /// Builds one `nwg::CheckBox` per collection in the Properties pane's COLLECTIONS section,
    /// labeled with its name and shortcut (e.g. "Landscape (L)") — a checkbox's real
    /// checked/unchecked visual shows collection membership, the same idiom `app.rs` uses for
    /// the File Types checkboxes, rather than inventing a new control style. The label's `&`
    /// mnemonic is on the collection's own shortcut letter, so Alt+<shortcut> toggles it too —
    /// since these checkboxes are built at runtime (unknown at compile time) rather than declared
    /// with a `\t`-suffixed accelerator label, this is the natural per-`CLAUDE.md` way to give
    /// each one a keyboard shortcut without inventing an unrelated binding; collisions between
    /// collections can't happen since shortcuts are enforced unique when a collection is
    /// created/edited. Stacked vertically by `build_layout`, one full-width row each.
    fn build_collection_buttons(&self) {
        let mut buttons = Vec::new();
        for collection in self.collections.borrow().iter() {
            let label = collection_button_label(&collection.name, &collection.shortcut);
            let mut checkbox = nwg::CheckBox::default();
            nwg::CheckBox::builder()
                .parent(&self.properties_frame)
                .text(&label)
                .build(&mut checkbox)
                .expect("Failed to build a collection checkbox");
            buttons.push((checkbox, collection.id));
        }
        *self.collection_buttons.borrow_mut() = buttons;
    }

    /// Lays out the window: a toolbar row along the top (Prev/Next, Image Nr, then the
    /// per-photo Toggle RAW/Rotate/Delete commands), and below it the photo filling the space
    /// left of a fixed-width Properties pane (PHOTO details, ADJUST controls, and one checkbox
    /// per collection). The status bar positions itself along the bottom edge, so its height is
    /// reserved as bottom padding. Only `root_layout` (on `window`), `body_layout` (on
    /// `body_frame`) and `properties_layout` (on `properties_frame`) use `.build()` — each on
    /// its own parent — while the two rows nested into them use `.build_partial()`.
    fn build_layout(&self) {
        let button = |width: f32| Size { width: D::Points(width), height: D::Points(TOOLBAR_BUTTON_HEIGHT) };
        nwg::FlexboxLayout::builder()
            .parent(&self.window)
            .flex_direction(FlexDirection::Row)
            .align_items(AlignItems::Center)
            .padding(Rect { start: D::Points(6.0), end: D::Points(6.0), top: D::Points(0.0), bottom: D::Points(0.0) })
            .child(&self.prev_button)
            .child_size(button(NAV_BUTTON_WIDTH))
            .child_margin(after(TOOLBAR_GAP))
            .child(&self.next_button)
            .child_size(button(NAV_BUTTON_WIDTH))
            .child_margin(after(TOOLBAR_GROUP_GAP))
            .child(&self.image_nr_label)
            .child_size(button(IMAGE_NR_LABEL_WIDTH))
            .child(&self.image_nr_input)
            .child_size(button(IMAGE_NR_INPUT_WIDTH))
            .child_margin(after(TOOLBAR_GROUP_GAP))
            .child(&self.toggle_raw_button)
            .child_size(button(TOGGLE_RAW_BUTTON_WIDTH))
            .child_margin(after(TOOLBAR_GAP))
            .child(&self.rotate_button)
            .child_size(button(COMMAND_BUTTON_WIDTH))
            .child_margin(after(TOOLBAR_GAP))
            .child(&self.delete_button)
            .child_size(button(COMMAND_BUTTON_WIDTH))
            .child_margin(after(TOOLBAR_GROUP_GAP))
            .child(&self.select_button)
            .child_size(button(COMMAND_BUTTON_WIDTH))
            .child(&self.toolbar_spacer)
            .child_size(Size { width: D::Auto, height: D::Points(TOOLBAR_BUTTON_HEIGHT) })
            .child_flex_grow(1.0)
            .child(&self.dock_button)
            .child_size(button(DOCK_BUTTON_WIDTH))
            .child_flex_shrink(0.0)
            .build_partial(&self.toolbar_layout)
            .expect("Failed to build the Image Viewer's toolbar layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.properties_frame)
            .flex_direction(FlexDirection::Row)
            .align_items(AlignItems::Center)
            .padding(uniform(0.0))
            .child(&self.blend_label)
            .child_size(Size { width: D::Points(BLEND_LABEL_WIDTH), height: D::Points(ROW_HEIGHT) })
            .child(&self.blend_trackbar)
            .child_size(Size { width: D::Auto, height: D::Points(ROW_HEIGHT) })
            .child_flex_grow(1.0)
            .child(&self.blend_value_label)
            .child_size(Size { width: D::Points(BLEND_VALUE_LABEL_WIDTH), height: D::Points(ROW_HEIGHT) })
            .build_partial(&self.blend_row_layout)
            .expect("Failed to build the Image Viewer's Blend row layout");

        self.build_properties_layout();
        self.rebuild_body_layout();

        self.rebuild_root_layout();
    }

    /// The window's column: toolbar row, then the body; the status bar's height is reserved
    /// at the bottom only while floating (docked, it is hidden — see `set_docked`).
    fn rebuild_root_layout(&self) {
        // Measured from the window rect rather than `ui_layout::status_bar_height`, which reads 0
        // while the viewer (and so its status bar) is still hidden.
        let status_height = if self.docked.get() {
            0.0
        } else {
            self.status_bar.handle.hwnd().map(|h| {
                let r = crate::docking::window_rect(h);
                (r.bottom - r.top).max(0) as f32
            }).unwrap_or(0.0)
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
            .expect("Failed to build the Image Viewer's root layout");
    }

    /// The Properties pane's column: PHOTO, ADJUST, then one row per collection checkbox,
    /// rebuilt by `load` whenever the checkboxes are.
    fn build_properties_layout(&self) {
        let full_row = |height: f32| Size { width: D::Percent(1.0), height: D::Points(height) };
        let mut builder = nwg::FlexboxLayout::builder()
            .parent(&self.properties_frame)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(PANE_PADDING))
            .child(&self.photo_header)
            .child_size(full_row(HEADER_HEIGHT))
            .child(&self.photo_info)
            .child_size(full_row(PHOTO_INFO_HEIGHT))
            .child_margin(below(SECTION_GAP))
            .child(&self.adjust_header)
            .child_size(full_row(HEADER_HEIGHT))
            .child(&self.auto_correct_button)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child_layout(&self.blend_row_layout)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(SECTION_GAP))
            .child(&self.collections_header)
            .child_size(full_row(HEADER_HEIGHT));
        for (checkbox, _) in self.collection_buttons.borrow().iter() {
            builder = builder.child(checkbox).child_size(full_row(ROW_HEIGHT));
        }
        builder.build(&self.properties_layout).expect("Failed to build the Image Viewer's Properties pane layout");

    }

    /// The photo, flex-growing, beside the fixed-width Properties pane — or the photo alone
    /// while View > Properties Pane is unchecked.
    fn rebuild_body_layout(&self) {
        let show_properties = self.view_properties_pane.checked();
        self.properties_frame.set_visible(show_properties);

        let mut builder = nwg::FlexboxLayout::builder()
            .parent(&self.body_frame)
            .flex_direction(FlexDirection::Row)
            .padding(uniform(0.0))
            .child(&self.image_frame)
            .child_size(Size { width: D::Auto, height: D::Auto })
            .child_flex_grow(1.0);
        if show_properties {
            builder = builder
                .child(&self.properties_frame)
                .child_size(Size { width: D::Points(PROPERTIES_WIDTH), height: D::Auto })
                .child_flex_shrink(0.0);
        }
        builder.build(&self.body_layout).expect("Failed to build the Image Viewer's body layout");
    }

    /// View > Properties Pane: shows/hides the pane, then refits the photo to its new area.
    pub fn toggle_properties_pane(&self) {
        self.view_properties_pane.set_checked(!self.view_properties_pane.checked());
        self.rebuild_body_layout();
        self.on_resize();
    }

    /// View > Go To Image... (Ctrl+G): focuses the Image Nr box with its text selected, so a
    /// photo number can be typed straight away and committed with Enter.
    pub fn go_to_image(&self) {
        self.image_nr_input.set_focus();
        self.image_nr_input.set_selection(0..self.image_nr_input.len());
    }

    /// File > Close, Ctrl+W, the floating window's close box, or deleting the last photo: hides
    /// the viewer, drops its bitmaps, and tells the owner, which restores the main window's
    /// layout if it was docked. The viewer itself is kept for the next session.
    pub fn close(&self) {
        self.window.set_visible(false);
        self.image_frame.set_bitmap(None);
        self.image_cache.borrow_mut().clear();
        self.prefetch_in_flight.borrow_mut().clear();
        self.emit(ViewerEvent::Closed);
    }

    /// Re-fits the current image whenever the window is resized — `ImageFrame::set_bitmap`
    /// displays a bitmap at its own pixel size (centered, never scaled; see `show_current_image`),
    /// so without this the image would stay sized for whatever the window was when it was last
    /// decoded rather than the window's new size. Every cached/in-flight bitmap was fit to the
    /// *old* size, so both are dropped/abandoned first — `apply_prefetch_results` also guards
    /// against a stale in-flight decode landing after this by comparing frame sizes, in case one
    /// was already on its way back from a thread this clears from `prefetch_in_flight`.
    fn on_resize(&self) {
        self.image_cache.borrow_mut().clear();
        self.prefetch_in_flight.borrow_mut().clear();
        self.show_current_image();
    }

    /// `handle` is whichever control actually received the keystroke — needed so a keypress
    /// while `image_nr_input` has focus (typing digits, moving the caret with Left/Right,
    /// Backspace) is treated as ordinary text editing rather than Prev/Next/Delete/collection-
    /// shortcut navigation, which would otherwise fire too since `setup`'s `full_bind_event_handler`
    /// hook sees every control's keystrokes regardless of focus. Only Enter is special-cased
    /// there, to commit the typed image number (`jump_to_image_number`).
    fn on_key_press(&self, data: &nwg::EventData, handle: nwg::ControlHandle) {
        let key = data.on_key();
        if handle == self.image_nr_input.handle {
            if key == nwg::keys::RETURN {
                self.jump_to_image_number();
            }
            return;
        }

        let ctrl = keyboard::key_down(winapi::um::winuser::VK_CONTROL);
        match image_viewer_shortcuts::resolve(key, ctrl) {
            Some(ViewerAction::Close) => return self.close(),
            Some(ViewerAction::Prev) => return self.prev(),
            Some(ViewerAction::Next) => return self.next(),
            Some(ViewerAction::Delete) => return self.delete_current_image(),
            Some(ViewerAction::GoTo) => return self.go_to_image(),
            None => {}
        }

        let shortcuts: Vec<(char, i64)> = self
            .collections
            .borrow()
            .iter()
            .filter_map(|c| c.shortcut.chars().next().map(|ch| (ch, c.id)))
            .collect();
        if let Some(collection_id) = image_viewer_shortcuts::resolve_collection_shortcut(key, ctrl, &shortcuts) {
            self.toggle_collection(collection_id);
        } else if ctrl {
            // e.g. Ctrl+S: the main window's accelerators keep working while the viewer has focus.
            self.emit(ViewerEvent::UnhandledKey(key));
        }
    }

    /// No wraparound, unlike an event tab's looping Prev/Next — a no-op on the first image.
    /// The button being disabled already prevents a click here, but the Left-arrow path needs
    /// the same guard.
    pub fn prev(&self) {
        let mut index = self.current_index.borrow_mut();
        if *index == 0 {
            return;
        }
        *index -= 1;
        drop(index);
        *self.showing_counterpart.borrow_mut() = false;
        self.show_current_image();
    }

    /// A no-op on the last image — see `prev`.
    pub fn next(&self) {
        let len = self.images.borrow().len();
        let mut index = self.current_index.borrow_mut();
        if *index + 1 >= len {
            return;
        }
        *index += 1;
        drop(index);
        *self.showing_counterpart.borrow_mut() = false;
        self.show_current_image();
    }

    /// The Image Nr box's Enter key: if its text names a valid 1-based position among the
    /// current photo list (`parse_target_image_number`), jumps there — resetting Toggle RAW back
    /// to the native photo, same as `prev`/`next`. An invalid entry (out of range, non-numeric,
    /// empty) leaves `current_index` untouched. Either way `show_current_image` re-syncs the
    /// box's text to whatever the current photo actually is, so an invalid entry snaps back
    /// rather than sitting there unresolved.
    fn jump_to_image_number(&self) {
        let count = self.images.borrow().len();
        if let Some(index) = parse_target_image_number(&self.image_nr_input.text(), count) {
            *self.current_index.borrow_mut() = index;
            *self.showing_counterpart.borrow_mut() = false;
        }
        self.show_current_image();
    }

    /// Toggle RAW's click: flips between the current photo and its linked RAW/compressed
    /// counterpart (if any — the button is disabled otherwise, see `show_current_image`).
    fn toggle_raw_compressed(&self) {
        let mut showing = self.showing_counterpart.borrow_mut();
        *showing = !*showing;
        drop(showing);
        self.show_current_image();
    }

    /// Displays the current image, updates the status label (path plus "N of M"), and
    /// enables/disables Prev/Next for the new position. Serves the bitmap from `image_cache`
    /// when `schedule_prefetch` (from a previous navigation) already decoded it in the
    /// background; otherwise decodes it synchronously here, same as before prefetching existed —
    /// so the first-ever photo, or a jump the cache didn't anticipate, still always shows
    /// something, just without the speedup.
    ///
    /// WIC (the decoder backing `nwg::ImageDecoder`) has no built-in RAW codec, so a `.CR2` (or
    /// other RAW) file fails to decode — rather than treat that as fatal, this just leaves
    /// `image_frame` blank and appends "preview unavailable" to the status bar, so browsing
    /// and the Meta Data dialog keep working for it.
    fn show_current_image(&self) {
        let images = self.images.borrow();
        let index = *self.current_index.borrow();
        let Some(native) = images.get(index) else { return };
        let linked_images = self.linked_images.borrow();
        let has_counterpart = linked_images.contains_key(&native.key);
        let showing_counterpart = *self.showing_counterpart.borrow() && has_counterpart;
        let Some(record) = record_to_display(&images, &linked_images, index, showing_counterpart) else { return };

        let source_dir = self.source_dir.borrow();
        let path = explorer::resolve_path(source_dir.as_path(), &record.path);
        let frame_size = self.image_frame.size();
        let cache_key = (index, showing_counterpart);

        let mut cache = self.image_cache.borrow_mut();
        if cache.get(cache_key).is_none() {
            let (rotation_degrees, color_params) = render_corrections(record);
            if let Some(bitmap) = decode_and_fit(&self.decoder, &path, frame_size, rotation_degrees, color_params.as_ref()) {
                cache.insert(cache_key, bitmap);
            }
        }
        let bitmap = cache.get(cache_key);

        let line = pick_status(status_text(&record.path, index, images.len(), bitmap.is_some()), self.pick_for.borrow().as_deref());
        self.status_bar.set_text(0, &line);
        *self.status_line.borrow_mut() = line;
        if self.docked.get() {
            self.emit(ViewerEvent::StatusChanged);
        }
        set_multiline_text(&self.photo_info, &photo_summary(record));
        self.image_nr_input.set_text(&(index + 1).to_string());
        self.image_frame.set_bitmap(bitmap);
        drop(cache);

        self.toggle_raw_button.set_enabled(has_counterpart);
        self.prev_button.set_enabled(index > 0);
        self.next_button.set_enabled(index + 1 < images.len());
        self.refresh_collection_buttons(&record.key);
        self.refresh_auto_correct_button(record);
        self.refresh_blend_slider(record);

        drop(source_dir);
        drop(linked_images);
        drop(images);
        self.schedule_prefetch();
        self.persist_current_image();
    }

    /// Persists which photo to resume on next time this collection is viewed
    /// (`collections.current_img`) — a no-op for an event-scoped session (`viewing_collection`
    /// is `None`). Called every time `show_current_image` successfully displays a photo, so
    /// this covers initial open, Prev/Next, and the redisplay after a delete alike. Errors are
    /// swallowed rather than shown via `nwg::simple_message`: this is background bookkeeping on
    /// every navigation, not a user-initiated action like Rotate/collection-toggle, so a dialog
    /// on every failed write would be disruptive.
    fn persist_current_image(&self) {
        let Some(collection_id) = *self.viewing_collection.borrow() else { return };
        let index = *self.current_index.borrow();
        let key = current_img_for_index(&self.images.borrow(), index);

        let db_path = self.db_path.borrow().clone();
        if let Ok(db) = db::ProjectDb::open(&db_path) {
            let _ = db.set_collection_current_image(collection_id, key.as_deref());
        }
    }

    /// Kicks off a background decode for every photo `prefetch_targets` says should be ready
    /// ahead of time (skipping one already cached or already being decoded), so a following
    /// Prev/Next lands on a warm `image_cache` entry instead of blocking on disk I/O and WIC
    /// decode/resize on the UI thread. Each spawned thread only touches plain owned data (a path
    /// and a target size) and reports back over `prefetch_tx`/`prefetch_notice` — never `self` —
    /// so it needs no synchronization with the UI thread beyond that channel.
    fn schedule_prefetch(&self) {
        let current = *self.current_index.borrow();
        let len = self.images.borrow().len();
        let frame_size = self.image_frame.size();
        if frame_size.0 == 0 || frame_size.1 == 0 {
            return;
        }
        let Some(tx) = self.prefetch_tx.borrow().clone() else { return };

        for index in prefetch_targets(current, len) {
            let cache_key = (index, false);
            if self.image_cache.borrow_mut().get(cache_key).is_some() {
                continue;
            }
            if !self.prefetch_in_flight.borrow_mut().insert(index) {
                continue;
            }

            let Some(record) = self.images.borrow().get(index).cloned() else { continue };
            let path = explorer::resolve_path(self.source_dir.borrow().as_path(), &record.path);
            let (rotation_degrees, color_params) = render_corrections(&record);
            let tx = tx.clone();
            let notice = self.prefetch_notice.sender();

            thread::spawn(move || {
                // WIC decoding needs COM initialized on the calling thread, and this is a fresh
                // one (the UI thread's own COM is initialized in `main`).
                unsafe {
                    winapi::um::combaseapi::CoInitializeEx(
                        std::ptr::null_mut(),
                        winapi::um::objbase::COINIT_APARTMENTTHREADED,
                    );
                }
                // A fresh `ImageDecoder` rather than reusing the viewer's own: its WIC factory
                // is a COM object bound to the thread that created it, so it can't be shared
                // with a background thread's own apartment.
                if let Ok(decoder) = nwg::ImageDecoder::new() {
                    if let Some(bitmap) = decode_and_fit(&decoder, &path, frame_size, rotation_degrees, color_params.as_ref()) {
                        let _ = tx.send(PrefetchResult { index, frame_size, bitmap: SendBitmap(bitmap) });
                        notice.notice();
                    }
                }
                unsafe {
                    winapi::um::combaseapi::CoUninitialize();
                }
            });
        }
    }

    /// Fired via `OnNotice` whenever a `schedule_prefetch` thread lands a decoded bitmap. Drains
    /// every result currently waiting (more than one can arrive between two pumps of the message
    /// loop) and files each into `image_cache` — unless the window was resized since that thread
    /// was spawned, in which case the bitmap was fit to a now-wrong size and is simply dropped;
    /// `on_resize` already cleared `prefetch_in_flight`/`image_cache` for the new size, and a
    /// fresh prefetch for the current size will follow from the next `show_current_image`.
    fn apply_prefetch_results(&self) {
        let current_frame_size = self.image_frame.size();
        let rx = self.prefetch_rx.borrow();
        let Some(rx) = rx.as_ref() else { return };
        while let Ok(result) = rx.try_recv() {
            self.prefetch_in_flight.borrow_mut().remove(&result.index);
            if result.frame_size == current_frame_size {
                self.image_cache.borrow_mut().insert((result.index, false), result.bitmap.0);
            }
        }
    }

    /// Sets every collection toggle button's checked state from `membership`'s entry for
    /// `image_key` — called at the end of `show_current_image` so this always reflects
    /// whichever photo (native or, if Toggle RAW is active, its counterpart) is actually being
    /// shown. Unlike `showing_counterpart`, membership is a property of the *photo*, not a
    /// per-navigation UI toggle, so it's never reset here — only freshly read for the new key.
    fn refresh_collection_buttons(&self, image_key: &str) {
        let membership = self.membership.borrow();
        let member_of = membership.get(image_key);
        for (checkbox, collection_id) in self.collection_buttons.borrow().iter() {
            let checked = member_of.map(|set| set.contains(collection_id)).unwrap_or(false);
            checkbox.set_check_state(if checked { nwg::CheckBoxState::Checked } else { nwg::CheckBoxState::Unchecked });
        }
    }

    /// A collection toggle button's click: flips whether the currently displayed photo belongs
    /// to that collection, in both the in-memory `membership` map (so the button's own state
    /// stays right without a database round trip) and the database — via a fresh, short-lived
    /// connection to `db_path`, the one place this viewer touches the database live, since
    /// everything else it shows was preloaded once at open time.
    fn toggle_collection(&self, collection_id: i64) {
        let images = self.images.borrow();
        let index = *self.current_index.borrow();
        let linked_images = self.linked_images.borrow();
        let showing_counterpart = *self.showing_counterpart.borrow();
        let Some(record) = record_to_display(&images, &linked_images, index, showing_counterpart) else { return };
        let key = record.key.clone();
        drop(linked_images);
        drop(images);

        let now_member = {
            let mut membership = self.membership.borrow_mut();
            let set = membership.entry(key.clone()).or_default();
            let now_member = !set.contains(&collection_id);
            if now_member {
                set.insert(collection_id);
            } else {
                set.remove(&collection_id);
            }
            now_member
        };

        let db_path = self.db_path.borrow().clone();
        if let Ok(db) = db::ProjectDb::open(&db_path) {
            let result = if now_member {
                db.add_image_to_collection(collection_id, &key)
            } else {
                db.remove_image_from_collection(collection_id, &key)
            };
            if let Err(err) = result {
                nwg::simple_message("PhotoMatic", &format!("Failed to update collection: {err}"));
            }
        }

        self.refresh_collection_buttons(&key);
    }

    /// The Rotate button / Alt+R: rotates the currently displayed photo (native or, if Toggle
    /// RAW is active, its counterpart — via `record_to_display`, since rotation is a property
    /// of that specific `key`) 90° clockwise, wrapping past 270° back to 0° (`next_rotation`).
    /// Persists to the database via a fresh, short-lived connection to `db_path` — same pattern
    /// as `toggle_collection` — then updates whichever in-memory record holds that key (it may
    /// be a plain `images` entry or a `linked_images` counterpart) and redraws. Every
    /// cached/in-flight bitmap was fit *and rotated* for the old value, so both are dropped
    /// first, same as `delete_current_image`/`on_resize`.
    pub fn rotate_current_image(&self) {
        let index = *self.current_index.borrow();
        let showing_counterpart = *self.showing_counterpart.borrow();

        let (key, new_rotation) = {
            let images = self.images.borrow();
            let linked_images = self.linked_images.borrow();
            let Some(record) = record_to_display(&images, &linked_images, index, showing_counterpart) else { return };
            (record.key.clone(), next_rotation(record.rotation))
        };

        let db_path = self.db_path.borrow().clone();
        let db = match db::ProjectDb::open(&db_path) {
            Ok(db) => db,
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to open the database: {err}"));
                return;
            }
        };
        if let Err(err) = db.set_image_rotation(&key, new_rotation) {
            nwg::simple_message("PhotoMatic", &format!("Failed to save rotation: {err}"));
            return;
        }

        if let Some(record) = self.images.borrow_mut().iter_mut().find(|r| r.key == key) {
            record.rotation = Some(new_rotation);
        }
        if let Some(record) = self.linked_images.borrow_mut().values_mut().find(|r| r.key == key) {
            record.rotation = Some(new_rotation);
        }

        self.image_cache.borrow_mut().clear();
        self.prefetch_in_flight.borrow_mut().clear();
        self.show_current_image();
        self.emit(ViewerEvent::ImageEdited(key));
    }

    /// Edit > Clear Time Correction: resets the displayed photo's (native, or its RAW/compressed
    /// counterpart if Toggle RAW is active — same `record_to_display` scope `rotate_current_image`
    /// uses) `corrected_date_taken` back to its original `date_taken`, undoing any shift a Set
    /// Time Correction run applied to it. Takes effect immediately with no confirmation, the same
    /// as unchecking Auto Correct — unlike Delete, this only ever touches one field on one row, so
    /// there's nothing destructive enough to warrant asking first. No bitmap is affected, so unlike
    /// `rotate_current_image` there's no cache to invalidate or redraw to trigger; only the
    /// in-memory record is kept in sync so a subsequently opened Meta Data dialog reflects it.
    pub fn clear_time_correction(&self) {
        let index = *self.current_index.borrow();
        let showing_counterpart = *self.showing_counterpart.borrow();

        let key = {
            let images = self.images.borrow();
            let linked_images = self.linked_images.borrow();
            let Some(record) = record_to_display(&images, &linked_images, index, showing_counterpart) else { return };
            record.key.clone()
        };

        let db_path = self.db_path.borrow().clone();
        let db = match db::ProjectDb::open(&db_path) {
            Ok(db) => db,
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to open the database: {err}"));
                return;
            }
        };
        if let Err(err) = db.clear_image_time_correction(&key) {
            nwg::simple_message("PhotoMatic", &format!("Failed to clear time correction: {err}"));
            return;
        }

        if let Some(record) = self.images.borrow_mut().iter_mut().find(|r| r.key == key) {
            record.corrected_date_taken = record.date_taken;
        }
        if let Some(record) = self.linked_images.borrow_mut().values_mut().find(|r| r.key == key) {
            record.corrected_date_taken = record.date_taken;
        }
    }

    /// Sets the Auto Correct checkbox's checked state from whether `record` currently has a
    /// stored correction (`color_correction::from_record`), and its enabled state from whether a
    /// background computation is currently running for *this* record's key
    /// (`auto_correct_in_flight`) — called from `show_current_image`, so Prev/Next, Toggle RAW,
    /// and a landed/failed background result (via `apply_auto_correct_results`'s own call into
    /// `show_current_image`) all keep it in sync automatically.
    fn refresh_auto_correct_button(&self, record: &ImageRecord) {
        let checked = color_correction::from_record(record).is_some();
        self.auto_correct_button.set_check_state(if checked { nwg::CheckBoxState::Checked } else { nwg::CheckBoxState::Unchecked });
        let computing = self.auto_correct_in_flight.borrow().as_deref() == Some(record.key.as_str());
        self.auto_correct_button.set_enabled(!computing);
    }

    /// Sets `blend_trackbar`/`blend_value_label` from `record`'s stored blend — enabled and at
    /// its actual value while `record` has an active correction, disabled and reset to the 50%
    /// position (the default a *new* correction would start at) otherwise. Called from
    /// `show_current_image` alongside `refresh_auto_correct_button`, so it stays in sync on
    /// every navigation the same way. Uses `set_trackbar_pos_silently` rather than
    /// `nwg::TrackBar::set_pos`: `set_pos` sends `TBM_SETPOSNOTIFY`, which synchronously fires
    /// the same `OnHorizontalScroll` a real user drag would — reentering `on_blend_changed`
    /// while `show_current_image`'s own borrows of `self.images`/`self.linked_images` are still
    /// held, which panics ("already borrowed") the moment `on_blend_changed` tries to
    /// `borrow_mut()` them.
    fn refresh_blend_slider(&self, record: &ImageRecord) {
        let stored_blend = color_correction::from_record(record).map(|params| params.blend);
        let enabled = stored_blend.is_some();
        let blend = stored_blend.unwrap_or(color_correction::DEFAULT_BLEND);
        let pos = color_correction::slider_pos_from_blend(blend);
        set_trackbar_pos_silently(&self.blend_trackbar, pos);
        self.blend_trackbar.set_enabled(enabled);
        self.blend_value_label.set_text(&format!("{pos}%"));
    }

    /// The Auto Correct checkbox: checking it computes a Simplest Color Balance
    /// brightness/contrast correction for the currently displayed photo (native or, if Toggle RAW
    /// is active, its counterpart — via `record_to_display`, same as `rotate_current_image`) and
    /// persists it non-destructively, starting at `color_correction::DEFAULT_BLEND` (the Blend
    /// slider comes up enabled at 50%, via `refresh_blend_slider`); unchecking it deletes the
    /// stored correction immediately (`clear_auto_correct`), disabling the slider again. The
    /// checked path runs on a background thread rather than
    /// synchronously, since accurate clip points need a full-resolution decode + pixel pass,
    /// which `decode_and_fit`'s own doc comment measured at up to several seconds for a real
    /// photo; freezing the UI for that long is unacceptable. Mirrors `schedule_prefetch`'s
    /// background-thread + channel + `Notice` pattern instead of Rotate's synchronous one.
    /// `check_state()` here reads the checkbox's *already-toggled* new state — the same
    /// assumption `app.rs::sync_file_extensions_from_checkboxes` relies on for its own checkboxes.
    fn toggle_auto_correct(&self) {
        let index = *self.current_index.borrow();
        let showing_counterpart = *self.showing_counterpart.borrow();
        let (key, path) = {
            let images = self.images.borrow();
            let linked_images = self.linked_images.borrow();
            let Some(record) = record_to_display(&images, &linked_images, index, showing_counterpart) else { return };
            let source_dir = self.source_dir.borrow();
            (record.key.clone(), explorer::resolve_path(source_dir.as_path(), &record.path))
        };

        if self.auto_correct_button.check_state() != nwg::CheckBoxState::Checked {
            self.clear_auto_correct(&key);
            return;
        }

        // Belt-and-suspenders: the checkbox is disabled while in flight for this key, so
        // `OnButtonClick` shouldn't fire again for it anyway.
        if self.auto_correct_in_flight.borrow().as_deref() == Some(key.as_str()) {
            return;
        }

        let Some(tx) = self.auto_correct_tx.borrow().clone() else { return };
        let notice = self.auto_correct_notice.sender();

        *self.auto_correct_in_flight.borrow_mut() = Some(key.clone());
        self.auto_correct_button.set_enabled(false);

        thread::spawn(move || {
            // Same reasoning as `schedule_prefetch`'s thread: WIC decoding needs COM initialized
            // on the calling thread, and a fresh `ImageDecoder` since a factory is bound to
            // whichever thread created it.
            unsafe {
                winapi::um::combaseapi::CoInitializeEx(
                    std::ptr::null_mut(),
                    winapi::um::objbase::COINIT_APARTMENTTHREADED,
                );
            }
            let params = nwg::ImageDecoder::new().ok().and_then(|decoder| compute_auto_correct_params(&decoder, &path));
            let _ = tx.send(AutoCorrectResult { key, params });
            notice.notice();
            unsafe {
                winapi::um::combaseapi::CoUninitialize();
            }
        });
    }

    /// The Auto Correct checkbox being unchecked: deletes the stored correction for `key` — both
    /// in the database (`clear_image_color_correction`) and the matching in-memory record(s), the
    /// same two `find`/mutate blocks `rotate_current_image` uses — then redraws so the photo
    /// reverts to its uncorrected pixels immediately. Synchronous, unlike the checked path: no
    /// decode is needed to remove seven numbers (the six clip points plus the blend fraction —
    /// `refresh_blend_slider`, reached through `show_current_image` below, resets the Blend
    /// slider back to its disabled 50% state).
    fn clear_auto_correct(&self, key: &str) {
        let db_path = self.db_path.borrow().clone();
        let db = match db::ProjectDb::open(&db_path) {
            Ok(db) => db,
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to open the database: {err}"));
                return;
            }
        };
        if let Err(err) = db.clear_image_color_correction(key) {
            nwg::simple_message("PhotoMatic", &format!("Failed to clear color correction: {err}"));
            return;
        }

        let clear_fields = |record: &mut ImageRecord| {
            record.color_black_r = None;
            record.color_black_g = None;
            record.color_black_b = None;
            record.color_white_r = None;
            record.color_white_g = None;
            record.color_white_b = None;
            record.color_blend = None;
        };
        if let Some(record) = self.images.borrow_mut().iter_mut().find(|r| r.key == key) {
            clear_fields(record);
        }
        if let Some(record) = self.linked_images.borrow_mut().values_mut().find(|r| r.key == key) {
            clear_fields(record);
        }

        self.image_cache.borrow_mut().clear();
        self.prefetch_in_flight.borrow_mut().clear();
        self.show_current_image();
        self.emit(ViewerEvent::ImageEdited(key.to_string()));
    }

    /// The Blend trackbar (`OnHorizontalScroll`): re-derives the current photo's (native or, if
    /// Toggle RAW is active, its counterpart's) blend fraction from the slider position and
    /// persists it — cheap and synchronous, unlike `toggle_auto_correct`'s checked path, since
    /// the clip points themselves aren't being recomputed, just re-blended with the original
    /// pixels. Mirrors `rotate_current_image`'s two-`find`-block in-memory update and
    /// `clear_auto_correct`'s invalidate-then-redraw sequence.
    fn on_blend_changed(&self) {
        let index = *self.current_index.borrow();
        let showing_counterpart = *self.showing_counterpart.borrow();
        let key = {
            let images = self.images.borrow();
            let linked_images = self.linked_images.borrow();
            let Some(record) = record_to_display(&images, &linked_images, index, showing_counterpart) else { return };
            record.key.clone()
        };

        let blend = color_correction::blend_from_slider_pos(self.blend_trackbar.pos());

        let db_path = self.db_path.borrow().clone();
        let db = match db::ProjectDb::open(&db_path) {
            Ok(db) => db,
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to open the database: {err}"));
                return;
            }
        };
        if let Err(err) = db.set_image_color_blend(&key, blend) {
            nwg::simple_message("PhotoMatic", &format!("Failed to save blend: {err}"));
            return;
        }

        if let Some(record) = self.images.borrow_mut().iter_mut().find(|r| r.key == key) {
            record.color_blend = Some(blend);
        }
        if let Some(record) = self.linked_images.borrow_mut().values_mut().find(|r| r.key == key) {
            record.color_blend = Some(blend);
        }

        self.image_cache.borrow_mut().clear();
        self.prefetch_in_flight.borrow_mut().clear();
        self.show_current_image();
        self.emit(ViewerEvent::ImageEdited(key));
    }

    /// Fired via `OnNotice` whenever `toggle_auto_correct`'s background thread lands a result.
    /// Drains every result currently waiting, same as `apply_prefetch_results`. A `None` `params`
    /// (decode/compute failure — e.g. a RAW file WIC can't decode) shows an error, same as a
    /// failed database write; otherwise persists to the database and to whichever in-memory
    /// record holds that key (mirrors `rotate_current_image`'s two `find`/mutate blocks). Every
    /// branch falls through to the same resync at the end — regardless of success or failure —
    /// rather than an early `continue`: Win32 already flips the checkbox to Checked the moment the
    /// user clicks it, before this result lands, so a *failed* computation needs that same resync
    /// to flip it back to Unchecked via `refresh_auto_correct_button` (reached through
    /// `show_current_image`), not just a successful one confirming it. Only redraws if the
    /// corrected photo is still the one on screen — regardless, the database write and in-memory
    /// record update above already happened, so the correction isn't lost just because Prev/Next
    /// was clicked while it was computing.
    fn apply_auto_correct_results(&self) {
        let rx = self.auto_correct_rx.borrow();
        let Some(rx) = rx.as_ref() else { return };
        while let Ok(result) = rx.try_recv() {
            if self.auto_correct_in_flight.borrow().as_deref() == Some(result.key.as_str()) {
                *self.auto_correct_in_flight.borrow_mut() = None;
            }

            match result.params {
                None => {
                    nwg::simple_message("PhotoMatic", "Failed to compute a color correction for this photo.");
                }
                Some(params) => {
                    let db_path = self.db_path.borrow().clone();
                    match db::ProjectDb::open(&db_path) {
                        Ok(db) => match db
                            .set_image_color_correction(&result.key, &params)
                            .and_then(|()| db.set_image_color_blend(&result.key, params.blend))
                        {
                            Ok(()) => {
                                let apply_params = |record: &mut ImageRecord| {
                                    record.color_black_r = Some(params.black[0]);
                                    record.color_black_g = Some(params.black[1]);
                                    record.color_black_b = Some(params.black[2]);
                                    record.color_white_r = Some(params.white[0]);
                                    record.color_white_g = Some(params.white[1]);
                                    record.color_white_b = Some(params.white[2]);
                                    record.color_blend = Some(params.blend);
                                };
                                if let Some(record) = self.images.borrow_mut().iter_mut().find(|r| r.key == result.key) {
                                    apply_params(record);
                                }
                                if let Some(record) = self.linked_images.borrow_mut().values_mut().find(|r| r.key == result.key) {
                                    apply_params(record);
                                }
                                self.emit(ViewerEvent::ImageEdited(result.key.clone()));
                            }
                            Err(err) => {
                                nwg::simple_message("PhotoMatic", &format!("Failed to save color correction: {err}"));
                            }
                        },
                        Err(err) => {
                            nwg::simple_message("PhotoMatic", &format!("Failed to open the database: {err}"));
                        }
                    }
                }
            }

            let index = *self.current_index.borrow();
            let showing_counterpart = *self.showing_counterpart.borrow();
            let still_displayed = {
                let images = self.images.borrow();
                let linked_images = self.linked_images.borrow();
                record_to_display(&images, &linked_images, index, showing_counterpart).map(|r| r.key == result.key).unwrap_or(false)
            };

            if still_displayed {
                self.image_cache.borrow_mut().clear();
                self.prefetch_in_flight.borrow_mut().clear();
                self.show_current_image();
            }
        }
    }

    /// The Delete button / Delete key: removes the current photo — and, if it has a linked
    /// RAW/compressed counterpart (`linked_images`), that counterpart too — from every
    /// collection (including the default one) and every event. The `images` row and the file
    /// on disk are left untouched, so a later Generate/Update MetaData + Generate Events run
    /// naturally re-adds it. Confirms first (`nwg::modal_message`, mirroring
    /// `App::delete_selected_collection`), since this can't be undone within the session
    /// without closing and reopening the viewer. Acts on the *native* record at
    /// `current_index` regardless of whether Toggle RAW is currently showing the counterpart,
    /// so a delete always targets the pair anchored to the current navigation slot.
    pub fn delete_current_image(&self) {
        let index = *self.current_index.borrow();
        let native_key = {
            let images = self.images.borrow();
            let Some(record) = images.get(index) else { return };
            record.key.clone()
        };
        let counterpart_key = self.linked_images.borrow().get(&native_key).map(|r| r.key.clone());

        let choice = nwg::modal_message(
            &self.window,
            &nwg::MessageParams {
                title: "PhotoMatic",
                content: "Remove this photo from every collection and event? The image file \
                          itself and its database record are not deleted, and it will \
                          reappear after the next Generate/Update MetaData and Generate \
                          Events run.",
                buttons: nwg::MessageButtons::YesNo,
                icons: nwg::MessageIcons::Warning,
            },
        );
        if choice != nwg::MessageChoice::Yes {
            return;
        }

        let db_path = self.db_path.borrow().clone();
        let db = match db::ProjectDb::open(&db_path) {
            Ok(db) => db,
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to open the database: {err}"));
                return;
            }
        };
        let result = (|| -> Result<(), db::DbError> {
            db.remove_image_from_all_collections(&native_key)?;
            db.remove_image_from_all_events(&native_key)?;
            if let Some(key) = &counterpart_key {
                db.remove_image_from_all_collections(key)?;
                db.remove_image_from_all_events(key)?;
            }
            Ok(())
        })();
        if let Err(err) = result {
            nwg::simple_message("PhotoMatic", &format!("Failed to delete image: {err}"));
            return;
        }

        self.membership.borrow_mut().remove(&native_key);
        self.linked_images.borrow_mut().remove(&native_key);
        if let Some(key) = &counterpart_key {
            self.membership.borrow_mut().remove(key);
        }

        let old_len = {
            let mut images = self.images.borrow_mut();
            let old_len = images.len();
            images.remove(index);
            old_len
        };

        let Some(new_index) = index_after_removal(index, old_len) else {
            // The collection is now empty, so `show_current_image` (which would otherwise
            // persist this) never runs again — clear `current_img` directly instead.
            if let Some(collection_id) = *self.viewing_collection.borrow() {
                let db_path = self.db_path.borrow().clone();
                if let Ok(db) = db::ProjectDb::open(&db_path) {
                    let _ = db.set_collection_current_image(collection_id, None);
                }
            }
            return self.close();
        };
        *self.current_index.borrow_mut() = new_index;
        *self.showing_counterpart.borrow_mut() = false;
        self.image_cache.borrow_mut().clear();
        self.prefetch_in_flight.borrow_mut().clear();
        self.show_current_image();
    }

    /// Edit > Meta Data...: every database field for the current photo, in a dialog locked to
    /// this window (`nwg::modal_info_message`, unlike `nwg::simple_message`, takes a parent and
    /// disables it for the duration — a genuine modal). All of it is already sitting in the
    /// `ImageRecord` fetched when the viewer opened, so this needs no new database query.
    pub fn show_metadata(&self) {
        let images = self.images.borrow();
        let index = *self.current_index.borrow();
        let linked_images = self.linked_images.borrow();
        let showing_counterpart = *self.showing_counterpart.borrow();
        let Some(record) = record_to_display(&images, &linked_images, index, showing_counterpart) else { return };
        nwg::modal_info_message(&self.window, "Image Metadata", &format_metadata(record));
    }

    fn show_about(&self) {
        nwg::simple_message("About PhotoMatic Image Viewer", "PhotoMatic image viewer. Tischer 2026");
    }
}

/// A `schedule_prefetch` thread's result, sent back over `prefetch_tx`/`prefetch_notice`. Carries
/// the `image_frame` size the bitmap was fit to (not just the index) so `apply_prefetch_results`
/// can detect and discard one that finished after a resize made it the wrong size.
struct PrefetchResult {
    index: usize,
    frame_size: (u32, u32),
    bitmap: SendBitmap,
}

/// Wraps `nwg::Bitmap` so a freshly decoded one can cross the `mpsc::channel` from a prefetch
/// thread back to the UI thread. Safe because a GDI bitmap handle (`HBITMAP`), unlike a window
/// handle, has no thread affinity — Windows allows using or deleting it from any thread. Only the
/// *decoding* that produces it (WIC, backed by COM) needs its own apartment-threaded COM per
/// thread, which `schedule_prefetch`'s spawned closure sets up itself.
struct SendBitmap(nwg::Bitmap);
unsafe impl Send for SendBitmap {}

/// A `toggle_auto_correct` background thread's result, sent back over
/// `auto_correct_tx`/`auto_correct_notice`. `params` is `None` when the full-resolution decode
/// or pixel read failed (e.g. a RAW file WIC can't decode) — `apply_auto_correct_results` shows
/// an error for that case rather than silently doing nothing, since this is a deliberate click.
/// Naturally `Send` (a `String` and a plain `Copy` struct of `u8`s), unlike `PrefetchResult`,
/// which needs `SendBitmap`'s `unsafe impl` to cross the same kind of channel.
struct AutoCorrectResult {
    key: String,
    params: Option<color_correction::ColorCorrectionParams>,
}

/// Decodes `path`, scales it to fit inside `frame_size` preserving aspect ratio, then rotates
/// the *already-scaled* result `rotation_degrees` clockwise (0/90/180/270 — the current photo's
/// `ImageRecord::rotation`) — the synchronous path in `show_current_image` and every
/// `schedule_prefetch` background thread both go through this, each with their own
/// `nwg::ImageDecoder` (an `ImageDecoder`'s WIC factory is a COM object bound to whichever
/// thread created it, so a background thread can't reuse the viewer's own).
///
/// Scaling happens *before* rotating, not after, even though that means computing the fit
/// target against a width/height-swapped `frame_size` (via `swapped_for_rotation`) for a
/// 90°/270° rotation — and the scaled result is then *materialized* into real memory
/// (`materialize_bitmap`) before rotating it, rather than rotating the still-lazy scaler chain
/// directly. Both steps were forced by direct measurement, not just theory:
///
/// - Rotating the full-resolution decoded frame first, then scaling it down, took **14.5
///   seconds** in `as_bitmap()` alone for a 3000×2000 test photo (a real DSLR photo would be far
///   worse — reads as a hung window). This is a known WIC pitfall: `IWICBitmapFlipRotator`
///   wrapped directly around a JPEG decoder frame needs column-major access, but JPEG decoding
///   is row-sequential, so satisfying a 90°/270° rotation's `CopyPixels` call forces large
///   amounts of redundant re-decoding. Scaling first (mathematically identical for a 90°
///   multiple, since rotation commutes with uniform scaling) cuts the *source* resolution the
///   rotator has to fight with, but only to **2.4 seconds** — still the same underlying problem,
///   one layer down: the rotator now sits directly on the still-lazy `IWICBitmapScaler`, which
///   itself still has to consult the row-sequential JPEG decoder to answer the rotator's
///   column-major requests.
/// - Materializing the scaled result into a real, randomly-accessible `IWICBitmap` first (rather
///   than leaving it as a lazy scaler chain) fixes this at the source: the rotator then reads
///   from an actual pixel buffer, not a decoder, regardless of access pattern.
pub(crate) fn decode_and_fit(
    decoder: &nwg::ImageDecoder,
    path: &Path,
    frame_size: (u32, u32),
    rotation_degrees: i32,
    color_params: Option<&color_correction::ColorCorrectionParams>,
) -> Option<nwg::Bitmap> {
    let source = decoder.from_filename(&path.to_string_lossy()).ok()?;
    fit_source(decoder, &source, frame_size, rotation_degrees, color_params)
}

/// `decode_and_fit` for an image held in memory — a stored thumbnail (`thumbnails`), drawn with
/// the photo's rotation and color correction like the original.
pub(crate) fn decode_bytes_and_fit(
    decoder: &nwg::ImageDecoder,
    bytes: &[u8],
    frame_size: (u32, u32),
    rotation_degrees: i32,
    color_params: Option<&color_correction::ColorCorrectionParams>,
) -> Option<nwg::Bitmap> {
    let source = decoder.from_stream(bytes).ok()?;
    fit_source(decoder, &source, frame_size, rotation_degrees, color_params)
}

/// The part of `decode_and_fit` after opening the image: its first frame scaled to fit
/// `frame_size` (turned by `rotation_degrees`), color-corrected, then rotated.
fn fit_source(
    decoder: &nwg::ImageDecoder,
    source: &nwg::ImageSource,
    frame_size: (u32, u32),
    rotation_degrees: i32,
    color_params: Option<&color_correction::ColorCorrectionParams>,
) -> Option<nwg::Bitmap> {
    let frame = source.frame(0).ok()?;
    let fit_target_size = swapped_for_rotation(frame_size, rotation_degrees);
    let scaled = match fitted_target_size(fit_target_size, frame.size()) {
        Some(target) => decoder.resize_image(&frame, target).ok()?,
        None => frame,
    };
    let scaled = materialize_bitmap(decoder, &scaled)?;
    let scaled = match color_params {
        Some(params) => apply_color_correction(decoder, &scaled, params)?,
        None => scaled,
    };
    let rotated = rotate_frame(decoder, &scaled, rotation_degrees)?;
    rotated.as_bitmap().ok()
}

/// The stored, non-destructive corrections a photo is drawn and exported with: its rotation in
/// degrees and its Auto Correct color balance (with Blend), if any. The Image Viewer, the album
/// canvas and the album export all take them from here, so what the album shows on screen is
/// what its export prints.
pub(crate) fn render_corrections(record: &ImageRecord) -> (i32, Option<color_correction::ColorCorrectionParams>) {
    (record.rotation.unwrap_or(0), color_correction::from_record(record))
}

/// Forces `source` into a real, randomly-accessible in-memory `IWICBitmap` (via
/// `IWICImagingFactory::CreateBitmapFromSource`), rather than leaving it as a lazy chain of WIC
/// filters — see `decode_and_fit`'s doc comment for why this matters: `rotate_frame`'s
/// `IWICBitmapFlipRotator` needs efficient column-major reads, which only a materialized bitmap
/// (not a decoder or scaler still consulting one) can give it cheaply.
pub(crate) fn materialize_bitmap(decoder: &nwg::ImageDecoder, source: &nwg::ImageData) -> Option<nwg::ImageData> {
    use winapi::shared::winerror::S_OK;
    use winapi::um::wincodec::{IWICBitmap, IWICBitmapSource, IWICImagingFactory, WICBitmapCacheOnLoad};

    unsafe {
        let factory = &*(decoder.factory as *const IWICImagingFactory);
        let mut bitmap: *mut IWICBitmap = std::ptr::null_mut();
        if factory.CreateBitmapFromSource(source.frame as *const IWICBitmapSource, WICBitmapCacheOnLoad, &mut bitmap) != S_OK {
            return None;
        }
        Some(nwg::ImageData { frame: bitmap as *mut IWICBitmapSource })
    }
}

/// `size` with its components swapped when `rotation_degrees` is 90 or 270 (which swap width
/// and height), unchanged otherwise — used to fit an image *before* rotating it against a
/// target that accounts for the rotation to come. Kept as a free function, independent of WIC,
/// so it's unit-testable without either.
pub(crate) fn swapped_for_rotation(size: (u32, u32), rotation_degrees: i32) -> (u32, u32) {
    match rotation_degrees {
        90 | 270 => (size.1, size.0),
        _ => size,
    }
}

/// Sets a trackbar's position via raw `TBM_SETPOS`, unlike `nwg::TrackBar::set_pos` (which sends
/// `TBM_SETPOSNOTIFY` and so synchronously fires the same scroll notification a real user drag
/// would — see `refresh_blend_slider`'s doc comment for why that's unsafe to use for a
/// programmatic sync). A no-op if the trackbar's handle isn't bound to a real `HWND` yet.
fn set_trackbar_pos_silently(trackbar: &nwg::TrackBar, pos: usize) {
    use winapi::um::commctrl::TBM_SETPOS;
    use winapi::um::winuser::SendMessageW;

    if let Some(hwnd) = trackbar.handle.hwnd() {
        unsafe {
            SendMessageW(hwnd, TBM_SETPOS, 1, pos as isize);
        }
    }
}

/// Rotates `frame` clockwise by `rotation_degrees` (0/90/180/270) via WIC's
/// `IWICBitmapFlipRotator` — the same "wrap a WIC bitmap source, hand the wrapper back as a
/// plain `ImageData`" technique `nwg::ImageDecoder::resize_image` uses internally for scaling
/// (via `IWICBitmapScaler`). `nwg` has no rotate API of its own, so this reaches one level below
/// it: `nwg::ImageData::frame` and `nwg::ImageDecoder::factory` are `pub` fields specifically
/// enabling this kind of extension. `None` on any WIC failure, which the caller treats the same
/// as a decode failure (leaves the image blank, "preview unavailable").
pub(crate) fn rotate_frame(decoder: &nwg::ImageDecoder, frame: &nwg::ImageData, rotation_degrees: i32) -> Option<nwg::ImageData> {
    use winapi::shared::winerror::S_OK;
    use winapi::um::wincodec::{
        IWICBitmapFlipRotator, IWICBitmapSource, IWICImagingFactory, WICBitmapTransformRotate0,
        WICBitmapTransformRotate90, WICBitmapTransformRotate180, WICBitmapTransformRotate270,
    };

    let option = match rotation_degrees {
        90 => WICBitmapTransformRotate90,
        180 => WICBitmapTransformRotate180,
        270 => WICBitmapTransformRotate270,
        _ => WICBitmapTransformRotate0,
    };

    unsafe {
        let factory = &*(decoder.factory as *const IWICImagingFactory);
        let mut rotator: *mut IWICBitmapFlipRotator = std::ptr::null_mut();
        if factory.CreateBitmapFlipRotator(&mut rotator) != S_OK {
            return None;
        }
        if (&*rotator).Initialize(frame.frame as *const IWICBitmapSource, option) != S_OK {
            return None;
        }
        Some(nwg::ImageData { frame: rotator as *mut IWICBitmapSource })
    }
}

/// Reads `image` as a flat, top-to-bottom, left-to-right buffer of 24bpp RGB triples, converting
/// from whatever pixel format the source actually has (via `WICConvertBitmapSource`, a one-call
/// convert-and-copy that needs no `IWICImagingFactory` — unlike `materialize_bitmap`/
/// `rotate_frame`, which build filters off `decoder.factory`). `None` on any WIC failure. Used
/// both to read pixel statistics (`compute_auto_correct_params`) and, by `apply_color_correction`
/// below, as the format every correction is computed and written back against.
fn read_rgb24_pixels(image: &nwg::ImageData) -> Option<(u32, u32, Vec<u8>)> {
    use winapi::shared::winerror::S_OK;
    use winapi::um::wincodec::{GUID_WICPixelFormat24bppRGB, IWICBitmapSource, WICConvertBitmapSource};

    let (width, height) = image.size();
    unsafe {
        let mut converted: *mut IWICBitmapSource = std::ptr::null_mut();
        let source = image.frame as *const IWICBitmapSource;
        if WICConvertBitmapSource(&GUID_WICPixelFormat24bppRGB, source, &mut converted) != S_OK {
            return None;
        }
        let stride = width * 3;
        let mut buffer = vec![0u8; (stride * height) as usize];
        let copied = (&*converted).CopyPixels(std::ptr::null(), stride, buffer.len() as u32, buffer.as_mut_ptr()) == S_OK;
        (&*converted).Release();
        if !copied {
            return None;
        }
        Some((width, height, buffer))
    }
}

/// Applies `params`'s per-channel Simplest Color Balance stretch to every pixel of `image`,
/// blended by `params.blend` (via `color_correction::build_blended_lut` — the Blend slider),
/// returning a new, real (`CreateBitmapFromMemory`-backed) `ImageData` in canonical 24bpp RGB —
/// regardless of `image`'s own native pixel format, via `read_rgb24_pixels`. Shared by
/// `decode_and_fit` (on-screen display) and `export::export_one` (recompressed export), so this
/// pixel-walk/WIC-interop logic lives in exactly one place, meaning both already automatically
/// respect whatever blend is stored for the photo. `None` on any WIC failure, handled
/// the same as every other stage in this pipeline (falls back to "preview unavailable" on
/// display, an export error during export).
pub(crate) fn apply_color_correction(
    decoder: &nwg::ImageDecoder,
    image: &nwg::ImageData,
    params: &color_correction::ColorCorrectionParams,
) -> Option<nwg::ImageData> {
    use winapi::shared::winerror::S_OK;
    use winapi::um::wincodec::{GUID_WICPixelFormat24bppRGB, IWICBitmap, IWICImagingFactory};

    let (width, height, mut buffer) = read_rgb24_pixels(image)?;

    let luts = [
        color_correction::build_blended_lut(params.black[0], params.white[0], params.blend),
        color_correction::build_blended_lut(params.black[1], params.white[1], params.blend),
        color_correction::build_blended_lut(params.black[2], params.white[2], params.blend),
    ];
    for pixel in buffer.chunks_exact_mut(3) {
        pixel[0] = luts[0][pixel[0] as usize];
        pixel[1] = luts[1][pixel[1] as usize];
        pixel[2] = luts[2][pixel[2] as usize];
    }

    let stride = width * 3;
    unsafe {
        let factory = &*(decoder.factory as *const IWICImagingFactory);
        let mut bitmap: *mut IWICBitmap = std::ptr::null_mut();
        let created = factory.CreateBitmapFromMemory(
            width,
            height,
            &GUID_WICPixelFormat24bppRGB,
            stride,
            buffer.len() as u32,
            buffer.as_ptr(),
            &mut bitmap,
        );
        if created != S_OK {
            return None;
        }
        Some(nwg::ImageData { frame: bitmap as *mut winapi::um::wincodec::IWICBitmapSource })
    }
}

/// Decodes the *full-resolution* source at `path` (no scaling — statistically meaningful clip
/// points need the real pixel distribution, not a viewport-sized preview) and computes its
/// Simplest Color Balance correction. The one part of `toggle_auto_correct`'s background
/// thread that touches WIC; kept separate so the thread closure itself stays plain glue.
fn compute_auto_correct_params(decoder: &nwg::ImageDecoder, path: &Path) -> Option<color_correction::ColorCorrectionParams> {
    let source = decoder.from_filename(&path.to_string_lossy()).ok()?;
    let frame = source.frame(0).ok()?;
    let (_, _, buffer) = read_rgb24_pixels(&frame)?;
    Some(color_correction::compute_scb_params(&buffer, 3, color_correction::DEFAULT_CLIP_FRACTION))
}

/// The pixel size an `img`-sized frame should be resized to so it fits inside `frame_size`
/// without changing its aspect ratio. `nwg::ImageFrame` centers a bitmap smaller than the control
/// and crops one larger than it, but never scales (confirmed by reading `image_frame.rs`) —
/// without this, a full-resolution DSLR photo would only ever show its center crop. `None` when
/// either size has a zero dimension (nothing meaningful to fit to/from), in which case the caller
/// falls back to the frame's native size.
fn fitted_target_size(frame_size: (u32, u32), img: (u32, u32)) -> Option<[u32; 2]> {
    let (frame_w, frame_h) = frame_size;
    let (img_w, img_h) = img;
    if frame_w == 0 || frame_h == 0 || img_w == 0 || img_h == 0 {
        return None;
    }

    let scale = (frame_w as f64 / img_w as f64).min(frame_h as f64 / img_h as f64);
    Some([((img_w as f64 * scale).round() as u32).max(1), ((img_h as f64 * scale).round() as u32).max(1)])
}

/// Which photo indices `schedule_prefetch` should try to have decoded ahead of time once
/// `current` is showing: the next two (favoring the direction Next moves, since that's the more
/// common browsing direction and the user's explicit ask — buffering "the next next image") and
/// the one before. Bounds-checked against `len` and never includes `current` itself. Kept as a
/// free function, independent of `RefCell`/threading, so it's unit-testable on its own.
fn prefetch_targets(current: usize, len: usize) -> Vec<usize> {
    let mut targets = Vec::new();
    if current + 1 < len {
        targets.push(current + 1);
    }
    if current + 2 < len {
        targets.push(current + 2);
    }
    if current > 0 {
        targets.push(current - 1);
    }
    targets
}

/// Every `ImageRecord` field as a label:value line, for the Meta Data dialog. Reuses
/// `context_tabs`'s exposure time/GPS formatting so the same photo reads identically here and
/// in the photo table.
fn format_metadata(record: &ImageRecord) -> String {
    let date_taken = record.corrected_date_taken.map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default();
    let metadata_read_at =
        record.metadata_read_at.map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default();

    format!(
        "Path: {}\nType: {}\nDirectory: {}\nDate taken: {}\nWidth: {}\nHeight: {}\nExposure time: {}\nISO: {}\nFocal length: {}\nLocation: {}\nAltitude: {}\nMetadata read at: {}",
        record.path,
        record.image_type,
        record.toplevel_dir.as_deref().unwrap_or(""),
        date_taken,
        record.width.map(|w| w.to_string()).unwrap_or_default(),
        record.height.map(|h| h.to_string()).unwrap_or_default(),
        context_tabs::format_exposure_time(record.exposure_time),
        record.iso.map(|i| i.to_string()).unwrap_or_default(),
        record.focal_length.map(|f| format!("{f:.1}mm")).unwrap_or_default(),
        context_tabs::format_gps_coordinates(record.gps_latitude, record.gps_longitude),
        context_tabs::format_gps_altitude(record.gps_altitude),
        metadata_read_at,
    )
}

/// The status bar text for the photo at `index` of `count`: its position, its path, and — when
/// Windows' built-in codecs couldn't decode it (e.g. a `.CR2`) — "preview unavailable".
fn status_text(path: &str, index: usize, count: usize, decoded: bool) -> String {
    let suffix = if decoded { "" } else { " \u{2014} preview unavailable" };
    format!("{} of {} \u{b7} {}{}", index + 1, count, path, suffix)
}

/// The Properties pane's PHOTO section: file name, folder, date taken (the corrected value
/// everything else orders by, plus the original when a time correction shifted it), pixel
/// size, exposure settings, and location — one line each, omitting lines whose data is
/// missing (e.g. before Generate MetaData has run). Reuses `context_tabs`'s exposure/GPS
/// formatting so a photo reads the same here as in the photo table.
fn photo_summary(record: &ImageRecord) -> String {
    let format_date = |d: chrono::NaiveDateTime| d.format("%Y-%m-%d %H:%M:%S").to_string();
    let file_name = record.path.rsplit(['/', '\\']).next().unwrap_or(&record.path);
    let mut lines = vec![file_name.to_string()];
    if let Some(dir) = &record.toplevel_dir {
        lines.push(format!("Folder: {dir}"));
    }
    match record.corrected_date_taken {
        Some(taken) => {
            lines.push(format!("Taken: {}", format_date(taken)));
            if let Some(original) = record.date_taken.filter(|original| *original != taken) {
                lines.push(format!("Original: {}", format_date(original)));
            }
        }
        None => lines.push("Taken: unknown".to_string()),
    }
    if let (Some(width), Some(height)) = (record.width, record.height) {
        lines.push(format!("{width} \u{d7} {height}"));
    }
    let exposure: Vec<String> = [
        record.focal_length.map(|f| format!("{f:.1}mm")),
        Some(context_tabs::format_exposure_time(record.exposure_time)).filter(|t| !t.is_empty()),
        record.iso.map(|iso| format!("ISO {iso}")),
    ]
    .into_iter()
    .flatten()
    .collect();
    if !exposure.is_empty() {
        lines.push(exposure.join(" \u{b7} "));
    }
    let location = context_tabs::format_gps_coordinates(record.gps_latitude, record.gps_longitude);
    if !location.is_empty() {
        let altitude = context_tabs::format_gps_altitude(record.gps_altitude);
        lines.push(if altitude.is_empty() { location } else { format!("{location} ({altitude})") });
    }
    lines.join("\r\n")
}

/// Formats a collection toggle button's label: the collection's name, then its shortcut letter
/// in parentheses with the `&` mnemonic on the letter itself (e.g. "Landscape (&L)"), so Alt+L
/// still toggles it exactly as before, now with the name visible instead of just the letter.
fn collection_button_label(name: &str, shortcut: &str) -> String {
    format!("{} (&{})", name, shortcut)
}

/// The `ImageRecord` `show_current_image`/`show_metadata` should render for `index`: the
/// linked counterpart from `linked_images` when `showing_counterpart` is set and one exists
/// for the photo at `index`, otherwise the photo at `index` itself. `None` only when `index`
/// is out of `images`' bounds. Kept as a free function, independent of NWG's controls/`RefCell`
/// borrows, so it's unit-testable without a window.
fn record_to_display<'a>(
    images: &'a [ImageRecord],
    linked_images: &'a HashMap<String, ImageRecord>,
    index: usize,
    showing_counterpart: bool,
) -> Option<&'a ImageRecord> {
    let native = images.get(index)?;
    if showing_counterpart {
        Some(linked_images.get(&native.key).unwrap_or(native))
    } else {
        Some(native)
    }
}

/// The index `delete_current_image` should select after removing `removed_index` from a list
/// that had `old_len` items — stays at `removed_index` (now pointing at what was the next
/// item) unless that was the last item, in which case it steps back to the new last item.
/// `None` when the list is now empty (the caller should close the window instead). Kept as a
/// free function so this arithmetic is unit-testable without a window or database.
fn index_after_removal(removed_index: usize, old_len: usize) -> Option<usize> {
    let new_len = old_len.saturating_sub(1);
    if new_len == 0 {
        None
    } else if removed_index >= new_len {
        Some(new_len - 1)
    } else {
        Some(removed_index)
    }
}

/// The rotation (degrees clockwise) after rotating `current` 90° further, wrapping past 270°
/// back to 0° — the Rotate button/Alt+R's core arithmetic. `None` (no rotation recorded yet) is
/// treated as 0°. Kept as a free function, independent of the database or WIC, so it's
/// unit-testable without either.
fn next_rotation(current: Option<i32>) -> i32 {
    (current.unwrap_or(0) + 90) % 360
}

/// What `persist_current_image` should write as `collections.current_img` for the photo at
/// `index` in `images` — `None` when it's the first photo, so the DB column stays `NULL` for
/// the common "start of the collection" case instead of redundantly storing its key. Kept as a
/// free function so this is unit-testable without a window or database.
fn current_img_for_index(images: &[ImageRecord], index: usize) -> Option<String> {
    if index == 0 {
        None
    } else {
        images.get(index).map(|r| r.key.clone())
    }
}

/// The index `App::open_collection_viewer` should start the viewer on, given the collection's
/// stored `current_img` and a freshly-queried image list: the position of that key if it's
/// still present, otherwise 0 — covering both `current_img` being `None` (never viewed, or was
/// viewing the first photo) and it naming a photo since removed from the collection. Kept as a
/// free function so this is unit-testable without a window or database.
/// The status line while picking a photo for the album: what it is for, then the usual line.
pub fn pick_status(line: String, pick_for: Option<&str>) -> String {
    match pick_for {
        Some(what) => format!("Choose a photo for {what}, then press Select \u{2014} {line}"),
        None => line,
    }
}

pub fn start_index_for_current_img(images: &[ImageRecord], current_img: Option<&str>) -> usize {
    current_img.and_then(|key| images.iter().position(|r| r.key == key)).unwrap_or(0)
}

/// Parses the Image Nr box's text as a 1-based photo position and, if it names a valid one
/// among `image_count` photos, returns the corresponding 0-based index — `jump_to_image_number`'s
/// core logic. `None` for anything that doesn't land in `1..=image_count` (non-numeric, empty,
/// zero, too large, or `image_count == 0`), so the caller can leave the current photo unchanged.
/// Kept as a free function so this is unit-testable without a window.
fn parse_target_image_number(text: &str, image_count: usize) -> Option<usize> {
    let number: usize = text.trim().parse().ok()?;
    if number == 0 || number > image_count {
        return None;
    }
    Some(number - 1)
}

/// The system icon fonts, newest first: Windows 11's Segoe Fluent Icons, then Windows 10's
/// Segoe MDL2 Assets (same code points for the glyphs used here).
const ICON_FONT_FAMILIES: [&str; 2] = ["Segoe Fluent Icons", "Segoe MDL2 Assets"];
/// Segoe icon-font glyphs: "FullScreen" (pop out) and "BackToWindow" (dock).
const POP_OUT_GLYPH: &str = "\u{E740}";
const DOCK_GLYPH: &str = "\u{E73F}";

/// The first installed system icon font from `ICON_FONT_FAMILIES`, if any.
pub fn icon_font_family(installed: &[String]) -> Option<&'static str> {
    ICON_FONT_FAMILIES.iter().copied().find(|family| installed.iter().any(|f| f.eq_ignore_ascii_case(family)))
}

/// The Pop Out/Dock button's face: a full-screen glyph while docked (pop out), a back-to-window
/// glyph while floating (dock), or plain words when no icon font is installed.
pub fn dock_button_text(docked: bool, has_icon_font: bool) -> &'static str {
    match (docked, has_icon_font) {
        (true, true) => POP_OUT_GLYPH,
        (false, true) => DOCK_GLYPH,
        (true, false) => "Pop Out",
        (false, false) => "Dock",
    }
}

/// The Pop Out/Dock button's tooltip, naming the action and its menu twin.
pub fn dock_button_tooltip(docked: bool) -> &'static str {
    if docked {
        "Pop Out into its own window (Image > Pop Out)"
    } else {
        "Dock into the main window (View > Dock), or drag the window onto it"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(key: &str, path: &str) -> ImageRecord {
        ImageRecord { key: key.to_string(), path: path.to_string(), image_type: "jpg".to_string(), ..ImageRecord::default() }
    }

    #[test]
    fn render_corrections_carry_rotation_and_color_balance() {
        let record = ImageRecord {
            rotation: Some(90),
            color_black_r: Some(10),
            color_black_g: Some(12),
            color_black_b: Some(14),
            color_white_r: Some(240),
            color_white_g: Some(242),
            color_white_b: Some(244),
            color_blend: Some(0.75),
            ..image("k", "a.jpg")
        };
        let (rotation, color) = render_corrections(&record);
        assert_eq!(rotation, 90);
        assert_eq!(
            color,
            Some(color_correction::ColorCorrectionParams { black: [10, 12, 14], white: [240, 242, 244], blend: 0.75 })
        );
    }

    #[test]
    fn render_corrections_of_an_untouched_photo_are_none() {
        assert_eq!(render_corrections(&image("k", "a.jpg")), (0, None));
    }

    #[test]
    fn status_text_shows_position_and_path() {
        assert_eq!(status_text("50D/a.jpg", 2, 12, true), "3 of 12 \u{b7} 50D/a.jpg");
    }

    #[test]
    fn status_text_flags_an_undecodable_photo() {
        assert_eq!(status_text("50D/a.CR2", 0, 1, false), "1 of 1 \u{b7} 50D/a.CR2 \u{2014} preview unavailable");
    }

    #[test]
    fn photo_summary_lists_every_present_field() {
        let taken = chrono::NaiveDate::from_ymd_opt(2026, 7, 14).unwrap().and_hms_opt(17, 20, 16).unwrap();
        let record = ImageRecord {
            path: "Pixel 7/PXL_1.jpg".to_string(),
            toplevel_dir: Some("Pixel 7".to_string()),
            date_taken: Some(taken + chrono::Duration::minutes(24)),
            corrected_date_taken: Some(taken),
            width: Some(4080),
            height: Some(3072),
            focal_length: Some(6.8),
            exposure_time: Some(1.0 / 125.0),
            iso: Some(50),
            gps_latitude: Some(0.03571),
            gps_longitude: Some(36.92957),
            gps_altitude: Some(1620.0),
            ..Default::default()
        };
        assert_eq!(
            photo_summary(&record),
            "PXL_1.jpg\r\nFolder: Pixel 7\r\nTaken: 2026-07-14 17:20:16\r\nOriginal: 2026-07-14 17:44:16\r\n\
             4080 \u{d7} 3072\r\n6.8mm \u{b7} 1/125s \u{b7} ISO 50\r\n0.03571, 36.92957 (1620m)"
        );
    }

    #[test]
    fn photo_summary_omits_missing_metadata() {
        let record = ImageRecord { path: "a.CR2".to_string(), ..Default::default() };
        assert_eq!(photo_summary(&record), "a.CR2\r\nTaken: unknown");
    }

    #[test]
    fn collection_button_label_wraps_shortcut_in_parens_with_mnemonic() {
        assert_eq!(collection_button_label("Landscape", "l"), "Landscape (&l)");
    }

    #[test]
    fn record_to_display_returns_native_when_not_toggled() {
        let images = vec![image("a", "a.jpg")];
        let linked = HashMap::from([("a".to_string(), image("a-raw", "a.cr2"))]);

        let record = record_to_display(&images, &linked, 0, false).unwrap();

        assert_eq!(record.key, "a");
    }

    #[test]
    fn record_to_display_returns_counterpart_when_toggled_and_present() {
        let images = vec![image("a", "a.jpg")];
        let linked = HashMap::from([("a".to_string(), image("a-raw", "a.cr2"))]);

        let record = record_to_display(&images, &linked, 0, true).unwrap();

        assert_eq!(record.key, "a-raw");
    }

    #[test]
    fn record_to_display_falls_back_to_native_when_toggled_but_no_counterpart() {
        let images = vec![image("a", "a.jpg")];
        let linked = HashMap::new();

        let record = record_to_display(&images, &linked, 0, true).unwrap();

        assert_eq!(record.key, "a");
    }

    #[test]
    fn record_to_display_returns_none_for_out_of_bounds_index() {
        let images = vec![image("a", "a.jpg")];
        let linked = HashMap::new();

        assert!(record_to_display(&images, &linked, 5, false).is_none());
    }

    #[test]
    fn index_after_removal_advances_to_next_when_not_last() {
        assert_eq!(index_after_removal(2, 5), Some(2));
    }

    #[test]
    fn index_after_removal_steps_back_when_last_was_removed() {
        assert_eq!(index_after_removal(4, 5), Some(3));
    }

    #[test]
    fn index_after_removal_is_none_when_list_becomes_empty() {
        assert_eq!(index_after_removal(0, 1), None);
    }

    #[test]
    fn parse_target_image_number_accepts_the_first_and_last_valid_position() {
        assert_eq!(parse_target_image_number("1", 5), Some(0));
        assert_eq!(parse_target_image_number("5", 5), Some(4));
    }

    #[test]
    fn parse_target_image_number_trims_surrounding_whitespace() {
        assert_eq!(parse_target_image_number("  3  ", 5), Some(2));
    }

    #[test]
    fn parse_target_image_number_rejects_zero() {
        assert_eq!(parse_target_image_number("0", 5), None);
    }

    #[test]
    fn parse_target_image_number_rejects_a_position_past_the_end() {
        assert_eq!(parse_target_image_number("6", 5), None);
    }

    #[test]
    fn parse_target_image_number_rejects_non_numeric_text() {
        assert_eq!(parse_target_image_number("abc", 5), None);
    }

    #[test]
    fn parse_target_image_number_rejects_empty_text() {
        assert_eq!(parse_target_image_number("", 5), None);
    }

    #[test]
    fn parse_target_image_number_rejects_everything_when_there_are_no_images() {
        assert_eq!(parse_target_image_number("1", 0), None);
    }

    #[test]
    fn next_rotation_from_none_is_90() {
        assert_eq!(next_rotation(None), 90);
    }

    #[test]
    fn next_rotation_advances_by_90() {
        assert_eq!(next_rotation(Some(90)), 180);
        assert_eq!(next_rotation(Some(180)), 270);
    }

    #[test]
    fn next_rotation_wraps_from_270_to_0() {
        assert_eq!(next_rotation(Some(270)), 0);
    }

    #[test]
    fn current_img_for_index_is_none_for_the_first_photo() {
        let images = vec![image("a", "a.jpg"), image("b", "b.jpg")];
        assert_eq!(current_img_for_index(&images, 0), None);
    }

    #[test]
    fn current_img_for_index_is_the_key_for_a_later_photo() {
        let images = vec![image("a", "a.jpg"), image("b", "b.jpg")];
        assert_eq!(current_img_for_index(&images, 1), Some("b".to_string()));
    }

    #[test]
    fn the_status_line_says_what_a_pick_is_for() {
        assert_eq!(pick_status("a.jpg (1 of 3)".into(), None), "a.jpg (1 of 3)");
        let line = pick_status("a.jpg (1 of 3)".into(), Some("photo area B on pages 2\u{2013}3"));
        assert!(line.starts_with("Choose a photo for photo area B on pages 2\u{2013}3, then press Select"));
        assert!(line.ends_with("a.jpg (1 of 3)"));
    }

    #[test]
    fn start_index_for_current_img_is_zero_when_none() {
        let images = vec![image("a", "a.jpg"), image("b", "b.jpg")];
        assert_eq!(start_index_for_current_img(&images, None), 0);
    }

    #[test]
    fn start_index_for_current_img_finds_a_present_key() {
        let images = vec![image("a", "a.jpg"), image("b", "b.jpg")];
        assert_eq!(start_index_for_current_img(&images, Some("b")), 1);
    }

    #[test]
    fn start_index_for_current_img_falls_back_to_zero_when_key_is_gone() {
        let images = vec![image("a", "a.jpg"), image("b", "b.jpg")];
        assert_eq!(start_index_for_current_img(&images, Some("deleted")), 0);
    }

    #[test]
    fn start_index_for_current_img_falls_back_to_zero_for_an_empty_list() {
        let images: Vec<ImageRecord> = vec![];
        assert_eq!(start_index_for_current_img(&images, Some("a")), 0);
    }

    #[test]
    fn swapped_for_rotation_swaps_for_a_quarter_turn() {
        assert_eq!(swapped_for_rotation((1000, 750), 90), (750, 1000));
        assert_eq!(swapped_for_rotation((1000, 750), 270), (750, 1000));
    }

    #[test]
    fn swapped_for_rotation_leaves_size_unchanged_for_0_or_180() {
        assert_eq!(swapped_for_rotation((1000, 750), 0), (1000, 750));
        assert_eq!(swapped_for_rotation((1000, 750), 180), (1000, 750));
    }

    #[test]
    fn prefetch_targets_looks_two_ahead_and_one_behind_in_the_middle() {
        assert_eq!(prefetch_targets(5, 10), vec![6, 7, 4]);
    }

    #[test]
    fn prefetch_targets_omits_out_of_bounds_neighbors_at_the_start() {
        assert_eq!(prefetch_targets(0, 10), vec![1, 2]);
    }

    #[test]
    fn prefetch_targets_omits_out_of_bounds_neighbors_at_the_end() {
        assert_eq!(prefetch_targets(9, 10), vec![8]);
    }

    #[test]
    fn prefetch_targets_is_empty_for_a_single_image() {
        assert_eq!(prefetch_targets(0, 1), Vec::<usize>::new());
    }

    #[test]
    fn fitted_target_size_scales_down_preserving_aspect_ratio() {
        let target = fitted_target_size((100, 100), (200, 100)).unwrap();
        assert_eq!(target, [100, 50]);
    }

    #[test]
    fn fitted_target_size_scales_up_preserving_aspect_ratio() {
        let target = fitted_target_size((400, 400), (100, 200)).unwrap();
        assert_eq!(target, [200, 400]);
    }

    #[test]
    fn fitted_target_size_is_none_for_a_zero_sized_frame() {
        assert!(fitted_target_size((0, 100), (200, 100)).is_none());
    }

    #[test]
    fn icon_font_prefers_fluent_then_mdl2() {
        let both = vec!["Arial".to_string(), "Segoe MDL2 Assets".to_string(), "segoe fluent icons".to_string()];
        assert_eq!(icon_font_family(&both), Some("Segoe Fluent Icons"));
        let mdl2 = vec!["Segoe MDL2 Assets".to_string()];
        assert_eq!(icon_font_family(&mdl2), Some("Segoe MDL2 Assets"));
        assert_eq!(icon_font_family(&["Arial".to_string()]), None);
    }

    #[test]
    fn dock_button_shows_pop_out_while_docked_and_dock_while_floating() {
        assert_eq!(dock_button_text(true, true), POP_OUT_GLYPH);
        assert_eq!(dock_button_text(false, true), DOCK_GLYPH);
        assert_eq!(dock_button_text(true, false), "Pop Out");
        assert_eq!(dock_button_text(false, false), "Dock");
        assert!(dock_button_tooltip(true).starts_with("Pop Out"));
        assert!(dock_button_tooltip(false).starts_with("Dock"));
    }
}

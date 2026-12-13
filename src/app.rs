use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::stretch::geometry::{Rect, Size};
use nwg::stretch::style::{AlignItems, Dimension as D, FlexDirection};

use crate::thumbnails;
use crate::album_export;
use crate::album_export_modal;
use crate::album_export_progress_modal;
use crate::album_view;
use crate::collection_modal;
use crate::collection_tree::{self, TreeNodeKind};
use crate::context_tabs;
use crate::dark_mode;
use crate::docking::{self, DockedDoc};
use crate::db;
use crate::event_tree;
use crate::exif;
use crate::explorer;
use crate::export;
use crate::export_modal;
use crate::export_progress_modal;
use crate::image_viewer;
use crate::keyboard;
use crate::nav_tree;
use crate::panel_background;
use crate::project::{self, EventThresholds, FileExtensions, ProjectFile};
use crate::properties_pane::{self, PropertiesPage};
use crate::scan;
use crate::settings::{self, AppConfig};
use crate::settings_modal;
use crate::shortcuts::{self, ShortcutAction};
use crate::time_links_modal;
use crate::tree_icons;
use crate::ui_layout::{after, below, fixed, full_row, set_multiline_text, set_status_bar_visible, status_bar_height, system_face_color, uniform};
use crate::ui_labels;
use crate::window_mode;

const PROJECT_FILTER: &str = "PhotoMatic Project(*.json)";

/// Width of the Library pane (left), as a fraction of the window width.
const NAV_WIDTH_PERCENT: f32 = 0.2;
/// Fixed width of the Properties pane (right), in points. A Win32 property inspector is
/// conventionally a fixed-width column rather than a proportional one, so the content area
/// (which flex-grows between the two panes) gets every extra pixel a wider window provides.
const PROPERTIES_WIDTH: f32 = 300.0;

/// Background color of the Context Window (the content area between the two panes).
const LIGHT_PANEL_COLOR: [u8; 3] = [245, 245, 245];

/// The main window's caption; while the Image Viewer is docked it becomes
/// "<viewer title> - PhotoMatic" (`docking::docked_window_title`).
const APP_TITLE: &str = "PhotoMatic";

/// Height of the toolbar strip below the menu bar, and of the buttons inside it.
const TOOLBAR_HEIGHT: f32 = 36.0;
const TOOLBAR_BUTTON_HEIGHT: f32 = 26.0;
/// Toolbar button widths: the file commands are short words, the project commands longer.
const TOOLBAR_SMALL_BUTTON_WIDTH: f32 = 64.0;
const TOOLBAR_LARGE_BUTTON_WIDTH: f32 = 150.0;
/// Gap between two toolbar buttons, and the wider gap separating the File and Project groups.
const TOOLBAR_BUTTON_GAP: f32 = 4.0;
const TOOLBAR_GROUP_GAP: f32 = 16.0;
/// Size of each marquee progress bar at the toolbar's right end (shown only while running).
const TOOLBAR_PROGRESS_WIDTH: f32 = 120.0;
const TOOLBAR_PROGRESS_HEIGHT: f32 = 14.0;

/// Height of a pane's small upper-case header ("LIBRARY"/"PROPERTIES") and of the
/// Properties pane's bold title line below it.
const PANE_HEADER_HEIGHT: f32 = 22.0;
const PANE_TITLE_HEIGHT: f32 = 26.0;
/// Inner padding of the Library and Properties panes.
const PANE_PADDING: f32 = 8.0;

/// Standard row height for one-line controls (labels, inputs, buttons) in the Properties pane,
/// and the vertical gap between rows.
const ROW_HEIGHT: f32 = 26.0;
const ROW_GAP: f32 = 6.0;
/// A small caption row (e.g. "Source Directory:") directly above the control it describes.
const CAPTION_HEIGHT: f32 = 18.0;
/// Width of the Browse... button.
const BROWSE_BUTTON_WIDTH: f32 = 90.0;
/// Width of each File Types checkbox.
const FILE_TYPE_CHECKBOX_WIDTH: f32 = 72.0;
/// Width of each Event Gaps/Event Distance numeric input and of the unit label after it.
const EVENT_THRESHOLD_INPUT_WIDTH: f32 = 45.0;
const EVENT_THRESHOLD_UNIT_LABEL_WIDTH: f32 = 36.0;
/// Height of a multi-line read-only details label on a Properties page.
const DETAILS_HEIGHT: f32 = 96.0;
/// Height of the Event page's multi-line Notes box.
const NOTES_HEIGHT: f32 = 96.0;
/// Width of the Event page's Previous/Next buttons, which share one row.
const EVENT_NAV_BUTTON_WIDTH: f32 = 90.0;

/// Sets a menu item's text after creation. `nwg::MenuItem` has no `set_text`, so this sends
/// `SetMenuItemInfoW` directly — the same raw-winapi pattern `tree_hit_test_at_cursor` uses for
/// queries NWG doesn't wrap. Used for the Project menu's Generate/Update MetaData item, whose
/// label follows the database state the same way its toolbar button's does.
/// The collection Delete confirmation, naming the albums that go with it.
fn delete_collection_prompt(album_count: usize) -> String {
    match album_count {
        0 => "Delete this collection? This cannot be undone.".to_string(),
        1 => "Delete this collection and the album made from it? This cannot be undone.".to_string(),
        n => format!("Delete this collection and the {n} albums made from it? This cannot be undone."),
    }
}

fn set_menu_item_text(item: &nwg::MenuItem, text: &str) {
    use winapi::um::winuser::{SetMenuItemInfoW, MENUITEMINFOW, MIIM_STRING};

    let Some((hmenu, id)) = item.handle.hmenu_item() else { return };
    let mut wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let mut info: MENUITEMINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<MENUITEMINFOW>() as u32;
        info.fMask = MIIM_STRING;
        info.dwTypeData = wide.as_mut_ptr();
        SetMenuItemInfoW(hmenu, id, 0, &info);
    }
}

/// Finds the tree item under the current cursor position, if any. `nwg::TreeView`
/// exposes no "item under a point" query of its own, so this sends `TVM_HITTEST`
/// directly to the control's `HWND` — the same low-level-winapi-call pattern
/// `crate::keyboard::key_down` uses for modifier keys, needed here because right-clicking a
/// Win32 tree view doesn't move its selection the way a left click does.
fn tree_hit_test_at_cursor(tree: &nwg::TreeView) -> Option<nwg::TreeItem> {
    use winapi::shared::windef::POINT;
    use winapi::um::commctrl::{TVHITTESTINFO, TVHT_ONITEM, TVHT_ONITEMRIGHT, TVM_HITTEST};

    let hwnd = tree.handle.hwnd()?;
    let (x, y) = nwg::GlobalCursor::local_position(tree, None);

    let mut hit_test = TVHITTESTINFO { pt: POINT { x, y }, flags: 0, hItem: std::ptr::null_mut() };
    unsafe {
        winapi::um::winuser::SendMessageW(
            hwnd,
            TVM_HITTEST,
            0,
            &mut hit_test as *mut TVHITTESTINFO as isize,
        );
    }

    // `TVHT_ONITEMRIGHT` counts too: the tree uses full-row selection
    // (`tree_icons::apply_explorer_style`), so the blank space right of a short label is
    // part of that item's row and selects it just like a click on the label does.
    if hit_test.hItem.is_null() || hit_test.flags & (TVHT_ONITEM | TVHT_ONITEMRIGHT) == 0 {
        None
    } else {
        Some(nwg::TreeItem { handle: hit_test.hItem })
    }
}

/// Makes `item` the tree's real selection (the caret item), scrolling it into view.
/// `nwg::TreeView::select_item` only sets the item's `TVIS_SELECTED` highlight state, which
/// leaves the actual selection where it was and fires no `TVN_SELCHANGED` — so the Properties
/// pane (driven by `OnTreeItemSelectionChanged`) would keep showing the previous node. This
/// sends `TVM_SELECTITEM`/`TVGN_CARET` instead, exactly what a click or arrow key does.
fn select_tree_item(tree: &nwg::TreeView, item: winapi::um::commctrl::HTREEITEM) {
    use winapi::um::commctrl::{TVGN_CARET, TVM_SELECTITEM};

    if let Some(hwnd) = tree.handle.hwnd() {
        unsafe {
            winapi::um::winuser::SendMessageW(hwnd, TVM_SELECTITEM, TVGN_CARET as usize, item as isize);
        }
    }
}

/// Removes the tab-strip header at `index` from `container`. `nwg::TabsContainer`/`Tab`
/// has no `TCM_DELETEITEM` wrapper — `Tab::drop` (native-windows-gui 1.0.13) only destroys
/// the tab's own content-pane HWND, not the tab-strip's separate header item — so this
/// sends the message directly, the same low-level pattern `tree_hit_test_at_cursor` above
/// uses for `TVM_HITTEST`. Without this, a closed tab's header lingers in the strip forever.
fn remove_tab_strip_item(container: &nwg::TabsContainer, index: usize) {
    use winapi::um::commctrl::TCM_DELETEITEM;

    if let Some(hwnd) = container.handle.hwnd() {
        unsafe {
            winapi::um::winuser::SendMessageW(hwnd, TCM_DELETEITEM, index, 0);
        }
    }
}

/// Finds the tab-strip header index under the current cursor position, if any (`None` if
/// the cursor isn't over a header) — the tab-strip analogue of `tree_hit_test_at_cursor`,
/// using `TCM_HITTEST` since `nwg::TabsContainer` has no such query of its own. Unlike
/// `TVM_HITTEST`, the hit item comes back as `TCM_HITTEST`'s return value itself, not a
/// field on the info struct.
fn tab_strip_hit_test_at_cursor(container: &nwg::TabsContainer) -> Option<usize> {
    use winapi::shared::windef::POINT;
    use winapi::um::commctrl::{TCHITTESTINFO, TCM_HITTEST};

    let hwnd = container.handle.hwnd()?;
    let (x, y) = nwg::GlobalCursor::local_position(container, None);

    let mut hit_test = TCHITTESTINFO { pt: POINT { x, y }, flags: 0 };
    let index = unsafe {
        winapi::um::winuser::SendMessageW(hwnd, TCM_HITTEST, 0, &mut hit_test as *mut TCHITTESTINFO as isize)
    };

    if index < 0 {
        None
    } else {
        Some(index as usize)
    }
}

/// The controls specific to one flavor of Context Window tab; `key`/`tab`/`layout` on
/// `ContextTabEntry` are common to both and drive the shared open/switch/close/visibility
/// machinery regardless of which kind a tab is.
enum ContextTabKind {
    /// A directory or File Type's photo table (`App::build_context_tab_entry`).
    ImageList {
        /// Never read after `build_context_tab_entry` populates it, but must be kept
        /// alive: dropping it would run `nwg::ListView`'s `Drop` impl and destroy the
        /// table's HWND out from under the still-visible tab.
        #[allow(dead_code)]
        list_view: nwg::ListView,
    },
    /// One event's photo table (`App::build_event_tab_entry`). The event's editable title and
    /// notes live in the Properties pane's Event page, not in the tab.
    Event {
        event_id: i64,
        #[allow(dead_code)]
        list_view: nwg::ListView,
    },
}

/// The Library tree node currently shown in the Properties pane — enough to find the same node
/// again after `refresh_nav_tree` rebuilds the tree, and to act on it from the pane's buttons.
#[derive(Debug, Clone, PartialEq, Default)]
enum SelectedNode {
    #[default]
    Project,
    /// A directory node (`image_type` `None`) or one of its File Type leaves.
    Directory { dir_name: String, image_type: Option<String> },
    Event(i64),
    Collection(i64),
    /// The Events root or one of its event-type nodes.
    EventsRoot,
    CollectionsRoot,
    Album(i64),
    AlbumsRoot,
}

/// One open Context Window tab (an "Image List" table or an event).
struct ContextTabEntry {
    /// Also the tab's display title — doubles as the switch-vs-create lookup key. An
    /// Image List tab's is `context_tabs::tab_title`'s dir/type name; an event tab's is
    /// the stable `context_tabs::event_tab_title` (never the event's editable title,
    /// which that function's doc comment explains).
    key: String,
    tab: nwg::Tab,
    kind: ContextTabKind,
    /// Never read after being populated, but must be kept alive: dropping it would run
    /// `nwg::FlexboxLayout`'s `Drop` impl and stop the tab's content from being laid out.
    #[allow(dead_code)]
    layout: nwg::FlexboxLayout,
}

#[derive(Default, NwgUi)]
pub struct App {
    /// The single, reused Image Viewer (`image_viewer::create`), built on first use. Declared
    /// first on purpose: fields drop in declaration order, and the viewer must unhook its
    /// handlers before the main window (its parent while docked) is destroyed.
    viewer: RefCell<Option<Rc<image_viewer::ImageViewerUi>>>,
    /// The single, reused Album window (`album_view::create`), built on first use — declared
    /// up here for the same drop-order reason as `viewer`.
    album: RefCell<Option<Rc<album_view::AlbumViewUi>>>,
    /// `App` itself, weakly, set once by `on_init` — what the viewer's and album's listener
    /// closures capture.
    self_weak: RefCell<std::rc::Weak<App>>,
    /// Whether the viewer window is currently a child of `dock_host_frame` (docked), whether
    /// or not it is showing. Only `dock_viewer`/`pop_out_viewer` change it.
    viewer_docked: Cell<bool>,
    /// The same for the Album window (`dock_album`/`pop_out_album`).
    album_docked: Cell<bool>,
    /// Which docked document `dock_host_frame` is showing, if any — it then replaces the Context
    /// Window and Properties pane in `rebuild_body_layout`. Only one shows at a time; the other
    /// may still be docked, hidden (`docking::docked_doc_to_hide`).
    docked_shown: Cell<Option<DockedDoc>>,
    /// The viewer's menu bar, detached while docked (`docking::dock`) and put back on pop-out.
    viewer_menu: Cell<usize>,
    /// Where the viewer floated last, so popping out again puts it back there.
    viewer_float_rect: Cell<Option<winapi::shared::windef::RECT>>,
    /// The album's menu bar while docked, and where it floated last — as for the viewer.
    album_menu_bar: Cell<usize>,
    album_float_rect: Cell<Option<winapi::shared::windef::RECT>>,
    /// Whether the merged Image menu is currently in the menu bar (`set_merged_menu_shown`).
    image_menu_shown: Cell<bool>,
    /// Set while `start_album_pick` opens the viewer, so that opening doesn't cancel the pick.
    opening_album_pick: Cell<bool>,
    /// Whether the merged Album menu is currently in the menu bar.
    album_menu_shown: Cell<bool>,
    /// The drop preview shown while the floating viewer is dragged over the dock area.
    dock_preview: RefCell<Option<docking::DockPreview>>,
    config: RefCell<AppConfig>,
    settings_thread: RefCell<Option<thread::JoinHandle<Option<settings_modal::SettingsChoice>>>>,
    /// The Paper Sizes dialog's thread, while it's open; `join()` says whether anything changed.
    paper_sizes_thread: RefCell<Option<thread::JoinHandle<bool>>>,
    project: RefCell<ProjectFile>,
    current_project_path: RefCell<Option<PathBuf>>,
    scan_thread: RefCell<Option<thread::JoinHandle<(scan::ScanResult, Option<db::ProjectDb>)>>>,
    metadata_thread: RefCell<Option<thread::JoinHandle<Option<db::ProjectDb>>>>,
    /// Generate Thumbnails: its thread, its stop flag, and its (done, total) progress.
    thumbs_thread: RefCell<Option<thread::JoinHandle<thumbnails::GenerateOutcome>>>,
    thumbs_stop: RefCell<Option<Arc<AtomicBool>>>,
    thumbs_progress: Arc<(AtomicUsize, AtomicUsize)>,
    /// The camera directory the running thumbnail job covers; `None` for every photo.
    thumbs_scope: RefCell<Option<String>>,
    /// The last Generate Thumbnails run's summary, shown in the status bar until the next project.
    thumbs_summary: RefCell<Option<String>>,
    db: RefCell<Option<db::ProjectDb>>,
    db_open_thread: RefCell<Option<thread::JoinHandle<Result<db::ProjectDb, db::DbError>>>>,
    /// The top-level directory right-clicked in `nav_tree`, remembered between
    /// `nav_tree_right_click` (which shows `nav_tree_menu`) and its menu items
    /// (`open_selected_dir_in_explorer`, `open_image_list_tab`).
    nav_tree_context_dir: RefCell<Option<String>>,
    /// The File Type extension right-clicked (leaf node only; `None` for a directory-node
    /// right-click), stashed alongside `nav_tree_context_dir` for `open_image_list_tab`.
    nav_tree_context_type: RefCell<Option<String>>,
    /// The event id right-clicked in `nav_tree`'s Events node, remembered between
    /// `nav_tree_right_click` (which shows `event_context_menu`) and
    /// `open_event_viewer_from_context_menu`.
    event_context_id: RefCell<Option<i64>>,
    /// Open Context Window tabs, left-to-right in the same order as
    /// `context_tabs_container`'s native tab strip — always kept contiguous: `close_tab_at`
    /// removes exactly the closed tab's entry, and Win32 itself shifts the remaining
    /// native tab-strip positions down to match.
    context_tabs: RefCell<Vec<ContextTabEntry>>,
    /// The tab-strip index right-clicked in `context_tabs_container`, remembered between
    /// `context_tabs_mouse_press` (which shows `context_tab_menu`) and
    /// `close_context_menu_tab` (the menu's only item).
    context_tab_context_index: RefCell<Option<usize>>,
    /// Subclass hooks for dynamically created Image List tabs (`build_context_tab_entry`).
    /// `native_windows_derive`'s generated dispatch only subclasses `window` and the
    /// children that exist when the app starts (`full_bind_event_handler`'s one-time
    /// `EnumChildWindows` sweep); a `Tab`/`ListView` created later at runtime is invisible
    /// to it, so once keyboard focus lands on one, shortcuts like Ctrl+W would otherwise
    /// silently stop working. Each new tab gets its own hook bound the same way, kept
    /// alive here for the app's lifetime.
    context_tab_event_handlers: RefCell<Vec<nwg::EventHandler>>,
    /// Every generated event's id, per type, in the same order as `nav_tree`'s Events
    /// node — `App::navigate_event` (Prev/Next) steps through this rather than
    /// re-querying the database on every click.
    event_order: RefCell<HashMap<db::models::EventType, Vec<i64>>>,
    /// Maps an event id to its `nav_tree` leaf node, rebuilt every `refresh_nav_tree` —
    /// lets `open_event_tab`/`context_tab_selection_changed` re-select the matching tree
    /// node whenever the active tab becomes that event (a direct tree click already moves
    /// Win32's own selection; this covers Prev/Next and tab-strip clicks, which don't).
    event_tree_items: RefCell<HashMap<i64, nwg::TreeItem>>,
    /// The absolute path to the currently open project database, if any — set by
    /// `start_db_open`/`ensure_database_provisioned`, cleared by `file_new`. Needed so the
    /// Image Viewer can be handed the database's location for its own toggle-write connection.
    current_db_path: RefCell<Option<PathBuf>>,
    /// Maps a collection id to its `nav_tree` leaf node under the Collections root, rebuilt
    /// every `refresh_nav_tree` — mirrors `event_tree_items`.
    collection_tree_items: RefCell<HashMap<i64, nwg::TreeItem>>,
    /// The collection id right-clicked in `nav_tree`'s Collections node, remembered between
    /// `nav_tree_right_click` (which shows `collection_context_menu`) and its menu items
    /// (`edit_selected_collection`/`view_selected_collection`/`delete_selected_collection`).
    collection_context_id: RefCell<Option<i64>>,
    /// The album id right-clicked in `nav_tree`'s Albums node, for `album_context_menu`'s items.
    album_context_id: RefCell<Option<i64>>,
    /// Maps an album id to its `nav_tree` leaf under the Albums root, rebuilt every
    /// `refresh_nav_tree` — lets a rename in the Album window update the leaf's label live.
    album_tree_items: RefCell<HashMap<i64, nwg::TreeItem>>,
    collection_modal_thread: RefCell<Option<thread::JoinHandle<Option<(String, String, String)>>>>,
    /// Which collection the pending `collection_modal_thread` result should apply to once it
    /// closes — `None` means the dialog was opened via Add Collection (create a new row on
    /// Accept); `Some(id)` means it was opened via Edit (update that row instead).
    collection_modal_editing_id: RefCell<Option<i64>>,
    export_options_thread: RefCell<Option<thread::JoinHandle<Option<export::ExportOptions>>>>,
    /// Which collection the pending `export_options_thread` result applies to — stashed by
    /// `export_selected_collection`, consumed by `export_options_closed`.
    export_options_collection_id: RefCell<Option<i64>>,
    export_progress_thread: RefCell<Option<thread::JoinHandle<export::ExportOutcome>>>,
    /// The Albums tree's Export...: the album Export dialog's thread with the album as it was
    /// when the dialog opened, then the export's own thread — one album export at a time.
    album_export_dialog: RefCell<Option<(thread::JoinHandle<Option<album_export::AlbumExportOptions>>, album_export::AlbumSnapshot)>>,
    album_export_run: RefCell<Option<thread::JoinHandle<album_export::AlbumExportOutcome>>>,
    time_correction_thread: RefCell<Option<thread::JoinHandle<Option<time_links_modal::CircleResult>>>>,
    /// The Library tree's Project root node, and its fixed Events/Collections roots — rebuilt
    /// by every `refresh_nav_tree`, remembered so `reselect_tree_node` can restore a selection
    /// on one of them after a rebuild.
    project_tree_item: RefCell<Option<nwg::TreeItem>>,
    events_root_item: RefCell<Option<nwg::TreeItem>>,
    collections_root_item: RefCell<Option<nwg::TreeItem>>,
    albums_root_item: RefCell<Option<nwg::TreeItem>>,
    /// Maps a directory name to its `nav_tree` node — mirrors `event_tree_items` /
    /// `collection_tree_items` so a directory selection survives a tree rebuild.
    directory_tree_items: RefCell<HashMap<String, nwg::TreeItem>>,
    /// Set while `refresh_nav_tree` clears and repopulates the tree, so the selection-change
    /// notifications that rebuild fires don't each re-render the Properties pane.
    rebuilding_tree: Cell<bool>,
    /// Whether Windows' app mode was Dark at startup (`dark_mode::apps_use_dark_theme`) —
    /// read once, so every photo table built later matches the tree and title bar.
    dark: Cell<bool>,
    /// What the Library tree currently has selected, as last applied to the Properties pane.
    /// `refresh_nav_tree` uses it to restore the selection after rebuilding the tree.
    selected_node: RefCell<SelectedNode>,
    /// Set while `show_event_page` fills the Event page's Title/Notes boxes, so the
    /// `OnTextInput` that filling fires isn't mistaken for a user edit and written back.
    filling_event_page: Cell<bool>,

    #[nwg_resource(family: "Segoe UI", size: 15, weight: 700)]
    header_font: nwg::Font,

    #[nwg_resource(family: "Segoe UI", size: 19, weight: 600)]
    title_font: nwg::Font,

    /// Declared before `window` on purpose: native-windows-derive passes the nearest
    /// previously-declared window-like control as `.parent(...)`, which `TooltipBuilder`
    /// doesn't have — a tooltip isn't parented, each control is registered with it instead
    /// (`register_tooltips`).
    #[nwg_control]
    tooltip: nwg::Tooltip,

    #[nwg_control(title: APP_TITLE, flags: "MAIN_WINDOW")]
    #[nwg_events(OnInit: [App::on_init(RC_SELF)], OnWindowClose: [App::exit], OnKeyPress: [App::on_key_press(SELF, EVT_DATA)])]
    window: nwg::Window,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::settings_dialog_closed])]
    settings_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::collection_modal_closed])]
    collection_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::paper_sizes_dialog_closed])]
    paper_sizes_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::export_options_closed])]
    export_options_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::export_finished])]
    export_progress_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::album_export_options_closed])]
    album_export_options_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::album_export_finished])]
    album_export_done_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::scan_finished])]
    scan_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::generate_metadata_finished])]
    metadata_notice: nwg::Notice,

    /// Fired by Generate Thumbnails after each batch it stores, and when it ends.
    #[nwg_control]
    #[nwg_events(OnNotice: [App::thumbnails_progress])]
    thumbs_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::time_correction_dialog_closed])]
    time_correction_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [App::db_open_finished])]
    db_notice: nwg::Notice,

    /// Posted by `dock_viewer` so the docked viewer gets keyboard focus only after Windows has
    /// finished re-activating the main window (which restores the main window's last focus).
    #[nwg_control]
    #[nwg_events(OnNotice: [App::focus_docked_document])]
    viewer_focus_notice: nwg::Notice,

    // ---- Menu bar ----
    #[nwg_control(parent: window, text: ui_labels::FILE_MENU)]
    file_menu: nwg::Menu,

    #[nwg_control(parent: file_menu, text: ui_labels::FILE_NEW)]
    #[nwg_events(OnMenuItemSelected: [App::file_new])]
    file_new: nwg::MenuItem,

    #[nwg_control(parent: file_menu, text: ui_labels::FILE_OPEN)]
    #[nwg_events(OnMenuItemSelected: [App::file_load])]
    file_load: nwg::MenuItem,

    #[nwg_control(parent: file_menu, text: ui_labels::FILE_SAVE)]
    #[nwg_events(OnMenuItemSelected: [App::file_save])]
    file_save: nwg::MenuItem,

    #[nwg_control(parent: file_menu, text: ui_labels::FILE_SAVE_AS)]
    #[nwg_events(OnMenuItemSelected: [App::file_save_as])]
    file_save_as: nwg::MenuItem,

    #[nwg_control(parent: file_menu)]
    file_menu_sep_recent: nwg::MenuSeparator,

    /// File > Recent Projects: one fixed item per slot (`settings::MAX_RECENT_PROJECTS`), its
    /// text set and unused slots taken out by `refresh_recent_menu`.
    #[nwg_control(parent: file_menu, text: ui_labels::FILE_RECENT)]
    file_recent_menu: nwg::Menu,

    #[nwg_control(parent: file_recent_menu, text: "&1")]
    #[nwg_events(OnMenuItemSelected: [App::open_recent_1])]
    file_recent_1: nwg::MenuItem,

    #[nwg_control(parent: file_recent_menu, text: "&2")]
    #[nwg_events(OnMenuItemSelected: [App::open_recent_2])]
    file_recent_2: nwg::MenuItem,

    #[nwg_control(parent: file_recent_menu, text: "&3")]
    #[nwg_events(OnMenuItemSelected: [App::open_recent_3])]
    file_recent_3: nwg::MenuItem,

    #[nwg_control(parent: file_recent_menu, text: "&4")]
    #[nwg_events(OnMenuItemSelected: [App::open_recent_4])]
    file_recent_4: nwg::MenuItem,

    #[nwg_control(parent: file_recent_menu, text: "&5")]
    #[nwg_events(OnMenuItemSelected: [App::open_recent_5])]
    file_recent_5: nwg::MenuItem,

    #[nwg_control(parent: file_menu)]
    file_menu_sep: nwg::MenuSeparator,

    #[nwg_control(parent: file_menu, text: ui_labels::FILE_EXIT)]
    #[nwg_events(OnMenuItemSelected: [App::exit])]
    file_exit: nwg::MenuItem,

    #[nwg_control(parent: window, text: ui_labels::EDIT_MENU)]
    edit_menu: nwg::Menu,

    #[nwg_control(parent: edit_menu, text: ui_labels::EDIT_SETTINGS)]
    #[nwg_events(OnMenuItemSelected: [App::open_settings])]
    edit_settings: nwg::MenuItem,

    #[nwg_control(parent: edit_menu, text: ui_labels::EDIT_ADD_COLLECTION)]
    #[nwg_events(OnMenuItemSelected: [App::open_add_collection])]
    edit_add_collection: nwg::MenuItem,

    #[nwg_control(parent: edit_menu, text: ui_labels::EDIT_PAPER_SIZES)]
    #[nwg_events(OnMenuItemSelected: [App::open_paper_sizes])]
    edit_paper_sizes: nwg::MenuItem,

    #[nwg_control(parent: edit_menu, text: ui_labels::EDIT_GENERATE_THUMBNAILS)]
    #[nwg_events(OnMenuItemSelected: [App::generate_all_thumbnails])]
    edit_generate_thumbnails: nwg::MenuItem,

    /// Checkable pane toggles. No accelerators per `CLAUDE.md`: Windows has no standard key
    /// combination for showing/hiding an application's own panes, so mnemonics only.
    #[nwg_control(parent: window, text: ui_labels::VIEW_MENU)]
    view_menu: nwg::Menu,

    #[nwg_control(parent: view_menu, text: ui_labels::VIEW_LIBRARY_PANE, check: true)]
    #[nwg_events(OnMenuItemSelected: [App::toggle_library_pane])]
    view_library_pane: nwg::MenuItem,

    #[nwg_control(parent: view_menu, text: ui_labels::VIEW_PROPERTIES_PANE, check: true)]
    #[nwg_events(OnMenuItemSelected: [App::toggle_properties_pane])]
    view_properties_pane: nwg::MenuItem,

    #[nwg_control(parent: view_menu, text: ui_labels::VIEW_STATUS_BAR, check: true)]
    #[nwg_events(OnMenuItemSelected: [App::toggle_status_bar])]
    view_status_bar: nwg::MenuItem,

    /// The project workflow commands, in the order they're normally run. No accelerators per
    /// `CLAUDE.md`: none of these has a Windows-standard key combination, so mnemonics only.
    #[nwg_control(parent: window, text: ui_labels::PROJECT_MENU)]
    project_menu: nwg::Menu,

    #[nwg_control(parent: project_menu, text: ui_labels::PROJECT_SCAN)]
    #[nwg_events(OnMenuItemSelected: [App::start_scan])]
    project_scan: nwg::MenuItem,

    /// Scans one new top-level subdirectory of the Source Directory instead of the whole
    /// tree, and merges its photos into events incrementally rather than wiping the
    /// project's events — see `open_add_camera_directory`.
    #[nwg_control(parent: project_menu, text: ui_labels::PROJECT_ADD_CAMERA_DIRECTORY)]
    #[nwg_events(OnMenuItemSelected: [App::open_add_camera_directory])]
    project_add_camera_directory: nwg::MenuItem,

    #[nwg_control(parent: project_menu)]
    project_menu_sep_scan: nwg::MenuSeparator,

    #[nwg_control(parent: project_menu, text: ui_labels::PROJECT_GENERATE_METADATA)]
    #[nwg_events(OnMenuItemSelected: [App::start_generate_metadata])]
    project_metadata: nwg::MenuItem,

    #[nwg_control(parent: project_menu, text: ui_labels::PROJECT_GENERATE_EVENTS)]
    #[nwg_events(OnMenuItemSelected: [App::start_generate_events])]
    project_events: nwg::MenuItem,

    #[nwg_control(parent: project_menu, text: ui_labels::PROJECT_SET_TIME_CORRECTION)]
    #[nwg_events(OnMenuItemSelected: [App::open_time_correction])]
    project_time_correction: nwg::MenuItem,

    #[nwg_control(parent: project_menu)]
    project_menu_sep_clear: nwg::MenuSeparator,

    /// Resets `corrected_date_taken` back to `date_taken` for every image in the project at
    /// once — the whole-project counterpart to the Image Viewer's per-photo Edit > Clear Time
    /// Correction. Set apart by a separator since, unlike the items above, it's destructive
    /// project-wide.
    #[nwg_control(parent: project_menu, text: ui_labels::PROJECT_CLEAR_ALL_TIME_CORRECTION)]
    #[nwg_events(OnMenuItemSelected: [App::clear_all_time_correction])]
    project_clear_all_time_correction: nwg::MenuItem,

    /// The Image Viewer's commands while it is docked (a docked viewer is a child window, so it
    /// has no menu bar of its own) — merged into the menu bar before Help by
    /// `set_image_menu_shown`, and taken out again in `init` and whenever the viewer floats or
    /// closes. Same labels, mnemonics and accelerators as the viewer's own Edit/View/File items;
    /// the accelerators are handled by the viewer's own `OnKeyPress`.
    #[nwg_control(parent: window, text: ui_labels::IMAGE_MENU)]
    image_menu: nwg::Menu,

    #[nwg_control(parent: image_menu, text: ui_labels::VIEWER_EDIT_METADATA)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_metadata])]
    image_metadata: nwg::MenuItem,

    #[nwg_control(parent: image_menu, text: ui_labels::VIEWER_EDIT_CLEAR_TIME_CORRECTION)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_clear_time_correction])]
    image_clear_time_correction: nwg::MenuItem,

    #[nwg_control(parent: image_menu)]
    image_menu_sep_edit: nwg::MenuSeparator,

    #[nwg_control(parent: image_menu, text: ui_labels::VIEWER_EDIT_ROTATE)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_rotate])]
    image_rotate: nwg::MenuItem,

    #[nwg_control(parent: image_menu, text: ui_labels::VIEWER_EDIT_DELETE)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_delete])]
    image_delete: nwg::MenuItem,

    /// Greyed out unless the viewer is picking a photo for the album (`set_viewer_pick`).
    #[nwg_control(parent: image_menu, text: ui_labels::VIEWER_EDIT_SELECT, disabled: true)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_select])]
    image_select: nwg::MenuItem,

    #[nwg_control(parent: image_menu)]
    image_menu_sep_view: nwg::MenuSeparator,

    #[nwg_control(parent: image_menu, text: ui_labels::VIEWER_VIEW_PREVIOUS)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_previous])]
    image_previous: nwg::MenuItem,

    #[nwg_control(parent: image_menu, text: ui_labels::VIEWER_VIEW_NEXT)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_next])]
    image_next: nwg::MenuItem,

    #[nwg_control(parent: image_menu, text: ui_labels::VIEWER_VIEW_GO_TO)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_go_to])]
    image_go_to: nwg::MenuItem,

    #[nwg_control(parent: image_menu, text: ui_labels::VIEWER_VIEW_PROPERTIES_PANE, check: true)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_properties_pane])]
    image_properties_pane: nwg::MenuItem,

    #[nwg_control(parent: image_menu)]
    image_menu_sep_window: nwg::MenuSeparator,

    /// Mnemonic only: Windows has no standard accelerator for floating a docked window.
    #[nwg_control(parent: image_menu, text: ui_labels::IMAGE_POP_OUT)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_pop_out])]
    image_pop_out: nwg::MenuItem,

    #[nwg_control(parent: image_menu, text: ui_labels::IMAGE_CLOSE)]
    #[nwg_events(OnMenuItemSelected: [App::image_menu_close])]
    image_close: nwg::MenuItem,

    /// The Album window's commands while it is docked — the Album counterpart of `image_menu`,
    /// merged in before Help only while an album is docked and showing. Page Up/Page Down and
    /// Ctrl+W are handled by the album's own `OnKeyPress`.
    #[nwg_control(parent: window, text: ui_labels::ALBUM_MENU)]
    album_menu: nwg::Menu,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_VIEW_PREVIOUS)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_previous])]
    album_previous: nwg::MenuItem,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_VIEW_NEXT)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_next])]
    album_next: nwg::MenuItem,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_VIEW_ADD_PHOTO_AREA)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_add_area])]
    album_add_area: nwg::MenuItem,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_VIEW_ADD_TEXT_AREA)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_add_text])]
    album_add_text: nwg::MenuItem,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_VIEW_DESIGN_MODE, check: true)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_design_mode])]
    album_design_mode: nwg::MenuItem,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_VIEW_PAGES)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_pages])]
    album_pages: nwg::MenuItem,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_INSERT_PAGE)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_insert_page])]
    album_insert_page: nwg::MenuItem,

    #[nwg_control(parent: album_menu)]
    album_menu_sep_view: nwg::MenuSeparator,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_VIEW_PROPERTIES_PANE, check: true)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_properties_pane])]
    album_properties_pane: nwg::MenuItem,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_VIEW_LOCK_SETTINGS, check: true)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_lock_settings])]
    album_lock_settings: nwg::MenuItem,

    #[nwg_control(parent: album_menu)]
    album_menu_sep_window: nwg::MenuSeparator,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_POP_OUT)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_pop_out])]
    album_pop_out: nwg::MenuItem,

    #[nwg_control(parent: album_menu, text: ui_labels::ALBUM_CLOSE)]
    #[nwg_events(OnMenuItemSelected: [App::album_menu_close])]
    album_close: nwg::MenuItem,

    #[nwg_control(parent: window, text: ui_labels::HELP_MENU)]
    help_menu: nwg::Menu,

    #[nwg_control(parent: help_menu, text: ui_labels::HELP_ABOUT)]
    #[nwg_events(OnMenuItemSelected: [App::show_about])]
    help_about: nwg::MenuItem,

    // ---- Toolbar ----
    #[nwg_control(parent: window, flags: "VISIBLE")]
    toolbar_frame: nwg::Frame,

    #[nwg_control(parent: toolbar_frame, text: ui_labels::TOOLBAR_NEW)]
    #[nwg_events(OnButtonClick: [App::file_new])]
    toolbar_new: nwg::Button,

    #[nwg_control(parent: toolbar_frame, text: ui_labels::TOOLBAR_OPEN)]
    #[nwg_events(OnButtonClick: [App::file_load])]
    toolbar_open: nwg::Button,

    #[nwg_control(parent: toolbar_frame, text: ui_labels::TOOLBAR_SAVE)]
    #[nwg_events(OnButtonClick: [App::file_save])]
    toolbar_save: nwg::Button,

    #[nwg_control(parent: toolbar_frame, text: ui_labels::TOOLBAR_SCAN)]
    #[nwg_events(OnButtonClick: [App::start_scan])]
    scan_button: nwg::Button,

    #[nwg_control(parent: toolbar_frame, text: ui_labels::TOOLBAR_GENERATE_METADATA)]
    #[nwg_events(OnButtonClick: [App::start_generate_metadata])]
    metadata_button: nwg::Button,

    #[nwg_control(parent: toolbar_frame, text: ui_labels::TOOLBAR_GENERATE_EVENTS)]
    #[nwg_events(OnButtonClick: [App::start_generate_events])]
    events_button: nwg::Button,

    #[nwg_control(parent: toolbar_frame, text: ui_labels::TOOLBAR_TIME_CORRECTION)]
    #[nwg_events(OnButtonClick: [App::open_time_correction])]
    time_correction_button: nwg::Button,

    /// Eats the toolbar's remaining width so the progress bars land at its right end.
    #[nwg_control(parent: toolbar_frame, text: "")]
    toolbar_spacer: nwg::Label,

    #[nwg_control(parent: toolbar_frame, flags: "MARQUEE", marquee: true, marquee_update: 30)]
    scan_progress: nwg::ProgressBar,

    #[nwg_control(parent: toolbar_frame, flags: "MARQUEE", marquee: true, marquee_update: 30)]
    metadata_progress: nwg::ProgressBar,

    /// Generate/Update Thumbnails' progress (photos done of all to check); shown while it runs.
    #[nwg_control(parent: toolbar_frame)]
    thumbs_progress_bar: nwg::ProgressBar,

    // ---- Body: Library | content | Properties ----
    #[nwg_control(parent: window, flags: "VISIBLE")]
    body_frame: nwg::Frame,

    #[nwg_control(parent: body_frame, flags: "VISIBLE")]
    nav_frame: nwg::Frame,

    #[nwg_control(parent: body_frame, flags: "VISIBLE")]
    context_frame: nwg::Frame,

    #[nwg_control(parent: body_frame, flags: "VISIBLE")]
    properties_frame: nwg::Frame,

    /// Holds the docked Image Viewer and/or Album (only one showing at a time), filling the
    /// space of the Context Window and the Properties pane (both hidden meanwhile) — see
    /// `rebuild_body_layout`. Hidden otherwise.
    #[nwg_control(parent: body_frame, flags: "VISIBLE")]
    dock_host_frame: nwg::Frame,

    #[nwg_control(parent: nav_frame, text: "LIBRARY", font: Some(&data.header_font))]
    library_header: nwg::Label,

    #[nwg_control(parent: nav_frame, flags: "VISIBLE|TAB_STOP|ALWAYS_SHOW_SELECTION")]
    #[nwg_events(
        OnTreeViewRightClick: [App::nav_tree_right_click],
        OnTreeViewClick: [App::nav_tree_click(RC_SELF)],
        OnTreeViewDoubleClick: [App::nav_tree_double_click],
        OnTreeItemSelectionChanged: [App::nav_tree_selection_changed],
        OnKeyPress: [App::on_key_press(SELF, EVT_DATA)],
    )]
    nav_tree: nwg::TreeView,

    #[nwg_control(parent: window, popup: true)]
    nav_tree_menu: nwg::Menu,

    #[nwg_control(parent: nav_tree_menu, text: ui_labels::DIR_OPEN_IN_EXPLORER)]
    #[nwg_events(OnMenuItemSelected: [App::open_selected_dir_in_explorer])]
    nav_tree_menu_open_explorer: nwg::MenuItem,

    #[nwg_control(parent: nav_tree_menu, text: ui_labels::DIR_IMAGE_LIST)]
    #[nwg_events(OnMenuItemSelected: [App::open_image_list_tab(RC_SELF)])]
    nav_tree_menu_image_list: nwg::MenuItem,

    #[nwg_control(parent: nav_tree_menu, text: ui_labels::DIR_VIEW_IMAGES)]
    #[nwg_events(OnMenuItemSelected: [App::open_directory_image_viewer])]
    nav_tree_menu_view_images: nwg::MenuItem,

    #[nwg_control(parent: nav_tree_menu, text: ui_labels::DIR_UPDATE_THUMBNAILS)]
    #[nwg_events(OnMenuItemSelected: [App::update_directory_thumbnails])]
    nav_tree_menu_update_thumbnails: nwg::MenuItem,

    #[nwg_control(parent: window, popup: true)]
    event_context_menu: nwg::Menu,

    #[nwg_control(parent: event_context_menu, text: "&View Images")]
    #[nwg_events(OnMenuItemSelected: [App::open_event_viewer_from_context_menu])]
    event_context_menu_view: nwg::MenuItem,

    #[nwg_control(parent: window, popup: true)]
    collection_context_menu: nwg::Menu,

    #[nwg_control(parent: collection_context_menu, text: ui_labels::COLLECTION_MENU_EDIT)]
    #[nwg_events(OnMenuItemSelected: [App::edit_selected_collection])]
    collection_context_menu_edit: nwg::MenuItem,

    #[nwg_control(parent: collection_context_menu, text: ui_labels::COLLECTION_MENU_VIEW)]
    #[nwg_events(OnMenuItemSelected: [App::view_selected_collection])]
    collection_context_menu_view: nwg::MenuItem,

    #[nwg_control(parent: collection_context_menu, text: ui_labels::COLLECTION_MENU_DELETE)]
    #[nwg_events(OnMenuItemSelected: [App::delete_selected_collection])]
    collection_context_menu_delete: nwg::MenuItem,

    // "Ex&port", not "&Export": "&Edit" (above) already claims E as its mnemonic within this
    // same menu, and CLAUDE.md requires mnemonics to be unique among siblings. No accelerator —
    // there's no standard Windows Ctrl+ binding for "Export".
    #[nwg_control(parent: collection_context_menu, text: ui_labels::COLLECTION_MENU_EXPORT)]
    #[nwg_events(OnMenuItemSelected: [App::export_selected_collection])]
    collection_context_menu_export: nwg::MenuItem,

    #[nwg_control(parent: collection_context_menu)]
    collection_context_menu_sep_album: nwg::MenuSeparator,

    /// Creates a new album from the collection and opens it docked (`create_album_from_collection`).
    /// No accelerator — Windows has no standard key combination for this — so mnemonic only.
    #[nwg_control(parent: collection_context_menu, text: ui_labels::COLLECTION_MENU_CREATE_ALBUM)]
    #[nwg_events(OnMenuItemSelected: [App::create_album_from_collection])]
    collection_context_menu_create_album: nwg::MenuItem,

    #[nwg_control(parent: window, popup: true)]
    album_context_menu: nwg::Menu,

    #[nwg_control(parent: album_context_menu, text: ui_labels::ALBUM_MENU_OPEN)]
    #[nwg_events(OnMenuItemSelected: [App::open_context_album])]
    album_context_menu_open: nwg::MenuItem,

    /// Opens the album with its Name box focused and selected — albums are renamed there.
    #[nwg_control(parent: album_context_menu, text: ui_labels::ALBUM_MENU_RENAME)]
    #[nwg_events(OnMenuItemSelected: [App::rename_context_album])]
    album_context_menu_rename: nwg::MenuItem,

    #[nwg_control(parent: album_context_menu, text: ui_labels::ALBUM_MENU_DELETE)]
    #[nwg_events(OnMenuItemSelected: [App::delete_context_album])]
    album_context_menu_delete: nwg::MenuItem,

    #[nwg_control(parent: album_context_menu)]
    album_context_menu_sep: nwg::MenuSeparator,

    /// Exports the album to PDF without opening it (the same dialogs as the Album window's
    /// canvas menus).
    #[nwg_control(parent: album_context_menu, text: ui_labels::ALBUM_EXPORT)]
    #[nwg_events(OnMenuItemSelected: [App::export_context_album])]
    album_context_menu_export: nwg::MenuItem,

    #[nwg_control(parent: context_frame, flags: "VISIBLE")]
    #[nwg_events(
        TabsContainerChanged: [App::context_tab_selection_changed],
        OnMousePress: [App::context_tabs_mouse_press(SELF, EVT)],
        OnKeyPress: [App::on_key_press(SELF, EVT_DATA)],
    )]
    context_tabs_container: nwg::TabsContainer,

    #[nwg_control(parent: window, popup: true)]
    context_tab_menu: nwg::Menu,

    #[nwg_control(parent: context_tab_menu, text: "&Close Tab")]
    #[nwg_events(OnMenuItemSelected: [App::close_context_menu_tab])]
    context_tab_menu_close: nwg::MenuItem,

    // ---- Properties pane ----
    #[nwg_control(parent: properties_frame, text: "PROPERTIES", font: Some(&data.header_font))]
    properties_header: nwg::Label,

    /// The selected node's name (project, directory, event title, collection name), in a
    /// larger bold font above whichever page is showing.
    #[nwg_control(parent: properties_frame, text: "", font: Some(&data.title_font))]
    properties_title: nwg::Label,

    /// Holds exactly one visible page frame at a time — see `show_properties_page`.
    #[nwg_control(parent: properties_frame, flags: "VISIBLE")]
    properties_body_frame: nwg::Frame,

    // -- Project page: the settings that used to fill the top Project Information strip --
    #[nwg_control(parent: properties_body_frame, flags: "VISIBLE")]
    project_page: nwg::Frame,

    #[nwg_control(parent: project_page, text: "Source Directory:")]
    source_dir_label: nwg::Label,

    #[nwg_control(parent: project_page, text: "")]
    source_dir_input: nwg::TextInput,

    #[nwg_control(parent: project_page, text: ui_labels::PROJECT_PAGE_BROWSE)]
    #[nwg_events(OnButtonClick: [App::browse_source_directory])]
    source_dir_browse: nwg::Button,

    #[nwg_control(parent: project_page, text: "File Types:")]
    file_types_label: nwg::Label,

    #[nwg_control(parent: project_page, text: ui_labels::PROJECT_PAGE_JPG, check_state: nwg::CheckBoxState::Checked)]
    #[nwg_events(OnButtonClick: [App::sync_file_extensions_from_checkboxes])]
    file_type_jpg: nwg::CheckBox,

    #[nwg_control(parent: project_page, text: ui_labels::PROJECT_PAGE_CR2, check_state: nwg::CheckBoxState::Checked)]
    #[nwg_events(OnButtonClick: [App::sync_file_extensions_from_checkboxes])]
    file_type_cr2: nwg::CheckBox,

    #[nwg_control(parent: project_page, text: ui_labels::PROJECT_PAGE_GIF, check_state: nwg::CheckBoxState::Unchecked)]
    #[nwg_events(OnButtonClick: [App::sync_file_extensions_from_checkboxes])]
    file_type_gif: nwg::CheckBox,

    #[nwg_control(parent: project_page, text: ui_labels::PROJECT_PAGE_LINK_RAW, check_state: nwg::CheckBoxState::Unchecked)]
    #[nwg_events(OnButtonClick: [App::toggle_link_raw_images])]
    link_raw_images_checkbox: nwg::CheckBox,

    #[nwg_control(parent: project_page, text: "Event Gaps:")]
    event_thresholds_label: nwg::Label,

    #[nwg_control(parent: project_page, text: "10")]
    burst_gap_input: nwg::TextInput,

    #[nwg_control(parent: project_page, text: "sec")]
    burst_gap_unit_label: nwg::Label,

    #[nwg_control(parent: project_page, text: "60")]
    session_gap_input: nwg::TextInput,

    #[nwg_control(parent: project_page, text: "min")]
    session_gap_unit_label: nwg::Label,

    #[nwg_control(parent: project_page, text: "8")]
    multi_hour_gap_input: nwg::TextInput,

    #[nwg_control(parent: project_page, text: "hr")]
    multi_hour_gap_unit_label: nwg::Label,

    #[nwg_control(parent: project_page, text: "Event Distance:")]
    event_distances_label: nwg::Label,

    #[nwg_control(parent: project_page, text: "2")]
    session_distance_input: nwg::TextInput,

    #[nwg_control(parent: project_page, text: "km")]
    session_distance_unit_label: nwg::Label,

    #[nwg_control(parent: project_page, text: "50")]
    multi_hour_distance_input: nwg::TextInput,

    #[nwg_control(parent: project_page, text: "km")]
    multi_hour_distance_unit_label: nwg::Label,

    // -- Directory page (a directory or one of its File Type leaves) --
    #[nwg_control(parent: properties_body_frame, flags: "VISIBLE")]
    directory_page: nwg::Frame,

    #[nwg_control(parent: directory_page, text: "", v_align: nwg::VTextAlign::Top)]
    directory_details: nwg::Label,

    #[nwg_control(parent: directory_page, text: ui_labels::DIRECTORY_PAGE_EXPLORER)]
    #[nwg_events(OnButtonClick: [App::directory_page_open_explorer])]
    directory_explorer_button: nwg::Button,

    #[nwg_control(parent: directory_page, text: ui_labels::DIRECTORY_PAGE_IMAGE_LIST)]
    #[nwg_events(OnButtonClick: [App::directory_page_image_list(RC_SELF)])]
    directory_image_list_button: nwg::Button,

    #[nwg_control(parent: directory_page, text: ui_labels::DIRECTORY_PAGE_VIEW_IMAGES)]
    #[nwg_events(OnButtonClick: [App::directory_page_view_images])]
    directory_view_images_button: nwg::Button,

    // -- Event page: the event's editable title/notes (moved here from the event tab) --
    #[nwg_control(parent: properties_body_frame, flags: "VISIBLE")]
    event_page: nwg::Frame,

    #[nwg_control(parent: event_page, text: "Title:")]
    event_title_label: nwg::Label,

    #[nwg_control(parent: event_page, text: "")]
    #[nwg_events(OnTextInput: [App::persist_event_page_text])]
    event_title_input: nwg::TextInput,

    #[nwg_control(parent: event_page, text: "Notes:")]
    event_notes_label: nwg::Label,

    #[nwg_control(parent: event_page, text: "", flags: "VISIBLE|VSCROLL|AUTOVSCROLL|TAB_STOP")]
    #[nwg_events(OnTextInput: [App::persist_event_page_text])]
    event_notes_input: nwg::TextBox,

    #[nwg_control(parent: event_page, text: "", v_align: nwg::VTextAlign::Top)]
    event_details: nwg::Label,

    #[nwg_control(parent: event_page, text: ui_labels::EVENT_PAGE_VIEW_IMAGES)]
    #[nwg_events(OnButtonClick: [App::event_page_view_images])]
    event_view_images_button: nwg::Button,

    #[nwg_control(parent: event_page, text: ui_labels::EVENT_PAGE_PREVIOUS)]
    #[nwg_events(OnButtonClick: [App::event_page_previous(RC_SELF)])]
    event_previous_button: nwg::Button,

    #[nwg_control(parent: event_page, text: ui_labels::EVENT_PAGE_NEXT)]
    #[nwg_events(OnButtonClick: [App::event_page_next(RC_SELF)])]
    event_next_button: nwg::Button,

    // -- Collection page --
    #[nwg_control(parent: properties_body_frame, flags: "VISIBLE")]
    collection_page: nwg::Frame,

    #[nwg_control(parent: collection_page, text: "", v_align: nwg::VTextAlign::Top)]
    collection_details: nwg::Label,

    #[nwg_control(parent: collection_page, text: ui_labels::COLLECTION_PAGE_EDIT)]
    #[nwg_events(OnButtonClick: [App::collection_page_edit])]
    collection_edit_button: nwg::Button,

    #[nwg_control(parent: collection_page, text: ui_labels::COLLECTION_PAGE_VIEW)]
    #[nwg_events(OnButtonClick: [App::collection_page_view])]
    collection_view_button: nwg::Button,

    #[nwg_control(parent: collection_page, text: ui_labels::COLLECTION_PAGE_EXPORT)]
    #[nwg_events(OnButtonClick: [App::collection_page_export])]
    collection_export_button: nwg::Button,

    #[nwg_control(parent: collection_page, text: ui_labels::COLLECTION_PAGE_DELETE)]
    #[nwg_events(OnButtonClick: [App::collection_page_delete])]
    collection_delete_button: nwg::Button,

    // -- Events summary page (Events root / event-type node) --
    #[nwg_control(parent: properties_body_frame, flags: "VISIBLE")]
    events_page: nwg::Frame,

    #[nwg_control(parent: events_page, text: "", v_align: nwg::VTextAlign::Top)]
    events_summary: nwg::Label,

    #[nwg_control(parent: events_page, text: ui_labels::EVENTS_PAGE_GENERATE)]
    #[nwg_events(OnButtonClick: [App::start_generate_events])]
    events_page_generate_button: nwg::Button,

    // -- Collections summary page (Collections root) --
    #[nwg_control(parent: properties_body_frame, flags: "VISIBLE")]
    collections_page: nwg::Frame,

    #[nwg_control(parent: collections_page, text: "", v_align: nwg::VTextAlign::Top)]
    collections_summary: nwg::Label,

    #[nwg_control(parent: collections_page, text: ui_labels::COLLECTIONS_PAGE_ADD)]
    #[nwg_events(OnButtonClick: [App::open_add_collection])]
    collections_page_add_button: nwg::Button,

    // -- Album page --
    #[nwg_control(parent: properties_body_frame, flags: "VISIBLE")]
    album_page: nwg::Frame,

    #[nwg_control(parent: album_page, text: "", v_align: nwg::VTextAlign::Top)]
    album_details: nwg::Label,

    #[nwg_control(parent: album_page, text: ui_labels::ALBUM_PAGE_OPEN)]
    #[nwg_events(OnButtonClick: [App::album_page_open])]
    album_open_button: nwg::Button,

    #[nwg_control(parent: album_page, text: ui_labels::ALBUM_PAGE_DELETE)]
    #[nwg_events(OnButtonClick: [App::album_page_delete])]
    album_delete_button: nwg::Button,

    // -- Albums summary page (Albums root) --
    #[nwg_control(parent: properties_body_frame, flags: "VISIBLE")]
    albums_page: nwg::Frame,

    #[nwg_control(parent: albums_page, text: "", v_align: nwg::VTextAlign::Top)]
    albums_summary: nwg::Label,

    // ---- Status bar ----
    #[nwg_control(parent: window)]
    status_bar: nwg::StatusBar,

    root_layout: nwg::FlexboxLayout,
    toolbar_layout: nwg::FlexboxLayout,
    body_layout: nwg::FlexboxLayout,
    nav_layout: nwg::FlexboxLayout,
    context_layout: nwg::FlexboxLayout,
    properties_layout: nwg::FlexboxLayout,
    properties_body_layout: nwg::FlexboxLayout,
    project_page_layout: nwg::FlexboxLayout,
    source_dir_row_layout: nwg::FlexboxLayout,
    file_types_row_layout: nwg::FlexboxLayout,
    event_gaps_row_layout: nwg::FlexboxLayout,
    event_distances_row_layout: nwg::FlexboxLayout,
    directory_page_layout: nwg::FlexboxLayout,
    event_page_layout: nwg::FlexboxLayout,
    event_nav_row_layout: nwg::FlexboxLayout,
    collection_page_layout: nwg::FlexboxLayout,
    events_page_layout: nwg::FlexboxLayout,
    collections_page_layout: nwg::FlexboxLayout,
    album_page_layout: nwg::FlexboxLayout,
    albums_page_layout: nwg::FlexboxLayout,
}

impl App {
    pub fn init(&self, config: AppConfig) {
        window_mode::apply(&self.window, config.fullscreen);
        *self.config.borrow_mut() = config;

        self.dark.set(dark_mode::apps_use_dark_theme());
        dark_mode::apply_title_bar(&self.window, self.dark.get());
        tree_icons::apply_explorer_style(&self.nav_tree, self.dark.get());
        tree_icons::install(&self.nav_tree);
        self.build_layout();
        crate::ui_layout::fix_text_input_frames(&self.window.handle);
        self.bind_dock_host_resize();
        // Both merged menus start out in the menu bar (declared children of `window`); take
        // them out until a document docks.
        self.image_menu_shown.set(true);
        self.album_menu_shown.set(true);
        self.set_merged_menu_shown(DockedDoc::Viewer, false);
        self.set_merged_menu_shown(DockedDoc::Album, false);

        let face = system_face_color();
        for frame in [
            &self.toolbar_frame,
            &self.body_frame,
            &self.nav_frame,
            &self.properties_frame,
            &self.properties_body_frame,
            &self.project_page,
            &self.directory_page,
            &self.event_page,
            &self.collection_page,
            &self.events_page,
            &self.collections_page,
            &self.album_page,
            &self.albums_page,
        ] {
            panel_background::paint(frame, face);
        }
        panel_background::paint(&self.context_frame, LIGHT_PANEL_COLOR);
        self.register_tooltips();

        self.refresh_nav_tree();
        self.refresh_metadata_button_enabled();
        self.refresh_metadata_button_label();
        self.refresh_events_button_enabled();
        self.thumbs_progress_bar.set_visible(false);
        self.refresh_status_bar();
        self.refresh_recent_menu();
        self.window.set_visible(true);
        self.offer_standard_paper_sizes();

        // "Open last project at startup": a project that has since gone missing is skipped
        // quietly here; choosing it from File > Recent Projects reports it and drops it.
        let startup = settings::startup_project(&self.config.borrow()).map(Path::to_path_buf);
        if let Some(path) = startup.filter(|path| path.exists()) {
            self.load_project_from(&path);
        }
    }

    /// With no paper sizes in the settings database (a new or freshly reset one), offers to fill
    /// in the standard sizes; declining leaves it empty and the question comes back next start.
    fn offer_standard_paper_sizes(&self) {
        let Ok(db) = crate::library::LibraryDb::open(&settings::library_path()) else { return };
        if !db.papers().map(|papers| papers.is_empty()).unwrap_or(false) {
            return;
        }
        let params = nwg::MessageParams {
            title: "PhotoMatic",
            content: "PhotoMatic has no paper sizes yet.\n\nAdd the standard paper sizes (A4, Letter, ...) now?",
            buttons: nwg::MessageButtons::YesNo,
            icons: nwg::MessageIcons::Question,
        };
        if nwg::modal_message(&self.window, &params) == nwg::MessageChoice::Yes {
            if let Err(err) = db.seed_default_papers() {
                nwg::modal_error_message(&self.window, "PhotoMatic", &format!("Failed to add the paper sizes: {err}"));
            }
        }
    }

    /// Each toolbar button's tooltip names the command and the menu shortcut it duplicates,
    /// since toolbar buttons carry no mnemonic of their own (see `ui_labels`'s toolbar note).
    fn register_tooltips(&self) {
        let tips: [(&nwg::Button, &str); 7] = [
            (&self.toolbar_new, "New project (Ctrl+N)"),
            (&self.toolbar_open, "Open project (Ctrl+O)"),
            (&self.toolbar_save, "Save project (Ctrl+S)"),
            (&self.scan_button, "Scan the Source Directory (Project > Scan Directory, Alt+P, S)"),
            (&self.metadata_button, "Read photo metadata (Project > Generate MetaData, Alt+P, M)"),
            (&self.events_button, "Group photos into events (Project > Generate Events, Alt+P, E)"),
            (&self.time_correction_button, "Align camera clocks (Project > Set Time Correction, Alt+P, T)"),
        ];
        for (button, text) in tips {
            self.tooltip.register(button, text);
        }
    }

    /// Builds every layout: the window's toolbar/body/status-bar column, the body's three panes,
    /// each pane's contents, and every Properties page. Each `FlexboxLayout` here is built with
    /// `.build()` on its *own* parent frame (never two on the same parent, which would stack
    /// competing `WM_SIZE` handlers); only the small row layouts nested into a page use
    /// `.build_partial()`, deferring to the page layout that adopts them.
    fn build_layout(&self) {
        self.build_toolbar_layout();

        nwg::FlexboxLayout::builder()
            .parent(&self.nav_frame)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(PANE_PADDING))
            .child(&self.library_header)
            .child_size(full_row(PANE_HEADER_HEIGHT))
            .child_margin(below(2.0))
            .child(&self.nav_tree)
            .child_size(Size { width: D::Percent(1.0), height: D::Auto })
            .child_flex_grow(1.0)
            .build(&self.nav_layout)
            .expect("Failed to build the Library pane layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.context_frame)
            .padding(uniform(PANE_PADDING))
            .child(&self.context_tabs_container)
            .child_size(Size { width: D::Percent(1.0), height: D::Percent(1.0) })
            .build(&self.context_layout)
            .expect("Failed to build the Context Window layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.properties_frame)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(PANE_PADDING))
            .child(&self.properties_header)
            .child_size(full_row(PANE_HEADER_HEIGHT))
            .child_margin(below(2.0))
            .child(&self.properties_title)
            .child_size(full_row(PANE_TITLE_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.properties_body_frame)
            .child_size(Size { width: D::Percent(1.0), height: D::Auto })
            .child_flex_grow(1.0)
            .build(&self.properties_layout)
            .expect("Failed to build the Properties pane layout");

        self.build_project_page_layout();
        self.build_directory_page_layout();
        self.build_event_page_layout();
        self.build_collection_page_layout();
        self.build_summary_page_layouts();

        self.rebuild_body_layout();
        self.rebuild_root_layout();
        self.show_properties_page(PropertiesPage::Project);
    }

    /// The toolbar: New/Open/Save, a wider gap, the four project workflow commands, then a
    /// flex-growing spacer pushing the two marquee progress bars to the right end.
    fn build_toolbar_layout(&self) {
        let small = fixed(TOOLBAR_SMALL_BUTTON_WIDTH, TOOLBAR_BUTTON_HEIGHT);
        let large = fixed(TOOLBAR_LARGE_BUTTON_WIDTH, TOOLBAR_BUTTON_HEIGHT);
        let progress = fixed(TOOLBAR_PROGRESS_WIDTH, TOOLBAR_PROGRESS_HEIGHT);
        nwg::FlexboxLayout::builder()
            .parent(&self.toolbar_frame)
            .flex_direction(FlexDirection::Row)
            .align_items(AlignItems::Center)
            .padding(Rect { start: D::Points(6.0), end: D::Points(6.0), top: D::Points(0.0), bottom: D::Points(0.0) })
            .child(&self.toolbar_new)
            .child_size(small)
            .child_margin(after(TOOLBAR_BUTTON_GAP))
            .child(&self.toolbar_open)
            .child_size(small)
            .child_margin(after(TOOLBAR_BUTTON_GAP))
            .child(&self.toolbar_save)
            .child_size(small)
            .child_margin(after(TOOLBAR_GROUP_GAP))
            .child(&self.scan_button)
            .child_size(large)
            .child_margin(after(TOOLBAR_BUTTON_GAP))
            .child(&self.metadata_button)
            .child_size(large)
            .child_margin(after(TOOLBAR_BUTTON_GAP))
            .child(&self.events_button)
            .child_size(large)
            .child_margin(after(TOOLBAR_BUTTON_GAP))
            .child(&self.time_correction_button)
            .child_size(large)
            .child_margin(after(TOOLBAR_BUTTON_GAP))
            .child(&self.toolbar_spacer)
            .child_size(Size { width: D::Auto, height: D::Points(TOOLBAR_BUTTON_HEIGHT) })
            .child_flex_grow(1.0)
            .child(&self.scan_progress)
            .child_size(progress)
            .child_margin(after(TOOLBAR_BUTTON_GAP))
            .child(&self.metadata_progress)
            .child_size(progress)
            .child_margin(after(TOOLBAR_BUTTON_GAP))
            .child(&self.thumbs_progress_bar)
            .child_size(progress)
            .build(&self.toolbar_layout)
            .expect("Failed to build the toolbar layout");
    }

    /// The window's outermost column: toolbar, then the body filling the rest. The status bar
    /// positions itself along the bottom edge (Win32's status bar does that on every parent
    /// resize), so this only reserves its height as bottom padding while it's shown. Rebuilt
    /// by View > Status Bar.
    fn rebuild_root_layout(&self) {
        let status_height = status_bar_height(&self.status_bar);
        nwg::FlexboxLayout::builder()
            .parent(&self.window)
            .flex_direction(FlexDirection::Column)
            .padding(Rect { start: D::Points(0.0), end: D::Points(0.0), top: D::Points(0.0), bottom: D::Points(status_height) })
            .child(&self.toolbar_frame)
            .child_size(Size { width: D::Percent(1.0), height: D::Points(TOOLBAR_HEIGHT) })
            .child(&self.body_frame)
            .child_size(Size { width: D::Percent(1.0), height: D::Auto })
            .child_flex_grow(1.0)
            .build(&self.root_layout)
            .expect("Failed to build the root layout");
    }

    /// The body row: Library pane, content area (flex-growing), Properties pane — each side
    /// pane only while its View menu toggle is checked. A hidden pane is left out of the layout
    /// entirely (and its frame hidden), so the content area takes its width.
    ///
    /// While a docked document (Image Viewer or Album) is showing, `dock_host_frame` takes the
    /// place of both the content area and the Properties pane (each brings its own).
    fn rebuild_body_layout(&self) {
        let show_library = self.view_library_pane.checked();
        let show_viewer = self.docked_shown.get().is_some();
        let show_properties = self.view_properties_pane.checked() && !show_viewer;
        self.nav_frame.set_visible(show_library);
        self.properties_frame.set_visible(show_properties);
        self.context_frame.set_visible(!show_viewer);
        self.dock_host_frame.set_visible(show_viewer);

        let mut builder = nwg::FlexboxLayout::builder()
            .parent(&self.body_frame)
            .flex_direction(FlexDirection::Row)
            .padding(uniform(0.0));
        if show_library {
            builder = builder
                .child(&self.nav_frame)
                .child_size(Size { width: D::Percent(NAV_WIDTH_PERCENT), height: D::Auto })
                .child_flex_shrink(0.0);
        }
        let content: &nwg::Frame = if show_viewer { &self.dock_host_frame } else { &self.context_frame };
        builder = builder.child(content).child_size(Size { width: D::Auto, height: D::Auto }).child_flex_grow(1.0);
        if show_properties {
            builder = builder
                .child(&self.properties_frame)
                .child_size(Size { width: D::Points(PROPERTIES_WIDTH), height: D::Auto })
                .child_flex_shrink(0.0);
        }
        builder.build(&self.body_layout).expect("Failed to build the body layout");
    }

    /// The Project page: the Source Directory, File Types, Link RAW+JPG, and Event Gaps/Event
    /// Distance settings, stacked vertically as caption-over-control rows to fit the pane's
    /// narrow width.
    fn build_project_page_layout(&self) {
        nwg::FlexboxLayout::builder()
            .parent(&self.project_page)
            .flex_direction(FlexDirection::Row)
            .padding(uniform(0.0))
            .child(&self.source_dir_input)
            .child_size(Size { width: D::Auto, height: D::Points(ROW_HEIGHT) })
            .child_flex_grow(1.0)
            .child_margin(after(ROW_GAP))
            .child(&self.source_dir_browse)
            .child_size(fixed(BROWSE_BUTTON_WIDTH, ROW_HEIGHT))
            .child_flex_shrink(0.0)
            .build_partial(&self.source_dir_row_layout)
            .expect("Failed to build the Source Directory row layout");

        let checkbox = fixed(FILE_TYPE_CHECKBOX_WIDTH, ROW_HEIGHT);
        nwg::FlexboxLayout::builder()
            .parent(&self.project_page)
            .flex_direction(FlexDirection::Row)
            .padding(uniform(0.0))
            .child(&self.file_type_jpg)
            .child_size(checkbox)
            .child_margin(after(ROW_GAP))
            .child(&self.file_type_cr2)
            .child_size(checkbox)
            .child_margin(after(ROW_GAP))
            .child(&self.file_type_gif)
            .child_size(checkbox)
            .build_partial(&self.file_types_row_layout)
            .expect("Failed to build the File Types row layout");

        let input = fixed(EVENT_THRESHOLD_INPUT_WIDTH, ROW_HEIGHT);
        let unit = fixed(EVENT_THRESHOLD_UNIT_LABEL_WIDTH, ROW_HEIGHT);
        let unit_margin = Rect { start: D::Points(4.0), end: D::Points(ROW_GAP), top: D::Points(0.0), bottom: D::Points(0.0) };
        nwg::FlexboxLayout::builder()
            .parent(&self.project_page)
            .flex_direction(FlexDirection::Row)
            .padding(uniform(0.0))
            .child(&self.burst_gap_input)
            .child_size(input)
            .child(&self.burst_gap_unit_label)
            .child_size(unit)
            .child_margin(unit_margin)
            .child(&self.session_gap_input)
            .child_size(input)
            .child(&self.session_gap_unit_label)
            .child_size(unit)
            .child_margin(unit_margin)
            .child(&self.multi_hour_gap_input)
            .child_size(input)
            .child(&self.multi_hour_gap_unit_label)
            .child_size(unit)
            .child_margin(unit_margin)
            .build_partial(&self.event_gaps_row_layout)
            .expect("Failed to build the Event Gaps row layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.project_page)
            .flex_direction(FlexDirection::Row)
            .padding(uniform(0.0))
            .child(&self.session_distance_input)
            .child_size(input)
            .child(&self.session_distance_unit_label)
            .child_size(unit)
            .child_margin(unit_margin)
            .child(&self.multi_hour_distance_input)
            .child_size(input)
            .child(&self.multi_hour_distance_unit_label)
            .child_size(unit)
            .child_margin(unit_margin)
            .build_partial(&self.event_distances_row_layout)
            .expect("Failed to build the Event Distance row layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.project_page)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(0.0))
            .child(&self.source_dir_label)
            .child_size(full_row(CAPTION_HEIGHT))
            .child_layout(&self.source_dir_row_layout)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP * 2.0))
            .child(&self.file_types_label)
            .child_size(full_row(CAPTION_HEIGHT))
            .child_layout(&self.file_types_row_layout)
            .child_size(full_row(ROW_HEIGHT))
            .child(&self.link_raw_images_checkbox)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP * 2.0))
            .child(&self.event_thresholds_label)
            .child_size(full_row(CAPTION_HEIGHT))
            .child_layout(&self.event_gaps_row_layout)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.event_distances_label)
            .child_size(full_row(CAPTION_HEIGHT))
            .child_layout(&self.event_distances_row_layout)
            .child_size(full_row(ROW_HEIGHT))
            .build(&self.project_page_layout)
            .expect("Failed to build the Project page layout");
    }

    /// The Directory page: counts, then one full-width button per action — the same three
    /// actions as the tree's right-click menu.
    fn build_directory_page_layout(&self) {
        nwg::FlexboxLayout::builder()
            .parent(&self.directory_page)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(0.0))
            .child(&self.directory_details)
            .child_size(full_row(DETAILS_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.directory_image_list_button)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.directory_view_images_button)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.directory_explorer_button)
            .child_size(full_row(ROW_HEIGHT))
            .build(&self.directory_page_layout)
            .expect("Failed to build the Directory page layout");
    }

    /// The Event page: editable Title and Notes, read-only details, View Images, and a
    /// Previous/Next row splitting the width evenly.
    fn build_event_page_layout(&self) {
        nwg::FlexboxLayout::builder()
            .parent(&self.event_page)
            .flex_direction(FlexDirection::Row)
            .padding(uniform(0.0))
            .child(&self.event_previous_button)
            .child_size(Size { width: D::Points(EVENT_NAV_BUTTON_WIDTH), height: D::Points(ROW_HEIGHT) })
            .child_flex_grow(1.0)
            .child_margin(after(ROW_GAP))
            .child(&self.event_next_button)
            .child_size(Size { width: D::Points(EVENT_NAV_BUTTON_WIDTH), height: D::Points(ROW_HEIGHT) })
            .child_flex_grow(1.0)
            .build_partial(&self.event_nav_row_layout)
            .expect("Failed to build the Event page's Previous/Next row layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.event_page)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(0.0))
            .child(&self.event_title_label)
            .child_size(full_row(CAPTION_HEIGHT))
            .child(&self.event_title_input)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.event_notes_label)
            .child_size(full_row(CAPTION_HEIGHT))
            .child(&self.event_notes_input)
            .child_size(full_row(NOTES_HEIGHT))
            .child_margin(below(ROW_GAP * 2.0))
            .child(&self.event_details)
            .child_size(full_row(CAPTION_HEIGHT * 3.0))
            .child_margin(below(ROW_GAP))
            .child(&self.event_view_images_button)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child_layout(&self.event_nav_row_layout)
            .child_size(full_row(ROW_HEIGHT))
            .build(&self.event_page_layout)
            .expect("Failed to build the Event page layout");
    }

    /// The Collection page: details, then View/Edit/Export/Delete — the tree's right-click
    /// menu actions, as buttons.
    fn build_collection_page_layout(&self) {
        nwg::FlexboxLayout::builder()
            .parent(&self.collection_page)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(0.0))
            .child(&self.collection_details)
            .child_size(full_row(DETAILS_HEIGHT + CAPTION_HEIGHT * 2.0))
            .child_margin(below(ROW_GAP))
            .child(&self.collection_view_button)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.collection_edit_button)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.collection_export_button)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.collection_delete_button)
            .child_size(full_row(ROW_HEIGHT))
            .build(&self.collection_page_layout)
            .expect("Failed to build the Collection page layout");
    }

    /// The Events and Collections summary pages: a short summary plus the one command that
    /// creates more of them.
    fn build_summary_page_layouts(&self) {
        nwg::FlexboxLayout::builder()
            .parent(&self.events_page)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(0.0))
            .child(&self.events_summary)
            .child_size(full_row(DETAILS_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.events_page_generate_button)
            .child_size(full_row(ROW_HEIGHT))
            .build(&self.events_page_layout)
            .expect("Failed to build the Events page layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.collections_page)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(0.0))
            .child(&self.collections_summary)
            .child_size(full_row(DETAILS_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.collections_page_add_button)
            .child_size(full_row(ROW_HEIGHT))
            .build(&self.collections_page_layout)
            .expect("Failed to build the Collections page layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.album_page)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(0.0))
            .child(&self.album_details)
            .child_size(full_row(DETAILS_HEIGHT + CAPTION_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.album_open_button)
            .child_size(full_row(ROW_HEIGHT))
            .child_margin(below(ROW_GAP))
            .child(&self.album_delete_button)
            .child_size(full_row(ROW_HEIGHT))
            .build(&self.album_page_layout)
            .expect("Failed to build the Album page layout");

        nwg::FlexboxLayout::builder()
            .parent(&self.albums_page)
            .flex_direction(FlexDirection::Column)
            .padding(uniform(0.0))
            .child(&self.albums_summary)
            .child_size(full_row(DETAILS_HEIGHT))
            .build(&self.albums_page_layout)
            .expect("Failed to build the Albums page layout");
    }

    /// The frame holding one Properties page.
    fn page_frame(&self, page: PropertiesPage) -> &nwg::Frame {
        match page {
            PropertiesPage::Project => &self.project_page,
            PropertiesPage::Directory => &self.directory_page,
            PropertiesPage::Event => &self.event_page,
            PropertiesPage::Collection => &self.collection_page,
            PropertiesPage::EventsSummary => &self.events_page,
            PropertiesPage::CollectionsSummary => &self.collections_page,
            PropertiesPage::Album => &self.album_page,
            PropertiesPage::AlbumsSummary => &self.albums_page,
        }
    }

    /// Shows exactly one Properties page: every other page's frame is hidden, and the body
    /// frame's layout is rebuilt around just this one so it fills the pane.
    fn show_properties_page(&self, page: PropertiesPage) {
        for other in PropertiesPage::ALL {
            if other != page {
                self.page_frame(other).set_visible(false);
            }
        }
        let frame = self.page_frame(page);
        nwg::FlexboxLayout::builder()
            .parent(&self.properties_body_frame)
            .padding(uniform(0.0))
            .child(frame)
            .child_size(Size { width: D::Percent(1.0), height: D::Percent(1.0) })
            .build(&self.properties_body_layout)
            .expect("Failed to build the Properties page layout");
        frame.set_visible(true);
    }

    /// View > Library Pane: shows/hides the left pane, giving the content area its width.
    fn toggle_library_pane(&self) {
        self.view_library_pane.set_checked(!self.view_library_pane.checked());
        self.rebuild_body_layout();
    }

    /// View > Properties Pane: shows/hides the right pane, giving the content area its width.
    fn toggle_properties_pane(&self) {
        self.view_properties_pane.set_checked(!self.view_properties_pane.checked());
        self.rebuild_body_layout();
    }

    /// View > Status Bar: shows/hides the status bar and reclaims its height for the body.
    fn toggle_status_bar(&self) {
        let show = !self.view_status_bar.checked();
        self.view_status_bar.set_checked(show);
        set_status_bar_visible(&self.status_bar, show);
        self.rebuild_root_layout();
    }


    fn exit(&self) {
        nwg::stop_thread_dispatch();
    }

    /// Dispatches the Ctrl-key accelerators declared in the File menu (Ctrl+N/O/S/Shift+S).
    /// The virtual-key code comes from the event; modifier state isn't part of `OnKeyPress`, so
    /// it's read directly from Win32.
    fn on_key_press(&self, data: &nwg::EventData) {
        self.run_shortcut(data.on_key());
    }

    /// Runs the accelerator `key` (plus the live Ctrl/Shift state) stands for, if any. Also
    /// called for Ctrl keys the docked Image Viewer doesn't use (`ViewerEvent::UnhandledKey`).
    fn run_shortcut(&self, key: u32) {
        let ctrl = keyboard::key_down(winapi::um::winuser::VK_CONTROL);
        let shift = keyboard::key_down(winapi::um::winuser::VK_SHIFT);

        match shortcuts::resolve(key, ctrl, shift) {
            Some(ShortcutAction::New) => self.file_new(),
            Some(ShortcutAction::Open) => self.file_load(),
            Some(ShortcutAction::Save) => self.file_save(),
            Some(ShortcutAction::SaveAs) => self.file_save_as(),
            // While a docked document is what's showing, Ctrl+W closes it (as Ctrl+F4 closes the
            // active document in Visual Studio), wherever keyboard focus happens to be.
            Some(ShortcutAction::CloseTab) if self.docked_shown.get() == Some(DockedDoc::Viewer) => self.image_menu_close(),
            Some(ShortcutAction::CloseTab) if self.docked_shown.get() == Some(DockedDoc::Album) => self.album_menu_close(),
            Some(ShortcutAction::CloseTab) => self.close_active_tab(),
            None => {}
        }
    }

    fn file_new(&self) {
        self.stop_generate_thumbnails();
        *self.project.borrow_mut() = ProjectFile::default();
        *self.current_project_path.borrow_mut() = None;
        *self.db.borrow_mut() = None;
        *self.current_db_path.borrow_mut() = None;
        self.source_dir_input.set_text("");
        self.set_file_type_checkboxes(&FileExtensions::default());
        self.set_link_raw_images_checkbox(false);
        self.set_event_threshold_inputs(&EventThresholds::default());
        *self.selected_node.borrow_mut() = SelectedNode::Project;
        self.refresh_nav_tree();
        self.refresh_metadata_button_enabled();
        self.refresh_metadata_button_label();
        self.refresh_events_button_enabled();
    }

    fn file_load(&self) {
        let mut dialog = nwg::FileDialog::default();
        if !self.build_project_dialog(&mut dialog, "Load PhotoMatic Project", nwg::FileDialogAction::Open) {
            return;
        }
        if !dialog.run(Some(&self.window)) {
            return;
        }

        let path = match dialog.get_selected_item() {
            Ok(item) => PathBuf::from(item),
            Err(_) => return,
        };

        self.load_project_from(&path);
    }

    /// Loads the project file at `path` into the window and starts opening its database —
    /// shared by File > Open, File > Recent Projects and "Open last project at startup".
    fn load_project_from(&self, path: &Path) {
        self.stop_generate_thumbnails();
        let path = path.to_path_buf();
        match project::load(&path) {
            Ok(loaded) => {
                let source_dir = loaded.source_directory.clone();
                let database_path = loaded.database_path.clone();
                self.set_file_type_checkboxes(&loaded.file_extensions);
                self.set_link_raw_images_checkbox(loaded.link_raw_images);
                self.set_event_threshold_inputs(&loaded.event_thresholds);
                *self.project.borrow_mut() = loaded;
                *self.current_project_path.borrow_mut() = Some(path.clone());
                self.source_dir_input.set_text(
                    source_dir.map(|dir| dir.to_string_lossy().into_owned()).as_deref().unwrap_or(""),
                );
                self.remember_recent_path(path.clone());

                *self.db.borrow_mut() = None;
                *self.selected_node.borrow_mut() = SelectedNode::Project;
                self.refresh_nav_tree();
                if let Some(relative) = database_path {
                    let absolute = path.parent().map(|parent| parent.join(&relative)).unwrap_or(relative);
                    self.start_db_open(absolute);
                }
            }
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to load project: {err}"));
            }
        }
    }

    /// Opens (and migrates) the project database at `database_path` on a background
    /// thread, so a large migration can't stall the GUI thread. Disallows a second
    /// concurrent open, mirroring `start_scan`'s guard against overlapping scans.
    fn start_db_open(&self, database_path: PathBuf) {
        if self.db_open_thread.borrow().is_some() {
            return;
        }

        *self.current_db_path.borrow_mut() = Some(database_path.clone());
        let sender = self.db_notice.sender();
        let handle = thread::spawn(move || {
            let result = db::ProjectDb::open(&database_path);
            sender.notice();
            result
        });
        *self.db_open_thread.borrow_mut() = Some(handle);
    }

    /// Fired via `OnNotice` once the background database-open thread finishes (started
    /// by `start_db_open` from `file_load`). Stores the opened `ProjectDb` and, if its
    /// post-migration schema version differs from the JSON's cached value, updates and
    /// re-saves the JSON so the cache never lags a migration that already ran. Failure
    /// is reported without blocking use of the rest of the loaded project.
    fn db_open_finished(&self) {
        let Some(handle) = self.db_open_thread.borrow_mut().take() else {
            return;
        };
        let Ok(result) = handle.join() else {
            return;
        };

        match result {
            Ok(db) => {
                let cached_version = self.project.borrow().database_schema_version;
                if db.schema_version().ok() != cached_version {
                    self.sync_database_metadata(&db);
                }
                *self.db.borrow_mut() = Some(db);
                self.refresh_nav_tree();
                self.refresh_metadata_button_enabled();
                self.refresh_metadata_button_label();
                self.refresh_events_button_enabled();
            }
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to open project database: {err}"));
            }
        }
    }

    /// Rebuilds `nav_tree`: a single Project root (named after the project file, present even
    /// before the first save so the Project settings page is always reachable), holding one node
    /// per top-level directory (sorted, labeled with its photo count, each with a count child per
    /// currently-enabled File Type — a disabled type gets no node at all), then the Events and
    /// Collections roots. Every node gets its stock icon (`nav_tree::node_icon`). Called whenever
    /// the database or the File Types selection changes under the tree — after a project load,
    /// after a scan, and after a File Types checkbox toggle — so the tree never drifts from
    /// what's stored or selected. The previous selection is restored afterwards
    /// (`reselect_tree_node`), falling back to the Project root if that node no longer exists.
    fn refresh_nav_tree(&self) {
        self.rebuilding_tree.set(true);
        self.nav_tree.clear();
        self.event_tree_items.borrow_mut().clear();
        self.event_order.borrow_mut().clear();
        self.collection_tree_items.borrow_mut().clear();
        self.album_tree_items.borrow_mut().clear();
        self.directory_tree_items.borrow_mut().clear();
        *self.events_root_item.borrow_mut() = None;
        *self.collections_root_item.borrow_mut() = None;
        *self.albums_root_item.borrow_mut() = None;

        let project_name = self.current_project_path.borrow().as_ref().and_then(|p| project::project_name_from_path(p));
        let root = self.insert_tree_node(&nav_tree::project_label(project_name.as_deref()), None, nwg::TreeInsert::Last, collection_tree::PROJECT_PARAM);

        self.populate_nav_tree(&root);
        self.nav_tree.set_expand_state(&root, nwg::ExpandState::Expand);
        *self.project_tree_item.borrow_mut() = Some(root);
        self.rebuilding_tree.set(false);

        let previous = self.selected_node.borrow().clone();
        self.reselect_tree_node(&previous);
        self.close_album_if_gone();
        self.refresh_status_bar();
    }

    /// Inserts one tree node carrying `param` as its `lParam`, with the icon its kind calls for.
    fn insert_tree_node(&self, label: &str, parent: Option<&nwg::TreeItem>, position: nwg::TreeInsert, param: isize) -> nwg::TreeItem {
        let item = self.nav_tree.insert_item_with_param(label, parent, position, param);
        let parent_param = parent.and_then(|p| self.nav_tree.item_param(p));
        tree_icons::set(&self.nav_tree, &item, nav_tree::node_icon(collection_tree::classify(param, parent_param)));
        item
    }

    /// Fills the Project root with the database's directories, events and collections. Does
    /// nothing before a database exists (a new, never-saved project), leaving just the root.
    fn populate_nav_tree(&self, root: &nwg::TreeItem) {
        let db = self.db.borrow();
        let Some(db) = db.as_ref() else { return };
        let (Ok(dirs), Ok(counts)) = (db.list_directories(), db.directory_type_counts()) else { return };
        let extensions = self.project.borrow().file_extensions.clone();

        for node in nav_tree::build(&dirs, &counts, &extensions) {
            let dir_item = self.insert_tree_node(&nav_tree::directory_label(&node), Some(root), nwg::TreeInsert::Sort, 0);
            for (ext, count) in &node.type_counts {
                self.insert_tree_node(&format!("{ext} ({count})"), Some(&dir_item), nwg::TreeInsert::Last, 0);
            }
            self.directory_tree_items.borrow_mut().insert(node.dir_name.clone(), nwg::TreeItem { handle: dir_item.handle });
        }

        // `TreeInsert::Last` (not `Sort`, unlike the directories above) so this always ends
        // up after every directory node regardless of directory names — always present, even
        // before Generate Events has ever run, in which case it simply gets no children.
        let events_root = self.insert_tree_node("Events", Some(root), nwg::TreeInsert::Last, collection_tree::EVENTS_ROOT_PARAM);
        for type_node in event_tree::build(&db.list_events().unwrap_or_default()) {
            let type_item =
                self.insert_tree_node(&type_node.label, Some(&events_root), nwg::TreeInsert::Last, collection_tree::EVENT_TYPE_PARAM);
            let mut ids = Vec::with_capacity(type_node.events.len());
            for leaf in &type_node.events {
                // The event id rides on the node as its `lParam` (see `collection_tree::classify`)
                // instead of being parsed out of the label — the label here is the event's own
                // editable title, not a fixed, parseable format.
                let item = self.insert_tree_node(&leaf.title, Some(&type_item), nwg::TreeInsert::Last, leaf.id as isize);
                self.event_tree_items.borrow_mut().insert(leaf.id, item);
                ids.push(leaf.id);
            }
            self.event_order.borrow_mut().insert(type_node.event_type, ids);
        }
        // The root is expanded so its type nodes are visible without an extra click; a type
        // node itself starts collapsed since it can hold many events.
        self.nav_tree.set_expand_state(&events_root, nwg::ExpandState::Expand);
        *self.events_root_item.borrow_mut() = Some(events_root);

        // A fixed "Collections" root (the project's albums), always present — flat and already
        // id-ascending from `list_collections`, each leaf labeled with its photo count and
        // shortcut key. Each leaf's id rides as the *negative* of its `lParam`
        // (`collection_tree::encode_collection_param`), so it can never be confused with an
        // event leaf's positive id.
        let collections_root =
            self.insert_tree_node("Collections", Some(root), nwg::TreeInsert::Last, collection_tree::COLLECTIONS_ROOT_PARAM);
        for collection in db.list_collections().unwrap_or_default() {
            let count = db.collection_image_count(collection.id).unwrap_or(0);
            let label = nav_tree::collection_label(&collection.name, count, &collection.shortcut);
            let param = collection_tree::encode_collection_param(collection.id);
            let item = self.insert_tree_node(&label, Some(&collections_root), nwg::TreeInsert::Last, param);
            self.collection_tree_items.borrow_mut().insert(collection.id, item);
        }
        self.nav_tree.set_expand_state(&collections_root, nwg::ExpandState::Expand);
        *self.collections_root_item.borrow_mut() = Some(collections_root);

        // A fixed "Albums" root, always present, with one leaf per album (id ascending), each
        // carrying its album id as `lParam` — `collection_tree::classify` tells it from an event
        // leaf by this parent.
        let albums_root = self.insert_tree_node("Albums", Some(root), nwg::TreeInsert::Last, collection_tree::ALBUMS_ROOT_PARAM);
        for album in db.list_albums().unwrap_or_default() {
            let item = self.insert_tree_node(&album.name, Some(&albums_root), nwg::TreeInsert::Last, album.id as isize);
            self.album_tree_items.borrow_mut().insert(album.id, item);
        }
        self.nav_tree.set_expand_state(&albums_root, nwg::ExpandState::Expand);
        *self.albums_root_item.borrow_mut() = Some(albums_root);
    }

    /// Selects the tree node matching `node` (which fires `nav_tree_selection_changed`, filling
    /// the Properties pane), or the Project root when that node no longer exists — e.g. a
    /// deleted collection, or an event merged away by Generate Events.
    fn reselect_tree_node(&self, node: &SelectedNode) {
        let handle = match node {
            SelectedNode::Project => None,
            SelectedNode::Directory { dir_name, .. } => self.directory_tree_items.borrow().get(dir_name).map(|i| i.handle),
            SelectedNode::Event(id) => self.event_tree_items.borrow().get(id).map(|i| i.handle),
            SelectedNode::Collection(id) => self.collection_tree_items.borrow().get(id).map(|i| i.handle),
            SelectedNode::EventsRoot => self.events_root_item.borrow().as_ref().map(|i| i.handle),
            SelectedNode::CollectionsRoot => self.collections_root_item.borrow().as_ref().map(|i| i.handle),
            SelectedNode::Album(id) => self.album_tree_items.borrow().get(id).map(|i| i.handle),
            SelectedNode::AlbumsRoot => self.albums_root_item.borrow().as_ref().map(|i| i.handle),
        };
        let handle = handle.or_else(|| self.project_tree_item.borrow().as_ref().map(|i| i.handle));
        if let Some(handle) = handle {
            select_tree_item(&self.nav_tree, handle);
        }
        // `select_item` on the node that's already selected fires no change notification, so
        // re-apply explicitly to refresh the pane's contents after a rebuild either way.
        self.apply_tree_selection();
    }

    /// What kind of node `item` is (see `collection_tree::classify`).
    fn tree_node_kind(&self, item: &nwg::TreeItem) -> TreeNodeKind {
        let param = self.nav_tree.item_param(item).unwrap_or(0);
        let parent_param = self.nav_tree.parent(item).and_then(|parent| self.nav_tree.item_param(&parent));
        collection_tree::classify(param, parent_param)
    }

    /// The directory a directory node or File Type leaf belongs to, plus the leaf's extension
    /// (`None` for the directory node itself) — read back from the node labels.
    fn tree_directory(&self, item: &nwg::TreeItem, kind: TreeNodeKind) -> Option<(String, Option<String>)> {
        match kind {
            TreeNodeKind::Directory => {
                let label = self.nav_tree.item_text(item)?;
                Some((nav_tree::directory_name_from_label(&label).to_string(), None))
            }
            TreeNodeKind::FileType => {
                let parent = self.nav_tree.parent(item)?;
                let dir_label = self.nav_tree.item_text(&parent)?;
                let label = self.nav_tree.item_text(item).unwrap_or_default();
                Some((
                    nav_tree::directory_name_from_label(&dir_label).to_string(),
                    nav_tree::parse_type_label(&label).map(str::to_string),
                ))
            }
            _ => None,
        }
    }

    /// The `SelectedNode` `item` represents.
    fn selected_node_for(&self, item: &nwg::TreeItem) -> SelectedNode {
        let kind = self.tree_node_kind(item);
        match kind {
            TreeNodeKind::Project => SelectedNode::Project,
            TreeNodeKind::Directory | TreeNodeKind::FileType => match self.tree_directory(item, kind) {
                Some((dir_name, image_type)) => SelectedNode::Directory { dir_name, image_type },
                None => SelectedNode::Project,
            },
            TreeNodeKind::EventsRoot | TreeNodeKind::EventType => SelectedNode::EventsRoot,
            TreeNodeKind::Event(id) => SelectedNode::Event(id),
            TreeNodeKind::CollectionsRoot => SelectedNode::CollectionsRoot,
            TreeNodeKind::Collection(id) => SelectedNode::Collection(id),
            TreeNodeKind::AlbumsRoot => SelectedNode::AlbumsRoot,
            TreeNodeKind::Album(id) => SelectedNode::Album(id),
        }
    }

    /// Fired via `OnTreeItemSelectionChanged` — by a click, by keyboard navigation in the tree,
    /// and by `select_item` (e.g. an event tab or Previous/Next re-selecting its event). Shows
    /// the Properties page for the newly selected node. Ignored mid-rebuild; `refresh_nav_tree`
    /// applies the final selection itself once the tree is complete.
    fn nav_tree_selection_changed(&self) {
        if self.rebuilding_tree.get() {
            return;
        }
        self.apply_tree_selection();
    }

    /// Reads the tree's current selection into `selected_node` and fills the Properties pane
    /// for it — the shared body of `nav_tree_selection_changed` and `reselect_tree_node`.
    fn apply_tree_selection(&self) {
        let (node, page) = match self.nav_tree.selected_item() {
            Some(item) => (self.selected_node_for(&item), properties_pane::page_for(self.tree_node_kind(&item))),
            None => (SelectedNode::Project, PropertiesPage::Project),
        };
        // A directory node whose label couldn't be read back falls back to the Project node, so
        // the page has to follow it rather than show an unfilled Directory page.
        let page = if node == SelectedNode::Project { PropertiesPage::Project } else { page };
        *self.selected_node.borrow_mut() = node.clone();

        match &node {
            SelectedNode::Project => self.fill_project_page(),
            SelectedNode::Directory { dir_name, image_type } => self.fill_directory_page(dir_name, image_type.as_deref()),
            SelectedNode::Event(id) => self.fill_event_page(*id),
            SelectedNode::Collection(id) => self.fill_collection_page(*id),
            SelectedNode::EventsRoot => self.fill_events_page(),
            SelectedNode::CollectionsRoot => self.fill_collections_page(),
            SelectedNode::Album(id) => self.fill_album_page(*id),
            SelectedNode::AlbumsRoot => self.fill_albums_page(),
        }
        self.show_properties_page(page);
    }

    fn fill_project_page(&self) {
        let project_name = self.current_project_path.borrow().as_ref().and_then(|p| project::project_name_from_path(p));
        self.properties_title.set_text(&nav_tree::project_label(project_name.as_deref()));
    }

    fn fill_directory_page(&self, dir_name: &str, image_type: Option<&str>) {
        self.properties_title.set_text(&properties_pane::directory_heading(dir_name, image_type));
        let details = {
            let db = self.db.borrow();
            let counts = db.as_ref().and_then(|db| db.directory_type_counts().ok()).unwrap_or_default();
            let dirs = vec![db::models::DirectoryRecord {
                dir_name: dir_name.to_string(),
                author: String::new(),
                camera_type: String::new(),
            }];
            let extensions = self.project.borrow().file_extensions.clone();
            let node = nav_tree::build(&dirs, &counts, &extensions).pop();
            let type_counts = node.map(|n| n.type_counts).unwrap_or_default();
            let thumbs = self
                .current_db_path
                .borrow()
                .as_deref()
                .map(thumbnails::cache_path)
                .filter(|path| path.exists())
                .and_then(|path| thumbnails::ThumbnailDb::open(&path).ok())
                .and_then(|store| store.directory_run(dir_name).ok().flatten());
            format!("{}\r\n{}", properties_pane::directory_details(&type_counts, image_type), thumbnails::directory_status_text(thumbs.as_ref()))
        };
        set_multiline_text(&self.directory_details, &details);
    }

    /// Fills the Event page for `event_id`. Title/Notes are set with `filling_event_page` raised
    /// so the `OnTextInput` that `set_text` fires isn't written back as a user edit.
    fn fill_event_page(&self, event_id: i64) {
        let loaded = {
            let db = self.db.borrow();
            db.as_ref().and_then(|db| {
                let event = db.get_event(event_id).ok().flatten()?;
                Some((event, db.event_images(event_id).unwrap_or_default()))
            })
        };
        let Some((event, images)) = loaded else { return };

        self.properties_title.set_text(&event.title);
        self.filling_event_page.set(true);
        self.event_title_input.set_text(&event.title);
        self.event_notes_input.set_text(&event.notes);
        self.filling_event_page.set(false);
        set_multiline_text(&self.event_details, &properties_pane::event_details(event.event_type, &images));
        self.event_view_images_button.set_enabled(!images.is_empty());
    }

    fn fill_collection_page(&self, collection_id: i64) {
        let loaded = {
            let db = self.db.borrow();
            db.as_ref().and_then(|db| {
                let collection = db.get_collection(collection_id).ok().flatten()?;
                let count = db.collection_image_count(collection_id).unwrap_or(0);
                let is_default = db.default_collection_id().unwrap_or(None) == Some(collection_id);
                Some((collection, count, is_default))
            })
        };
        let Some((collection, count, is_default)) = loaded else { return };

        self.properties_title.set_text(&collection.name);
        set_multiline_text(&self.collection_details, &properties_pane::collection_details(&collection, count, is_default));
        // Same enable rules as the collection context menu (`show_collection_context_menu`).
        self.collection_view_button.set_enabled(count > 0);
        self.collection_export_button.set_enabled(count > 0);
        self.collection_delete_button.set_enabled(!is_default);
    }

    fn fill_events_page(&self) {
        self.properties_title.set_text("Events");
        let events = self.db.borrow().as_ref().and_then(|db| db.list_events().ok()).unwrap_or_default();
        set_multiline_text(&self.events_summary, &properties_pane::events_summary(&events));
    }

    fn fill_album_page(&self, album_id: i64) {
        let loaded = {
            let db = self.db.borrow();
            db.as_ref().and_then(|db| {
                let album = db.get_album(album_id).ok().flatten()?;
                let collection = db.get_collection(album.collection_id).ok().flatten().map(|c| c.name).unwrap_or_default();
                Some((album, collection))
            })
        };
        let Some((album, collection_name)) = loaded else { return };
        self.properties_title.set_text(&album.name);
        set_multiline_text(&self.album_details, &properties_pane::album_details(&album, &collection_name));
    }

    fn fill_albums_page(&self) {
        self.properties_title.set_text("Albums");
        let count = self.db.borrow().as_ref().and_then(|db| db.list_albums().ok()).map(|a| a.len()).unwrap_or(0);
        set_multiline_text(&self.albums_summary, &properties_pane::albums_summary(count));
    }

    fn fill_collections_page(&self) {
        self.properties_title.set_text("Collections");
        let count = self.db.borrow().as_ref().and_then(|db| db.list_collections().ok()).map(|c| c.len()).unwrap_or(0);
        set_multiline_text(&self.collections_summary, &properties_pane::collections_summary(count));
    }

    /// Updates the status bar: the project's photo/event/collection counts, or what's running
    /// in the background while a scan or metadata read has the database checked out.
    fn refresh_status_bar(&self) {
        // A docked Image Viewer or Album has no status bar of its own; its line shows here.
        let docked_line = match self.docked_shown.get() {
            Some(DockedDoc::Viewer) => self.current_viewer().map(|v| v.status_line()),
            Some(DockedDoc::Album) => self.current_album().map(|a| a.status_line()),
            None => None,
        };
        // A thumbnail job runs alongside anything, so its progress shows with a docked line too.
        let thumbs_line = if self.thumbs_thread.borrow().is_some() {
            let (done, total) = &*self.thumbs_progress;
            Some(thumbnails::progress_text(self.thumbs_scope.borrow().as_deref(), done.load(Ordering::Relaxed), total.load(Ordering::Relaxed)))
        } else {
            self.thumbs_summary.borrow().clone()
        };
        if let Some(line) = docked_line {
            match thumbs_line {
                Some(thumbs) if !line.is_empty() => self.status_bar.set_text(0, &format!("{thumbs}    \u{2014}    {line}")),
                Some(thumbs) => self.status_bar.set_text(0, &thumbs),
                None => self.status_bar.set_text(0, &line),
            }
            return;
        }
        let activity = if self.scan_thread.borrow().is_some() {
            Some("Scanning\u{2026}".to_string())
        } else if self.metadata_thread.borrow().is_some() {
            Some("Generating metadata\u{2026}".to_string())
        } else {
            thumbs_line
        };
        let activity = activity.as_deref();
        let counts = self.db.borrow().as_ref().map(|db| {
            let photos: i64 = db.directory_type_counts().unwrap_or_default().iter().map(|(_, _, n)| n).sum();
            let events = db.list_events().map(|e| e.len()).unwrap_or(0);
            let collections = db.list_collections().map(|c| c.len()).unwrap_or(0);
            (photos, events, collections)
        });
        self.status_bar.set_text(0, &properties_pane::status_text(counts, activity));
    }

    /// Fired via `OnTreeViewRightClick`. `nwg::TreeView` doesn't change selection on a
    /// right click and has no "item under cursor" query, so the item is found with a
    /// manual `TVM_HITTEST` at the current cursor position. Directory nodes and their
    /// `jpg (n)`/`cr2 (n)`/`gif (n)` File Type children get the directory menu — the directory
    /// name and (for a leaf) its extension are stashed for the menu items; an event gets its
    /// one-item View Images menu and a collection its Edit/View/Delete/Export menu. The Project
    /// and the fixed Events/Collections/event-type nodes have no context menu.
    fn nav_tree_right_click(&self) {
        let Some(item) = tree_hit_test_at_cursor(&self.nav_tree) else { return };

        let kind = self.tree_node_kind(&item);
        match kind {
            TreeNodeKind::Event(event_id) => {
                *self.event_context_id.borrow_mut() = Some(event_id);
                let (x, y) = nwg::GlobalCursor::position();
                self.event_context_menu.popup(x, y);
            }
            TreeNodeKind::Collection(collection_id) => self.show_collection_context_menu(collection_id),
            TreeNodeKind::Album(album_id) => {
                *self.album_context_id.borrow_mut() = Some(album_id);
                let (x, y) = nwg::GlobalCursor::position();
                self.album_context_menu.popup(x, y);
            }
            TreeNodeKind::Directory | TreeNodeKind::FileType => {
                let Some((dir_name, image_type)) = self.tree_directory(&item, kind) else { return };
                *self.nav_tree_context_dir.borrow_mut() = Some(dir_name);
                *self.nav_tree_context_type.borrow_mut() = image_type;
                let (x, y) = nwg::GlobalCursor::position();
                self.nav_tree_menu.popup(x, y);
            }
            _ => {}
        }
    }


    /// Stashes `collection_id` for `collection_context_menu`'s items, sets View's enabled
    /// state to whether the collection actually has any photos yet, sets Delete's enabled
    /// state to whether this is *not* the default collection (deleting it would silently
    /// hand "default" status to a different collection on the next Generate/Update MetaData
    /// run — see `db::collections::ensure_default_collection`), then pops the menu.
    fn show_collection_context_menu(&self, collection_id: i64) {
        let db = self.db.borrow();
        let Some(db) = db.as_ref() else { return };

        *self.collection_context_id.borrow_mut() = Some(collection_id);
        let has_images = db.collection_image_count(collection_id).unwrap_or(0) > 0;
        self.collection_context_menu_view.set_enabled(has_images);
        self.collection_context_menu_export.set_enabled(has_images);
        let is_default = db.default_collection_id().unwrap_or(None) == Some(collection_id);
        self.collection_context_menu_delete.set_enabled(!is_default);

        let (x, y) = nwg::GlobalCursor::position();
        self.collection_context_menu.popup(x, y);
    }

    /// The `collection_context_menu`'s Edit item: opens the Add/Edit Collection dialog
    /// prefilled with the collection last right-clicked in `nav_tree`.
    fn edit_selected_collection(&self) {
        let Some(collection_id) = self.collection_context_id.borrow_mut().take() else { return };
        let record = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            db.get_collection(collection_id).ok().flatten()
        };
        let Some(record) = record else { return };
        self.open_edit_collection(record);
    }

    /// The `collection_context_menu`'s View item: opens the Image Viewer for the collection
    /// last right-clicked in `nav_tree`, starting at its first photo — disabled by
    /// `show_collection_context_menu` while the collection has no photos yet.
    fn view_selected_collection(&self) {
        let Some(collection_id) = self.collection_context_id.borrow_mut().take() else { return };
        self.open_collection_viewer(collection_id);
    }

    /// The `collection_context_menu`'s Delete item: confirms (since this can't be undone),
    /// then removes the collection and every `collection_images` row that referenced it, and
    /// refreshes the tree so it disappears immediately.
    fn delete_selected_collection(&self) {
        let Some(collection_id) = self.collection_context_id.borrow_mut().take() else { return };

        let album_count = self
            .db
            .borrow()
            .as_ref()
            .and_then(|db| db.list_albums_for_collection(collection_id).ok())
            .map(|a| a.len())
            .unwrap_or(0);
        let content = delete_collection_prompt(album_count);
        let choice = nwg::modal_message(
            &self.window,
            &nwg::MessageParams {
                title: "PhotoMatic",
                content: &content,
                buttons: nwg::MessageButtons::YesNo,
                icons: nwg::MessageIcons::Warning,
            },
        );
        if choice != nwg::MessageChoice::Yes {
            return;
        }

        let result = {
            let mut db = self.db.borrow_mut();
            let Some(db) = db.as_mut() else { return };
            db.delete_collection(collection_id)
        };
        if let Err(err) = result {
            nwg::simple_message("PhotoMatic", &format!("Failed to delete collection: {err}"));
            return;
        }
        self.refresh_nav_tree();
    }

    /// The `collection_context_menu`'s Export item: opens the Export Options dialog for the
    /// collection last right-clicked in `nav_tree` — disabled by `show_collection_context_menu`
    /// while the collection has no photos yet.
    fn export_selected_collection(&self) {
        let Some(collection_id) = self.collection_context_id.borrow_mut().take() else { return };
        if self.export_options_thread.borrow().is_some() {
            return;
        }
        if self.project.borrow().source_directory.is_none() {
            nwg::simple_message("PhotoMatic", "Please choose a Source Directory before exporting.");
            return;
        }

        *self.export_options_collection_id.borrow_mut() = Some(collection_id);
        let handle = export_modal::open(self.export_options_notice.sender());
        *self.export_options_thread.borrow_mut() = Some(handle);
    }

    /// Fired via `OnNotice` once the Export Options dialog thread finishes. `None` (Cancel or
    /// the window's own close button) does nothing; `Some` fetches the collection's photos and
    /// opens the Exporting dialog, which does the actual copy/encode work on its own thread.
    fn export_options_closed(&self) {
        let Some(handle) = self.export_options_thread.borrow_mut().take() else { return };
        let Ok(Some(options)) = handle.join() else { return };
        let Some(collection_id) = self.export_options_collection_id.borrow_mut().take() else { return };
        if self.export_progress_thread.borrow().is_some() {
            return;
        }

        let (images, source_dir) = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            let Some(source_dir) = self.project.borrow().source_directory.clone() else { return };
            (db.collection_images(collection_id).unwrap_or_default(), source_dir)
        };
        if images.is_empty() {
            return;
        }

        let handle = export_progress_modal::open(images, source_dir, options, self.export_progress_notice.sender());
        *self.export_progress_thread.borrow_mut() = Some(handle);
    }

    /// Fired via `OnNotice` once the Exporting dialog (and the background copy/encode work it
    /// ran) finishes. A fully clean export stays silent, matching `scan_finished`'s lack of a
    /// success popup — only an abort or per-file errors are reported.
    fn export_finished(&self) {
        let Some(handle) = self.export_progress_thread.borrow_mut().take() else { return };
        let Ok(outcome) = handle.join() else { return };
        if outcome.aborted || !outcome.errors.is_empty() {
            nwg::simple_message("PhotoMatic", &export::summary_message(&outcome));
        }
    }

    /// Edit > Add Collection... (also the Collections page's button): opens the dialog with no prefilled fields, validated
    /// against every existing collection's shortcut.
    fn open_add_collection(&self) {
        if self.collection_modal_thread.borrow().is_some() {
            return;
        }
        let other_shortcuts: HashSet<String> = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else {
                nwg::simple_message("PhotoMatic", "Please open or save a project before adding a collection.");
                return;
            };
            db.list_collections().unwrap_or_default().into_iter().map(|c| c.shortcut).collect()
        };

        *self.collection_modal_editing_id.borrow_mut() = None;
        let handle = collection_modal::open(None, other_shortcuts, self.collection_notice.sender());
        *self.collection_modal_thread.borrow_mut() = Some(handle);
    }

    /// Project > Clear All Time Correction: resets every image's `corrected_date_taken` back to
    /// its original `date_taken`, undoing every Set Time Correction alignment made anywhere in
    /// the project — effectively forcing a fresh start. Confirms first (`nwg::modal_message`,
    /// mirroring `delete_selected_collection`), since this touches every row at once and can't
    /// be undone short of re-running Set Time Correction for every directory again. Re-runs
    /// Generate Events afterward (`regenerate_events_now`), same as
    /// `time_correction_dialog_closed`, since `corrected_date_taken` just changed for every photo.
    fn clear_all_time_correction(&self) {
        let has_db = self.db.borrow().is_some();
        if !has_db {
            nwg::simple_message("PhotoMatic", "Please open or save a project before clearing time corrections.");
            return;
        }

        let choice = nwg::modal_message(
            &self.window,
            &nwg::MessageParams {
                title: "PhotoMatic",
                content: "Reset every photo's corrected date taken back to its original value? \
                          This removes every Set Time Correction link between cameras and the \
                          chosen master camera in this project, and cannot be undone.",
                buttons: nwg::MessageButtons::YesNo,
                icons: nwg::MessageIcons::Warning,
            },
        );
        if choice != nwg::MessageChoice::Yes {
            return;
        }

        {
            let mut db = self.db.borrow_mut();
            let Some(db) = db.as_mut() else { return };
            if let Err(err) = db.clear_all_time_corrections() {
                nwg::simple_message("PhotoMatic", &format!("Failed to clear time corrections: {err}"));
                return;
            }
        }

        self.regenerate_events_now();
    }

    /// The collection context menu's Edit item's dialog opener: prefills the dialog with
    /// `record`'s current fields, validated against every *other* collection's shortcut (its
    /// own current shortcut is excluded, so re-submitting it unchanged isn't rejected as a
    /// duplicate of itself).
    fn open_edit_collection(&self, record: db::models::CollectionRecord) {
        if self.collection_modal_thread.borrow().is_some() {
            return;
        }
        let other_shortcuts: HashSet<String> = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            db.list_collections().unwrap_or_default().into_iter().filter(|c| c.id != record.id).map(|c| c.shortcut).collect()
        };

        *self.collection_modal_editing_id.borrow_mut() = Some(record.id);
        let handle = collection_modal::open(Some(record), other_shortcuts, self.collection_notice.sender());
        *self.collection_modal_thread.borrow_mut() = Some(handle);
    }

    /// Fired via `OnNotice` once the Add/Edit Collection dialog thread finishes. `None`
    /// (Cancel, or the window's own close button) does nothing; `Some` creates a new
    /// collection or updates the one being edited depending on what
    /// `collection_modal_editing_id` was set to when the dialog was opened.
    fn collection_modal_closed(&self) {
        let Some(handle) = self.collection_modal_thread.borrow_mut().take() else { return };
        let Ok(Some((title, notes, shortcut))) = handle.join() else { return };

        let editing_id = self.collection_modal_editing_id.borrow_mut().take();
        let result = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            match editing_id {
                Some(id) => db.update_collection(id, &title, &notes, &shortcut),
                None => db.create_collection(&title, &notes, &shortcut).map(|_| ()),
            }
        };

        if let Err(err) = result {
            nwg::simple_message("PhotoMatic", &format!("Failed to save collection: {err}"));
            return;
        }
        self.refresh_nav_tree();
    }

    /// The `event_context_menu`'s only item: opens the Image Viewer for the event last
    /// right-clicked in `nav_tree` (recorded by `nav_tree_right_click`), starting at its
    /// first photo.
    fn open_event_viewer_from_context_menu(&self) {
        let Some(event_id) = self.event_context_id.borrow_mut().take() else { return };
        self.open_image_viewer(event_id, 0);
    }

    /// Fired via `OnTreeViewClick`. A Win32 tree view sends this `NM_CLICK` *before* it moves
    /// its selection to the clicked item, so the item is found by hit-testing the cursor (the
    /// same way `nav_tree_right_click` does) rather than read from `selected_item`, which would
    /// still be the previous node. Clicking an event additionally opens (or switches to) its
    /// photo tab; every other node only updates the Properties pane, which
    /// `nav_tree_selection_changed` does once the selection actually moves. Takes `&Rc<App>`
    /// (via `RC_SELF`) because opening a tab needs one.
    fn nav_tree_click(app: &Rc<App>) {
        let Some(item) = tree_hit_test_at_cursor(&app.nav_tree) else { return };
        if let TreeNodeKind::Event(event_id) = app.tree_node_kind(&item) {
            Self::open_event_tab(app, event_id);
        }
    }

    /// Fired via `OnTreeViewDoubleClick`: double-clicking an album leaf opens the album.
    fn nav_tree_double_click(&self) {
        let Some(item) = tree_hit_test_at_cursor(&self.nav_tree) else { return };
        if let TreeNodeKind::Album(album_id) = self.tree_node_kind(&item) {
            self.open_album(album_id);
        }
    }

    // ---- Albums ----

    /// The `collection_context_menu`'s Create Album item: adds an album for the collection last
    /// right-clicked (named after it, every other setting at its default), selects its new
    /// Albums leaf, and opens it docked.
    fn create_album_from_collection(&self) {
        let Some(collection_id) = self.collection_context_id.borrow_mut().take() else { return };
        let created = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            let Some(collection) = db.get_collection(collection_id).ok().flatten() else { return };
            db.create_album(collection_id, &album_view::default_album_name(&collection.name))
        };
        let album_id = match created {
            Ok(id) => id,
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to create the album: {err}"));
                return;
            }
        };
        *self.selected_node.borrow_mut() = SelectedNode::Album(album_id);
        self.refresh_nav_tree();
        self.open_album(album_id);
    }

    fn selected_album(&self) -> Option<i64> {
        match *self.selected_node.borrow() {
            SelectedNode::Album(id) => Some(id),
            _ => None,
        }
    }

    fn open_context_album(&self) {
        if let Some(album_id) = self.album_context_id.borrow_mut().take() {
            self.open_album(album_id);
        }
    }

    fn rename_context_album(&self) {
        if let Some(album_id) = self.album_context_id.borrow_mut().take() {
            self.open_album(album_id);
            if let Some(album) = self.current_album() {
                album.focus_name();
            }
        }
    }

    fn delete_context_album(&self) {
        if let Some(album_id) = self.album_context_id.borrow_mut().take() {
            self.delete_album(album_id);
        }
    }

    /// The Albums tree's Export...: opens the album Export dialog for the right-clicked album,
    /// read as saved (`album_export::load_snapshot`), without opening the album.
    fn export_context_album(&self) {
        let Some(album_id) = self.album_context_id.borrow_mut().take() else { return };
        if self.album_export_dialog.borrow().is_some() || self.album_export_run.borrow().is_some() {
            return;
        }
        let Some(source_dir) = self.project.borrow().source_directory.clone() else {
            nwg::simple_message("PhotoMatic", "Please choose a Source Directory before exporting.");
            return;
        };
        let loaded = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            let Some(album) = db.get_album(album_id).ok().flatten() else { return };
            album_export::load_snapshot(db, &album, &source_dir)
        };
        let snapshot = match loaded {
            Ok(snapshot) => snapshot,
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to read the album: {err}"));
                return;
            }
        };
        let suggested = album_export::default_output_path(&snapshot.source_dir, &snapshot.album.name);
        let papers = crate::album_layout::paper_choices(&crate::library::load_papers(), Some(&snapshot.album));
        let handle = album_export_modal::open(suggested, crate::album_layout::album_page_mm(&snapshot.album), papers, self.album_export_options_notice.sender());
        *self.album_export_dialog.borrow_mut() = Some((handle, snapshot));
    }

    /// The album Export dialog closed: Export starts the export with its progress window.
    fn album_export_options_closed(&self) {
        let Some((handle, snapshot)) = self.album_export_dialog.borrow_mut().take() else { return };
        let Ok(Some(options)) = handle.join() else { return };
        let run = album_export_progress_modal::open(snapshot, options, self.album_export_done_notice.sender());
        *self.album_export_run.borrow_mut() = Some(run);
    }

    /// The album export ended: silent when clean, as the Album window's export.
    fn album_export_finished(&self) {
        let Some(handle) = self.album_export_run.borrow_mut().take() else { return };
        let Ok(outcome) = handle.join() else { return };
        if outcome.cancelled || outcome.failed || !outcome.errors.is_empty() {
            nwg::simple_message("PhotoMatic", &album_export::summary_message(&outcome));
        }
    }

    /// Album page: Open Album.
    fn album_page_open(&self) {
        if let Some(album_id) = self.selected_album() {
            self.open_album(album_id);
        }
    }

    /// Album page: Delete.
    fn album_page_delete(&self) {
        if let Some(album_id) = self.selected_album() {
            self.delete_album(album_id);
        }
    }

    /// Confirms, deletes the album, closes it if it is the one open, and refreshes the tree.
    fn delete_album(&self, album_id: i64) {
        let choice = nwg::modal_message(
            &self.window,
            &nwg::MessageParams {
                title: "PhotoMatic",
                content: "Delete this album? This cannot be undone. The collection and its photos are kept.",
                buttons: nwg::MessageButtons::YesNo,
                icons: nwg::MessageIcons::Warning,
            },
        );
        if choice != nwg::MessageChoice::Yes {
            return;
        }
        let result = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            db.delete_album(album_id)
        };
        if let Err(err) = result {
            nwg::simple_message("PhotoMatic", &format!("Failed to delete the album: {err}"));
            return;
        }
        self.refresh_nav_tree();
    }

    /// Opens the album in the (single, reused) Album window: docked by default, or reloaded in
    /// place if the window is already floating.
    fn open_album(&self, album_id: i64) {
        let session = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            let Some(album) = db.get_album(album_id).ok().flatten() else { return };
            let collection_name = db.get_collection(album.collection_id).ok().flatten().map(|c| c.name).unwrap_or_default();
            let Some(db_path) = self.current_db_path.borrow().clone() else { return };
            let Some(source_dir) = self.project.borrow().source_directory.clone() else { return };
            album_view::AlbumSession { album, collection_name, db_path, source_dir }
        };
        let Some(view) = self.ensure_album() else { return };
        view.load(session);
        if !self.album_docked.get() && view.window.visible() {
            if let Some(hwnd) = view.window.handle.hwnd() {
                unsafe {
                    winapi::um::winuser::SetForegroundWindow(hwnd);
                }
            }
            view.focus();
        } else {
            self.dock_album();
        }
    }

    /// Closes the Album window if the album it shows no longer exists in the open project —
    /// deleted (directly or with its collection), or a different project opened (checked by
    /// GUID, since another project can reuse the same row id).
    fn close_album_if_gone(&self) {
        let Some(view) = self.current_album() else { return };
        let Some(shown) = view.album() else { return };
        let still_there = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            db.get_album(shown.id).ok().flatten().is_some_and(|a| a.guid == shown.guid)
        };
        if !still_there && view.window.visible() {
            view.close();
        }
    }

    /// The Album window, built on first use with a listener that routes its events here.
    fn ensure_album(&self) -> Option<Rc<album_view::AlbumViewUi>> {
        if let Some(album) = self.album.borrow().as_ref() {
            return Some(album.clone());
        }
        let weak = self.self_weak.borrow().clone();
        weak.upgrade()?;
        let listener: album_view::AlbumListener = Rc::new(move |event| {
            if let Some(app) = weak.upgrade() {
                app.on_album_event(event);
            }
        });
        let album = album_view::create(&self.window, listener);
        *self.album.borrow_mut() = Some(album.clone());
        Some(album)
    }

    fn current_album(&self) -> Option<Rc<album_view::AlbumViewUi>> {
        self.album.borrow().clone()
    }

    fn on_album_event(&self, event: album_view::AlbumEvent) {
        use album_view::AlbumEvent;
        match event {
            AlbumEvent::Closed => {
                if self.album_docked.get() {
                    self.show_docked(docking::dock_after_closing(self.docked_shown.get(), DockedDoc::Album));
                }
            }
            AlbumEvent::ToggleDock => {
                if self.album_docked.get() {
                    self.pop_out_album();
                } else {
                    self.dock_album();
                }
            }
            AlbumEvent::Moving => {
                let dragged = self.current_album().and_then(|a| a.window.handle.hwnd());
                self.update_dock_preview(dragged);
            }
            AlbumEvent::MoveEnded => {
                if self.end_dock_drag() {
                    self.dock_album();
                }
            }
            AlbumEvent::UnhandledKey(key) => self.run_shortcut(key),
            AlbumEvent::StatusChanged => {
                if let Some(album) = self.current_album() {
                    let design_mode = album.design_mode();
                    self.album_design_mode.set_checked(design_mode);
                    self.album_lock_settings.set_checked(album.settings_locked());
                    // Photo areas are drawn in Design mode, text areas in Album mode.
                    self.album_add_area.set_enabled(design_mode);
                    self.album_add_text.set_enabled(!design_mode);
                    // Pages are arranged in Album mode.
                    self.album_pages.set_enabled(!design_mode);
                    self.album_insert_page.set_enabled(album.can_insert_page());
                }
                if self.docked_shown.get() == Some(DockedDoc::Album) {
                    self.refresh_status_bar();
                }
            }
            AlbumEvent::SettingsChanged => self.album_settings_changed(),
            AlbumEvent::PickPhoto => self.start_album_pick(),
            AlbumEvent::PickCancelled => self.set_viewer_pick(None),
        }
    }

    /// Album mode clicked a photo area: shows the Image Viewer on the album's collection (as it
    /// is, if it already shows that collection; freshly loaded otherwise) with Select enabled.
    fn start_album_pick(&self) {
        let Some(album) = self.current_album() else { return };
        let Some(collection_id) = album.collection_id() else { return };
        let reuse = self.current_viewer().filter(|v| v.viewing_collection() == Some(collection_id));
        match reuse {
            Some(viewer) => {
                if self.viewer_docked.get() {
                    self.dock_viewer();
                } else {
                    viewer.window.set_visible(true);
                    self.raise_floating_viewer(&viewer);
                }
            }
            None => {
                self.opening_album_pick.set(true);
                self.open_collection_viewer(collection_id);
                self.opening_album_pick.set(false);
            }
        }
        let opened = self.current_viewer().is_some_and(|v| v.viewing_collection() == Some(collection_id) && v.window.visible());
        if !opened {
            album.cancel_pick();
            nwg::simple_message("PhotoMatic", "The album's collection has no photos to choose from.");
            return;
        }
        self.set_viewer_pick(Some(album.pick_label()));
    }

    /// Turns the viewer's Select (and the merged Image menu's) on for `pick_for`, or off.
    fn set_viewer_pick(&self, pick_for: Option<String>) {
        self.image_select.set_enabled(pick_for.is_some());
        if let Some(viewer) = self.current_viewer() {
            viewer.set_pick_mode(pick_for);
        }
    }

    /// The viewer's Select: the shown photo goes into the album's pending photo area, and the
    /// album comes back.
    fn finish_album_pick(&self) {
        let (Some(viewer), Some(album)) = (self.current_viewer(), self.current_album()) else { return };
        let Some(key) = viewer.current_image_key() else { return };
        album.place_photo(&key);
        self.set_viewer_pick(None);
        if self.album_docked.get() {
            self.dock_album();
        } else {
            album.window.set_visible(true);
            if let Some(hwnd) = album.window.handle.hwnd() {
                unsafe {
                    winapi::um::winuser::SetForegroundWindow(hwnd);
                }
            }
            album.focus();
        }
    }

    /// Keeps the Library tree's album label, the Album page and the docked window title in step
    /// with a setting just saved in the Album window.
    fn album_settings_changed(&self) {
        let Some(album) = self.current_album().and_then(|v| v.album()) else { return };
        if let Some(item) = self.album_tree_items.borrow().get(&album.id) {
            self.nav_tree.set_item_text(item, &album.name);
        }
        if self.selected_album() == Some(album.id) {
            self.fill_album_page(album.id);
        }
        if self.docked_shown.get() == Some(DockedDoc::Album) {
            self.refresh_window_title();
        }
    }

    /// The selected directory (and File Type, for a leaf), if the Library tree's selection is
    /// a directory node — what the Directory page's buttons act on.
    fn selected_directory(&self) -> Option<(String, Option<String>)> {
        match &*self.selected_node.borrow() {
            SelectedNode::Directory { dir_name, image_type } => Some((dir_name.clone(), image_type.clone())),
            _ => None,
        }
    }

    /// Stashes the selected directory where the tree context menu's handlers read it from, so
    /// the Directory page's buttons reuse exactly those handlers. `false` if no directory is
    /// selected.
    fn stash_selected_directory(&self) -> bool {
        let Some((dir_name, image_type)) = self.selected_directory() else { return false };
        *self.nav_tree_context_dir.borrow_mut() = Some(dir_name);
        *self.nav_tree_context_type.borrow_mut() = image_type;
        true
    }

    /// Directory page: Open in Explorer.
    fn directory_page_open_explorer(&self) {
        if self.stash_selected_directory() {
            self.open_selected_dir_in_explorer();
        }
    }

    /// Directory page: Image List.
    fn directory_page_image_list(app: &Rc<App>) {
        if app.stash_selected_directory() {
            Self::open_image_list_tab(app);
        }
    }

    /// Directory page: View Images.
    fn directory_page_view_images(&self) {
        if self.stash_selected_directory() {
            self.open_directory_image_viewer();
        }
    }

    /// The selected event's id, if the Library tree's selection is an event.
    fn selected_event(&self) -> Option<i64> {
        match *self.selected_node.borrow() {
            SelectedNode::Event(id) => Some(id),
            _ => None,
        }
    }

    /// Event page: View Images.
    fn event_page_view_images(&self) {
        if let Some(event_id) = self.selected_event() {
            self.open_image_viewer(event_id, 0);
        }
    }

    /// Event page: Previous — the previous event of the same type, looping past the start.
    fn event_page_previous(app: &Rc<App>) {
        Self::step_selected_event(app, -1);
    }

    /// Event page: Next — the next event of the same type, looping past the end.
    fn event_page_next(app: &Rc<App>) {
        Self::step_selected_event(app, 1);
    }

    fn step_selected_event(app: &Rc<App>, direction: i32) {
        let Some(event_id) = app.selected_event() else { return };
        let event_type = app.event_order.borrow().iter().find(|(_, ids)| ids.contains(&event_id)).map(|(t, _)| *t);
        if let Some(event_type) = event_type {
            Self::navigate_event(app, event_id, event_type, direction);
        }
    }

    /// The selected collection's id, if the Library tree's selection is a collection.
    fn selected_collection(&self) -> Option<i64> {
        match *self.selected_node.borrow() {
            SelectedNode::Collection(id) => Some(id),
            _ => None,
        }
    }

    /// Collection page: Edit... — the same dialog as the context menu's Edit.
    fn collection_page_edit(&self) {
        if let Some(id) = self.selected_collection() {
            *self.collection_context_id.borrow_mut() = Some(id);
            self.edit_selected_collection();
        }
    }

    /// Collection page: View Images.
    fn collection_page_view(&self) {
        if let Some(id) = self.selected_collection() {
            self.open_collection_viewer(id);
        }
    }

    /// Collection page: Export... — the same dialog as the context menu's Export.
    fn collection_page_export(&self) {
        if let Some(id) = self.selected_collection() {
            *self.collection_context_id.borrow_mut() = Some(id);
            self.export_selected_collection();
        }
    }

    /// Collection page: Delete — the same confirmation and removal as the context menu's Delete.
    fn collection_page_delete(&self) {
        if let Some(id) = self.selected_collection() {
            *self.collection_context_id.borrow_mut() = Some(id);
            self.delete_selected_collection();
        }
    }


    /// The `nav_tree_menu`'s "Open in Explorer" item: opens Windows Explorer at the
    /// top-level directory last right-clicked in `nav_tree` (recorded by
    /// `nav_tree_right_click`) — the same folder regardless of whether a directory node
    /// or one of its File Type children was clicked.
    fn open_selected_dir_in_explorer(&self) {
        let Some(dir_name) = self.nav_tree_context_dir.borrow_mut().take() else { return };
        let Some(source_dir) = self.project.borrow().source_directory.clone() else { return };

        let path = explorer::resolve_path(&source_dir, &dir_name);
        if let Err(err) = explorer::open(&path) {
            nwg::simple_message("PhotoMatic", &format!("Failed to open Explorer: {err}"));
        }
    }

    /// The `nav_tree_menu`'s "Image List" item: opens (or switches to) the Context
    /// Window tab for the directory/type last right-clicked in `nav_tree`. Takes `&Rc<App>`
    /// (via `RC_SELF`) rather than plain `&self` because creating a tab needs one — see
    /// `build_context_tab_entry`.
    fn open_image_list_tab(app: &Rc<App>) {
        let Some(dir_name) = app.nav_tree_context_dir.borrow_mut().take() else { return };
        let image_type = app.nav_tree_context_type.borrow_mut().take();
        let title = context_tabs::tab_title(&dir_name, image_type.as_deref());

        if let Some(index) = app.context_tabs.borrow().iter().position(|t| t.key == title) {
            app.context_tabs_container.set_selected_tab(index);
            app.sync_context_tab_visibility(&app.context_tabs.borrow());
            return;
        }

        let rows = {
            let db = app.db.borrow();
            let Some(db) = db.as_ref() else { return };
            db.list_images_by_directory(&dir_name, image_type.as_deref()).unwrap_or_default()
        };

        let mut tabs = app.context_tabs.borrow_mut();
        tabs.push(Self::build_context_tab_entry(app, &title, &rows));
        let new_index = tabs.len() - 1;
        app.context_tabs_container.set_selected_tab(new_index);
        app.sync_context_tab_visibility(&tabs);
    }

    /// The `nav_tree_menu`'s "View Images" item: opens the Image Viewer directly for the
    /// directory/type last right-clicked in `nav_tree`, starting at its first photo — the same
    /// query `open_image_list_tab` uses to populate its table (`list_images_by_directory`), and
    /// the same title (`context_tabs::tab_title`), so the two entry points agree on which photos
    /// and in what order. A plain `&self` method like `open_image_viewer`/`open_collection_viewer`:
    /// it only reads the database and hands the session to the (single, reused) Image Viewer.
    fn open_directory_image_viewer(&self) {
        let Some(dir_name) = self.nav_tree_context_dir.borrow_mut().take() else { return };
        let image_type = self.nav_tree_context_type.borrow_mut().take();
        let title = context_tabs::tab_title(&dir_name, image_type.as_deref());

        let images = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            db.list_images_by_directory(&dir_name, image_type.as_deref()).unwrap_or_default()
        };
        self.open_viewer_with_images(title, images, 0, None);
    }

    /// Builds one Context Window tab: a `Tab` in `context_tabs_container` holding a
    /// `ListView` (Detailed/report style, so it gets a native vertical scrollbar for
    /// free) populated with `rows`. The tab's title is only ever set via the `Tab`
    /// builder here, never via `Tab::set_text` afterwards — that method reads
    /// `GWL_USERDATA - 1` as the tab's index, which underflows for the very first tab
    /// (`GWL_USERDATA == 0`); the builder's own insertion path doesn't have that bug.
    ///
    /// Needs `&Rc<App>`, not just `&self`, to rebind keyboard shortcuts onto the new
    /// `Tab`/`ListView` at the end (see `context_tab_event_handlers`'s doc comment) — that
    /// hook's closure must own a `'static` reference to the app to call back into it later.
    fn build_context_tab_entry(app: &Rc<App>, title: &str, rows: &[db::models::ImageRecord]) -> ContextTabEntry {
        let mut tab = nwg::Tab::default();
        nwg::Tab::builder()
            .parent(&app.context_tabs_container)
            .text(title)
            .build(&mut tab)
            .expect("Failed to build Image List tab");

        let mut list_view = nwg::ListView::default();
        nwg::ListView::builder()
            .parent(&tab)
            .list_style(nwg::ListViewStyle::Detailed)
            .flags(nwg::ListViewFlags::VISIBLE | nwg::ListViewFlags::TAB_STOP)
            // Grid lines draw in a fixed light color that's glaring on a dark table, so dark
            // mode leaves them off, as File Explorer does.
            .ex_flags(if app.dark.get() {
                nwg::ListViewExFlags::FULL_ROW_SELECT
            } else {
                nwg::ListViewExFlags::FULL_ROW_SELECT | nwg::ListViewExFlags::GRID
            })
            // NWG's own double buffering clears to a hard-coded white brush, which would show
            // as a white block below the rows in dark mode; `dark_mode::apply_list` switches
            // to the list view's native double buffering instead.
            .double_buffer(!app.dark.get())
            .build(&mut list_view)
            .expect("Failed to build Image List table");
        dark_mode::apply_list(&list_view, app.dark.get());

        for (index, (column_title, width)) in context_tabs::COLUMNS.iter().enumerate() {
            list_view.insert_column(nwg::InsertListViewColumn {
                index: Some(index as i32),
                text: Some((*column_title).to_string()),
                width: Some(*width),
                ..Default::default()
            });
        }
        list_view.set_headers_enabled(true);

        for record in rows {
            let items: Vec<nwg::InsertListViewItem> = context_tabs::image_row(record)
                .into_iter()
                .map(|text| nwg::InsertListViewItem { text: Some(text), ..Default::default() })
                .collect();
            list_view.insert_items_row(None, &items);
        }

        let mut layout = nwg::FlexboxLayout::default();
        nwg::FlexboxLayout::builder()
            .parent(&tab)
            .child(&list_view)
            .child_size(Size { width: D::Percent(1.0), height: D::Percent(1.0) })
            .build(&mut layout)
            .expect("Failed to build the Image List tab's layout");

        // `tab` and its `list_view` child were both created after startup, so
        // `native_windows_derive`'s one-time `EnumChildWindows` sweep never subclassed
        // them — without this, keyboard shortcuts (Ctrl+W included) would go silent the
        // moment focus lands in this tab. `full_bind_event_handler` recursively subclasses
        // `tab` and everything already parented under it (`list_view`) in one call.
        let app_weak = Rc::downgrade(app);
        let handler = nwg::full_bind_event_handler(&tab.handle, move |evt, evt_data, _handle| {
            if evt == nwg::Event::OnKeyPress {
                if let Some(app) = app_weak.upgrade() {
                    app.on_key_press(&evt_data);
                }
            }
        });
        app.context_tab_event_handlers.borrow_mut().push(handler);

        ContextTabEntry { key: title.to_string(), tab, kind: ContextTabKind::ImageList { list_view }, layout }
    }

    /// The Events tree node's leaf click (`nav_tree_click`) and the Event page's Previous/Next
    /// buttons both funnel through here: opens (or switches to) the Context Window tab for
    /// `event_id`, and — either way — re-selects that event's `nav_tree` node, which is
    /// what keeps the tree (and so the Properties pane) showing the currently displayed event
    /// for Previous/Next and tab-strip clicks (a direct tree click already moves the selection
    /// itself). Silently does nothing if `event_id` no longer exists (e.g. a stale
    /// Previous/Next target after a "Generate Events" rebuild changed the id space).
    fn open_event_tab(app: &Rc<App>, event_id: i64) {
        let key = context_tabs::event_tab_title(event_id);

        if let Some(index) = app.context_tabs.borrow().iter().position(|t| t.key == key) {
            app.context_tabs_container.set_selected_tab(index);
            app.sync_context_tab_visibility(&app.context_tabs.borrow());
            app.select_event_tree_node(event_id);
            return;
        }

        let images = {
            let db = app.db.borrow();
            let Some(db) = db.as_ref() else { return };
            if db.get_event(event_id).ok().flatten().is_none() {
                return;
            }
            db.event_images(event_id).unwrap_or_default()
        };

        let mut tabs = app.context_tabs.borrow_mut();
        tabs.push(Self::build_event_tab_entry(app, event_id, &images));
        let new_index = tabs.len() - 1;
        app.context_tabs_container.set_selected_tab(new_index);
        app.sync_context_tab_visibility(&tabs);
        drop(tabs);
        app.select_event_tree_node(event_id);
    }

    /// Selects `event_id`'s leaf node in `nav_tree`, if it's currently in the tree
    /// (`refresh_nav_tree` populates `event_tree_items`; a stale id after a rebuild is a
    /// harmless no-op).
    fn select_event_tree_node(&self, event_id: i64) {
        let handle = self.event_tree_items.borrow().get(&event_id).map(|item| item.handle);
        if let Some(handle) = handle {
            select_tree_item(&self.nav_tree, handle);
        }
    }

    /// Builds one event tab: the event's photo table, in the same Path/Date taken/.../Altitude
    /// shape as an Image List tab's — `build_context_tab_entry` builds it, then the entry is
    /// re-tagged as an event tab so tab-strip clicks re-select the event in the tree. The
    /// event's editable title and notes live in the Properties pane's Event page instead.
    /// The tab header text is fixed at `context_tabs::event_tab_title` for the reason that
    /// function's doc comment gives (never renamed to the live title).
    fn build_event_tab_entry(app: &Rc<App>, event_id: i64, images: &[db::models::ImageRecord]) -> ContextTabEntry {
        let entry = Self::build_context_tab_entry(app, &context_tabs::event_tab_title(event_id), images);
        let ContextTabEntry { key, tab, kind, layout } = entry;
        let list_view = match kind {
            ContextTabKind::ImageList { list_view } | ContextTabKind::Event { list_view, .. } => list_view,
        };
        ContextTabEntry { key, tab, kind: ContextTabKind::Event { event_id, list_view }, layout }
    }


    /// A Prev/Next button's click: steps to the sibling event of `event_id` within its own
    /// `event_type` in `event_order` (looping past either end), and opens (or switches to)
    /// its tab. A type with only one event loops back to itself.
    fn navigate_event(app: &Rc<App>, event_id: i64, event_type: db::models::EventType, direction: i32) {
        let order = app.event_order.borrow();
        let Some(siblings) = order.get(&event_type) else { return };
        let Some(position) = siblings.iter().position(|&id| id == event_id) else { return };
        let next_position = (position as i32 + direction).rem_euclid(siblings.len() as i32) as usize;
        let target = siblings[next_position];
        drop(order);
        Self::open_event_tab(app, target);
    }

    /// Opens the Image Viewer (docked by default, see `open_viewer_with_images`) for
    /// `event_id`'s photos, starting at `start_index`. The event tab's View Images
    /// button and the Left Navigation tree's event context menu both funnel through here. Reuses
    /// the same `get_event`/`event_images` queries `open_event_tab` uses, so no new database
    /// query is introduced — `event_images` already orders photos the same way the event tab's
    /// photo table does, keeping `start_index` meaningful between the two.
    ///
    /// Also batch-fetches every displayed photo's linked RAW/compressed counterpart in one
    /// extra query (`list_images_by_keys`), keyed by the *displayed* photo's own key so the
    /// viewer's Toggle RAW button can look one up in O(1) regardless of which side (RAW or
    /// compressed) happens to be in `images`.
    ///
    /// A plain `&self` method, unlike `open_event_tab`/`build_event_tab_entry` — it only reads
    /// the database/project and spawns a thread, it never touches `App`'s own controls, so it
    /// doesn't need `Rc<App>`.
    fn open_image_viewer(&self, event_id: i64, start_index: usize) {
        let (title, images) = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            let Some(event) = db.get_event(event_id).ok().flatten() else { return };
            (event.title, db.event_images(event_id).unwrap_or_default())
        };
        self.open_viewer_with_images(title, images, start_index, None);
    }

    /// The `collection_context_menu`'s View item's opener: the Image Viewer for
    /// `collection_id`'s photos, ordered by `date_taken`, starting on whichever photo
    /// `collections.current_img` names (`image_viewer::start_index_for_current_img`), or the
    /// first one if that's `None` or no longer in the collection.
    /// `show_collection_context_menu` already disables View while a collection has no photos,
    /// but `open_viewer_with_images`'s own empty check guards this too, in case membership
    /// changed between the right-click and the click.
    fn open_collection_viewer(&self, collection_id: i64) {
        let (title, images, start_index) = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            let Some(collection) = db.get_collection(collection_id).ok().flatten() else { return };
            let images = db.collection_images(collection_id).unwrap_or_default();
            let start_index = image_viewer::start_index_for_current_img(&images, collection.current_img.as_deref());
            (collection.name, images, start_index)
        };
        self.open_viewer_with_images(title, images, start_index, Some(collection_id));
    }

    /// Shared by `open_image_viewer` and `open_collection_viewer`: batch-fetches every
    /// displayed photo's linked RAW/compressed counterpart (`list_images_by_keys`) and every
    /// collection each currently belongs to (`collections_for_images`), loads the full list of
    /// collections (for the viewer's per-collection toggle buttons), and loads all of it into the
    /// single Image Viewer as one `ViewerSession`. The viewer docks into the main window by
    /// default; if it is currently floating (popped out) and open, it reloads in place instead.
    /// `viewing_collection` is `Some(collection_id)` for `open_collection_viewer`, `None` for
    /// `open_image_viewer` — see `image_viewer::ViewerSession`.
    fn open_viewer_with_images(
        &self,
        title: String,
        images: Vec<db::models::ImageRecord>,
        start_index: usize,
        viewing_collection: Option<i64>,
    ) {
        if images.is_empty() {
            return;
        }
        // Opened for anything but the album's photo pick: that pick is over.
        if !self.opening_album_pick.get() {
            if let Some(album) = self.current_album() {
                album.cancel_pick();
            }
            self.image_select.set_enabled(false);
        }
        let (linked_images, collections, membership, source_dir, db_path) = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else { return };
            let linked_keys: Vec<String> = images.iter().filter_map(|i| i.linked_key.clone()).collect();
            let counterparts = db.list_images_by_keys(&linked_keys).unwrap_or_default();
            let linked_images: HashMap<String, db::models::ImageRecord> = images
                .iter()
                .filter_map(|img| {
                    let counterpart = counterparts.iter().find(|c| Some(&c.key) == img.linked_key.as_ref())?;
                    Some((img.key.clone(), counterpart.clone()))
                })
                .collect();
            let keys: Vec<String> = images.iter().map(|i| i.key.clone()).collect();
            let membership = db.collections_for_images(&keys).unwrap_or_default();
            let collections = db.list_collections().unwrap_or_default();
            (
                linked_images,
                collections,
                membership,
                self.project.borrow().source_directory.clone(),
                self.current_db_path.borrow().clone(),
            )
        };
        let (Some(source_dir), Some(db_path)) = (source_dir, db_path) else { return };
        let start_index = start_index.min(images.len() - 1);
        let session = image_viewer::ViewerSession {
            title,
            images,
            linked_images,
            start_index,
            source_dir,
            collections,
            membership,
            db_path,
            viewing_collection,
        };
        let Some(viewer) = self.ensure_viewer() else { return };
        viewer.load(session);
        if !self.viewer_docked.get() && viewer.window.visible() {
            // A floating viewer that's already open reloads in place.
            self.raise_floating_viewer(&viewer);
        } else {
            self.dock_viewer();
        }
    }

    // ---- Image Viewer: docking (see `docking.rs`) ----

    /// Fired once when the message loop starts: remembers `App`'s own `Rc` weakly, for the
    /// Image Viewer's listener (`ensure_viewer`).
    fn on_init(app: &Rc<App>) {
        *app.self_weak.borrow_mut() = Rc::downgrade(app);
    }

    /// The Image Viewer, built on first use with a listener that routes its `ViewerEvent`s here.
    fn ensure_viewer(&self) -> Option<Rc<image_viewer::ImageViewerUi>> {
        if let Some(viewer) = self.viewer.borrow().as_ref() {
            return Some(viewer.clone());
        }
        let weak = self.self_weak.borrow().clone();
        weak.upgrade()?;
        let listener: image_viewer::ViewerListener = Rc::new(move |event| {
            if let Some(app) = weak.upgrade() {
                app.on_viewer_event(event);
            }
        });
        let viewer = image_viewer::create(&self.window, listener);
        *self.viewer.borrow_mut() = Some(viewer.clone());
        Some(viewer)
    }

    /// The viewer, if it exists — cloned out so no borrow is held while calling into it.
    fn current_viewer(&self) -> Option<Rc<image_viewer::ImageViewerUi>> {
        self.viewer.borrow().clone()
    }

    fn on_viewer_event(&self, event: image_viewer::ViewerEvent) {
        use image_viewer::ViewerEvent;
        match event {
            ViewerEvent::Closed => {
                // Closing the viewer abandons a photo pick for the album.
                if let Some(album) = self.current_album() {
                    album.cancel_pick();
                }
                self.set_viewer_pick(None);
                if self.viewer_docked.get() {
                    self.show_docked(docking::dock_after_closing(self.docked_shown.get(), DockedDoc::Viewer));
                }
            }
            ViewerEvent::ToggleDock => {
                if self.viewer_docked.get() {
                    self.pop_out_viewer();
                } else {
                    self.dock_viewer();
                }
            }
            ViewerEvent::Moving => {
                let dragged = self.current_viewer().and_then(|v| v.window.handle.hwnd());
                self.update_dock_preview(dragged);
            }
            ViewerEvent::MoveEnded => {
                if self.end_dock_drag() {
                    self.dock_viewer();
                }
            }
            ViewerEvent::UnhandledKey(key) => self.run_shortcut(key),
            ViewerEvent::StatusChanged => self.refresh_status_bar(),
            ViewerEvent::ImageEdited(key) => {
                if let Some(album) = self.current_album() {
                    album.image_edited(&key);
                }
            }
            ViewerEvent::Selected => self.finish_album_pick(),
        }
    }

    /// While a floating document (`dragged`) is dragged: shows the dock preview over the dock
    /// area if the cursor is over it, hides it otherwise.
    fn update_dock_preview(&self, dragged: Option<winapi::shared::windef::HWND>) {
        let target = self.drag_dock_target();
        let mut preview = self.dock_preview.borrow_mut();
        if preview.is_none() && target.is_some() {
            *preview = docking::DockPreview::new();
        }
        if let (Some(preview), Some(dragged)) = (preview.as_ref(), dragged) {
            preview.show(target, dragged);
        }
    }

    /// A floating document's drag ended: hides the preview, and says whether it was released
    /// over the dock area (and so should dock).
    fn end_dock_drag(&self) -> bool {
        if let Some(preview) = self.dock_preview.borrow().as_ref() {
            preview.show(None, std::ptr::null_mut());
        }
        self.drag_dock_target().is_some()
    }

    /// The dock area's screen rectangle if the cursor is over it right now (and Ctrl isn't held,
    /// which suppresses docking) — `None` otherwise.
    fn drag_dock_target(&self) -> Option<winapi::shared::windef::RECT> {
        let body = docking::window_rect(self.body_frame.handle.hwnd()?);
        let library = if self.view_library_pane.checked() {
            self.nav_frame.handle.hwnd().map(docking::window_rect)
        } else {
            None
        };
        let area = docking::dock_rect(body, library);
        let mut cursor = winapi::shared::windef::POINT { x: 0, y: 0 };
        unsafe {
            winapi::um::winuser::GetCursorPos(&mut cursor);
        }
        let ctrl = keyboard::key_down(winapi::um::winuser::VK_CONTROL);
        docking::is_dock_target((cursor.x, cursor.y), area, ctrl).then_some(area)
    }

    /// Docks the viewer into `dock_host_frame` (if it isn't already its child) and shows it
    /// there, replacing the Context Window and Properties pane.
    fn dock_viewer(&self) {
        let Some(viewer) = self.current_viewer() else { return };
        let (Some(viewer_hwnd), Some(host)) = (viewer.window.handle.hwnd(), self.dock_host_frame.handle.hwnd()) else {
            return;
        };
        self.hide_other_docked(DockedDoc::Viewer);
        if !self.viewer_docked.get() {
            if viewer.window.visible() {
                self.viewer_float_rect.set(Some(docking::window_rect(viewer_hwnd)));
            }
            // The host must be laid out (visible) before the viewer is sized to fill it.
            self.docked_shown.set(Some(DockedDoc::Viewer));
            self.rebuild_body_layout();
            let menu = docking::dock(viewer_hwnd, host);
            self.viewer_menu.set(menu as usize);
            self.viewer_docked.set(true);
            viewer.set_docked(true);
        }
        viewer.window.set_visible(true);
        self.show_docked(Some(DockedDoc::Viewer));
        viewer.focus();
        // Docking by drag happens inside the drag's `WM_EXITSIZEMOVE`; the main window is
        // re-activated afterwards and restores its own last focus, so focus again once that's done.
        self.viewer_focus_notice.sender().notice();
    }

    fn focus_docked_document(&self) {
        match self.docked_shown.get() {
            Some(DockedDoc::Viewer) => {
                if let Some(viewer) = self.current_viewer() {
                    viewer.focus();
                }
            }
            Some(DockedDoc::Album) => {
                if let Some(album) = self.current_album() {
                    album.focus();
                }
            }
            None => {}
        }
    }

    /// Before `showing` is shown docked: hides whichever other document is showing in the dock
    /// host — it stays docked (and alive), just not visible, until opened again.
    fn hide_other_docked(&self, showing: DockedDoc) {
        match docking::docked_doc_to_hide(self.docked_shown.get(), showing) {
            Some(DockedDoc::Viewer) => {
                if let Some(viewer) = self.current_viewer() {
                    viewer.window.set_visible(false);
                }
            }
            Some(DockedDoc::Album) => {
                if let Some(album) = self.current_album() {
                    album.window.set_visible(false);
                }
            }
            None => {}
        }
    }

    /// Docks the Album window into `dock_host_frame` (if it isn't already its child) and shows
    /// it there in place of the Context Window and Properties pane — and of a docked viewer,
    /// which is hidden meanwhile.
    fn dock_album(&self) {
        let Some(album) = self.current_album() else { return };
        let (Some(album_hwnd), Some(host)) = (album.window.handle.hwnd(), self.dock_host_frame.handle.hwnd()) else {
            return;
        };
        self.hide_other_docked(DockedDoc::Album);
        if !self.album_docked.get() {
            if album.window.visible() {
                self.album_float_rect.set(Some(docking::window_rect(album_hwnd)));
            }
            self.docked_shown.set(Some(DockedDoc::Album));
            self.rebuild_body_layout();
            let menu = docking::dock(album_hwnd, host);
            self.album_menu_bar.set(menu as usize);
            self.album_docked.set(true);
            album.set_docked(true);
        }
        album.window.set_visible(true);
        self.show_docked(Some(DockedDoc::Album));
        self.album_properties_pane.set_checked(album.properties_pane_shown());
        album.focus();
        self.viewer_focus_notice.sender().notice();
    }

    /// Pops the docked album out into its own window, where it last floated (or centered over
    /// the main window the first time).
    fn pop_out_album(&self) {
        let Some(album) = self.current_album() else { return };
        let (Some(album_hwnd), Some(owner)) = (album.window.handle.hwnd(), self.window.handle.hwnd()) else { return };
        if !self.album_docked.get() {
            return;
        }
        self.show_docked(docking::dock_after_closing(self.docked_shown.get(), DockedDoc::Album));
        let rect = self
            .album_float_rect
            .get()
            .unwrap_or_else(|| docking::centered_rect(docking::window_rect(owner), docking::DEFAULT_FLOAT_SIZE));
        docking::float(album_hwnd, owner, self.album_menu_bar.get() as winapi::shared::windef::HMENU, rect);
        self.album_docked.set(false);
        album.set_docked(false);
        dark_mode::apply_title_bar(&album.window, self.dark.get());
        album.focus();
    }

    /// Pops the docked viewer out into its own window, owned by the main window, where it last
    /// floated (or centered over the main window the first time).
    fn pop_out_viewer(&self) {
        let Some(viewer) = self.current_viewer() else { return };
        let (Some(viewer_hwnd), Some(owner)) = (viewer.window.handle.hwnd(), self.window.handle.hwnd()) else { return };
        if !self.viewer_docked.get() {
            return;
        }
        self.show_docked(docking::dock_after_closing(self.docked_shown.get(), DockedDoc::Viewer));
        let rect = self
            .viewer_float_rect
            .get()
            .unwrap_or_else(|| docking::centered_rect(docking::window_rect(owner), docking::DEFAULT_FLOAT_SIZE));
        docking::float(viewer_hwnd, owner, self.viewer_menu.get() as winapi::shared::windef::HMENU, rect);
        self.viewer_docked.set(false);
        viewer.set_docked(false);
        dark_mode::apply_title_bar(&viewer.window, self.dark.get());
        viewer.focus();
    }

    /// Brings the already-floating viewer to the front after a reload.
    fn raise_floating_viewer(&self, viewer: &image_viewer::ImageViewerUi) {
        if let Some(hwnd) = viewer.window.handle.hwnd() {
            unsafe {
                winapi::um::winuser::SetForegroundWindow(hwnd);
            }
        }
        viewer.focus();
    }

    /// Switches the main window between showing a docked document (host frame laid out, its
    /// menu merged in, "<title> - PhotoMatic" caption) and, for `None`, its normal content.
    fn show_docked(&self, doc: Option<DockedDoc>) {
        self.docked_shown.set(doc);
        self.rebuild_body_layout();
        // Take a menu out before putting the other in, so "before Help" stays right for both.
        for (menu, shown) in [(DockedDoc::Viewer, doc == Some(DockedDoc::Viewer)), (DockedDoc::Album, doc == Some(DockedDoc::Album))] {
            if !shown {
                self.set_merged_menu_shown(menu, false);
            }
        }
        if let Some(doc) = doc {
            self.set_merged_menu_shown(doc, true);
        }
        self.refresh_window_title();
        self.refresh_status_bar();
    }

    /// "<docked document's title> - PhotoMatic" while one is showing docked, else "PhotoMatic".
    fn refresh_window_title(&self) {
        let title = match self.docked_shown.get() {
            Some(DockedDoc::Viewer) => self.current_viewer().map(|v| v.window.text()),
            Some(DockedDoc::Album) => self.current_album().map(|a| a.window.text()),
            None => None,
        };
        self.window.set_text(&docking::docked_window_title(title.as_deref().unwrap_or(""), APP_TITLE));
    }

    /// Merges `doc`'s menu (Image or Album) into the menu bar before Help, or takes it out again
    /// (keeping the menu itself, and with it NWG's item ids, intact).
    fn set_merged_menu_shown(&self, doc: DockedDoc, shown: bool) {
        use winapi::um::winuser::{
            DrawMenuBar, GetMenu, GetMenuItemCount, GetSubMenu, InsertMenuW, RemoveMenu, MF_BYPOSITION, MF_POPUP,
            MF_STRING,
        };
        let (menu, label, flag) = match doc {
            DockedDoc::Viewer => (&self.image_menu, ui_labels::IMAGE_MENU, &self.image_menu_shown),
            DockedDoc::Album => (&self.album_menu, ui_labels::ALBUM_MENU, &self.album_menu_shown),
        };
        if flag.get() == shown {
            return;
        }
        let (Some(window), Some((_, submenu))) = (self.window.handle.hwnd(), menu.handle.hmenu()) else {
            return;
        };
        unsafe {
            let bar = GetMenu(window);
            let count = GetMenuItemCount(bar).max(0);
            if shown {
                let text: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
                InsertMenuW(
                    bar,
                    docking::document_menu_position(count as u32),
                    MF_BYPOSITION | MF_POPUP | MF_STRING,
                    submenu as usize,
                    text.as_ptr(),
                );
            } else if let Some(index) = (0..count).find(|&i| GetSubMenu(bar, i) == submenu) {
                RemoveMenu(bar, index as u32, MF_BYPOSITION);
            }
            DrawMenuBar(window);
        }
        flag.set(shown);
    }

    /// Keeps every docked document (shown or hidden) filling `dock_host_frame` whenever the
    /// layout resizes it, so one shown again later is already the right size.
    fn bind_dock_host_resize(&self) {
        use winapi::shared::minwindef::{HIWORD, LOWORD, TRUE};
        use winapi::um::winuser::{GetWindow, MoveWindow, GW_CHILD, GW_HWNDNEXT, WM_SIZE};
        const HOST_RESIZE_HANDLER_ID: usize = 0x5054_0003;
        let _ = nwg::bind_raw_event_handler(&self.dock_host_frame.handle, HOST_RESIZE_HANDLER_ID, |hwnd, msg, _w, l| {
            if msg == WM_SIZE {
                unsafe {
                    let mut child = GetWindow(hwnd, GW_CHILD);
                    while !child.is_null() {
                        MoveWindow(child, 0, 0, LOWORD(l as u32) as i32, HIWORD(l as u32) as i32, TRUE);
                        child = GetWindow(child, GW_HWNDNEXT);
                    }
                }
            }
            None
        });
    }

    // ---- Image menu (merged while the viewer is docked) ----

    fn image_menu_metadata(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.show_metadata();
        }
    }

    fn image_menu_clear_time_correction(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.clear_time_correction();
        }
    }

    fn image_menu_rotate(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.rotate_current_image();
        }
    }

    fn image_menu_delete(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.delete_current_image();
        }
    }

    fn image_menu_previous(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.prev();
        }
    }

    fn image_menu_next(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.next();
        }
    }

    fn image_menu_go_to(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.go_to_image();
        }
    }

    fn image_menu_properties_pane(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.toggle_properties_pane();
            self.image_properties_pane.set_checked(viewer.properties_pane_shown());
        }
    }

    fn image_menu_pop_out(&self) {
        self.pop_out_viewer();
    }

    fn image_menu_close(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.close();
        }
    }

    // ---- Album menu (merged while an album is docked) ----

    fn album_menu_previous(&self) {
        if let Some(album) = self.current_album() {
            album.previous_pages();
        }
    }

    fn album_menu_next(&self) {
        if let Some(album) = self.current_album() {
            album.next_pages();
        }
    }

    fn album_menu_add_area(&self) {
        if let Some(album) = self.current_album() {
            album.toggle_add_area();
        }
    }

    fn album_menu_add_text(&self) {
        if let Some(album) = self.current_album() {
            album.toggle_add_text();
        }
    }

    fn album_menu_design_mode(&self) {
        if let Some(album) = self.current_album() {
            album.toggle_mode();
        }
    }

    fn album_menu_pages(&self) {
        if let Some(album) = self.current_album() {
            album.open_pages();
        }
    }

    fn album_menu_insert_page(&self) {
        if let Some(album) = self.current_album() {
            album.insert_page();
        }
    }

    fn image_menu_select(&self) {
        if let Some(viewer) = self.current_viewer() {
            viewer.select();
        }
    }

    fn album_menu_properties_pane(&self) {
        if let Some(album) = self.current_album() {
            album.toggle_properties_pane();
            self.album_properties_pane.set_checked(album.properties_pane_shown());
        }
    }

    fn album_menu_lock_settings(&self) {
        if let Some(album) = self.current_album() {
            album.toggle_settings_lock();
            self.album_lock_settings.set_checked(album.settings_locked());
        }
    }

    fn album_menu_pop_out(&self) {
        self.pop_out_album();
    }

    fn album_menu_close(&self) {
        if let Some(album) = self.current_album() {
            album.close();
        }
    }

    /// The Event page's Title input or Notes box firing `OnTextInput`: writes both controls'
    /// current text straight to the database (title/notes have no separate Save control — see
    /// `db::events::update_event`'s doc comment), and keeps the tree node's label and the pane's
    /// title live so an edited title shows up immediately. Ignored while `fill_event_page` is
    /// loading the boxes (`filling_event_page`), which fires the same event.
    fn persist_event_page_text(&self) {
        if self.filling_event_page.get() {
            return;
        }
        let Some(event_id) = self.selected_event() else { return };
        let title = self.event_title_input.text();
        let notes = self.event_notes_input.text();

        if let Some(db) = self.db.borrow().as_ref() {
            let _ = db.update_event(event_id, &title, &notes);
        }
        if let Some(item) = self.event_tree_items.borrow().get(&event_id) {
            self.nav_tree.set_item_text(item, &title);
        }
        self.properties_title.set_text(&title);
    }

    /// Corrects `context_tabs_container`'s per-tab visibility ourselves: the underlying
    /// Win32 tab control's built-in show/hide bookkeeping (native-windows-gui 1.0.13) is
    /// off-by-one, so every call site that selects a tab (including here, in response to
    /// a genuine user click) re-derives visibility from our own contiguous `context_tabs`
    /// ordering instead of trusting it.
    fn sync_context_tab_visibility(&self, tabs: &[ContextTabEntry]) {
        let selected = self.context_tabs_container.selected_tab();
        for (i, entry) in tabs.iter().enumerate() {
            entry.tab.set_visible(i == selected);
        }
    }

    /// Fired via `TabsContainerChanged` — i.e. only for a genuine user click on the tab
    /// strip (programmatic `set_selected_tab` calls do NOT raise this event, which is why
    /// every code path that calls `set_selected_tab` also calls
    /// `sync_context_tab_visibility` directly). Also re-selects `nav_tree`'s matching node
    /// when the newly active tab is an event — `open_event_tab` already does this for its
    /// own tab-selecting code paths, but a tab-strip click bypasses it entirely.
    fn context_tab_selection_changed(&self) {
        let tabs = self.context_tabs.borrow();
        self.sync_context_tab_visibility(&tabs);
        if let Some(ContextTabEntry { kind: ContextTabKind::Event { event_id, .. }, .. }) =
            tabs.get(self.context_tabs_container.selected_tab())
        {
            let event_id = *event_id;
            drop(tabs);
            self.select_event_tree_node(event_id);
        }
    }

    /// Closes the Context Window tab currently active (Ctrl+W's target — there's no
    /// per-tab "x", so Ctrl+W always acts on whichever tab is selected).
    fn close_active_tab(&self) {
        self.close_tab_at(self.context_tabs_container.selected_tab());
    }

    /// Closes the tab at tab-strip position `index`, regardless of whether it's the
    /// active one (used by both `close_active_tab` and the right-click "Close Tab" menu
    /// item, which can target a background tab). Removes its native tab-strip header via
    /// `remove_tab_strip_item` (see that function's doc comment for why that can't just be
    /// left to `Drop`) and drops its `ContextTabEntry`, which destroys its content-pane/
    /// `ListView`/layout HWNDs. The surviving tabs' `Tab`/`ListView` controls are left
    /// untouched — no rebuild needed, since `TCM_DELETEITEM` makes Win32 itself shift their
    /// tab-strip positions down to stay contiguous, and none of our own logic reads the
    /// crate's internal (buggy, see `sync_context_tab_visibility`) per-tab bookkeeping that
    /// a deletion might leave stale. The selection is then explicitly re-derived (never
    /// trusting Win32's own post-deletion auto-selection): closing the active tab lands on
    /// its old slot; closing a background tab keeps the same tab selected, shifted left by
    /// one if it sat after the one just removed.
    fn close_tab_at(&self, index: usize) {
        let mut tabs = self.context_tabs.borrow_mut();
        if index >= tabs.len() {
            return;
        }
        let selected_before = self.context_tabs_container.selected_tab();

        remove_tab_strip_item(&self.context_tabs_container, index);
        tabs.remove(index);

        if tabs.is_empty() {
            return;
        }

        let next = match selected_before.cmp(&index) {
            std::cmp::Ordering::Less => selected_before,
            std::cmp::Ordering::Equal => index.min(tabs.len() - 1),
            std::cmp::Ordering::Greater => selected_before - 1,
        };
        self.context_tabs_container.set_selected_tab(next);
        self.sync_context_tab_visibility(&tabs);
    }

    /// Fired via `OnMousePress` on `context_tabs_container`. Only a right-button release
    /// over an actual tab header (not the content pane below it, which belongs to the
    /// active `Tab`/`ListView` child window and never reaches this handler) shows
    /// `context_tab_menu`; the tab-strip index under the cursor is found the same way
    /// `nav_tree_right_click` finds a tree item, via a manual hit-test.
    fn context_tabs_mouse_press(&self, evt: nwg::Event) {
        if evt != nwg::Event::OnMousePress(nwg::MousePressEvent::MousePressRightUp) {
            return;
        }
        let Some(index) = tab_strip_hit_test_at_cursor(&self.context_tabs_container) else { return };

        *self.context_tab_context_index.borrow_mut() = Some(index);
        let (x, y) = nwg::GlobalCursor::position();
        self.context_tab_menu.popup(x, y);
    }

    /// The `context_tab_menu`'s only item: closes the tab last right-clicked in
    /// `context_tabs_container` (recorded by `context_tabs_mouse_press`), which may not be
    /// the currently active one.
    fn close_context_menu_tab(&self) {
        let Some(index) = self.context_tab_context_index.borrow_mut().take() else { return };
        self.close_tab_at(index);
    }

    /// Refreshes the project's cached `database_schema_version`/`database_last_modified`
    /// fields from `db`'s current state and re-saves the project file. Only called once a
    /// `ProjectDb` exists, which only happens after the project has been saved at least
    /// once, so `current_project_path` is always set here.
    fn sync_database_metadata(&self, db: &db::ProjectDb) {
        {
            let mut project = self.project.borrow_mut();
            project.database_schema_version = db.schema_version().ok();
            project.database_last_modified = Some(chrono::Utc::now());
        }
        if let Some(path) = self.current_project_path.borrow().clone() {
            if let Err(err) = project::save(&path, &self.project.borrow()) {
                nwg::simple_message("PhotoMatic", &format!("Failed to save project: {err}"));
            }
        }
    }

    fn file_save(&self) {
        let path = self.current_project_path.borrow().clone();
        match path {
            Some(path) => self.save_project_to(&path),
            None => self.file_save_as(),
        }
    }

    fn file_save_as(&self) {
        let mut dialog = nwg::FileDialog::default();
        if !self.build_project_dialog(&mut dialog, "Save PhotoMatic Project As", nwg::FileDialogAction::Save) {
            return;
        }
        if !dialog.run(Some(&self.window)) {
            return;
        }

        let path = match dialog.get_selected_item() {
            Ok(item) => PathBuf::from(item),
            Err(_) => return,
        };

        self.save_project_to(&path);
    }

    fn save_project_to(&self, path: &Path) {
        self.sync_source_directory_from_input();
        self.ensure_database_provisioned(path);

        match project::save(path, &self.project.borrow()) {
            Ok(()) => {
                *self.current_project_path.borrow_mut() = Some(path.to_path_buf());
                self.remember_recent_path(path.to_path_buf());
            }
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to save project: {err}"));
            }
        }
    }

    /// Creates the project's sibling `.sqlite3` database on first save (same stem as
    /// `path`, `.sqlite3` extension), migrating it to the latest schema and caching its
    /// version/timestamp on the project. Subsequent saves reuse the existing
    /// `database_path`, since this is a no-op once it's `Some`.
    fn ensure_database_provisioned(&self, path: &Path) {
        if self.project.borrow().database_path.is_some() {
            return;
        }

        let db_path = path.with_extension("sqlite3");
        match db::ProjectDb::open(&db_path) {
            Ok(db) => {
                *self.current_db_path.borrow_mut() = Some(db_path.clone());
                let version = db.schema_version().ok();
                let relative = path
                    .parent()
                    .and_then(|parent| db_path.strip_prefix(parent).ok())
                    .map(Path::to_path_buf)
                    .unwrap_or_else(|| db_path.clone());

                let mut project = self.project.borrow_mut();
                project.database_path = Some(relative);
                project.database_schema_version = version;
                project.database_last_modified = Some(chrono::Utc::now());
                drop(project);

                *self.db.borrow_mut() = Some(db);
            }
            Err(err) => {
                nwg::simple_message("PhotoMatic", &format!("Failed to create project database: {err}"));
            }
        }
    }

    /// Builds a `.json`-filtered file dialog, defaulting to the recent project's
    /// directory when it still exists on disk. Returns `false` if the dialog
    /// couldn't be built at all (rare — e.g. a race where that directory just
    /// vanished), in which case the caller does nothing.
    fn build_project_dialog(&self, dialog: &mut nwg::FileDialog, title: &str, action: nwg::FileDialogAction) -> bool {
        let mut builder = nwg::FileDialog::builder().title(title).action(action).filters(PROJECT_FILTER);
        if let Some(dir) = self.recent_dir() {
            builder = builder.default_folder(dir.to_string_lossy().to_string());
        }
        builder.build(dialog).is_ok()
    }

    /// Opens a folder picker for the Source Directory field, defaulting to whatever's
    /// currently typed there (falling back to the recent project's directory).
    fn browse_source_directory(&self) {
        let mut dialog = nwg::FileDialog::default();
        let mut builder = nwg::FileDialog::builder()
            .title("Select Source Directory")
            .action(nwg::FileDialogAction::OpenDirectory);

        let current = self.source_dir_input.text();
        if !current.is_empty() {
            builder = builder.default_folder(current);
        } else if let Some(dir) = self.recent_dir() {
            builder = builder.default_folder(dir.to_string_lossy().to_string());
        }

        if builder.build(&mut dialog).is_err() {
            return;
        }
        if !dialog.run(Some(&self.window)) {
            return;
        }

        let Ok(item) = dialog.get_selected_item() else {
            return;
        };
        self.source_dir_input.set_text(&item.to_string_lossy());
        self.sync_source_directory_from_input();
    }

    /// Writes the Source Directory text box's current value into `self.project`, treating an
    /// empty box as "unset" rather than as a literal empty path.
    fn sync_source_directory_from_input(&self) {
        let text = self.source_dir_input.text();
        self.project.borrow_mut().source_directory =
            if text.is_empty() { None } else { Some(PathBuf::from(text)) };
    }

    /// Writes the File Types checkboxes' current state into `self.project`, then
    /// refreshes the Left Navigation tree so a disabled type's nodes disappear (and a
    /// re-enabled type's nodes reappear) immediately, without requiring a rescan.
    fn sync_file_extensions_from_checkboxes(&self) {
        self.project.borrow_mut().file_extensions = FileExtensions {
            jpg: self.file_type_jpg.check_state() == nwg::CheckBoxState::Checked,
            cr2: self.file_type_cr2.check_state() == nwg::CheckBoxState::Checked,
            gif: self.file_type_gif.check_state() == nwg::CheckBoxState::Checked,
        };
        self.refresh_nav_tree();
    }

    /// Sets the File Types checkboxes to reflect `extensions` — used when starting a new
    /// project or loading one, the reverse direction of `sync_file_extensions_from_checkboxes`.
    fn set_file_type_checkboxes(&self, extensions: &FileExtensions) {
        let state = |checked: bool| if checked { nwg::CheckBoxState::Checked } else { nwg::CheckBoxState::Unchecked };
        self.file_type_jpg.set_check_state(state(extensions.jpg));
        self.file_type_cr2.set_check_state(state(extensions.cr2));
        self.file_type_gif.set_check_state(state(extensions.gif));
    }

    /// The "Link RAW+JPG" checkbox's click: writes the new value into `self.project`, then
    /// applies it immediately against the database rather than waiting for the next Scan
    /// Directory run — turning it on relinks right away and removes every now-linked RAW from
    /// whatever collection(s) it was in (so an already-scanned project gets both without
    /// needing a rescan), turning it off clears every link right away and restores every
    /// image, RAW included, to the default collection. If the database hasn't been opened yet
    /// (`self.db` is still `None`, e.g. before the project's first save), this silently no-ops
    /// on the DB side — the project file still records the choice correctly, and the next Scan
    /// Directory run's `finish_scan` self-corrects regardless (see `db::mod::finish_scan`'s
    /// doc comment).
    fn toggle_link_raw_images(&self) {
        let enabled = self.link_raw_images_checkbox.check_state() == nwg::CheckBoxState::Checked;
        self.project.borrow_mut().link_raw_images = enabled;

        let mut db = self.db.borrow_mut();
        let Some(db) = db.as_mut() else { return };
        let result = (|| {
            if enabled {
                db.relink_raw_images()?;
                db.remove_linked_raw_images_from_collections()
            } else {
                db.clear_raw_links()?;
                db.restore_all_images_to_default_collection()
            }
        })();
        if let Err(err) = result {
            nwg::simple_message("PhotoMatic", &format!("Failed to update RAW/JPG links: {err}"));
        }
    }

    /// Sets the "Link RAW+JPG" checkbox to reflect `enabled` — used when starting a new
    /// project or loading one, the reverse direction of `toggle_link_raw_images`. Deliberately
    /// does not touch the database: a loaded project's DB already carries whatever
    /// `linked_key` state it was saved with, and a new project has no DB yet.
    fn set_link_raw_images_checkbox(&self, enabled: bool) {
        let state = if enabled { nwg::CheckBoxState::Checked } else { nwg::CheckBoxState::Unchecked };
        self.link_raw_images_checkbox.set_check_state(state);
    }

    /// Writes the Event Gaps inputs' current values into `self.project`, read at the point
    /// Generate Events runs (the same pull-based pattern `sync_source_directory_from_input`
    /// uses at `start_scan`, rather than syncing on every keystroke). A box that doesn't
    /// parse as a whole number simply leaves the previously-synced value in place.
    fn sync_event_thresholds_from_inputs(&self) {
        let mut thresholds = self.project.borrow().event_thresholds.clone();
        if let Ok(value) = self.burst_gap_input.text().trim().parse() {
            thresholds.burst_gap_seconds = value;
        }
        if let Ok(value) = self.session_gap_input.text().trim().parse() {
            thresholds.session_gap_minutes = value;
        }
        if let Ok(value) = self.multi_hour_gap_input.text().trim().parse() {
            thresholds.multi_hour_gap_hours = value;
        }
        if let Ok(value) = self.session_distance_input.text().trim().parse() {
            thresholds.session_max_distance_km = value;
        }
        if let Ok(value) = self.multi_hour_distance_input.text().trim().parse() {
            thresholds.multi_hour_max_distance_km = value;
        }
        self.project.borrow_mut().event_thresholds = thresholds;
    }

    /// Sets the Event Gaps/Event Distance inputs to reflect `thresholds` — used when starting a
    /// new project or loading one, the reverse direction of `sync_event_thresholds_from_inputs`.
    fn set_event_threshold_inputs(&self, thresholds: &EventThresholds) {
        self.burst_gap_input.set_text(&thresholds.burst_gap_seconds.to_string());
        self.session_gap_input.set_text(&thresholds.session_gap_minutes.to_string());
        self.multi_hour_gap_input.set_text(&thresholds.multi_hour_gap_hours.to_string());
        self.session_distance_input.set_text(&thresholds.session_max_distance_km.to_string());
        self.multi_hour_distance_input.set_text(&thresholds.multi_hour_max_distance_km.to_string());
    }

    /// Directory of the most recently loaded/saved project, if that directory
    /// still exists — used to default the Load and Save As dialogs.
    fn recent_dir(&self) -> Option<PathBuf> {
        let config = self.config.borrow();
        let dir = config.recent_projects.first()?.parent()?;
        dir.exists().then(|| dir.to_path_buf())
    }

    /// Puts `path` at the top of File > Recent Projects and saves the config.
    fn remember_recent_path(&self, path: PathBuf) {
        settings::push_recent(&mut self.config.borrow_mut().recent_projects, path);
        self.save_config();
        self.refresh_recent_menu();
    }

    fn save_config(&self) {
        if let Err(err) = settings::save(&self.config.borrow()) {
            nwg::simple_message("PhotoMatic", &format!("Failed to save settings: {err}"));
        }
    }

    fn recent_menu_items(&self) -> [&nwg::MenuItem; settings::MAX_RECENT_PROJECTS] {
        [&self.file_recent_1, &self.file_recent_2, &self.file_recent_3, &self.file_recent_4, &self.file_recent_5]
    }

    /// Shows one File > Recent Projects item per remembered project, newest first, and takes
    /// the unused slots out of the submenu (disabling the submenu when there are none).
    /// `nwg::MenuItem` can't be hidden, so a slot is removed and re-inserted by its command ID —
    /// NWG routes a menu click by that ID (`WM_MENUCOMMAND` -> `GetMenuItemID`), so a
    /// re-inserted item still reaches its `open_recent_N` handler.
    fn refresh_recent_menu(&self) {
        use winapi::um::winuser::{GetMenuState, InsertMenuW, RemoveMenu, MF_BYCOMMAND, MF_BYPOSITION, MF_STRING};

        let recent = self.config.borrow().recent_projects.clone();
        let mut position = 0u32;
        for (index, item) in self.recent_menu_items().into_iter().enumerate() {
            let Some((submenu, id)) = item.handle.hmenu_item() else { continue };
            let present = unsafe { GetMenuState(submenu, id, MF_BYCOMMAND) } != u32::MAX;
            match recent.get(index) {
                Some(path) => {
                    let label = ui_labels::recent_project_label(index, path);
                    if present {
                        set_menu_item_text(item, &label);
                    } else {
                        let text: Vec<u16> = label.encode_utf16().chain(std::iter::once(0)).collect();
                        unsafe { InsertMenuW(submenu, position, MF_BYPOSITION | MF_STRING, id as usize, text.as_ptr()) };
                    }
                    position += 1;
                }
                None if present => unsafe {
                    RemoveMenu(submenu, id, MF_BYCOMMAND);
                },
                None => {}
            }
        }
        self.file_recent_menu.set_enabled(!recent.is_empty());
    }

    fn open_recent_1(&self) {
        self.open_recent(0);
    }

    fn open_recent_2(&self) {
        self.open_recent(1);
    }

    fn open_recent_3(&self) {
        self.open_recent(2);
    }

    fn open_recent_4(&self) {
        self.open_recent(3);
    }

    fn open_recent_5(&self) {
        self.open_recent(4);
    }

    /// Opens File > Recent Projects slot `index`. A project file that no longer exists is
    /// reported and dropped from the list instead.
    fn open_recent(&self, index: usize) {
        let Some(path) = self.config.borrow().recent_projects.get(index).cloned() else { return };
        if !path.exists() {
            settings::remove_recent(&mut self.config.borrow_mut().recent_projects, &path);
            self.save_config();
            self.refresh_recent_menu();
            nwg::simple_message(
                "PhotoMatic",
                &format!("Project not found:\n{}\n\nIt has been removed from the Recent Projects list.", path.display()),
            );
            return;
        }
        self.load_project_from(&path);
    }

    fn show_about(&self) {
        crate::about_modal::show();
    }

    /// Opens the Settings dialog. Disallows a second one while one is already open, since
    /// `settings_thread` only has room for a single in-flight dialog.
    fn open_settings(&self) {
        if self.settings_thread.borrow().is_some() {
            return;
        }

        let current = {
            let config = self.config.borrow();
            settings_modal::SettingsChoice { fullscreen: config.fullscreen, open_last_project: config.open_last_project }
        };
        let handle = settings_modal::open(current, self.settings_notice.sender());
        *self.settings_thread.borrow_mut() = Some(handle);
    }

    /// Edit > Paper Sizes...: opens the dialog for the user's own paper sizes (one at a time).
    fn open_paper_sizes(&self) {
        if self.paper_sizes_thread.borrow().is_some() {
            return;
        }
        *self.paper_sizes_thread.borrow_mut() = Some(crate::paper_sizes_modal::open(self.paper_sizes_notice.sender()));
    }

    /// The Paper Sizes dialog closed: an open Album window lists the new set of paper sizes.
    fn paper_sizes_dialog_closed(&self) {
        let Some(handle) = self.paper_sizes_thread.borrow_mut().take() else { return };
        if handle.join().unwrap_or(false) {
            if let Some(album) = self.current_album() {
                album.paper_sizes_changed();
            }
        }
    }

    /// Fired via `OnNotice` once the Settings dialog thread finishes (Accept, Cancel, or the
    /// dialog's own close button all route here through `settings_modal`'s thread join).
    fn settings_dialog_closed(&self) {
        let handle = match self.settings_thread.borrow_mut().take() {
            Some(handle) => handle,
            None => return,
        };

        let Ok(Some(choice)) = handle.join() else {
            return;
        };

        {
            let mut config = self.config.borrow_mut();
            config.fullscreen = choice.fullscreen;
            config.open_last_project = choice.open_last_project;
        }
        self.save_config();
        window_mode::apply(&self.window, choice.fullscreen);
    }

    /// Starts a recursive directory scan on a background thread, so the GUI stays responsive.
    /// Disallows a second concurrent scan while one is already running.
    fn start_scan(&self) {
        if self.scan_thread.borrow().is_some() {
            return;
        }

        self.sync_source_directory_from_input();
        let project = self.project.borrow();
        let Some(root) = project.source_directory.clone() else {
            nwg::simple_message("PhotoMatic", "Please choose a Source Directory before scanning.");
            return;
        };
        let extensions = project.file_extensions.clone();
        let link_raw_images = project.link_raw_images;
        drop(project);

        // Moved into the closure alongside `root`/`extensions`, same ownership-transfer
        // idiom used above — `rusqlite::Connection` isn't `Sync`, so only one thread
        // touches it at a time, and folding the DB writes into the scan thread (one
        // `apply_scan_unit` call per unit as the walk discovers it, so records land
        // while the scan is still running) avoids a second thread hop. `db` is `None`
        // until the project has been saved once; the checks above are then a no-op,
        // so scanning before first save still works.
        let db = self.db.borrow_mut().take();

        self.set_scan_running(true);

        let sender = self.scan_notice.sender();
        let handle = thread::spawn(move || {
            let mut db = db;
            let result = scan::scan_directory(&root, &extensions, |unit| {
                if let Some(db) = db.as_mut() {
                    let _ = db.apply_scan_unit(unit);
                }
            });
            if let Some(db) = db.as_mut() {
                let _ = db.finish_scan(link_raw_images);
            }
            sender.notice();
            (result, db)
        });
        *self.scan_thread.borrow_mut() = Some(handle);
        self.refresh_status_bar();
    }

    /// Fired via `OnNotice` once the scan thread finishes. Joining is effectively
    /// non-blocking here since `notice()` is only sent after the thread's work is done.
    fn scan_finished(&self) {
        let Some(handle) = self.scan_thread.borrow_mut().take() else {
            return;
        };
        let Ok((_result, db)) = handle.join() else {
            return;
        };

        self.set_scan_running(false);

        if let Some(db) = db {
            self.sync_database_metadata(&db);
            *self.db.borrow_mut() = Some(db);
            self.refresh_nav_tree();
        }
        self.refresh_metadata_button_enabled();
        self.refresh_events_button_enabled();
        self.refresh_status_bar();
    }

    /// Project > Add Camera Directory...: scans exactly one top-level subdirectory of the Source
    /// Directory instead of walking the whole tree — the scoped counterpart to Scan Directory,
    /// for picking up a newly added camera's photos without re-walking every already-scanned
    /// directory. `finish_scan` still runs afterward (same as a full scan): it's pure SQL, not
    /// per-file disk/EXIF I/O, so re-deriving RAW/compressed links and default-collection
    /// membership for the whole project stays cheap. Reuses `scan_thread`/`scan_notice`/
    /// `scan_finished`, the same infrastructure `start_scan` uses, which also rejects a second
    /// concurrent scan of either kind for free.
    fn open_add_camera_directory(&self) {
        if self.scan_thread.borrow().is_some() {
            return;
        }

        self.sync_source_directory_from_input();
        let project = self.project.borrow();
        let Some(root) = project.source_directory.clone() else {
            nwg::simple_message("PhotoMatic", "Please choose a Source Directory before adding a camera.");
            return;
        };
        let extensions = project.file_extensions.clone();
        let link_raw_images = project.link_raw_images;
        drop(project);

        let mut dialog = nwg::FileDialog::default();
        let builder = nwg::FileDialog::builder()
            .title("Select the new camera's directory")
            .action(nwg::FileDialogAction::OpenDirectory)
            .default_folder(root.to_string_lossy().to_string());
        if builder.build(&mut dialog).is_err() {
            return;
        }
        if !dialog.run(Some(&self.window)) {
            return;
        }
        let Ok(selected) = dialog.get_selected_item() else { return };
        let selected = PathBuf::from(selected);

        if selected.parent() != Some(root.as_path()) {
            nwg::simple_message(
                "PhotoMatic",
                "Please choose a folder directly inside the Source Directory — nested camera folders aren't supported.",
            );
            return;
        }
        let Some(dir_name) = selected.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            return;
        };

        // Moved into the closure alongside `root`/`dir_name`/`extensions`, the same
        // ownership-transfer idiom `start_scan` uses — see its comment for why the DB writes
        // happen on this thread rather than being handed back to the UI thread first.
        let db = self.db.borrow_mut().take();

        self.set_scan_running(true);

        let sender = self.scan_notice.sender();
        let handle = thread::spawn(move || {
            let mut db = db;
            let start = std::time::Instant::now();
            let unit = scan::scan_single_directory(&root, &dir_name, &extensions);
            if let Some(db) = db.as_mut() {
                let _ = db.apply_scan_unit(&unit);
                let _ = db.finish_scan(link_raw_images);
            }
            let files = match &unit {
                scan::ScanUnit::ToplevelDir { files, .. } => files.clone(),
                scan::ScanUnit::RootFiles(files) => files.clone(),
            };
            let result = scan::ScanResult { files, dirs: vec![PathBuf::from(&dir_name)], elapsed: start.elapsed() };
            sender.notice();
            (result, db)
        });
        *self.scan_thread.borrow_mut() = Some(handle);
        self.refresh_status_bar();
    }

    /// Reflects a running (or finished) Scan Directory / Add Camera Directory run in the UI:
    /// both scan commands (toolbar and Project menu) are disabled and the toolbar's marquee
    /// progress bar shown while it runs — `start_scan` also rejects a second concurrent scan.
    fn set_scan_running(&self, running: bool) {
        self.scan_button.set_enabled(!running);
        self.project_scan.set_enabled(!running);
        self.project_add_camera_directory.set_enabled(!running);
        self.scan_progress.set_visible(running);
    }

    /// Enables `metadata_button` only once a scan has populated the database —
    /// `project_settings.last_scan` (stamped by `finish_scan` after every completed
    /// scan) is used as the "has scan run" signal. Disabled (including while `db`
    /// is `None`, e.g. before the project's first save) otherwise, since there's
    /// nothing to iterate before a scan has run.
    fn refresh_metadata_button_enabled(&self) {
        let enabled = self
            .db
            .borrow()
            .as_ref()
            .and_then(|db| db.project_settings().ok())
            .map(|settings| settings.last_scan.is_some())
            .unwrap_or(false)
            && self.metadata_thread.borrow().is_none();
        self.metadata_button.set_enabled(enabled);
        self.project_metadata.set_enabled(enabled);
        // Thumbnails need the project's photos, and one run at a time.
        let has_db = self.db.borrow().is_some() && self.current_db_path.borrow().is_some();
        self.edit_generate_thumbnails.set_enabled(has_db && self.thumbs_thread.borrow().is_none());
    }

    /// Switches `metadata_button`'s label between "Generate MetaData" and "Update
    /// MetaData" based on whether the default collection has ever been created —
    /// derived from the database rather than a separate persisted flag, since
    /// `db::default_collection_exists` already answers exactly this question.
    fn refresh_metadata_button_label(&self) {
        let default_collection_exists =
            self.db.borrow().as_ref().and_then(|db| db.default_collection_exists().ok()).unwrap_or(false);
        self.metadata_button.set_text(ui_labels::metadata_toolbar_label(default_collection_exists));
        set_menu_item_text(&self.project_metadata, ui_labels::metadata_menu_label(default_collection_exists));
    }

    /// Enables `events_button` under the same "has a scan run" condition as
    /// `refresh_metadata_button_enabled`, rather than requiring Generate MetaData to have
    /// completed first — clicking before any `date_taken` values exist just produces zero
    /// events (see `start_generate_events`), which is harmless.
    fn refresh_events_button_enabled(&self) {
        let enabled = self
            .db
            .borrow()
            .as_ref()
            .and_then(|db| db.project_settings().ok())
            .map(|settings| settings.last_scan.is_some())
            .unwrap_or(false);
        self.events_button.set_enabled(enabled);
        self.project_events.set_enabled(enabled);
        self.events_page_generate_button.set_enabled(enabled);
    }

    /// Clusters every image in the project by `date_taken` at all three tiers (Tight Burst,
    /// Session, Multi-hour) and writes the result into the `events`/`event_images` tables,
    /// replacing whatever was there from a previous run. Runs synchronously on the UI thread
    /// (unlike Generate MetaData): it only reads already-cached `date_taken` values and
    /// writes locally to SQLite, no per-file disk/EXIF reads, so it doesn't need a
    /// background thread.
    fn start_generate_events(&self) {
        self.sync_event_thresholds_from_inputs();
        self.regenerate_events_now();
    }

    /// The actual regenerate-events work `start_generate_events` does, factored out so
    /// `time_correction_dialog_closed` and `clear_all_time_correction` can also call it — a
    /// time correction changes `corrected_date_taken`, which is exactly what event clustering
    /// is keyed on, so applying one needs events re-clustered too. Unlike the old
    /// wipe-and-rebuild behavior, this only ever touches events whose membership actually
    /// changed (see `db::events::plan`'s doc comment) — an event nothing here affects keeps
    /// its id, title, and notes untouched, with no confirmation needed. Asks for confirmation
    /// first (and returns without changing anything) only when the plan would actually discard
    /// a title/notes edit on one of the events it's about to merge away or delete. Refreshes
    /// `nav_tree`'s Events node on completion either way (matching `start_generate_events`'s
    /// original behavior of refreshing even after a failed regeneration).
    fn regenerate_events_now(&self) {
        {
            let mut db = self.db.borrow_mut();
            let Some(db) = db.as_mut() else { return };

            let images = db.list_images_for_event_generation().unwrap_or_default();
            let thresholds = self.project.borrow().event_thresholds.clone();
            let db_thresholds = db::EventThresholds {
                burst: chrono::Duration::seconds(thresholds.burst_gap_seconds as i64),
                session: chrono::Duration::minutes(thresholds.session_gap_minutes as i64),
                multi_hour: chrono::Duration::hours(thresholds.multi_hour_gap_hours as i64),
                session_max_distance_km: thresholds.session_max_distance_km,
                multi_hour_max_distance_km: thresholds.multi_hour_max_distance_km,
            };

            let plan = match db.plan_event_regeneration(&images, &db_thresholds) {
                Ok(plan) => plan,
                Err(err) => {
                    nwg::simple_message("PhotoMatic", &format!("Failed to generate events: {err}"));
                    return;
                }
            };

            if plan.is_destructive() {
                let choice = nwg::modal_message(
                    &self.window,
                    &nwg::MessageParams {
                        title: "PhotoMatic",
                        content: &format!(
                            "Regenerating events will erase the title/notes on {} event(s) that no longer cluster the \
                             same way ({}). Continue?",
                            plan.discarded_edited_titles.len(),
                            plan.discarded_edited_titles.join(", "),
                        ),
                        buttons: nwg::MessageButtons::YesNo,
                        icons: nwg::MessageIcons::Warning,
                    },
                );
                if choice != nwg::MessageChoice::Yes {
                    return;
                }
            }

            if let Err(err) = db.apply_event_regeneration(plan) {
                nwg::simple_message("PhotoMatic", &format!("Failed to generate events: {err}"));
            }
        }

        // Regenerating wrote new `events`/`event_images` rows directly to the database, so
        // `nav_tree`'s Events node (and `event_order`/`event_tree_items`) needs rebuilding
        // to reflect them — nothing else does this automatically after Generate Events.
        self.refresh_nav_tree();
    }

    /// Opens Set Time Correction's circle view (`time_links_modal`) with the event-eligible,
    /// undeleted photos and the project's stored camera links and master. Disallows a second
    /// concurrent dialog, same guard as `open_add_collection`.
    fn open_time_correction(&self) {
        if self.time_correction_thread.borrow().is_some() {
            return;
        }
        let Some(source_dir) = self.project.borrow().source_directory.clone() else {
            nwg::simple_message("PhotoMatic", "Please choose and scan a Source Directory first.");
            return;
        };
        let (images, links, master) = {
            let db = self.db.borrow();
            let Some(db) = db.as_ref() else {
                nwg::simple_message("PhotoMatic", "Please scan and generate metadata before setting a time correction.");
                return;
            };
            // Deleted photos aren't shown, but OK still corrects them with their camera.
            (db.list_images_for_time_correction().unwrap_or_default(), db.camera_links().unwrap_or_default(), db.time_master().unwrap_or_default())
        };

        let thumbs_path = self.current_db_path.borrow().as_deref().map(thumbnails::cache_path);
        let input = time_links_modal::CircleInput { images, source_dir, thumbs_path, links, master };
        let handle = time_links_modal::open(input, self.time_correction_notice.sender());
        *self.time_correction_thread.borrow_mut() = Some(handle);
    }

    /// Fired via `OnNotice` once the Set Time Correction dialog thread finishes. `None`
    /// (Cancel, or the dialog's own close button) does nothing. `Some((links, master))` stores the
    /// camera links and master, recalculates every photo's corrected time from them
    /// (`ProjectDb::apply_camera_links`), then re-runs Generate Events (`regenerate_events_now`)
    /// — events were clustered on the previous corrected times, which just changed.
    fn time_correction_dialog_closed(&self) {
        let Some(handle) = self.time_correction_thread.borrow_mut().take() else { return };
        let Ok(Some((links, master))) = handle.join() else { return };

        {
            let mut db = self.db.borrow_mut();
            let Some(db) = db.as_mut() else { return };
            let saved = db.replace_camera_links(&links).and_then(|()| db.set_time_master(master.as_ref())).and_then(|()| db.apply_camera_links());
            if let Err(err) = saved {
                nwg::simple_message("PhotoMatic", &format!("Failed to apply the time correction: {err}"));
                return;
            }
        }

        self.regenerate_events_now();
    }

    /// Extracts EXIF metadata for every image that doesn't have it yet, on a small
    /// pool of reader threads, while keeping all database access on this one
    /// orchestrating thread. Disallows a second concurrent run, and won't run
    /// alongside a scan — both need exclusive ownership of `self.db`, the same
    /// reason `rusqlite::Connection` (`Send` but not `Sync`) is moved into a single
    /// thread rather than shared, as `start_scan` already does.
    fn start_generate_metadata(&self) {
        if self.metadata_thread.borrow().is_some() || self.scan_thread.borrow().is_some() {
            return;
        }

        let Some(db) = self.db.borrow_mut().take() else {
            return;
        };
        let Some(source_dir) = self.project.borrow().source_directory.clone() else {
            *self.db.borrow_mut() = Some(db);
            return;
        };
        let project_name = self.current_project_path.borrow().as_ref().and_then(|p| project::project_name_from_path(p));
        let link_raw_images = self.project.borrow().link_raw_images;

        self.metadata_button.set_enabled(false);
        self.project_metadata.set_enabled(false);
        self.metadata_progress.set_visible(true);

        let sender = self.metadata_notice.sender();
        let handle = thread::spawn(move || {
            let mut db = db;
            if let Some(name) = &project_name {
                let _ = db.sync_default_collection(name, db::DEFAULT_COLLECTION_DESCRIPTION);
                // `sync_default_collection` unconditionally adds every image, RAW included —
                // undo that for a linked RAW when linking is on, so this doesn't silently
                // re-admit one `toggle_link_raw_images`/`finish_scan` already excluded.
                if link_raw_images {
                    let _ = db.remove_linked_raw_images_from_collections();
                }
            }

            let Ok(pending) = db.list_images_pending_metadata() else {
                sender.notice();
                return Some(db);
            };

            // Shared work queue: reader threads pop the next record (brief lock, no
            // I/O held under it), read its file, and send the result back; this one
            // thread is the only one that ever touches `db`.
            let queue = Arc::new(Mutex::new(VecDeque::from(pending)));
            let (tx, rx) = mpsc::channel::<(String, exif::ImageMetadata)>();

            let reader_count = thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
            let readers: Vec<_> = (0..reader_count)
                .map(|_| {
                    let queue = Arc::clone(&queue);
                    let reader_tx = tx.clone();
                    let source_dir = source_dir.clone();
                    thread::spawn(move || loop {
                        let record = queue.lock().unwrap().pop_front();
                        let Some(record) = record else { break };
                        let path = explorer::resolve_path(&source_dir, &record.path);
                        let metadata = exif::read_metadata(&path);
                        if reader_tx.send((record.key, metadata)).is_err() {
                            break;
                        }
                    })
                })
                .collect();
            drop(tx);

            for (key, metadata) in rx {
                let _ = db.update_image_metadata(&key, &metadata);
            }

            for reader in readers {
                let _ = reader.join();
            }

            sender.notice();
            Some(db)
        });
        *self.metadata_thread.borrow_mut() = Some(handle);
        self.refresh_status_bar();
    }

    /// Fired via `OnNotice` once the Generate MetaData thread finishes.
    /// Edit > Generate Thumbnails: makes and stores a thumbnail (`thumbnails`) of every photo
    /// without an up-to-date one, beside the project database, on a pool of decoding threads
    /// with one writer. It reads the photo list once and then needs nothing more from the project
    /// database, so the app stays usable while it runs; progress shows in the status bar.
    fn generate_all_thumbnails(&self) {
        self.start_generate_thumbnails(None);
    }

    /// The Library tree's directory menu "Update Thumbnails": brings the right-clicked camera
    /// directory's thumbnails up to date (only new or changed photos are made again).
    fn update_directory_thumbnails(&self) {
        let Some(dir) = self.nav_tree_context_dir.borrow_mut().take() else { return };
        if self.thumbs_thread.borrow().is_some() {
            nwg::modal_info_message(&self.window, "PhotoMatic", "Thumbnails are already being generated. Please wait until that finishes.");
            return;
        }
        self.start_generate_thumbnails(Some(dir));
    }

    /// Starts making thumbnails for camera directory `scope`, or for every photo when `None`.
    fn start_generate_thumbnails(&self, scope: Option<String>) {
        if self.thumbs_thread.borrow().is_some() {
            return;
        }
        let (Some(db_path), Some(source_dir)) = (self.current_db_path.borrow().clone(), self.project.borrow().source_directory.clone()) else { return };
        let images = match self.db.borrow().as_ref().map(|db| db.list_images()) {
            Some(Ok(images)) => match &scope {
                Some(dir) => images.into_iter().filter(|i| i.toplevel_dir.as_deref() == Some(dir.as_str())).collect(),
                None => images,
            },
            Some(Err(err)) => {
                nwg::modal_error_message(&self.window, "PhotoMatic", &format!("Failed to read the photos: {err}"));
                return;
            }
            None => return,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::clone(&self.thumbs_progress);
        progress.0.store(0, Ordering::Relaxed);
        progress.1.store(images.len(), Ordering::Relaxed);
        *self.thumbs_summary.borrow_mut() = None;
        *self.thumbs_scope.borrow_mut() = scope;
        self.thumbs_progress_bar.set_range(0..images.len().max(1) as u32);
        self.thumbs_progress_bar.set_pos(0);
        self.thumbs_progress_bar.set_visible(true);
        let sender = self.thumbs_notice.sender();
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || {
            let outcome = generate_thumbnails(&thumbnails::cache_path(&db_path), &source_dir, images, &thread_stop, &progress, &sender);
            sender.notice();
            outcome
        });
        *self.thumbs_thread.borrow_mut() = Some(handle);
        *self.thumbs_stop.borrow_mut() = Some(stop);
        self.refresh_metadata_button_enabled();
        self.refresh_status_bar();
    }

    /// A Generate Thumbnails batch was stored, or the run ended: updates the status bar, and at
    /// the end reports what it did.
    fn thumbnails_progress(&self) {
        let finished = self.thumbs_thread.borrow().as_ref().is_some_and(|h| h.is_finished());
        if finished {
            let handle = self.thumbs_thread.borrow_mut().take();
            self.thumbs_stop.borrow_mut().take();
            let outcome = handle.and_then(|h| h.join().ok()).unwrap_or_default();
            *self.thumbs_summary.borrow_mut() = Some(thumbnails::summary_text(&outcome));
            self.thumbs_progress_bar.set_visible(false);
            self.refresh_metadata_button_enabled();
            // A shown directory's "Thumbnails:" line may have changed.
            if let SelectedNode::Directory { dir_name, image_type } = self.selected_node.borrow().clone() {
                self.fill_directory_page(&dir_name, image_type.as_deref());
            }
        } else {
            self.thumbs_progress_bar.set_pos(self.thumbs_progress.0.load(Ordering::Relaxed) as u32);
        }
        self.refresh_status_bar();
    }

    /// Stops a Generate Thumbnails run (a project is closing) and waits for it; what it stored
    /// so far is kept.
    fn stop_generate_thumbnails(&self) {
        if let Some(stop) = self.thumbs_stop.borrow_mut().take() {
            stop.store(true, Ordering::Relaxed);
        }
        if let Some(handle) = self.thumbs_thread.borrow_mut().take() {
            let _ = handle.join();
        }
        *self.thumbs_summary.borrow_mut() = None;
        self.thumbs_progress_bar.set_visible(false);
    }

    fn generate_metadata_finished(&self) {
        let Some(handle) = self.metadata_thread.borrow_mut().take() else {
            return;
        };
        let Ok(db) = handle.join() else {
            return;
        };

        self.metadata_progress.set_visible(false);
        *self.db.borrow_mut() = db;
        // Newly read photos start on their camera's own clock: give them their camera's
        // correction, so Set Time Correction's links keep holding.
        if let Some(db) = self.db.borrow_mut().as_mut() {
            if db.camera_links().is_ok_and(|links| !links.is_empty()) {
                if let Err(err) = db.apply_camera_links() {
                    nwg::simple_message("PhotoMatic", &format!("Failed to reapply the time correction: {err}"));
                }
            }
        }
        // Generate MetaData creates/fills the default collection, so the tree's Collections
        // node (and its photo counts) may have changed.
        self.refresh_nav_tree();
        self.refresh_metadata_button_enabled();
        self.refresh_metadata_button_label();
        self.refresh_events_button_enabled();
    }
}

/// Generate Thumbnails' work, on its own thread: reader threads (each with its own COM and WIC
/// decoder) check each photo's file against its stored thumbnail and make the ones needed; this
/// thread alone writes them, `thumbnails::WRITE_BATCH` at a time, counting `progress.0` up and
/// noticing the window after each batch. Stops early when `stop` is set.
fn generate_thumbnails(
    cache: &Path,
    source_dir: &Path,
    images: Vec<db::models::ImageRecord>,
    stop: &Arc<AtomicBool>,
    progress: &Arc<(AtomicUsize, AtomicUsize)>,
    notice: &nwg::NoticeSender,
) -> thumbnails::GenerateOutcome {
    enum Made {
        UpToDate,
        Missing,
        New(thumbnails::NewThumb),
    }
    let mut outcome = thumbnails::GenerateOutcome::default();
    let directories = thumbnails::directory_counts(images.iter().map(|i| i.toplevel_dir.as_deref()));
    let Ok(store) = thumbnails::ThumbnailDb::open(cache) else {
        outcome.missing = images.len();
        return outcome;
    };
    let stored = Arc::new(store.stamps().unwrap_or_default());
    let queue = Arc::new(Mutex::new(VecDeque::from(images)));
    let (tx, rx) = mpsc::channel::<Made>();
    let reader_count = thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let readers: Vec<_> = (0..reader_count)
        .map(|_| {
            let (queue, tx, stored, stop, source_dir) = (Arc::clone(&queue), tx.clone(), Arc::clone(&stored), Arc::clone(stop), source_dir.to_path_buf());
            thread::spawn(move || {
                unsafe {
                    winapi::um::combaseapi::CoInitializeEx(std::ptr::null_mut(), winapi::um::objbase::COINIT_APARTMENTTHREADED);
                }
                let decoder = nwg::ImageDecoder::new().ok();
                while !stop.load(Ordering::Relaxed) {
                    let Some(record) = queue.lock().unwrap().pop_front() else { break };
                    let path = explorer::resolve_path(&source_dir, &record.path);
                    let made = match thumbnails::file_stamp(&path) {
                        None => Made::Missing,
                        Some(stamp) if !thumbnails::needs_thumbnail(stored.get(&record.key).copied(), stamp) => Made::UpToDate,
                        Some(stamp) => {
                            let thumb = decoder
                                .as_ref()
                                .and_then(|d| thumbnails::make_thumbnail(d, &path))
                                .unwrap_or(thumbnails::StoredThumb { stamp, size: (0, 0), jpeg: None });
                            Made::New(thumbnails::NewThumb { key: record.key, thumb })
                        }
                    };
                    if tx.send(made).is_err() {
                        break;
                    }
                }
                drop(decoder);
                unsafe {
                    winapi::um::combaseapi::CoUninitialize();
                }
            })
        })
        .collect();
    drop(tx);

    let mut batch = Vec::with_capacity(thumbnails::WRITE_BATCH);
    // The window hears of progress a few times a second, however fast photos go by.
    let mut last_notice = std::time::Instant::now();
    for made in rx {
        match made {
            Made::UpToDate => outcome.up_to_date += 1,
            Made::Missing => outcome.missing += 1,
            Made::New(thumb) => {
                if thumb.thumb.jpeg.is_some() {
                    outcome.made += 1;
                } else {
                    outcome.unreadable += 1;
                }
                batch.push(thumb);
            }
        }
        progress.0.fetch_add(1, Ordering::Relaxed);
        if batch.len() >= thumbnails::WRITE_BATCH {
            let _ = store.put_many(&batch);
            batch.clear();
        }
        if last_notice.elapsed() >= std::time::Duration::from_millis(200) {
            last_notice = std::time::Instant::now();
            notice.notice();
        }
    }
    let _ = store.put_many(&batch);
    for reader in readers {
        let _ = reader.join();
    }
    outcome.cancelled = stop.load(Ordering::Relaxed);
    if !outcome.cancelled {
        let _ = store.record_directories(&directories);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_collection_prompt_names_the_albums_that_go_with_it() {
        assert_eq!(delete_collection_prompt(0), "Delete this collection? This cannot be undone.");
        assert!(delete_collection_prompt(1).contains("the album made from it"));
        assert!(delete_collection_prompt(3).contains("the 3 albums made from it"));
    }

    #[test]
    fn library_pane_takes_a_fifth_of_the_width_and_properties_a_fixed_column() {
        assert_eq!(NAV_WIDTH_PERCENT, 0.2);
        assert!(PROPERTIES_WIDTH > 0.0);
    }
}

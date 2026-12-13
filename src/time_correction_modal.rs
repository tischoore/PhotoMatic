use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;

use crate::color_correction;
use crate::db::models::ImageRecord;
use crate::explorer;
use crate::image_viewer;
use crate::thumbnails;
use crate::time_correction::{self, CameraLink};

/// The thumbnails' size: drawn from the stored thumbnails (`thumbnails`, 200 px), so they stay
/// sharp at this size.
const THUMBNAIL_SIZE: f32 = 128.0;
const THUMB_BORDER: f32 = 3.0;
const THUMB_CELL: f32 = THUMBNAIL_SIZE + 2.0 * THUMB_BORDER;
const THUMB_GAP: f32 = 4.0;
/// The fewest and most thumbnail cells a card's strip has — as many as fit the screen's width
/// (`dialog_layout`). The strip is virtual: these few cells show whichever photos its scrollbar
/// (counting photos, not pixels) has scrolled to (`show_strip`).
const MIN_STRIP_CELLS: usize = 4;
const MAX_STRIP_CELLS: usize = 10;
/// How many decoded thumbnails a card keeps before dropping those no longer on screen.
const DECODED_CACHE: usize = 64;
const CARD_STRIP_HEIGHT: f32 = THUMB_CELL;
const SCROLLBAR_THICKNESS: f32 = 17.0;
const CARD_PADDING: f32 = 8.0;
const CARD_HEADER_HEIGHT: f32 = 22.0;
const CARD_STATUS_HEIGHT: f32 = 18.0;
const CARD_INNER_GAP: f32 = 4.0;
/// A strip of `cells` thumbnails' width.
fn strip_width(cells: usize) -> f32 {
    cells as f32 * THUMB_CELL + (cells as f32 - 1.0) * THUMB_GAP
}

fn card_width(cells: usize) -> f32 {
    strip_width(cells) + 2.0 * CARD_PADDING
}
const CARD_HEIGHT: f32 = 2.0 * CARD_PADDING
    + CARD_HEADER_HEIGHT
    + CARD_INNER_GAP
    + CARD_STRIP_HEIGHT
    + CARD_INNER_GAP
    + SCROLLBAR_THICKNESS
    + CARD_INNER_GAP
    + CARD_STATUS_HEIGHT;
const CARD_GAP: f32 = 12.0;
const WINDOW_PADDING: f32 = 12.0;
const FOOTER_HEIGHT: f32 = 30.0;
/// Room the window's title bar and borders take beyond its client area.
const WINDOW_FRAME: (f32, f32) = (16.0, 40.0);

/// How the two cameras' cards are laid out: one above the other, card rows shown before the grid
/// scrolls, and thumbnail cells per strip. Chosen to fit the screen (`dialog_layout`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GridLayout {
    cards_per_row: usize,
    visible_rows: usize,
    cells: usize,
}

impl GridLayout {
    fn content_width(&self) -> f32 {
        self.cards_per_row as f32 * card_width(self.cells) + (self.cards_per_row as f32 - 1.0) * CARD_GAP
    }

    /// The window's client width: the grid, its scrollbar and the padding.
    fn dialog_width(&self) -> f32 {
        2.0 * WINDOW_PADDING + self.content_width() + SCROLLBAR_THICKNESS
    }

    fn viewport_max_height(&self) -> f32 {
        self.visible_rows as f32 * CARD_HEIGHT + (self.visible_rows as f32 - 1.0) * CARD_GAP
    }

    /// The window's client height with every visible row shown.
    fn dialog_height(&self) -> f32 {
        3.0 * WINDOW_PADDING + self.viewport_max_height() + FOOTER_HEIGHT
    }
}

/// The pair view's layout on a `work_area` (width, height) screen: the two cameras' cards one
/// above the other (both visible where they fit, else one at a time), each strip with as many
/// cells as fit the width, between `MIN_STRIP_CELLS` and `MAX_STRIP_CELLS`.
fn dialog_layout(work_area: (i32, i32)) -> GridLayout {
    let fits_width = |layout: &GridLayout| layout.dialog_width() + WINDOW_FRAME.0 <= work_area.0 as f32;
    let fits = |layout: &GridLayout| fits_width(layout) && layout.dialog_height() + WINDOW_FRAME.1 <= work_area.1 as f32;
    let cells = (MIN_STRIP_CELLS..=MAX_STRIP_CELLS)
        .rev()
        .find(|&cells| fits_width(&GridLayout { cards_per_row: 1, visible_rows: 1, cells }))
        .unwrap_or(MIN_STRIP_CELLS);
    let visible_rows = if fits(&GridLayout { cards_per_row: 1, visible_rows: 2, cells }) { 2 } else { 1 };
    GridLayout { cards_per_row: 1, visible_rows, cells }
}

/// The screen's work area (without the taskbar): left, top, width, height.
fn work_area() -> (i32, i32, i32, i32) {
    use winapi::shared::windef::RECT;
    use winapi::um::winuser::{SystemParametersInfoW, SPI_GETWORKAREA};
    let mut rect = RECT { left: 0, top: 0, right: 1280, bottom: 720 };
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut rect as *mut _ as _, 0);
    }
    (rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top)
}
const FOOTER_BUTTON_WIDTH: f32 = 90.0;
/// How far one scrollbar arrow click moves the page-level grid: one card row plus its gap.
const GRID_LINE_STEP: i32 = (CARD_HEIGHT + CARD_GAP) as i32;

/// Handler id for the raw `WM_VSCROLL` subclass bound to `window.handle` (the page-level grid
/// scrollbar's parent). Must be `> 0xFFFF` (ids at or below that are reserved by NWG itself, see
/// `nwg::bind_raw_event_handler`'s doc comment) — matches `panel_background.rs`'s own starting
/// point for the same reason.
const VSCROLL_HANDLER_ID: usize = 0x1_0000;
/// Handler id for the raw `WM_HSCROLL` subclass bound to `grid_content.handle` (every card's
/// thumbnail-strip scrollbar shares this one parent, so one handler dispatches all of them —
/// see `init`'s doc comment).
const HSCROLL_HANDLER_ID: usize = 0x1_0001;

/// Opens Set Time Correction's pair view on its own thread — the two cameras whose photos
/// `images` holds, one strip above the other — and returns a handle whose `join()` yields the
/// `CameraLink` the user's two chosen photos make if they hit Accept, or `None` on Cancel/close.
/// `existing` is the pair's current link, if any: its photos start selected.
/// Same thread-per-dialog pattern as `settings_modal.rs`/`collection_modal.rs` (NWG only allows
/// one message loop per thread), plus `export_modal.rs`'s `CoInitializeEx`/`CoUninitialize`
/// bracket: this dialog decodes thumbnails via `nwg::ImageDecoder`, which needs COM initialized
/// on the thread that uses it.
///
/// `images` is the two cameras' photos from `ProjectDb::list_images_for_time_correction` (already
/// RAW/compressed-linking aware, deleted photos left out) — grouped into lanes by `init`, fired via
/// `OnInit` once `dispatch`'s message loop starts, by which point `images`/`source_dir` below are
/// already populated (see `init`'s doc comment). `init` immediately shows a small "Generating
/// Thumbnails" spinner dialog and kicks off `generate_thumbnails` on a second, inner background
/// thread rather than decoding synchronously, so the window doesn't freeze while it works.
pub fn open(
    images: Vec<ImageRecord>,
    source_dir: PathBuf,
    thumbs_path: Option<PathBuf>,
    existing: Option<CameraLink>,
    sender: nwg::NoticeSender,
) -> thread::JoinHandle<Option<CameraLink>> {
    thread::spawn(move || {
        unsafe {
            winapi::um::combaseapi::CoInitializeEx(std::ptr::null_mut(), winapi::um::objbase::COINIT_APARTMENTTHREADED);
        }

        let dialog =
            TimeCorrectionDialog::build_ui(Default::default()).expect("Failed to build the Set Time Correction dialog");
        let dark = crate::dark_mode::apps_use_dark_theme();
        crate::dark_mode::apply_title_bar(&dialog.window, dark);
        crate::dark_mode::apply_title_bar(&dialog.progress_window, dark);
        *dialog.images.borrow_mut() = images;
        *dialog.source_dir.borrow_mut() = source_dir;
        *dialog.thumbs_path.borrow_mut() = thumbs_path;
        *dialog.existing.borrow_mut() = existing;

        dispatch();

        unsafe {
            winapi::um::combaseapi::CoUninitialize();
        }

        sender.notice();
        dialog.result.take()
    })
}

/// A custom `GetMessageW` loop instead of plain `nwg::dispatch_thread_events()` — that call
/// routes every message through `IsDialogMessageW`, Win32's dialog-navigation helper, which
/// consumes Enter/Escape key-downs as default-button/cancel dialog navigation before
/// `OnKeyPress` would ever see them. `image_viewer.rs`'s message loop hits the identical problem
/// for Left/Right arrows and fixes it the same way: divert the keys this dialog needs straight
/// to dispatch (`bypasses_dialog_navigation`), leave every other message (Tab, mnemonics, etc.)
/// routed through `IsDialogMessageW` exactly as before, so normal dialog-style focus navigation
/// between Accept/Cancel is unaffected.
pub(crate) fn dispatch() {
    unsafe {
        let mut msg: winapi::um::winuser::MSG = std::mem::zeroed();
        while winapi::um::winuser::GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) != 0 {
            let consumed_by_dialog_navigation = !bypasses_dialog_navigation(msg.message, msg.wParam)
                && winapi::um::winuser::IsDialogMessageW(
                    winapi::um::winuser::GetAncestor(msg.hwnd, winapi::um::winuser::GA_ROOT),
                    &mut msg,
                ) != 0;
            if !consumed_by_dialog_navigation {
                winapi::um::winuser::TranslateMessage(&msg);
                winapi::um::winuser::DispatchMessageW(&msg);
            }
        }
    }
}

/// A `generate_thumbnails` background thread's result, sent back over a channel plus
/// `thumbnails_notice`: every lane's every photo's thumbnail JPEG (`None` when it can't be read),
/// decoded only when it scrolls into view (`show_strip`). `cancelled` is set when `cancel_flag`
/// was observed before every photo was done, in which case `jpegs` is incomplete and discarded.
struct ThumbnailBatchResult {
    cancelled: bool,
    jpegs: Vec<Vec<Option<Vec<u8>>>>,
}

/// Decodes every lane's every photo into a small thumbnail on a background thread, so
/// `TimeCorrectionDialog::init` can show a spinner immediately instead of blocking the window's
/// first appearance on however long the *entire* project's photo count takes to decode. Checks
/// `cancel_flag` between photos and stops as soon as it's set — decoding a thumbnail has no
/// partial-write concern (unlike `export_progress_modal::run_export`'s "finish the current file"
/// rule), so cancellation is immediate. Uses its own `nwg::ImageDecoder` (and its own COM
/// apartment via `CoInitializeEx`) rather than sharing one with another thread, the same
/// reasoning `image_viewer::schedule_prefetch` documents.
fn generate_thumbnails(
    groups: Vec<time_correction::LaneImages>,
    source_dir: PathBuf,
    thumbs_path: Option<PathBuf>,
    cancel_flag: Arc<AtomicBool>,
    tx: mpsc::Sender<ThumbnailBatchResult>,
    notice: nwg::NoticeSender,
) {
    unsafe {
        winapi::um::combaseapi::CoInitializeEx(std::ptr::null_mut(), winapi::um::objbase::COINIT_APARTMENTTHREADED);
    }

    // The stored thumbnails, when the project has them; new ones made here are stored too.
    let store = thumbs_path.and_then(|path| thumbnails::ThumbnailDb::open(&path).ok());
    let mut made: Vec<thumbnails::NewThumb> = Vec::new();
    let mut jpegs: Vec<Vec<Option<Vec<u8>>>> = Vec::with_capacity(groups.len());
    let mut cancelled = false;
    'lanes: for group in &groups {
        let mut lane_jpegs = Vec::with_capacity(group.photos.len());
        let Ok(decoder) = nwg::ImageDecoder::new() else {
            jpegs.push(group.photos.iter().map(|_| None).collect());
            continue;
        };
        for photo in &group.photos {
            if cancel_flag.load(Ordering::Relaxed) {
                cancelled = true;
                break 'lanes;
            }

            let path = explorer::resolve_path(&source_dir, &photo.path);
            let jpeg = match &store {
                Some(store) => stored_or_made(store, &decoder, &photo.key, &path, &mut made),
                None => thumbnails::make_thumbnail(&decoder, &path).and_then(|thumb| thumb.jpeg),
            };
            lane_jpegs.push(jpeg);
            if made.len() >= thumbnails::WRITE_BATCH {
                if let Some(store) = &store {
                    let _ = store.put_many(&made);
                }
                made.clear();
            }
        }
        jpegs.push(lane_jpegs);
    }

    if let Some(store) = &store {
        let _ = store.put_many(&made);
    }
    unsafe {
        winapi::um::combaseapi::CoUninitialize();
    }

    let _ = tx.send(ThumbnailBatchResult { cancelled, jpegs });
    notice.notice();
}

/// The JPEG of photo `key`'s thumbnail: the stored one while its file is unchanged, else one made
/// from the file now (added to `made`, for storing). `None` when the photo can't be read.
fn stored_or_made(
    store: &thumbnails::ThumbnailDb,
    decoder: &nwg::ImageDecoder,
    key: &str,
    path: &std::path::Path,
    made: &mut Vec<thumbnails::NewThumb>,
) -> Option<Vec<u8>> {
    let stamp = thumbnails::file_stamp(path)?;
    if let Ok(Some(stored)) = store.get(key) {
        if !thumbnails::needs_thumbnail(Some(stored.stamp), stamp) {
            return stored.jpeg;
        }
    }
    let thumb = thumbnails::make_thumbnail(decoder, path)?;
    let jpeg = thumb.jpeg.clone();
    made.push(thumbnails::NewThumb { key: key.to_string(), thumb });
    jpeg
}

/// One photo's clickable cell inside a lane's thumbnail strip: `outline` is a `WS_BORDER` frame
/// slightly larger than `image`, toggled via `set_visible` to mark the lane's currently selected
/// photo — deliberately *not* a painted/colored highlight (see `select_thumbnail`'s doc comment
/// for why). Both must be kept alive: dropping either destroys its HWND out from under the
/// still-visible card.
struct ThumbnailCell {
    outline: nwg::Frame,
    image: nwg::ImageFrame,
}

/// One directory's card in the dialog's grid: its ordered photo list, which one is currently
/// selected (`current_index`), and the controls displaying it — a bold/larger directory-name
/// header, a virtual strip of a few clickable `ThumbnailCell`s showing the
/// photos `strip_scrollbar` (counting photos) has scrolled to, and a status label. Built at runtime by `build_card` (the number of lanes
/// — one per top-level directory with at least one event-eligible photo — is only known once the
/// project's images are grouped), so these can't be static `#[nwg_control]` fields on
/// `TimeCorrectionDialog`; see `App::build_event_tab_entry` in `app.rs` for the same
/// runtime-controls-in-a-placeholder-frame technique this mirrors.
struct Lane {
    toplevel_dir: Option<String>,
    photos: Vec<ImageRecord>,
    /// Which photo is selected — the photo of the moment both cameras captured.
    current_index: Cell<Option<usize>>,
    /// Shows the camera's name: "(reference)" on the first card, the live offset to it on the
    /// second (see `refresh_lane_headers`) — refreshed on every thumbnail click in either card.
    dir_label: nwg::Label,
    status_label: nwg::Label,
    /// The strip's cells, left to right (as many as `dialog_layout` fits); cell `c` shows photo
    /// `first_shown + c` (`strip_photo`). A strip of every photo side by side would be far wider
    /// than the ±32,767 px Win32 child windows reliably paint, so the strip is virtual.
    thumbnails: Vec<ThumbnailCell>,
    /// Never read after `build_card` populates it, but must be kept alive (see `dir_label`).
    #[allow(dead_code)]
    strip_viewport: nwg::Frame,
    /// The photo index shown in the first cell — also `strip_scrollbar`'s position, which counts
    /// photos. Tracked here so the raw `WM_HSCROLL` handler in `init` never reads it back.
    first_shown: Cell<usize>,
    /// Each photo's thumbnail JPEG (`None` when it can't be read), from `generate_thumbnails`.
    jpegs: Vec<Option<Vec<u8>>>,
    /// Thumbnails decoded so far, by photo index (`None` when decoding failed); trimmed to the
    /// shown ones once it passes `DECODED_CACHE`. A shown cell's bitmap must stay alive here.
    decoded: RefCell<HashMap<usize, Option<nwg::Bitmap>>>,
    strip_scrollbar: nwg::ScrollBar,
}

#[derive(Default, NwgUi)]
pub struct TimeCorrectionDialog {
    images: RefCell<Vec<ImageRecord>>,
    source_dir: RefCell<PathBuf>,
    /// The project's stored thumbnails (`thumbnails::cache_path`), when it has a database.
    thumbs_path: RefCell<Option<PathBuf>>,
    lanes: RefCell<Vec<Lane>>,
    /// Decodes thumbnails as they scroll into view (`show_strip`), on this dialog's thread
    /// (COM is initialised by `open`).
    decoder: RefCell<Option<nwg::ImageDecoder>>,
    result: RefCell<Option<CameraLink>>,
    /// The pair's link before this alignment, whose photos start selected.
    existing: RefCell<Option<CameraLink>>,
    /// Set before `generate_thumbnails` is spawned, read by `on_progress_window_close` to decide
    /// whether closing `progress_window` must be treated as Cancel (still generating) or allowed
    /// through normally (already finished — `thumbnails_ready` closes it programmatically itself).
    thumbnails_pending: Cell<bool>,
    /// Shared with the `generate_thumbnails` background thread; set by `cancel_thumbnail_generation`
    /// or `on_progress_window_close`, checked by the worker between photos.
    cancel_flag: Arc<AtomicBool>,
    /// `time_correction::group_lanes`'s result, stashed by `init` and consumed by
    /// `thumbnails_ready` once decoding finishes — kept separate from the raw `images`/`source_dir`
    /// above since grouping (unlike decoding) is cheap enough to do once, up front, on the UI thread.
    pending_groups: RefCell<Vec<time_correction::LaneImages>>,
    /// Receiving half of the one-shot channel `generate_thumbnails` reports back over. `None`
    /// until `init` creates it.
    thumbnails_rx: RefCell<Option<mpsc::Receiver<ThumbnailBatchResult>>>,
    /// The bold/larger font applied to every card's `dir_label`. Kept alive on the dialog (rather
    /// than as a local in `init`) so it outlives every label using it for as long as the dialog
    /// is open — `nwg::Font` has no `Drop` impl in this NWG version (its `HFONT` is intentionally
    /// never deleted, the same accepted one-object-per-open cost `panel_background.rs` documents
    /// for its brushes), so this is a hygiene choice rather than a strict safety requirement.
    header_font: RefCell<Option<nwg::Font>>,
    /// Current vertical scroll offset, in pixels, of `grid_content` within `grid_viewport`.
    grid_offset: Cell<i32>,
    /// `grid_content`'s full height in pixels, computed once in `init` from the lane count.
    grid_content_height: Cell<i32>,
    /// `grid_viewport`'s actual height in pixels — `min(grid_content_height, the layout's viewport_max_height)`.
    grid_viewport_height: Cell<i32>,
    /// Holds the `full_bind_event_handler` subclass `init` binds for thumbnail clicks and
    /// Enter/Escape — never read again, but must be kept alive for the same reason
    /// `image_viewer.rs`'s `key_press_handler` and `app.rs`'s `context_tab_event_handlers` are:
    /// nothing unbinds it before the window closes.
    #[allow(dead_code)]
    event_handler: RefCell<Option<nwg::EventHandler>>,
    /// Holds the raw `WM_VSCROLL` subclass bound to `window.handle` for the page-level grid
    /// scrollbar. Kept alive for the same reason as `event_handler`.
    #[allow(dead_code)]
    vscroll_handler: RefCell<Option<nwg::RawEventHandler>>,
    /// Holds the raw `WM_HSCROLL` subclass bound to `grid_content.handle`, shared by every
    /// card's thumbnail-strip scrollbar. Kept alive for the same reason as `event_handler`.
    #[allow(dead_code)]
    hscroll_handler: RefCell<Option<nwg::RawEventHandler>>,

    #[nwg_control(size: (800, 400), position: (420, 150), title: "Align Two Cameras", flags: "WINDOW")]
    #[nwg_events(
        OnInit: [TimeCorrectionDialog::init(RC_SELF)],
        OnWindowClose: [TimeCorrectionDialog::exit],
    )]
    window: nwg::Window,

    /// A small standalone spinner dialog shown immediately (before `window`, which stays hidden
    /// until thumbnails are ready) so the user gets feedback right away instead of a click that
    /// appears to do nothing while `generate_thumbnails` works through the whole project's photos.
    #[nwg_control(size: (300, 120), position: (420, 150), title: "Generating Thumbnails", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [TimeCorrectionDialog::on_progress_window_close(SELF, EVT_DATA)])]
    progress_window: nwg::Window,

    #[nwg_control(parent: progress_window, text: "Generating thumbnails\u{2026}", position: (20, 15), size: (260, 20))]
    progress_label: nwg::Label,

    #[nwg_control(parent: progress_window, position: (20, 40), size: (260, 24), flags: "VISIBLE|MARQUEE", marquee: true, marquee_update: 30)]
    progress_bar: nwg::ProgressBar,

    #[nwg_control(parent: progress_window, text: "&Cancel", position: (105, 75), size: (90, 30))]
    #[nwg_events(OnButtonClick: [TimeCorrectionDialog::cancel_thumbnail_generation])]
    progress_cancel_btn: nwg::Button,

    /// Fires once `generate_thumbnails` sends its result. Declared after `window`/`progress_window`
    /// since native-windows-derive's auto-parent detection for a `Notice` with no explicit parent
    /// only looks *backward* through already-declared controls — see `image_viewer.rs`'s
    /// `prefetch_notice` for the same requirement spelled out in full.
    #[nwg_control]
    #[nwg_events(OnNotice: [TimeCorrectionDialog::thumbnails_ready(RC_SELF)])]
    thumbnails_notice: nwg::Notice,

    /// The fixed-size, clipping viewport for the card grid. Only as tall as `the layout's viewport_max_height`
    /// allows; `grid_content` (its child) can be taller, in which case `grid_scrollbar` (a sibling,
    /// not a child — it must never scroll along with the content it controls) lets the user pan it.
    #[nwg_control(parent: window, flags: "VISIBLE", size: (100, 100), position: (0, 0))]
    grid_viewport: nwg::Frame,

    /// Holds every card, stacked into rows of `GridLayout::cards_per_row`. Resized to its true (possibly
    /// overflowing) height in `init`, then repositioned vertically by the `WM_VSCROLL` handler.
    #[nwg_control(parent: grid_viewport, flags: "VISIBLE", size: (100, 100), position: (0, 0))]
    grid_content: nwg::Frame,

    /// The page-level vertical scrollbar. Only made visible in `init` when the grid's full content
    /// height exceeds `the layout's viewport_max_height` — default `ScrollBar` flags are already
    /// `VISIBLE | VERTICAL`, which is exactly what's wanted once shown, so no explicit `flags` override.
    #[nwg_control(parent: window, size: (100, 100), position: (0, 0))]
    grid_scrollbar: nwg::ScrollBar,

    #[nwg_control(parent: window, text: "&Accept")]
    #[nwg_events(OnButtonClick: [TimeCorrectionDialog::accept])]
    accept_btn: nwg::Button,

    #[nwg_control(parent: window, text: "&Cancel")]
    #[nwg_events(OnButtonClick: [TimeCorrectionDialog::cancel])]
    cancel_btn: nwg::Button,
}

impl TimeCorrectionDialog {
    /// Fired once via `OnInit`, after `open` has already populated `images`/`source_dir`
    /// (posted, so it only runs once the message loop starts pumping — see `dispatch`'s doc
    /// comment).
    ///
    /// `progress_window` is already visible by this point (its own `flags` include `VISIBLE`, so
    /// it appeared as soon as `dispatch`'s message loop started pumping paint messages — before
    /// this handler even runs). Groups `images` into lanes (`time_correction::group_lanes`,
    /// cheap — no decoding), stashes them for `thumbnails_ready`, then spawns
    /// `generate_thumbnails` on a background thread to do the actual (potentially slow) decode
    /// work. `window` itself — the real card grid — stays hidden until that finishes.
    fn init(dialog: &Rc<TimeCorrectionDialog>) {
        let images = dialog.images.borrow().clone();
        let source_dir = dialog.source_dir.borrow().clone();
        let thumbs_path = dialog.thumbs_path.borrow().clone();
        let groups = time_correction::group_lanes(images);
        let groups_for_worker = groups.clone();
        *dialog.pending_groups.borrow_mut() = groups;

        let mut header_font = nwg::Font::default();
        nwg::Font::builder().size(18).weight(700).build(&mut header_font).expect("Failed to build the card header font");
        *dialog.header_font.borrow_mut() = Some(header_font);

        let (tx, rx) = mpsc::channel();
        *dialog.thumbnails_rx.borrow_mut() = Some(rx);
        dialog.thumbnails_pending.set(true);
        let cancel_flag = dialog.cancel_flag.clone();
        let notice = dialog.thumbnails_notice.sender();
        thread::spawn(move || generate_thumbnails(groups_for_worker, source_dir, thumbs_path, cancel_flag, tx, notice));
    }

    /// Fired via `OnNotice` once `generate_thumbnails` sends its result. On cancel, discards
    /// everything and closes both windows (yielding `None` from `open`, the same as any other
    /// Cancel). Otherwise builds every lane as a fixed-size card (`build_card`) positioned into a
    /// `GridLayout::cards_per_row`-wide grid inside `grid_content` — every position is computed directly in
    /// Rust (not via a flex/wrap layout engine) since the scrollable content height must be known
    /// *before* `grid_viewport`/the window are sized, the same reason the original single-column
    /// version of this dialog computed `lanes_frame_height` by hand instead of querying a layout
    /// engine. Sizes `grid_viewport`/`grid_scrollbar` (showing the scrollbar only if the grid
    /// doesn't fit `the layout's viewport_max_height`), the window, then binds one `full_bind_event_handler`
    /// (thumbnail clicks + Enter/Escape, mirroring the by-handle lookup idiom `ImageViewer::setup`
    /// uses for its runtime-built collection toggle buttons) plus two raw scroll handlers — see
    /// `VSCROLL_HANDLER_ID`/`HSCROLL_HANDLER_ID`'s doc comments for why there are only two despite
    /// there being one scrollbar per card. Finally closes `progress_window` and shows `window`,
    /// avoiding a flash of unlaid-out controls.
    fn thumbnails_ready(dialog: &Rc<TimeCorrectionDialog>) {
        dialog.thumbnails_pending.set(false);
        let Some(rx) = dialog.thumbnails_rx.borrow_mut().take() else { return };
        let Ok(result) = rx.try_recv() else { return };

        if result.cancelled {
            dialog.progress_window.close();
            dialog.window.close();
            return;
        }

        let groups = std::mem::take(&mut *dialog.pending_groups.borrow_mut());
        let lane_count = groups.len();
        let header_font_ref = dialog.header_font.borrow();
        let header_font_ref = header_font_ref.as_ref().expect("Header font was built in init");

        let (area_left, area_top, area_width, area_height) = work_area();
        let layout = dialog_layout((area_width, area_height));
        let cards_per_row = layout.cards_per_row;
        let mut lanes = Vec::with_capacity(lane_count);
        *dialog.decoder.borrow_mut() = nwg::ImageDecoder::new().ok();
        let decoder = dialog.decoder.borrow();
        for (index, (group, jpegs)) in groups.into_iter().zip(result.jpegs.into_iter()).enumerate() {
            let row = index / cards_per_row;
            let col = index % cards_per_row;
            let position = (
                (col as f32 * (card_width(layout.cells) + CARD_GAP)) as i32,
                (row as f32 * (CARD_HEIGHT + CARD_GAP)) as i32,
            );
            let chosen = dialog.existing.borrow().as_ref().and_then(|link| link.key_for(&group.toplevel_dir).map(str::to_string));
            let lane = build_card(&dialog.grid_content, header_font_ref, group, jpegs, position, layout.cells, chosen.as_deref());
            show_strip(&lane, decoder.as_ref());
            lanes.push(lane);
        }
        drop(decoder);
        refresh_lane_headers(&lanes);
        *dialog.lanes.borrow_mut() = lanes;

        let rows = row_count(lane_count, cards_per_row);
        let grid_content_height = if rows == 0 { 0 } else { (rows as f32 * CARD_HEIGHT + (rows as f32 - 1.0) * CARD_GAP) as i32 };
        let grid_viewport_height = grid_content_height.min(layout.viewport_max_height() as i32);
        dialog.grid_content_height.set(grid_content_height);
        dialog.grid_viewport_height.set(grid_viewport_height);

        dialog.grid_viewport.set_position(WINDOW_PADDING as i32, WINDOW_PADDING as i32);
        dialog.grid_viewport.set_size(layout.content_width() as u32, grid_viewport_height.max(0) as u32);
        dialog.grid_content.set_position(0, 0);
        dialog.grid_content.set_size(layout.content_width() as u32, grid_content_height.max(0) as u32);

        let needs_grid_scroll = grid_content_height > grid_viewport_height;
        dialog.grid_scrollbar.set_position((WINDOW_PADDING + layout.content_width()) as i32, WINDOW_PADDING as i32);
        dialog.grid_scrollbar.set_size(SCROLLBAR_THICKNESS as u32, grid_viewport_height.max(0) as u32);
        dialog.grid_scrollbar.set_range(0..(grid_content_height - grid_viewport_height).max(0) as usize);
        dialog.grid_scrollbar.set_pos(0);
        dialog.grid_scrollbar.set_visible(needs_grid_scroll);

        let footer_y = WINDOW_PADDING as i32 + grid_viewport_height + WINDOW_PADDING as i32;
        dialog.accept_btn.set_position(WINDOW_PADDING as i32, footer_y);
        dialog.accept_btn.set_size(FOOTER_BUTTON_WIDTH as u32, FOOTER_HEIGHT as u32);
        dialog.cancel_btn.set_position(WINDOW_PADDING as i32 + FOOTER_BUTTON_WIDTH as i32, footer_y);
        dialog.cancel_btn.set_size(FOOTER_BUTTON_WIDTH as u32, FOOTER_HEIGHT as u32);

        let window_height = 3.0 * WINDOW_PADDING + grid_viewport_height as f32 + FOOTER_HEIGHT;
        let window_width = layout.dialog_width();
        dialog.window.set_size(window_width as u32, window_height as u32);
        // Centred on the screen's work area, which it was sized to fit.
        let left = area_left + ((area_width as f32 - window_width - WINDOW_FRAME.0) / 2.0).max(0.0) as i32;
        let top = area_top + ((area_height as f32 - window_height - WINDOW_FRAME.1) / 2.0).max(0.0) as i32;
        dialog.window.set_position(left, top);

        let dialog_weak = Rc::downgrade(dialog);
        let click_handler_weak = dialog_weak.clone();
        let handler = nwg::full_bind_event_handler(&dialog.window.handle, move |evt, evt_data, handle| {
            let Some(dialog) = click_handler_weak.upgrade() else { return };
            match evt {
                nwg::Event::OnKeyPress => match resolve_dialog_key(evt_data.on_key()) {
                    Some(DialogAction::Accept) => dialog.accept(),
                    Some(DialogAction::Cancel) => dialog.cancel(),
                    None => {}
                },
                nwg::Event::OnImageFrameClick => {
                    let lanes = dialog.lanes.borrow();
                    let decoder = dialog.decoder.borrow();
                    for lane in lanes.iter() {
                        if let Some(cell) = lane.thumbnails.iter().position(|cell| cell.image.handle == handle) {
                            if let Some(index) = strip_photo(lane.first_shown.get(), cell, lane.photos.len()) {
                                select_thumbnail(lane, index, decoder.as_ref());
                            }
                            break;
                        }
                    }
                    refresh_lane_headers(&lanes);
                }
                _ => {}
            }
        });
        *dialog.event_handler.borrow_mut() = Some(handler);

        // The page-level vertical scrollbar's own WM_VSCROLL is sent to *its* parent (`window`,
        // since `grid_scrollbar` is a sibling of `grid_viewport`, not a child — see that field's
        // doc comment). Only one such scrollbar exists, so no by-handle lookup is needed.
        let vscroll_weak = dialog_weak.clone();
        let vscroll_handler = nwg::bind_raw_event_handler(&dialog.window.handle, VSCROLL_HANDLER_ID, move |_hwnd, msg, w, l| {
            use winapi::shared::minwindef::LOWORD;
            use winapi::um::winuser::WM_VSCROLL;

            if msg != WM_VSCROLL {
                return None;
            }
            let Some(dialog) = vscroll_weak.upgrade() else { return None };

            let next = scroll_offset_after(
                dialog.grid_offset.get(),
                dialog.grid_content_height.get(),
                dialog.grid_viewport_height.get(),
                LOWORD(w as u32),
                scroll_track_pos(l as winapi::shared::windef::HWND),
                GRID_LINE_STEP,
            );
            dialog.grid_offset.set(next);
            dialog.grid_content.set_position(0, -next);
            dialog.grid_scrollbar.set_pos(next as usize);
            None
        })
        .expect("Failed to bind the Set Time Correction grid's vertical scroll handler");
        *dialog.vscroll_handler.borrow_mut() = Some(vscroll_handler);

        // Every card's thumbnail-strip scrollbar is parented to `grid_content` (so it scrolls
        // vertically along with its own card when the page scrolls), which means WM_HSCROLL for
        // *all* of them arrives here — `lParam` carries the specific scrollbar's HWND, so one
        // handler dispatches to the right lane by matching it, the same by-handle lookup idiom
        // the click handler above and the old Prev/Next dispatch both used.
        let hscroll_weak = dialog_weak;
        let hscroll_handler = nwg::bind_raw_event_handler(&dialog.grid_content.handle, HSCROLL_HANDLER_ID, move |_hwnd, msg, w, l| {
            use winapi::shared::minwindef::LOWORD;
            use winapi::shared::windef::HWND;
            use winapi::um::winuser::WM_HSCROLL;

            if msg != WM_HSCROLL {
                return None;
            }
            let Some(dialog) = hscroll_weak.upgrade() else { return None };

            let scrollbar_hwnd = l as HWND;
            let lanes = dialog.lanes.borrow();
            let decoder = dialog.decoder.borrow();
            for lane in lanes.iter() {
                if lane.strip_scrollbar.handle.hwnd() != Some(scrollbar_hwnd) {
                    continue;
                }
                // In photos: an arrow moves one, the track a cellful, the thumb anywhere — its
                // 32-bit track position, not wParam's 16-bit one, so long strips reach the end.
                let next = scroll_offset_after(
                    lane.first_shown.get() as i32,
                    lane.photos.len() as i32,
                    lane.thumbnails.len() as i32,
                    LOWORD(w as u32),
                    scroll_track_pos(scrollbar_hwnd),
                    1,
                );
                if next as usize != lane.first_shown.get() {
                    lane.first_shown.set(next as usize);
                    show_strip(lane, decoder.as_ref());
                }
                lane.strip_scrollbar.set_pos(next as usize);
                break;
            }
            None
        })
        .expect("Failed to bind the Set Time Correction card thumbnail strip scroll handler");
        *dialog.hscroll_handler.borrow_mut() = Some(hscroll_handler);

        dialog.progress_window.close();
        dialog.window.set_visible(true);
    }

    /// Only sets `cancel_flag` — `generate_thumbnails` is checked between photos, not files, so
    /// there's no "let the current one finish" concern the way `export_progress_modal::abort`
    /// has. The window stays open, showing the spinner, until `thumbnails_ready` closes it for
    /// real once the worker acknowledges the cancellation.
    fn cancel_thumbnail_generation(&self) {
        self.cancel_flag.store(true, Ordering::Relaxed);
        self.progress_cancel_btn.set_enabled(false);
    }

    /// Covers both the Windows system-menu/Alt+F4 close and `thumbnails_ready`'s own
    /// `progress_window.close()`. While thumbnails are still generating (`thumbnails_pending`),
    /// treat this exactly like Cancel — request cancellation but veto the close via
    /// `WindowCloseData::close(false)` so the message loop (and the worker thread it's tracking)
    /// stays alive until the worker actually finishes; only then does `thumbnails_ready`'s own
    /// `close()` call (with `thumbnails_pending` already cleared) pass through for real. Mirrors
    /// `export_progress_modal::ExportingDialog::on_window_close` exactly.
    fn on_progress_window_close(&self, data: &nwg::EventData) {
        if self.thumbnails_pending.get() {
            self.cancel_flag.store(true, Ordering::Relaxed);
            if let nwg::EventData::OnWindowClose(close_data) = data {
                close_data.close(false);
            }
        }
    }

    /// Makes the link the two selected photos give (`CameraLink::between`) and closes; when a
    /// photo has no date yet, shows why and leaves the dialog open so the user can choose another,
    /// the same validate-then-close-or-explain shape `collection_modal::accept` uses.
    fn accept(&self) {
        let lanes = self.lanes.borrow();
        let selected: Vec<&ImageRecord> = lanes.iter().filter_map(|lane| lane.current_index.get().and_then(|i| lane.photos.get(i))).collect();
        let link = match selected.as_slice() {
            [a, b] => CameraLink::between(a, b),
            _ => Err("Select one photo in each camera.".to_string()),
        };
        match link {
            Ok(link) => {
                *self.result.borrow_mut() = Some(link);
                self.window.close();
            }
            Err(message) => {
                nwg::modal_error_message(&self.window, "PhotoMatic", &message);
            }
        }
    }

    fn cancel(&self) {
        self.window.close();
    }

    fn exit(&self) {
        nwg::stop_thread_dispatch();
    }
}

/// Builds one lane's card (parented to `parent`, the placeholder `grid_content`) at `position`
/// (top-left, in `grid_content`-local coordinates): a bold/larger directory-name header, every
/// `cells` empty `ThumbnailCell`s in a row (filled by `show_strip` from `jpegs`, one per photo of
/// `group`, same order), the strip's scrollbar counting photos, and a status label. `chosen` is
/// the key of the photo to start selected (scrolled into view), else the first. The strip's own
/// scrollbar is only shown when the lane has more photos than `cells` — every card still
/// reserves the space for it, so every card in a grid row stays the same height regardless of
/// photo count.
fn build_card(
    parent: &nwg::Frame,
    header_font: &nwg::Font,
    group: time_correction::LaneImages,
    jpegs: Vec<Option<Vec<u8>>>,
    position: (i32, i32),
    cells: usize,
    chosen: Option<&str>,
) -> Lane {
    let strip_w = strip_width(cells);
    let selected = chosen.and_then(|key| group.photos.iter().position(|p| p.key == key)).unwrap_or(0);
    let first_shown = selected.saturating_sub(cells / 2).min(strip_max_first(group.photos.len(), cells));
    let (card_x, card_y) = position;
    let dir_text = group.toplevel_dir.clone().unwrap_or_else(|| "(root)".to_string());

    let mut dir_label = nwg::Label::default();
    nwg::Label::builder()
        .parent(parent)
        .text(&dir_text)
        .font(Some(header_font))
        .position((card_x + CARD_PADDING as i32, card_y + CARD_PADDING as i32))
        .size((strip_w as i32, CARD_HEADER_HEIGHT as i32))
        .build(&mut dir_label)
        .expect("Failed to build a card's directory label");

    let strip_y = card_y + CARD_PADDING as i32 + CARD_HEADER_HEIGHT as i32 + CARD_INNER_GAP as i32;
    let mut strip_viewport = nwg::Frame::default();
    nwg::Frame::builder()
        .parent(parent)
        .flags(nwg::FrameFlags::VISIBLE)
        .position((card_x + CARD_PADDING as i32, strip_y))
        .size((strip_w as i32, CARD_STRIP_HEIGHT as i32))
        .build(&mut strip_viewport)
        .expect("Failed to build a card's thumbnail strip viewport");

    let mut thumbnails = Vec::with_capacity(cells);
    for cell in 0..cells {
        let cell_x = (cell as f32 * (THUMB_CELL + THUMB_GAP)) as i32;

        let mut outline = nwg::Frame::default();
        nwg::Frame::builder()
            .parent(&strip_viewport)
            .flags(nwg::FrameFlags::BORDER)
            .position((cell_x, 0))
            .size((THUMB_CELL as i32, THUMB_CELL as i32))
            .build(&mut outline)
            .expect("Failed to build a thumbnail's selection outline");

        let mut image = nwg::ImageFrame::default();
        nwg::ImageFrame::builder()
            .parent(&strip_viewport)
            .flags(nwg::ImageFrameFlags::VISIBLE)
            .background_color(Some([255, 255, 255]))
            .position((cell_x + THUMB_BORDER as i32, THUMB_BORDER as i32))
            .size((THUMBNAIL_SIZE as i32, THUMBNAIL_SIZE as i32))
            .build(&mut image)
            .expect("Failed to build a thumbnail's image frame");

        thumbnails.push(ThumbnailCell { outline, image });
    }

    let scrollbar_y = strip_y + CARD_STRIP_HEIGHT as i32 + CARD_INNER_GAP as i32;
    let mut strip_scrollbar = nwg::ScrollBar::default();
    nwg::ScrollBar::builder()
        .parent(parent)
        .flags(nwg::ScrollBarFlags::VISIBLE | nwg::ScrollBarFlags::HORIZONTAL)
        .position((card_x + CARD_PADDING as i32, scrollbar_y))
        .size((strip_w as i32, SCROLLBAR_THICKNESS as i32))
        .range(Some(0..strip_max_first(group.photos.len(), cells)))
        .pos(Some(first_shown))
        .build(&mut strip_scrollbar)
        .expect("Failed to build a card's thumbnail strip scrollbar");
    strip_scrollbar.set_visible(group.photos.len() > cells);

    let status_y = scrollbar_y + SCROLLBAR_THICKNESS as i32 + CARD_INNER_GAP as i32;
    let mut status_label = nwg::Label::default();
    nwg::Label::builder()
        .parent(parent)
        .text(&lane_status_text(&group.photos, Some(selected)))
        .position((card_x + CARD_PADDING as i32, status_y))
        .size((strip_w as i32, CARD_STATUS_HEIGHT as i32))
        .build(&mut status_label)
        .expect("Failed to build a card's status label");

    Lane {
        toplevel_dir: group.toplevel_dir,
        photos: group.photos,
        current_index: Cell::new(Some(selected)),
        dir_label,
        status_label,
        thumbnails,
        strip_viewport,
        first_shown: Cell::new(first_shown),
        jpegs,
        decoded: RefCell::new(HashMap::new()),
        strip_scrollbar,
    }
}

/// Handles a click on `lane`'s `clicked_index` thumbnail: it becomes the lane's selected photo,
/// the status label follows, and the strip is redrawn (`show_strip`) so the outline sits on it.
///
/// The outline is a plain `WS_BORDER` frame rather than a painted/colored highlight deliberately:
/// `panel_background::paint` and `ImageFrame::background_color` allocate a GDI brush plus a raw
/// event handler with no cleanup path, which would leak per thumbnail per dialog open;
/// `set_visible` has no such cost.
fn select_thumbnail(lane: &Lane, clicked_index: usize, decoder: Option<&nwg::ImageDecoder>) {
    lane.current_index.set(Some(clicked_index));
    lane.status_label.set_text(&lane_status_text(&lane.photos, Some(clicked_index)));
    show_strip(lane, decoder);
}

/// Fills `lane`'s cells with the photos from `first_shown` on: each thumbnail is decoded from its
/// JPEG (with the photo's rotation and color correction) the first time it's shown and kept in
/// `decoded`; the outline marks the selected photo; cells past the last photo are hidden.
fn show_strip(lane: &Lane, decoder: Option<&nwg::ImageDecoder>) {
    let first = lane.first_shown.get();
    let mut decoded = lane.decoded.borrow_mut();
    if decoded.len() > DECODED_CACHE {
        decoded.retain(|index, _| (first..first + lane.thumbnails.len()).contains(index));
    }
    let size = (THUMBNAIL_SIZE as u32, THUMBNAIL_SIZE as u32);
    for (cell_index, cell) in lane.thumbnails.iter().enumerate() {
        let Some(index) = strip_photo(first, cell_index, lane.photos.len()) else {
            cell.image.set_bitmap(None);
            cell.image.set_visible(false);
            cell.outline.set_visible(false);
            continue;
        };
        let bitmap = decoded.entry(index).or_insert_with(|| {
            let photo = &lane.photos[index];
            let jpeg = lane.jpegs.get(index)?.as_ref()?;
            let color_params = color_correction::from_record(photo);
            image_viewer::decode_bytes_and_fit(decoder?, jpeg, size, photo.rotation.unwrap_or(0), color_params.as_ref())
        });
        cell.image.set_bitmap(bitmap.as_ref());
        cell.image.set_visible(true);
        cell.outline.set_visible(lane.current_index.get() == Some(index));
    }
}

/// The photo index cell `cell` shows when the strip starts at `first_shown`, or `None` past the
/// last of `photo_count` photos.
fn strip_photo(first_shown: usize, cell: usize, photo_count: usize) -> Option<usize> {
    let index = first_shown + cell;
    (index < photo_count).then_some(index)
}

/// The furthest a strip of `photo_count` photos, `visible` at a time, can scroll: the first photo
/// shown when the last one is in the last cell.
fn strip_max_first(photo_count: usize, visible: usize) -> usize {
    photo_count.saturating_sub(visible)
}

/// A scrollbar control's live thumb position while it's dragged — from `GetScrollInfo`, which is
/// 32-bit, unlike the 16-bit position `WM_HSCROLL`/`WM_VSCROLL` carry in wParam.
fn scroll_track_pos(scrollbar: winapi::shared::windef::HWND) -> i32 {
    use winapi::um::winuser::{GetScrollInfo, SB_CTL, SCROLLINFO, SIF_TRACKPOS};
    let mut info = SCROLLINFO { cbSize: std::mem::size_of::<SCROLLINFO>() as u32, fMask: SIF_TRACKPOS, nMin: 0, nMax: 0, nPage: 0, nPos: 0, nTrackPos: 0 };
    unsafe {
        GetScrollInfo(scrollbar, SB_CTL as i32, &mut info);
    }
    info.nTrackPos
}

/// Redraws both cards' headers: the first camera is the reference, the second shows how far its
/// clock is from the first's by the two selected photos (`pair_offset_text`).
fn refresh_lane_headers(lanes: &[Lane]) {
    fn selected(lane: &Lane) -> Option<&ImageRecord> {
        lane.current_index.get().and_then(|i| lane.photos.get(i))
    }
    let first = lanes.first().and_then(selected);
    for (index, lane) in lanes.iter().enumerate() {
        let name = time_correction::camera_label(&lane.toplevel_dir);
        let text = if index == 0 {
            format!("{name}   (reference)")
        } else {
            let reference = lanes.first().map(|l| time_correction::camera_label(&l.toplevel_dir)).unwrap_or_default();
            format!("{name}   {}", pair_offset_text(first, selected(lane), reference))
        };
        lane.dir_label.set_text(&text);
    }
}

/// How far the second camera's selected photo is from the reference camera's, as the time to add
/// to it: `+00:05:00 to 50D`, or a note when either photo has no date yet.
fn pair_offset_text(reference: Option<&ImageRecord>, other: Option<&ImageRecord>, reference_name: &str) -> String {
    match (reference.and_then(|p| p.date_taken), other.and_then(|p| p.date_taken)) {
        (Some(a), Some(b)) => format!("{} to {reference_name}", time_correction::format_offset(a - b)),
        _ => "no date yet".to_string(),
    }
}

/// The status label text under a lane's thumbnail strip: filename, position within the lane, and
/// the selected photo's `corrected_date_taken` (or a call-out that it's missing) — or, when
/// `index` is `None`, nothing. Pure so it's unit-testable without a window.
fn lane_status_text(photos: &[ImageRecord], index: Option<usize>) -> String {
    let Some(index) = index else { return String::new() };
    let Some(photo) = photos.get(index) else { return String::new() };
    let filename = photo.path.rsplit('/').next().unwrap_or(photo.path.as_str());
    match photo.corrected_date_taken {
        Some(date_taken) => format!("{filename}  \u{2014}  {} of {}  \u{2014}  {date_taken}", index + 1, photos.len()),
        None => format!("{filename}  \u{2014}  {} of {}  \u{2014}  no date yet", index + 1, photos.len()),
    }
}

/// How many grid rows `lane_count` cards need at `columns` cards per row (ceiling division).
/// Pure arithmetic, kept alongside the other small pure helpers in this file since it has no
/// NWG/db dependency of its own despite feeding the grid layout.
fn row_count(lane_count: usize, columns: usize) -> usize {
    if lane_count == 0 {
        0
    } else {
        (lane_count + columns - 1) / columns
    }
}

/// Clamps a scroll offset (in pixels) to the valid `0..=(content_size - viewport_size)` range —
/// when `content_size <= viewport_size` there's nothing to scroll, so the only valid offset is 0.
fn clamp_scroll_offset(offset: i32, content_size: i32, viewport_size: i32) -> i32 {
    let max_offset = (content_size - viewport_size).max(0);
    offset.clamp(0, max_offset)
}

/// Computes the next scroll offset from a raw `WM_VSCROLL`/`WM_HSCROLL` message's `wParam`,
/// split into `low_word` (the `SB_*` scroll code — shared between the vertical and
/// horizontal code sets, e.g. `SB_LINEUP == SB_LINELEFT`, so this one function serves both the
/// page-level vertical scroll and every card's horizontal strip scroll) and `track_pos` (the
/// live thumb position from `scroll_track_pos`, only meaningful for `SB_THUMBTRACK`/`SB_THUMBPOSITION`). `line_step` is
/// how far one arrow-click line-scroll moves; a page-scroll moves by `viewport_size`. Always
/// clamped via `clamp_scroll_offset`. Pure and NWG-independent so every scroll code and both
/// clamp ends are directly unit-testable.
fn scroll_offset_after(current: i32, content_size: i32, viewport_size: i32, low_word: u16, track_pos: i32, line_step: i32) -> i32 {
    use winapi::um::winuser::{SB_BOTTOM, SB_LINEDOWN, SB_LINEUP, SB_PAGEDOWN, SB_PAGEUP, SB_THUMBPOSITION, SB_THUMBTRACK, SB_TOP};

    let code = low_word as isize;
    let next = match code {
        SB_LINEUP => current - line_step,
        SB_LINEDOWN => current + line_step,
        SB_PAGEUP => current - viewport_size,
        SB_PAGEDOWN => current + viewport_size,
        SB_THUMBTRACK | SB_THUMBPOSITION => track_pos,
        SB_TOP => 0,
        SB_BOTTOM => content_size - viewport_size,
        _ => current,
    };

    clamp_scroll_offset(next, content_size, viewport_size)
}

/// A dialog-level action reachable via a standard Windows OK/Cancel accelerator.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum DialogAction {
    Accept,
    Cancel,
}

/// Maps Enter/Escape to Accept/Cancel — the standard Windows modal-dialog convention. Kept
/// independent of NWG so it's unit-testable without a window, the same way `shortcuts::resolve`
/// and `image_viewer_shortcuts::resolve` are.
fn resolve_dialog_key(key: u32) -> Option<DialogAction> {
    match key {
        nwg::keys::RETURN => Some(DialogAction::Accept),
        nwg::keys::ESCAPE => Some(DialogAction::Cancel),
        _ => None,
    }
}

/// Whether a raw Win32 message is an Enter/Escape key-down that must bypass `IsDialogMessageW`'s
/// dialog-navigation handling so it reaches `OnKeyPress` (see `dispatch`'s doc comment) — the
/// same problem, and same fix, `image_viewer_shortcuts::bypasses_dialog_navigation` documents
/// for Left/Right arrows.
fn bypasses_dialog_navigation(message: u32, virtual_key: usize) -> bool {
    message == winapi::um::winuser::WM_KEYDOWN
        && (virtual_key == nwg::keys::RETURN as usize || virtual_key == nwg::keys::ESCAPE as usize)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDateTime;

    fn photo(path: &str, corrected_date_taken: Option<&str>) -> ImageRecord {
        ImageRecord {
            path: path.to_string(),
            corrected_date_taken: corrected_date_taken.map(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap()),
            ..ImageRecord::default()
        }
    }

    #[test]
    fn lane_status_text_includes_filename_position_and_date() {
        let photos = vec![photo("50D/a.jpg", Some("2026-01-01 10:00:00")), photo("50D/b.jpg", Some("2026-01-01 10:05:00"))];

        let text = lane_status_text(&photos, Some(1));

        assert!(text.contains("b.jpg"));
        assert!(text.contains("2 of 2"));
        assert!(text.contains("2026-01-01 10:05:00"));
    }

    #[test]
    fn lane_status_text_calls_out_a_missing_corrected_date() {
        let photos = vec![photo("50D/a.jpg", None)];

        let text = lane_status_text(&photos, Some(0));

        assert!(text.contains("no date yet"));
    }

    #[test]
    fn lane_status_text_is_empty_without_a_selection() {
        let photos = vec![photo("50D/a.jpg", Some("2026-01-01 10:00:00"))];
        assert_eq!(lane_status_text(&photos, None), "");
    }

    #[test]
    fn resolve_dialog_key_maps_return_and_escape() {
        assert_eq!(resolve_dialog_key(nwg::keys::RETURN), Some(DialogAction::Accept));
        assert_eq!(resolve_dialog_key(nwg::keys::ESCAPE), Some(DialogAction::Cancel));
    }

    #[test]
    fn resolve_dialog_key_ignores_unrelated_keys() {
        assert_eq!(resolve_dialog_key(nwg::keys::_A), None);
    }

    #[test]
    fn return_and_escape_keydown_bypass_dialog_navigation() {
        assert!(bypasses_dialog_navigation(winapi::um::winuser::WM_KEYDOWN, nwg::keys::RETURN as usize));
        assert!(bypasses_dialog_navigation(winapi::um::winuser::WM_KEYDOWN, nwg::keys::ESCAPE as usize));
    }

    #[test]
    fn unrelated_keydown_does_not_bypass_dialog_navigation() {
        assert!(!bypasses_dialog_navigation(winapi::um::winuser::WM_KEYDOWN, nwg::keys::_A as usize));
    }

    #[test]
    fn non_keydown_message_does_not_bypass_dialog_navigation_even_for_return() {
        assert!(!bypasses_dialog_navigation(winapi::um::winuser::WM_CHAR, nwg::keys::RETURN as usize));
    }

    #[test]
    fn the_two_cameras_fit_the_screen_with_as_many_thumbnails_as_room_allows() {
        assert_eq!(dialog_layout((1920, 1040)), GridLayout { cards_per_row: 1, visible_rows: 2, cells: 10 });
        assert_eq!(dialog_layout((1366, 728)), GridLayout { cards_per_row: 1, visible_rows: 2, cells: 9 });
        assert_eq!(dialog_layout((1024, 728)), GridLayout { cards_per_row: 1, visible_rows: 2, cells: 6 });
        assert_eq!(dialog_layout((640, 300)), GridLayout { cards_per_row: 1, visible_rows: 1, cells: 4 }, "at least one card of four");
        let big = dialog_layout((1920, 1040));
        assert!(big.dialog_width() + WINDOW_FRAME.0 <= 1920.0 && big.dialog_height() + WINDOW_FRAME.1 <= 1040.0);
    }

    #[test]
    fn the_second_camera_shows_its_time_to_the_reference() {
        let at = |dir: &str, date: &str| ImageRecord {
            toplevel_dir: Some(dir.to_string()),
            date_taken: Some(NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H:%M:%S").unwrap()),
            ..ImageRecord::default()
        };
        let reference = at("50D", "2026-01-01 10:00:00");
        let other = at("Pixel7", "2026-01-01 10:05:00");
        assert_eq!(pair_offset_text(Some(&reference), Some(&other), "50D"), "-00:05:00 to 50D");
        assert_eq!(pair_offset_text(Some(&reference), Some(&ImageRecord::default()), "50D"), "no date yet");
    }

    #[test]
    fn row_count_is_a_ceiling_division() {
        assert_eq!(row_count(0, 2), 0);
        assert_eq!(row_count(1, 2), 1);
        assert_eq!(row_count(2, 2), 1);
        assert_eq!(row_count(3, 2), 2);
        assert_eq!(row_count(4, 2), 2);
        assert_eq!(row_count(5, 2), 3);
    }

    #[test]
    fn clamp_scroll_offset_keeps_an_in_range_offset_unchanged() {
        assert_eq!(clamp_scroll_offset(50, 500, 200), 50);
    }

    #[test]
    fn clamp_scroll_offset_clamps_a_negative_offset_to_zero() {
        assert_eq!(clamp_scroll_offset(-10, 500, 200), 0);
    }

    #[test]
    fn clamp_scroll_offset_clamps_an_over_max_offset() {
        assert_eq!(clamp_scroll_offset(1000, 500, 200), 300);
    }

    #[test]
    fn clamp_scroll_offset_is_always_zero_when_content_fits_the_viewport() {
        assert_eq!(clamp_scroll_offset(50, 200, 500), 0);
    }

    #[test]
    fn scroll_offset_after_line_up_and_down() {
        let up = winapi::um::winuser::SB_LINEUP as u16;
        let down = winapi::um::winuser::SB_LINEDOWN as u16;
        assert_eq!(scroll_offset_after(100, 1000, 200, down, 0, 20), 120);
        assert_eq!(scroll_offset_after(100, 1000, 200, up, 0, 20), 80);
    }

    #[test]
    fn scroll_offset_after_line_up_clamps_at_zero() {
        let up = winapi::um::winuser::SB_LINEUP as u16;
        assert_eq!(scroll_offset_after(10, 1000, 200, up, 0, 20), 0);
    }

    #[test]
    fn scroll_offset_after_page_up_and_down() {
        let page_up = winapi::um::winuser::SB_PAGEUP as u16;
        let page_down = winapi::um::winuser::SB_PAGEDOWN as u16;
        assert_eq!(scroll_offset_after(100, 1000, 200, page_down, 0, 20), 300);
        assert_eq!(scroll_offset_after(300, 1000, 200, page_up, 0, 20), 100);
    }

    #[test]
    fn scroll_offset_after_thumb_track_and_position_use_the_track_position() {
        let track = winapi::um::winuser::SB_THUMBTRACK as u16;
        let position = winapi::um::winuser::SB_THUMBPOSITION as u16;
        assert_eq!(scroll_offset_after(0, 1000, 200, track, 450, 20), 450);
        assert_eq!(scroll_offset_after(0, 1000, 200, position, 450, 20), 450);
    }

    #[test]
    fn scroll_offset_after_thumb_track_clamps_to_the_max_offset() {
        let track = winapi::um::winuser::SB_THUMBTRACK as u16;
        assert_eq!(scroll_offset_after(0, 1000, 200, track, 9000, 20), 800);
    }

    #[test]
    fn scroll_offset_after_top_and_bottom() {
        let top = winapi::um::winuser::SB_TOP as u16;
        let bottom = winapi::um::winuser::SB_BOTTOM as u16;
        assert_eq!(scroll_offset_after(500, 1000, 200, top, 0, 20), 0);
        assert_eq!(scroll_offset_after(0, 1000, 200, bottom, 0, 20), 800);
    }

    #[test]
    fn a_long_strip_scrolls_by_photo_all_the_way_to_its_end() {
        let track = winapi::um::winuser::SB_THUMBTRACK as u16;
        let line_right = winapi::um::winuser::SB_LINEDOWN as u16;
        assert_eq!(strip_max_first(1659, 4), 1655);
        assert_eq!(strip_max_first(3, 4), 0);
        // A thumb position beyond 16 bits arrives intact and lands at the very end.
        assert_eq!(scroll_offset_after(0, 100_000, 4, track, 99_996, 1), 99_996);
        assert_eq!(scroll_offset_after(0, 1659, 4, track, 1655, 1), 1655);
        assert_eq!(scroll_offset_after(1655, 1659, 4, line_right, 0, 1), 1655, "no further than the end");
    }

    #[test]
    fn each_cell_shows_the_photo_its_strip_has_scrolled_to() {
        assert_eq!(strip_photo(0, 0, 10), Some(0));
        assert_eq!(strip_photo(1655, 3, 1659), Some(1658));
        assert_eq!(strip_photo(0, 3, 2), None, "past the last photo");
    }

    #[test]
    fn scroll_offset_after_ignores_an_unrecognized_code() {
        assert_eq!(scroll_offset_after(100, 1000, 200, 0xFFFF, 0, 20), 100);
    }
}

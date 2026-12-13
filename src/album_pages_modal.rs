//! The Album window's Pages overview: every page (single-sided) or spread (double-sided) as a
//! thumbnail in a standard icon-view list. Drag thumbnails to reorder them (the list's own
//! insertion mark shows where they'll drop), Ctrl/Shift-click to move several together, point
//! between two thumbnails and click "+" to insert a blank one there. Move Earlier, Move Later and
//! Insert do the same from the keyboard. Inserted pages have no photos or text; Design for new
//! pages chooses the design they use (for the selected new ones, and for those inserted next). The cover (and a lone last page) can't move. Nothing is
//! written until Apply; Cancel (Esc, the close box) leaves the album as it was. The rules are in
//! `album_pages`.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;
use winapi::shared::windef::{HWND, POINT, RECT};

use crate::album_pages::{self, Slot, Unit};
use crate::db::models::AlbumRecord;
use crate::ui_labels;

/// The size of each thumbnail cell, in pixels (a spread is fitted into it as two pages).
pub const THUMB_SIZE: (i32, i32) = (200, 140);

/// The "+" button's side, in pixels.
const PLUS_SIZE: i32 = 24;

/// The thumbnails the dialog shows: one per unit of the album as it is (in `album_pages::units`
/// order), a blank one for inserted units without a design, and one per design an inserted unit
/// can use (id, name, thumbnail). GDI bitmaps (as `usize`, to cross the thread); the dialog
/// copies them into its image list and deletes them.
pub struct Thumbnails {
    pub units: Vec<usize>,
    pub blank: usize,
    pub designs: Vec<(i64, String, usize)>,
}

/// Opens the dialog on its own thread (the pattern of the other dialogs). `join()` yields the
/// new order on Apply when something changed, `None` otherwise.
pub fn open(album: AlbumRecord, thumbnails: Thumbnails, sender: nwg::NoticeSender) -> thread::JoinHandle<Option<Vec<Slot>>> {
    thread::spawn(move || {
        let dialog = PagesDialog::build_ui(Default::default()).expect("Failed to build the Pages dialog");
        let dark = crate::dark_mode::apps_use_dark_theme();
        crate::dark_mode::apply_title_bar(&dialog.window, dark);
        crate::dark_mode::apply_list(&dialog.list, dark);
        crate::ui_layout::show_label_mnemonics(&[&dialog.list_label, &dialog.design_label]);
        crate::album_export_modal::bind_dialog_keys(&dialog.window, &dialog.apply_btn);

        let double_sided = album.double_sided;
        dialog.window.set_text(&format!("Pages \u{2014} {}", album.name));
        dialog.list_label.set_text(if double_sided { ui_labels::PAGES_DIALOG_SPREADS } else { ui_labels::PAGES_DIALOG_PAGES });
        dialog.insert_btn.set_text(if double_sided { ui_labels::PAGES_DIALOG_INSERT_SPREAD } else { ui_labels::PAGES_DIALOG_INSERT_PAGE });
        dialog.design_label.set_text(if double_sided { ui_labels::PAGES_DIALOG_DESIGN_SPREADS } else { ui_labels::PAGES_DIALOG_DESIGN_PAGES });
        dialog.design_combo.set_collection(design_choices(&thumbnails.designs));
        dialog.design_combo.set_selection(Some(0));
        dialog.hint.set_text(&hint_text(double_sided));

        let state = dialog.state.clone();
        state.list.set(dialog.list.handle.hwnd().map_or(0, |h| h as usize));
        state.plus.set(dialog.plus_btn.handle.hwnd().map_or(0, |h| h as usize));
        *state.units.borrow_mut() = album_pages::units(&album);
        *state.order.borrow_mut() = album_pages::current_order(&album);
        *state.album.borrow_mut() = Some(album);
        *state.designs.borrow_mut() = thumbnails.designs.iter().map(|(id, _, _)| *id).collect();
        let images = setup_list(state.list(), &thumbnails);
        bind_drag(&dialog.window, state.clone());
        bind_hover(&dialog.list, &dialog.plus_btn, state.clone());
        fill_list(&state);
        select(&state, &[]);
        dialog.refresh_buttons();
        dialog.list.set_focus();

        nwg::dispatch_thread_events();

        unsafe {
            winapi::um::commctrl::ImageList_Destroy(images as _);
        }
        sender.notice();
        dialog.result.take()
    })
}

/// The line under the title saying how the dialog works.
fn hint_text(double_sided: bool) -> String {
    let what = if double_sided { "spreads" } else { "pages" };
    format!("Drag to reorder; Ctrl+click or Shift+click to move several {what}. Point between two and click + to insert. The cover stays first.")
}

/// The Design for new pages entries: no design, then each design by name.
fn design_choices(designs: &[(i64, String, usize)]) -> Vec<String> {
    std::iter::once(NO_DESIGN.to_string()).chain(designs.iter().map(|(_, name, _)| name.clone())).collect()
}

/// The Design for new pages entry for no design: the inserted pages are left without one.
const NO_DESIGN: &str = "(No design)";

/// What the dialog's thread and its Win32 hooks share.
#[derive(Default)]
struct State {
    album: RefCell<Option<AlbumRecord>>,
    /// The album's units as it is: what each thumbnail image shows.
    units: RefCell<Vec<Unit>>,
    order: RefCell<Vec<Slot>>,
    /// The designs an inserted unit can use, in the Design for new pages order (after "(No
    /// design)"); their thumbnails follow the blank one in the image list.
    designs: RefCell<Vec<i64>>,
    /// The design the next inserted unit gets.
    new_design: Cell<Option<i64>>,
    list: Cell<usize>,
    plus: Cell<usize>,
    /// Where the shown "+" inserts.
    plus_at: Cell<Option<usize>>,
    /// The units being dragged, and where they'd drop.
    dragging: RefCell<Option<Vec<usize>>>,
    drop_at: Cell<Option<usize>>,
    tracking_leave: Cell<bool>,
}

impl State {
    fn list(&self) -> HWND {
        self.list.get() as HWND
    }

    fn album(&self) -> AlbumRecord {
        self.album.borrow().clone().expect("the Pages dialog has its album")
    }

    /// The image list index of `slot`'s thumbnail.
    fn image(&self, slot: &Slot) -> i32 {
        let units = self.units.borrow();
        match slot {
            Slot::Existing(unit) => units.iter().position(|u| u == unit).unwrap_or(units.len()) as i32,
            Slot::New(None) => units.len() as i32,
            Slot::New(Some(design)) => {
                let at = self.designs.borrow().iter().position(|d| d == design);
                at.map_or(units.len(), |i| units.len() + 1 + i) as i32
            }
        }
    }
}

/// Gives the list its image list (the thumbnails, then the blank one), its spacing and the
/// styles the insertion mark and the "+" need. Returns the image list, for destroying.
fn setup_list(list: HWND, thumbnails: &Thumbnails) -> usize {
    use winapi::um::commctrl::{ImageList_Add, ImageList_Create, ILC_COLOR24, LVM_SETICONSPACING, LVM_SETIMAGELIST, LVSIL_NORMAL, LVS_AUTOARRANGE};
    use winapi::um::winuser::{GetWindowLongW, SendMessageW, SetWindowLongW, GWL_STYLE, WS_CLIPSIBLINGS};
    unsafe {
        let count = thumbnails.units.len() + 1 + thumbnails.designs.len();
        let images = ImageList_Create(THUMB_SIZE.0, THUMB_SIZE.1, ILC_COLOR24, count as i32, 1);
        let designs = thumbnails.designs.iter().map(|(_, _, bitmap)| bitmap);
        for bitmap in thumbnails.units.iter().chain(std::iter::once(&thumbnails.blank)).chain(designs) {
            ImageList_Add(images, *bitmap as _, std::ptr::null_mut());
            winapi::um::wingdi::DeleteObject(*bitmap as _);
        }
        SendMessageW(list, LVM_SETIMAGELIST, LVSIL_NORMAL as usize, images as isize);
        let spacing = ((THUMB_SIZE.0 + 28) as u32 & 0xFFFF) | (((THUMB_SIZE.1 + 36) as u32) << 16);
        SendMessageW(list, LVM_SETICONSPACING, 0, spacing as isize);
        let style = GetWindowLongW(list, GWL_STYLE) as u32;
        SetWindowLongW(list, GWL_STYLE, (style | LVS_AUTOARRANGE | WS_CLIPSIBLINGS) as i32);
        images as usize
    }
}

/// Fills the list with the order's thumbnails and captions.
fn fill_list(state: &State) {
    use winapi::um::commctrl::{LVIF_IMAGE, LVIF_TEXT, LVITEMW, LVM_DELETEALLITEMS, LVM_INSERTITEMW};
    use winapi::um::winuser::SendMessageW;
    let order = state.order.borrow().clone();
    let captions = album_pages::captions(&state.album(), &order);
    let list = state.list();
    unsafe {
        SendMessageW(list, LVM_DELETEALLITEMS, 0, 0);
        for (index, (slot, caption)) in order.iter().zip(captions).enumerate() {
            let mut text: Vec<u16> = caption.encode_utf16().chain(std::iter::once(0)).collect();
            let mut item: LVITEMW = std::mem::zeroed();
            item.mask = LVIF_TEXT | LVIF_IMAGE;
            item.iItem = index as i32;
            item.pszText = text.as_mut_ptr();
            item.iImage = state.image(slot);
            SendMessageW(list, LVM_INSERTITEMW, 0, &item as *const _ as isize);
        }
    }
}

/// Selects exactly `indices` (focusing and scrolling to the first).
fn select(state: &State, indices: &[usize]) {
    use winapi::um::commctrl::{LVIS_FOCUSED, LVIS_SELECTED, LVITEMW, LVM_ENSUREVISIBLE, LVM_SETITEMSTATE};
    use winapi::um::winuser::SendMessageW;
    let list = state.list();
    unsafe {
        let mut item: LVITEMW = std::mem::zeroed();
        item.stateMask = LVIS_SELECTED | LVIS_FOCUSED;
        SendMessageW(list, LVM_SETITEMSTATE, usize::MAX, &item as *const _ as isize);
        for (n, &index) in indices.iter().enumerate() {
            item.state = if n == 0 { LVIS_SELECTED | LVIS_FOCUSED } else { LVIS_SELECTED };
            SendMessageW(list, LVM_SETITEMSTATE, index, &item as *const _ as isize);
        }
        if let Some(&first) = indices.first() {
            SendMessageW(list, LVM_ENSUREVISIBLE, first, 0);
        }
    }
}

/// The selected items' indices.
fn selected(list: HWND) -> Vec<usize> {
    use winapi::um::commctrl::{LVM_GETNEXTITEM, LVNI_SELECTED};
    use winapi::um::winuser::SendMessageW;
    let mut found = Vec::new();
    let mut at: isize = -1;
    loop {
        at = unsafe { SendMessageW(list, LVM_GETNEXTITEM, at as usize, LVNI_SELECTED as isize) };
        if at < 0 {
            return found;
        }
        found.push(at as usize);
    }
}

/// Applies a new order and selection to the list.
fn show_order(state: &State, order: Vec<Slot>, selection: &[usize]) {
    *state.order.borrow_mut() = order;
    fill_list(state);
    select(state, selection);
}

/// Where a unit would go for list point `pt` (list client coordinates): before the item the
/// list's insertion-mark hit test names, or after it.
fn drop_index_at(list: HWND, pt: POINT) -> Option<usize> {
    use winapi::um::commctrl::{LVIM_AFTER, LVINSERTMARK, LVM_INSERTMARKHITTEST};
    use winapi::um::winuser::SendMessageW;
    let mut mark: LVINSERTMARK = unsafe { std::mem::zeroed() };
    mark.cbSize = std::mem::size_of::<LVINSERTMARK>() as u32;
    unsafe {
        SendMessageW(list, LVM_INSERTMARKHITTEST, &pt as *const _ as usize, &mut mark as *mut _ as isize);
    }
    (mark.iItem >= 0).then(|| mark.iItem as usize + usize::from(mark.dwFlags & LVIM_AFTER != 0))
}

/// Shows the insertion mark before item `index` (after the last item for `index == len`), or
/// hides it (`None`).
fn set_mark(list: HWND, len: usize, index: Option<usize>) {
    use winapi::um::commctrl::{LVIM_AFTER, LVINSERTMARK, LVM_SETINSERTMARK};
    use winapi::um::winuser::SendMessageW;
    let mut mark: LVINSERTMARK = unsafe { std::mem::zeroed() };
    mark.cbSize = std::mem::size_of::<LVINSERTMARK>() as u32;
    mark.iItem = -1;
    if let Some(index) = index.filter(|_| len > 0) {
        if index < len {
            mark.iItem = index as i32;
        } else {
            mark.iItem = len as i32 - 1;
            mark.dwFlags = LVIM_AFTER;
        }
    }
    unsafe {
        SendMessageW(list, LVM_SETINSERTMARK, 0, &mark as *const _ as isize);
    }
}

fn hide_plus(state: &State) {
    state.plus_at.set(None);
    unsafe {
        winapi::um::winuser::ShowWindow(state.plus.get() as HWND, winapi::um::winuser::SW_HIDE);
    }
    set_mark(state.list(), 0, None);
}

/// Dragging thumbnails: the list's `LVN_BEGINDRAG` reaches the dialog window, which then
/// captures the mouse, shows the drop place with the insertion mark (scrolling near the list's
/// top and bottom), and moves the units on release. Esc (the dialog manager's `IDCANCEL`)
/// abandons a drag instead of closing the dialog.
fn bind_drag(window: &nwg::Window, state: Rc<State>) {
    use winapi::um::commctrl::{LVM_SCROLL, LVN_BEGINDRAG};
    use winapi::um::winuser::NMHDR;
    use winapi::um::winuser::{
        GetClientRect, MapWindowPoints, ReleaseCapture, SendMessageW, SetCapture, IDCANCEL, WM_CAPTURECHANGED, WM_COMMAND, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NOTIFY,
    };
    const DRAG_HANDLER_ID: usize = 0x5054_0041;
    let _ = nwg::bind_raw_event_handler(&window.handle, DRAG_HANDLER_ID, move |hwnd, msg, w, l| {
        let list = state.list();
        let dragging = state.dragging.borrow().is_some();
        match msg {
            WM_NOTIFY => {
                let header = unsafe { &*(l as *const NMHDR) };
                if header.hwndFrom != list || header.code != LVN_BEGINDRAG {
                    return None;
                }
                let order = state.order.borrow().clone();
                let picked: Vec<usize> = selected(list).into_iter().filter(|&i| album_pages::movable(&order, i)).collect();
                if picked.is_empty() {
                    return None;
                }
                hide_plus(&state);
                *state.dragging.borrow_mut() = Some(picked);
                state.drop_at.set(None);
                unsafe {
                    SetCapture(hwnd);
                }
                Some(0)
            }
            WM_MOUSEMOVE if dragging => {
                let mut pt = POINT { x: (l & 0xFFFF) as i16 as i32, y: ((l >> 16) & 0xFFFF) as i16 as i32 };
                let mut client: RECT = unsafe { std::mem::zeroed() };
                unsafe {
                    MapWindowPoints(hwnd, list, &mut pt, 1);
                    GetClientRect(list, &mut client);
                    if pt.y < 24 {
                        SendMessageW(list, LVM_SCROLL, 0, -24);
                    } else if pt.y > client.bottom - 24 {
                        SendMessageW(list, LVM_SCROLL, 0, 24);
                    }
                }
                let order = state.order.borrow().clone();
                let (low, high) = album_pages::drop_limits(&order);
                let at = drop_index_at(list, pt).map(|i| i.clamp(low, high));
                if at.is_some() {
                    state.drop_at.set(at);
                }
                set_mark(list, order.len(), state.drop_at.get());
                Some(0)
            }
            WM_LBUTTONUP if dragging => {
                let picked = state.dragging.borrow_mut().take().unwrap_or_default();
                let drop_at = state.drop_at.take();
                unsafe {
                    ReleaseCapture();
                }
                set_mark(list, 0, None);
                let order = state.order.borrow().clone();
                if let Some((order, selection)) = drop_at.and_then(|at| album_pages::move_units(&order, &picked, at)) {
                    show_order(&state, order, &selection);
                }
                Some(0)
            }
            WM_CAPTURECHANGED if dragging => {
                state.dragging.borrow_mut().take();
                state.drop_at.set(None);
                set_mark(list, 0, None);
                None
            }
            WM_COMMAND if dragging && l == 0 && (w & 0xFFFF) as i32 == IDCANCEL => {
                unsafe {
                    ReleaseCapture();
                }
                Some(0)
            }
            _ => None,
        }
    });
}

/// The "+": while the mouse is over the gap between two thumbnails where a unit may be inserted,
/// the insertion mark shows there with a small "+" button on it; over a thumbnail, or anywhere
/// it can't insert, both hide. Scrolling hides them too.
fn bind_hover(list_control: &nwg::ListView, plus_control: &nwg::Button, state: Rc<State>) {
    use winapi::um::commctrl::{LVHITTESTINFO, LVHT_ONITEM, LVM_GETINSERTMARKRECT, LVM_HITTEST, _TrackMouseEvent};
    use winapi::um::winuser::TRACKMOUSEEVENT;
    use winapi::um::winuser::{
        GetCursorPos, GetParent, MapWindowPoints, SendMessageW, SetWindowPos, WindowFromPoint, HWND_TOP, SWP_NOACTIVATE, SWP_SHOWWINDOW, TME_LEAVE, WM_MOUSELEAVE, WM_MOUSEMOVE,
        WM_MOUSEWHEEL, WM_VSCROLL,
    };
    const HOVER_HANDLER_ID: usize = 0x5054_0042;
    const PLUS_HANDLER_ID: usize = 0x5054_0043;
    let hover_state = state.clone();
    let _ = nwg::bind_raw_event_handler(&list_control.handle, HOVER_HANDLER_ID, move |list, msg, _w, l| {
        let state = &hover_state;
        if state.dragging.borrow().is_some() {
            return None;
        }
        match msg {
            WM_MOUSEMOVE => {
                if !state.tracking_leave.get() {
                    let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: list, dwHoverTime: 0 };
                    unsafe {
                        _TrackMouseEvent(&mut track);
                    }
                    state.tracking_leave.set(true);
                }
                let pt = POINT { x: (l & 0xFFFF) as i16 as i32, y: ((l >> 16) & 0xFFFF) as i16 as i32 };
                let mut hit: LVHITTESTINFO = unsafe { std::mem::zeroed() };
                hit.pt = pt;
                let on_item = unsafe { SendMessageW(list, LVM_HITTEST, 0, &mut hit as *mut _ as isize) } >= 0 && hit.flags & LVHT_ONITEM != 0;
                let order = state.order.borrow().clone();
                let album = state.album();
                let at = if on_item { None } else { drop_index_at(list, pt).filter(|&i| album_pages::can_insert_at(&album, &order, i)) };
                let Some(at) = at else {
                    if state.plus_at.get().is_some() {
                        hide_plus(state);
                    }
                    return None;
                };
                if state.plus_at.get() == Some(at) {
                    return None;
                }
                set_mark(list, order.len(), Some(at));
                let mut rect: RECT = unsafe { std::mem::zeroed() };
                unsafe {
                    SendMessageW(list, LVM_GETINSERTMARKRECT, 0, &mut rect as *mut _ as isize);
                    let mut centre = POINT { x: (rect.left + rect.right) / 2, y: (rect.top + rect.bottom) / 2 };
                    MapWindowPoints(list, GetParent(list), &mut centre, 1);
                    SetWindowPos(
                        state.plus.get() as HWND,
                        HWND_TOP,
                        centre.x - PLUS_SIZE / 2,
                        centre.y - PLUS_SIZE / 2,
                        PLUS_SIZE,
                        PLUS_SIZE,
                        SWP_SHOWWINDOW | SWP_NOACTIVATE,
                    );
                }
                state.plus_at.set(Some(at));
                None
            }
            WM_MOUSELEAVE => {
                state.tracking_leave.set(false);
                let mut cursor = POINT { x: 0, y: 0 };
                let over_plus = unsafe {
                    GetCursorPos(&mut cursor);
                    WindowFromPoint(cursor) == state.plus.get() as HWND
                };
                if !over_plus {
                    hide_plus(state);
                }
                None
            }
            WM_VSCROLL | WM_MOUSEWHEEL => {
                hide_plus(state);
                None
            }
            _ => None,
        }
    });
    // Leaving the "+" for anywhere but the list hides it.
    let _ = nwg::bind_raw_event_handler(&plus_control.handle, PLUS_HANDLER_ID, move |plus, msg, _w, _l| {
        match msg {
            WM_MOUSEMOVE => unsafe {
                let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: plus, dwHoverTime: 0 };
                _TrackMouseEvent(&mut track);
            },
            WM_MOUSELEAVE => {
                let mut cursor = POINT { x: 0, y: 0 };
                let over_list = unsafe {
                    GetCursorPos(&mut cursor);
                    WindowFromPoint(cursor) == state.list()
                };
                if !over_list {
                    hide_plus(&state);
                }
            }
            _ => {}
        }
        None
    });
}

#[derive(Default, NwgUi)]
pub struct PagesDialog {
    state: Rc<State>,
    result: RefCell<Option<Vec<Slot>>>,

    #[nwg_control(size: (760, 556), position: (300, 140), title: "Pages", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [PagesDialog::exit])]
    window: nwg::Window,

    #[nwg_control(parent: window, text: ui_labels::PAGES_DIALOG_PAGES, position: (12, 12), size: (90, 20))]
    list_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (104, 12), size: (644, 20))]
    hint: nwg::Label,

    #[nwg_control(
        parent: window,
        list_style: nwg::ListViewStyle::Icon,
        flags: "VISIBLE|TAB_STOP|ALWAYS_SHOW_SELECTION",
        position: (12, 36),
        size: (736, 424)
    )]
    #[nwg_events(OnListViewItemChanged: [PagesDialog::refresh_buttons])]
    list: nwg::ListView,

    /// Shown on the gap the mouse points at (`bind_hover`); not in the tab order — Insert is
    /// its keyboard twin.
    #[nwg_control(parent: window, text: "+", position: (0, 0), size: (PLUS_SIZE, PLUS_SIZE), flags: "NONE")]
    #[nwg_events(OnButtonClick: [PagesDialog::plus_clicked])]
    plus_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::PAGES_DIALOG_DESIGN_PAGES, position: (12, 474), size: (170, 20))]
    design_label: nwg::Label,

    /// The design inserted pages use: the selected new ones', and the next ones'.
    #[nwg_control(parent: window, position: (186, 470), size: (300, 24))]
    #[nwg_events(OnComboxBoxSelection: [PagesDialog::design_chosen])]
    design_combo: nwg::ComboBox<String>,

    #[nwg_control(parent: window, text: ui_labels::PAGES_DIALOG_EARLIER, position: (12, 508), size: (110, 28))]
    #[nwg_events(OnButtonClick: [PagesDialog::earlier])]
    earlier_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::PAGES_DIALOG_LATER, position: (128, 508), size: (110, 28))]
    #[nwg_events(OnButtonClick: [PagesDialog::later])]
    later_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::PAGES_DIALOG_INSERT_PAGE, position: (244, 508), size: (120, 28))]
    #[nwg_events(OnButtonClick: [PagesDialog::insert])]
    insert_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::PAGES_DIALOG_APPLY, position: (562, 508), size: (90, 28))]
    #[nwg_events(OnButtonClick: [PagesDialog::apply])]
    apply_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::PAGES_DIALOG_CANCEL, position: (658, 508), size: (90, 28))]
    #[nwg_events(OnButtonClick: [PagesDialog::cancel])]
    cancel_btn: nwg::Button,
}

impl PagesDialog {
    fn exit(&self) {
        nwg::stop_thread_dispatch();
    }

    fn selection(&self) -> Vec<usize> {
        selected(self.state.list())
    }

    /// Move Earlier / Move Later / Insert are available where the rules allow them.
    fn refresh_buttons(&self) {
        let order = self.state.order.borrow().clone();
        let selection = self.selection();
        self.earlier_btn.set_enabled(album_pages::nudge(&order, &selection, -1).is_some());
        self.later_btn.set_enabled(album_pages::nudge(&order, &selection, 1).is_some());
        self.insert_btn.set_enabled(album_pages::insert_index(&self.state.album(), &order, &selection).is_some());
        // The combo shows the selected new pages' design, else the one the next insert gets.
        let design = album_pages::selected_new_design(&order, &selection).unwrap_or(self.state.new_design.get());
        let index = design.and_then(|d| self.state.designs.borrow().iter().position(|id| *id == d)).map_or(0, |i| i + 1);
        self.design_combo.set_selection(Some(index));
    }

    /// Design for new pages: the selected new pages, and the next ones inserted, use the design.
    fn design_chosen(&self) {
        let index = self.design_combo.selection().unwrap_or(0);
        let design = index.checked_sub(1).and_then(|i| self.state.designs.borrow().get(i).copied());
        self.state.new_design.set(design);
        let order = self.state.order.borrow().clone();
        let selection = self.selection();
        if let Some(order) = album_pages::with_new_design(&order, &selection, design) {
            show_order(&self.state, order, &selection);
        }
    }

    fn nudge(&self, step: i64) {
        let order = self.state.order.borrow().clone();
        if let Some((order, selection)) = album_pages::nudge(&order, &self.selection(), step) {
            show_order(&self.state, order, &selection);
        }
        self.list.set_focus();
    }

    fn earlier(&self) {
        self.nudge(-1);
    }

    fn later(&self) {
        self.nudge(1);
    }

    /// Inserts a blank unit before `index` and selects it.
    fn insert_at(&self, index: usize) {
        let order = self.state.order.borrow().clone();
        if let Some(order) = album_pages::insert_at(&self.state.album(), &order, index, self.state.new_design.get()) {
            show_order(&self.state, order, &[index]);
        }
        self.list.set_focus();
    }

    /// Insert: a blank unit after the selection (`album_pages::insert_index`).
    fn insert(&self) {
        let order = self.state.order.borrow().clone();
        if let Some(index) = album_pages::insert_index(&self.state.album(), &order, &self.selection()) {
            self.insert_at(index);
        }
    }

    fn plus_clicked(&self) {
        let at = self.state.plus_at.get();
        hide_plus(&self.state);
        if let Some(at) = at {
            self.insert_at(at);
        }
    }

    /// Apply: hands the new order back (when it differs) and closes.
    fn apply(&self) {
        let order = self.state.order.borrow().clone();
        if album_pages::is_changed(&self.state.album(), &order) {
            *self.result.borrow_mut() = Some(order);
        }
        self.window.close();
    }

    fn cancel(&self) {
        self.window.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blank_bitmap() -> usize {
        unsafe {
            let screen = winapi::um::winuser::GetDC(std::ptr::null_mut());
            let bitmap = winapi::um::wingdi::CreateCompatibleBitmap(screen, THUMB_SIZE.0, THUMB_SIZE.1);
            winapi::um::winuser::ReleaseDC(std::ptr::null_mut(), screen);
            bitmap as usize
        }
    }

    #[test]
    fn the_list_shows_every_unit_and_a_move_keeps_the_moved_ones_selected() {
        use winapi::um::commctrl::LVM_GETITEMCOUNT;
        nwg::init().unwrap();
        let dialog = PagesDialog::build_ui(Default::default()).unwrap();
        dialog.window.set_visible(false);
        let album = AlbumRecord {
            id: 1,
            guid: "g".into(),
            collection_id: 1,
            name: "Trip".into(),
            paper_size: "A4".into(),
            orientation: "portrait".into(),
            margin_mm: 10.0,
            page_count: 7,
            page_limit: None,
            double_sided: true,
            current_page: 1,
            settings_locked: false,
            default_border_width_mm: 0.0,
            default_corner_radius_mm: 0.0,
            paper: None,
        };
        let state = dialog.state.clone();
        state.list.set(dialog.list.handle.hwnd().unwrap() as usize);
        *state.units.borrow_mut() = album_pages::units(&album);
        *state.order.borrow_mut() = album_pages::current_order(&album);
        *state.album.borrow_mut() = Some(album);
        let thumbnails = Thumbnails { units: (0..4).map(|_| blank_bitmap()).collect(), blank: blank_bitmap(), designs: vec![(42, "Grid".into(), blank_bitmap())] };
        *state.designs.borrow_mut() = vec![42];
        dialog.design_combo.set_collection(design_choices(&thumbnails.designs));
        let images = setup_list(state.list(), &thumbnails);
        fill_list(&state);
        let count = unsafe { winapi::um::winuser::SendMessageW(state.list(), LVM_GETITEMCOUNT, 0, 0) };
        assert_eq!(count, 4, "cover, 2-3, 4-5, 6-7");

        select(&state, &[3]);
        dialog.earlier();
        assert_eq!(selected(state.list()), [2]);
        assert_eq!(album_pages::captions(&state.album(), &state.order.borrow())[2], "Pages 4\u{2013}5");
        dialog.insert();
        assert_eq!(selected(state.list()), [3]);
        assert_eq!(state.order.borrow()[3], Slot::New(None));
        assert_eq!(dialog.design_combo.selection(), Some(0), "(No design)");

        // Choosing a design gives it to the selected new spread and to the next one inserted.
        dialog.design_combo.set_selection(Some(1));
        dialog.design_chosen();
        assert_eq!(state.order.borrow()[3], Slot::New(Some(42)));
        assert_eq!(state.image(&Slot::New(Some(42))), 5, "after the 4 units and the blank");
        dialog.insert();
        assert_eq!(state.order.borrow()[4], Slot::New(Some(42)));
        unsafe {
            winapi::um::commctrl::ImageList_Destroy(images as _);
        }
    }

    #[test]
    fn the_design_list_starts_with_no_design() {
        assert_eq!(design_choices(&[(1, "Grid".into(), 0)]), [NO_DESIGN, "Grid"]);
    }

    #[test]
    fn the_hint_names_what_moves() {
        assert!(hint_text(true).contains("spreads"));
        assert!(hint_text(false).contains("pages"));
    }
}

//! Set Time Correction's circle view: every camera (top-level directory) as a circle, the
//! master camera in the centre and the others around it, with a line between each pair of
//! cameras brought into relation (`time_correction::CameraLink`). Pick two cameras and Align
//! Selected opens the pair view (`time_correction_modal`) to choose a photo of the same moment in
//! each; Accepting there draws their line. Right-click a camera to make it the master, align it
//! with another, or remove one of its lines. OK returns the links and the chosen master for
//! `App` to store and apply; Cancel discards everything changed here.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;
use winapi::shared::windef::{HDC, HWND, RECT};

use crate::db::models::ImageRecord;
use crate::time_correction::{self, Camera, CameraLink, LinkCheck};
use crate::time_correction_modal;
use crate::ui_labels;

/// The dialog's client size.
const CLIENT: (i32, i32) = (760, 600);
const MARGIN: i32 = 12;
const BUTTON_HEIGHT: i32 = 28;
const BUTTON_WIDTH: i32 = 86;
const ALIGN_WIDTH: i32 = 140;
const BUTTON_GAP: i32 = 8;
const STATUS_HEIGHT: i32 = 20;
/// A camera circle's radius, in pixels.
const CIRCLE_RADIUS: i32 = 56;
/// How close to a line a click must be to pick it, in pixels.
const LINE_HIT: f64 = 6.0;
const CANVAS_HANDLER_ID: usize = 0x5054_0031;

/// What the circle view starts from: the photos (deleted ones already left out), where they live,
/// the stored thumbnails, and the project's links and chosen master.
pub struct CircleInput {
    pub images: Vec<ImageRecord>,
    pub source_dir: PathBuf,
    pub thumbs_path: Option<PathBuf>,
    pub links: Vec<CameraLink>,
    pub master: Option<Camera>,
}

/// OK's result: the links, and the chosen master (`None`: none chosen, the default applies).
pub type CircleResult = (Vec<CameraLink>, Option<Camera>);

/// Opens the circle view on its own thread (NWG allows one message loop per thread); `join()`
/// yields `Some` on OK, `None` on Cancel or close. `sender` is noticed when it closes.
pub fn open(input: CircleInput, sender: nwg::NoticeSender) -> thread::JoinHandle<Option<CircleResult>> {
    thread::spawn(move || {
        let dialog = CircleDialog::build_ui(Default::default()).expect("Failed to build the Set Time Correction dialog");
        crate::dark_mode::apply_title_bar(&dialog.window, crate::dark_mode::apps_use_dark_theme());
        *dialog.input.borrow_mut() = Some(input);
        time_correction_modal::dispatch();
        sender.notice();
        dialog.result.take()
    })
}

/// A camera context-menu command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MenuAction {
    SetMaster,
    AlignWith(usize),
    RemoveLink(usize),
}

/// The right-click menu for a camera: whether Set as Master applies, the cameras it can be aligned
/// with and those it has a line to — each `(label, camera index)`, the label numbered for its
/// mnemonic (`numbered`).
#[derive(Debug, Clone, PartialEq)]
struct CameraMenu {
    set_master: bool,
    align_with: Vec<(String, usize)>,
    remove_link: Vec<(String, usize)>,
}

/// The menu for camera `index` among `cameras`, with `links` and the master at `master`.
fn camera_menu(index: usize, cameras: &[(Camera, usize)], links: &[CameraLink], master: Option<usize>) -> CameraMenu {
    let camera = &cameras[index].0;
    let others: Vec<usize> = (0..cameras.len()).filter(|&i| i != index).collect();
    let linked: Vec<usize> =
        time_correction::linked_cameras(links, camera).into_iter().filter_map(|other| cameras.iter().position(|(c, _)| c == other)).collect();
    let label = |n: usize, i: usize| numbered(n, time_correction::camera_label(&cameras[i].0));
    CameraMenu {
        set_master: master != Some(index),
        align_with: others.iter().enumerate().map(|(n, &i)| (label(n, i), i)).collect(),
        remove_link: linked.iter().enumerate().map(|(n, &i)| (label(n, i), i)).collect(),
    }
}

/// A submenu item's text: numbered `&1` to `&9` (its mnemonic) for the first nine, the name
/// alone after that.
fn numbered(n: usize, name: &str) -> String {
    if n < 9 {
        format!("&{} {name}", n + 1)
    } else {
        name.to_string()
    }
}

/// The order cameras are placed in: the master first (the centre), then the rest as listed.
fn display_order(count: usize, master: Option<usize>) -> Vec<usize> {
    let mut order: Vec<usize> = master.into_iter().filter(|&m| m < count).collect();
    order.extend((0..count).filter(|&i| Some(i) != master));
    order
}

/// A key on the canvas: moving the focus between cameras, or selecting the focused one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CanvasKey {
    Previous,
    Next,
    Toggle,
}

/// The canvas's keys: Left/Up and Right/Down move the focus, Space selects. Enter and Escape are
/// the dialog's (OK/Align and Cancel), and Shift+F10/the Menu key open the context menu through
/// `WM_CONTEXTMENU`.
fn canvas_key(key: u32) -> Option<CanvasKey> {
    match key {
        nwg::keys::LEFT | nwg::keys::UP => Some(CanvasKey::Previous),
        nwg::keys::RIGHT | nwg::keys::DOWN => Some(CanvasKey::Next),
        nwg::keys::SPACE => Some(CanvasKey::Toggle),
        _ => None,
    }
}

/// Enter's meaning: Align Selected with two cameras selected, otherwise OK.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EnterAction {
    Align,
    Ok,
}

fn enter_action(selected: usize) -> EnterAction {
    if selected == 2 {
        EnterAction::Align
    } else {
        EnterAction::Ok
    }
}

/// `selected` after clicking camera `index`: a selected one is unselected; otherwise it's added,
/// the oldest pick giving way so at most two are selected.
fn toggled(selected: &[usize], index: usize) -> Vec<usize> {
    if selected.contains(&index) {
        return selected.iter().copied().filter(|&i| i != index).collect();
    }
    let mut out = selected.to_vec();
    out.push(index);
    if out.len() > 2 {
        out.remove(0);
    }
    out
}

/// The status line: what to do next, and how many cameras follow the master.
fn status_text(names: &[&str], following: usize, total: usize) -> String {
    let next = match names {
        [] => "Click two cameras (or the line between them), then click Align Selected.".to_string(),
        [one] => format!("{one} is selected; click a second camera."),
        [a, b, ..] => format!("{a} and {b} are selected; click Align Selected."),
    };
    format!("{next}   {following} of {total} cameras follow the master.")
}

/// A camera circle's third line: "Master", its correction to the master, or "Own clock" when no
/// line joins it to the master.
fn correction_text(is_master: bool, offset: Option<chrono::Duration>) -> String {
    match (is_master, offset) {
        (true, _) => "Master".to_string(),
        (false, Some(offset)) => time_correction::format_offset(offset),
        (false, None) => "Own clock".to_string(),
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Default, NwgUi)]
pub struct CircleDialog {
    input: RefCell<Option<CircleInput>>,
    images: RefCell<Vec<ImageRecord>>,
    source_dir: RefCell<PathBuf>,
    thumbs_path: RefCell<Option<PathBuf>>,
    /// Every camera with its photo count, most photos first (`time_correction::group_lanes`).
    cameras: RefCell<Vec<(Camera, usize)>>,
    links: RefCell<Vec<CameraLink>>,
    /// The master the user chose (`None`: the default, the camera with the most photos).
    chosen_master: RefCell<Option<Camera>>,
    /// The selected cameras (indices into `cameras`), oldest first, at most two.
    selected: RefCell<Vec<usize>>,
    /// The camera the keyboard focus ring is on.
    focus: Cell<usize>,
    /// The open pair view, while one is.
    pair: RefCell<Option<thread::JoinHandle<Option<CameraLink>>>>,
    /// The last context menu, kept alive while it's shown, with its commands by item.
    menu: RefCell<Option<(nwg::Menu, Vec<nwg::Menu>, Vec<(nwg::MenuItem, MenuAction)>)>>,
    menu_camera: Cell<usize>,
    /// The canvas fonts (`HFONT`s): normal and bold, from the system message font.
    fonts: Cell<(usize, usize)>,
    result: RefCell<Option<CircleResult>>,
    #[allow(dead_code)]
    canvas_handler: RefCell<Option<nwg::RawEventHandler>>,
    #[allow(dead_code)]
    event_handler: RefCell<Option<nwg::EventHandler>>,

    #[nwg_control(size: CLIENT, position: (300, 100), title: "Set Time Correction", flags: "WINDOW")]
    #[nwg_events(OnInit: [CircleDialog::init(RC_SELF)], OnWindowClose: [CircleDialog::exit])]
    window: nwg::Window,

    #[nwg_control(parent: window, flags: "VISIBLE", size: (100, 100), position: (0, 0))]
    canvas: nwg::Frame,

    #[nwg_control(parent: window, text: "")]
    status_label: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::TIME_LINKS_ALIGN)]
    #[nwg_events(OnButtonClick: [CircleDialog::align_selected])]
    align_button: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::TIME_LINKS_OK)]
    #[nwg_events(OnButtonClick: [CircleDialog::ok])]
    ok_button: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::TIME_LINKS_CANCEL)]
    #[nwg_events(OnButtonClick: [CircleDialog::cancel])]
    cancel_button: nwg::Button,

    /// Fired when the pair view closes.
    #[nwg_control]
    #[nwg_events(OnNotice: [CircleDialog::pair_closed])]
    pair_notice: nwg::Notice,
}

impl CircleDialog {
    fn init(dialog: &Rc<CircleDialog>) {
        let Some(input) = dialog.input.borrow_mut().take() else { return };
        let lanes = time_correction::group_lanes(input.images.clone());
        *dialog.cameras.borrow_mut() = lanes.iter().map(|lane| (lane.toplevel_dir.clone(), lane.photos.len())).collect();
        *dialog.images.borrow_mut() = input.images;
        *dialog.source_dir.borrow_mut() = input.source_dir;
        *dialog.thumbs_path.borrow_mut() = input.thumbs_path;
        *dialog.links.borrow_mut() = input.links;
        *dialog.chosen_master.borrow_mut() = input.master;
        dialog.focus.set(dialog.master_index().unwrap_or(0));
        dialog.build_fonts();
        dialog.lay_out();
        Self::bind(dialog);
        dialog.refresh();
        dialog.window.set_visible(true);
        unsafe {
            if let Some(hwnd) = dialog.canvas.handle.hwnd() {
                use winapi::um::winuser::{GetWindowLongW, SetFocus, SetWindowLongW, GWL_STYLE, WS_TABSTOP};
                SetWindowLongW(hwnd, GWL_STYLE, GetWindowLongW(hwnd, GWL_STYLE) | WS_TABSTOP as i32);
                SetFocus(hwnd);
            }
        }
    }

    /// The system message font, and a bold copy of it, for the camera names.
    fn build_fonts(&self) {
        use winapi::um::wingdi::{CreateFontIndirectW, FW_BOLD};
        use winapi::um::winuser::{SystemParametersInfoW, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS};
        unsafe {
            let mut metrics: NONCLIENTMETRICSW = std::mem::zeroed();
            metrics.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
            SystemParametersInfoW(SPI_GETNONCLIENTMETRICS, metrics.cbSize, &mut metrics as *mut _ as _, 0);
            let normal = CreateFontIndirectW(&metrics.lfMessageFont);
            let mut bold = metrics.lfMessageFont;
            bold.lfWeight = FW_BOLD;
            let bold = CreateFontIndirectW(&bold);
            self.fonts.set((normal as usize, bold as usize));
        }
    }

    /// Places the controls: the canvas filling the top, the status line under it, Align Selected
    /// at the left of the button row and OK/Cancel at its right; the window centred on the screen.
    fn lay_out(&self) {
        let (w, h) = CLIENT;
        let buttons_y = h - MARGIN - BUTTON_HEIGHT;
        let status_y = buttons_y - BUTTON_GAP - STATUS_HEIGHT;
        let canvas_h = status_y - BUTTON_GAP - MARGIN;
        self.canvas.set_position(MARGIN, MARGIN);
        self.canvas.set_size((w - 2 * MARGIN) as u32, canvas_h as u32);
        self.status_label.set_position(MARGIN, status_y);
        self.status_label.set_size((w - 2 * MARGIN) as u32, STATUS_HEIGHT as u32);
        self.align_button.set_position(MARGIN, buttons_y);
        self.align_button.set_size(ALIGN_WIDTH as u32, BUTTON_HEIGHT as u32);
        self.cancel_button.set_position(w - MARGIN - BUTTON_WIDTH, buttons_y);
        self.cancel_button.set_size(BUTTON_WIDTH as u32, BUTTON_HEIGHT as u32);
        self.ok_button.set_position(w - MARGIN - 2 * BUTTON_WIDTH - BUTTON_GAP, buttons_y);
        self.ok_button.set_size(BUTTON_WIDTH as u32, BUTTON_HEIGHT as u32);
        self.window.set_size(w as u32, h as u32);

        use winapi::um::winuser::{SystemParametersInfoW, SPI_GETWORKAREA};
        let mut area = RECT { left: 0, top: 0, right: 1280, bottom: 720 };
        unsafe {
            SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut _ as _, 0);
        }
        let left = area.left + ((area.right - area.left - w) / 2).max(0);
        let top = area.top + ((area.bottom - area.top - h - 40) / 2).max(0);
        self.window.set_position(left, top);
    }

    /// Binds the canvas (painting, mouse, keys, context menu) and the dialog's Enter/Escape and
    /// context-menu commands.
    fn bind(dialog: &Rc<CircleDialog>) {
        use winapi::um::winuser::{
            DLGC_WANTARROWS, DLGC_WANTCHARS, WM_CONTEXTMENU, WM_ERASEBKGND, WM_GETDLGCODE, WM_KEYDOWN, WM_KILLFOCUS, WM_LBUTTONDOWN, WM_PAINT,
            WM_SETFOCUS, WM_SIZE,
        };
        let weak = Rc::downgrade(dialog);
        let handler = nwg::bind_raw_event_handler(&dialog.canvas.handle, CANVAS_HANDLER_ID, move |hwnd, msg, w, l| {
            let dialog = weak.upgrade()?;
            match msg {
                WM_PAINT => {
                    dialog.paint(hwnd);
                    Some(0)
                }
                WM_ERASEBKGND => Some(1),
                WM_GETDLGCODE => Some((DLGC_WANTARROWS | DLGC_WANTCHARS) as isize),
                WM_SETFOCUS | WM_KILLFOCUS | WM_SIZE => {
                    dialog.redraw();
                    None
                }
                WM_LBUTTONDOWN => {
                    unsafe {
                        winapi::um::winuser::SetFocus(hwnd);
                    }
                    let point = ((l & 0xFFFF) as u16 as i16 as i32, ((l >> 16) & 0xFFFF) as u16 as i16 as i32);
                    dialog.clicked(point);
                    Some(0)
                }
                WM_KEYDOWN => {
                    let key = canvas_key(w as u32)?;
                    dialog.canvas_key(key);
                    Some(0)
                }
                WM_CONTEXTMENU => {
                    dialog.context_menu(l);
                    Some(0)
                }
                _ => None,
            }
        })
        .expect("Failed to bind the Set Time Correction canvas");
        *dialog.canvas_handler.borrow_mut() = Some(handler);

        let weak = Rc::downgrade(dialog);
        let events = nwg::full_bind_event_handler(&dialog.window.handle, move |evt, data, handle| {
            let Some(dialog) = weak.upgrade() else { return };
            match evt {
                nwg::Event::OnKeyPress => match data.on_key() {
                    // Enter on a focused button presses it, as Windows does; elsewhere it's OK,
                    // or Align Selected while two cameras are selected.
                    nwg::keys::RETURN if handle == dialog.cancel_button.handle => dialog.cancel(),
                    nwg::keys::RETURN if handle == dialog.align_button.handle => dialog.align_selected(),
                    nwg::keys::RETURN if handle == dialog.ok_button.handle => dialog.ok(),
                    nwg::keys::RETURN => match enter_action(dialog.selected.borrow().len()) {
                        EnterAction::Align => dialog.align_selected(),
                        EnterAction::Ok => dialog.ok(),
                    },
                    nwg::keys::ESCAPE => dialog.cancel(),
                    _ => {}
                },
                nwg::Event::OnMenuItemSelected => {
                    let action = dialog.menu.borrow().as_ref().and_then(|(_, _, items)| items.iter().find(|(item, _)| item.handle == handle).map(|(_, a)| *a));
                    if let Some(action) = action {
                        dialog.menu_command(action);
                    }
                }
                _ => {}
            }
        });
        *dialog.event_handler.borrow_mut() = Some(events);
    }

    // ---- State ----

    fn master_index(&self) -> Option<usize> {
        let cameras = self.cameras.borrow();
        let master = time_correction::effective_master(self.chosen_master.borrow().as_ref(), &cameras)?;
        cameras.iter().position(|(camera, _)| *camera == master)
    }

    /// Each camera's correction to the master (`None`: own clock), in `cameras` order.
    fn offsets(&self) -> Vec<Option<chrono::Duration>> {
        let cameras = self.cameras.borrow();
        let Some(master) = self.master_index() else { return vec![None; cameras.len()] };
        let list: Vec<Camera> = cameras.iter().map(|(c, _)| c.clone()).collect();
        time_correction::camera_offsets(&cameras[master].0, &list, &self.links.borrow()).into_iter().map(|(_, o)| o).collect()
    }

    /// Each camera's centre on a canvas of `size`, in `cameras` order.
    fn positions(&self, size: (i32, i32)) -> Vec<(i32, i32)> {
        let count = self.cameras.borrow().len();
        let order = display_order(count, self.master_index());
        let points = time_correction::circle_layout(count.saturating_sub(1), size, CIRCLE_RADIUS);
        let mut positions = vec![(0, 0); count];
        for (slot, &camera) in order.iter().enumerate() {
            positions[camera] = points[slot];
        }
        positions
    }

    fn canvas_size(&self) -> (i32, i32) {
        let (w, h) = self.canvas.size();
        (w as i32, h as i32)
    }

    fn camera_index(&self, camera: &Camera) -> Option<usize> {
        self.cameras.borrow().iter().position(|(c, _)| c == camera)
    }

    /// Redraws the canvas and updates the status line and Align Selected.
    fn refresh(&self) {
        let cameras = self.cameras.borrow();
        let selected = self.selected.borrow();
        let names: Vec<&str> = selected.iter().map(|&i| time_correction::camera_label(&cameras[i].0)).collect();
        let following = self.offsets().iter().filter(|o| o.is_some()).count();
        self.status_label.set_text(&status_text(&names, following, cameras.len()));
        self.align_button.set_enabled(selected.len() == 2);
        drop((cameras, selected));
        self.redraw();
    }

    fn redraw(&self) {
        if let Some(hwnd) = self.canvas.handle.hwnd() {
            unsafe {
                winapi::um::winuser::InvalidateRect(hwnd, std::ptr::null(), 0);
            }
        }
    }

    // ---- Mouse and keys ----

    /// A click on the canvas: on a camera toggles its selection; on a line selects its two
    /// cameras; elsewhere clears the selection.
    fn clicked(&self, point: (i32, i32)) {
        let positions = self.positions(self.canvas_size());
        if let Some(index) = time_correction::camera_at(point, &positions, CIRCLE_RADIUS) {
            self.focus.set(index);
            let next = toggled(&self.selected.borrow(), index);
            *self.selected.borrow_mut() = next;
        } else {
            let line = self.links.borrow().iter().find_map(|link| {
                let (a, b) = (self.camera_index(&link.a)?, self.camera_index(&link.b)?);
                (time_correction::distance_to_segment(point, positions[a], positions[b]) <= LINE_HIT).then_some((a, b))
            });
            *self.selected.borrow_mut() = line.map(|(a, b)| vec![a, b]).unwrap_or_default();
        }
        self.refresh();
    }

    fn canvas_key(&self, key: CanvasKey) {
        let count = self.cameras.borrow().len();
        if count == 0 {
            return;
        }
        let order = display_order(count, self.master_index());
        let at = order.iter().position(|&i| i == self.focus.get()).unwrap_or(0);
        match key {
            CanvasKey::Previous => self.focus.set(order[(at + count - 1) % count]),
            CanvasKey::Next => self.focus.set(order[(at + 1) % count]),
            CanvasKey::Toggle => {
                let next = toggled(&self.selected.borrow(), self.focus.get());
                *self.selected.borrow_mut() = next;
            }
        }
        self.refresh();
    }

    /// `WM_CONTEXTMENU`: from the mouse (`l` holds the screen point) for the camera under it, or
    /// from the keyboard (`l` is -1) for the focused camera.
    fn context_menu(&self, l: isize) {
        let positions = self.positions(self.canvas_size());
        let Some(hwnd) = self.canvas.handle.hwnd() else { return };
        let (index, screen) = if l == -1 {
            let index = self.focus.get();
            let Some(&(x, y)) = positions.get(index) else { return };
            let mut point = winapi::shared::windef::POINT { x, y };
            unsafe {
                winapi::um::winuser::ClientToScreen(hwnd, &mut point);
            }
            (index, (point.x, point.y))
        } else {
            let screen = ((l & 0xFFFF) as u16 as i16 as i32, ((l >> 16) & 0xFFFF) as u16 as i16 as i32);
            let mut point = winapi::shared::windef::POINT { x: screen.0, y: screen.1 };
            unsafe {
                winapi::um::winuser::ScreenToClient(hwnd, &mut point);
            }
            let Some(index) = time_correction::camera_at((point.x, point.y), &positions, CIRCLE_RADIUS) else { return };
            (index, screen)
        };
        self.focus.set(index);
        self.redraw();
        self.show_menu(index, screen);
    }

    /// Builds and shows camera `index`'s context menu (`camera_menu`) at the screen point.
    fn show_menu(&self, index: usize, screen: (i32, i32)) {
        let shape = camera_menu(index, &self.cameras.borrow(), &self.links.borrow(), self.master_index());
        // The previous menu goes first, so its items are gone before new ones are made.
        self.menu.borrow_mut().take();
        let mut popup = nwg::Menu::default();
        if nwg::Menu::builder().popup(true).parent(&self.window).build(&mut popup).is_err() {
            return;
        }
        let mut items = Vec::new();
        let mut submenus = Vec::new();
        let mut item = |parent: &nwg::Menu, text: &str, enabled: bool, action: MenuAction| {
            let mut built = nwg::MenuItem::default();
            if nwg::MenuItem::builder().text(text).disabled(!enabled).parent(parent).build(&mut built).is_ok() {
                items.push((built, action));
            }
        };
        item(&popup, ui_labels::TIME_LINKS_SET_MASTER, shape.set_master, MenuAction::SetMaster);
        for (title, entries, make) in [
            (ui_labels::TIME_LINKS_ALIGN_WITH, &shape.align_with, MenuAction::AlignWith as fn(usize) -> MenuAction),
            (ui_labels::TIME_LINKS_REMOVE_LINK, &shape.remove_link, MenuAction::RemoveLink as fn(usize) -> MenuAction),
        ] {
            let mut submenu = nwg::Menu::default();
            if nwg::Menu::builder().text(title).disabled(entries.is_empty()).parent(&popup).build(&mut submenu).is_err() {
                continue;
            }
            for (label, other) in entries {
                item(&submenu, label, true, make(*other));
            }
            submenus.push(submenu);
        }
        self.menu_camera.set(index);
        popup.popup(screen.0, screen.1);
        *self.menu.borrow_mut() = Some((popup, submenus, items));
    }

    fn menu_command(&self, action: MenuAction) {
        let index = self.menu_camera.get();
        let Some(camera) = self.cameras.borrow().get(index).map(|(c, _)| c.clone()) else { return };
        match action {
            MenuAction::SetMaster => {
                *self.chosen_master.borrow_mut() = Some(camera);
                self.refresh();
            }
            MenuAction::AlignWith(other) => {
                *self.selected.borrow_mut() = vec![index, other];
                self.refresh();
                self.align(index, other);
            }
            MenuAction::RemoveLink(other) => {
                let Some(other) = self.cameras.borrow().get(other).map(|(c, _)| c.clone()) else { return };
                let next = time_correction::remove_link(&self.links.borrow(), &camera, &other);
                *self.links.borrow_mut() = next;
                self.refresh();
            }
        }
    }

    // ---- Aligning ----

    fn align_selected(&self) {
        let selected = self.selected.borrow().clone();
        if let [a, b] = selected[..] {
            self.align(a, b);
        }
    }

    /// Opens the pair view for cameras `a` and `b` — unless they're already related through other
    /// cameras, which a direct line would contradict.
    fn align(&self, a: usize, b: usize) {
        if self.pair.borrow().is_some() {
            return;
        }
        let (camera_a, camera_b) = {
            let cameras = self.cameras.borrow();
            (cameras[a].0.clone(), cameras[b].0.clone())
        };
        let links = self.links.borrow().clone();
        if let LinkCheck::Loop(via) = time_correction::link_check(&links, &camera_a, &camera_b) {
            nwg::modal_info_message(&self.window, "Set Time Correction", &time_correction::loop_message(&camera_a, &camera_b, &via));
            return;
        }
        let images: Vec<ImageRecord> =
            self.images.borrow().iter().filter(|i| i.toplevel_dir == camera_a || i.toplevel_dir == camera_b).cloned().collect();
        let existing = links.iter().find(|l| l.joins(&camera_a, &camera_b)).cloned();
        let handle = time_correction_modal::open(
            images,
            self.source_dir.borrow().clone(),
            self.thumbs_path.borrow().clone(),
            existing,
            self.pair_notice.sender(),
        );
        *self.pair.borrow_mut() = Some(handle);
        self.window.set_enabled(false);
    }

    /// The pair view closed: an accepted alignment becomes (or replaces) the pair's line.
    fn pair_closed(&self) {
        let Some(handle) = self.pair.borrow_mut().take() else { return };
        self.window.set_enabled(true);
        if let Some(hwnd) = self.window.handle.hwnd() {
            unsafe {
                winapi::um::winuser::SetForegroundWindow(hwnd);
            }
        }
        if let Ok(Some(link)) = handle.join() {
            let next = time_correction::with_link(&self.links.borrow(), link);
            *self.links.borrow_mut() = next;
            self.selected.borrow_mut().clear();
        }
        self.refresh();
    }

    fn ok(&self) {
        *self.result.borrow_mut() = Some((self.links.borrow().clone(), self.chosen_master.borrow().clone()));
        self.window.close();
    }

    fn cancel(&self) {
        self.window.close();
    }

    fn exit(&self) {
        let (normal, bold) = self.fonts.get();
        unsafe {
            for font in [normal, bold] {
                if font != 0 {
                    winapi::um::wingdi::DeleteObject(font as _);
                }
            }
        }
        nwg::stop_thread_dispatch();
    }

    // ---- Painting ----

    fn paint(&self, hwnd: HWND) {
        use winapi::um::wingdi::{BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, SelectObject, SRCCOPY};
        use winapi::um::winuser::{BeginPaint, EndPaint, GetClientRect, PAINTSTRUCT};
        unsafe {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut client: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut client);
            let (w, h) = (client.right.max(1), client.bottom.max(1));
            let mem = CreateCompatibleDC(hdc);
            let bitmap = CreateCompatibleBitmap(hdc, w, h);
            let old = SelectObject(mem, bitmap as _);
            let focused = winapi::um::winuser::GetFocus() == hwnd;
            self.draw(mem, (w, h), focused);
            BitBlt(hdc, 0, 0, w, h, mem, 0, 0, SRCCOPY);
            SelectObject(mem, old);
            DeleteObject(bitmap as _);
            DeleteDC(mem);
            EndPaint(hwnd, &ps);
        }
    }

    /// Draws the lines between linked cameras, then each camera's circle — its name, photo count
    /// and correction to the master; the master with a thick ring, selected cameras in the
    /// highlight colour — and the focus ring when the canvas has the keyboard focus.
    fn draw(&self, dc: HDC, size: (i32, i32), focused: bool) {
        use winapi::um::wingdi::{CreatePen, CreateSolidBrush, DeleteObject, Ellipse, LineTo, MoveToEx, SelectObject, SetBkMode, SetTextColor, PS_SOLID, TRANSPARENT};
        use winapi::um::winuser::{
            DrawFocusRect, DrawTextW, FillRect, GetSysColor, GetSysColorBrush, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW,
            COLOR_WINDOWTEXT, DT_CENTER, DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER,
        };
        let (w, h) = size;
        let cameras = self.cameras.borrow();
        let positions = self.positions(size);
        let master = self.master_index();
        let offsets = self.offsets();
        let selected = self.selected.borrow();
        let (normal_font, bold_font) = self.fonts.get();
        unsafe {
            FillRect(dc, &RECT { left: 0, top: 0, right: w, bottom: h }, GetSysColorBrush(COLOR_WINDOW));
            SetBkMode(dc, TRANSPARENT as i32);
            let text = |text: &str, rect: RECT, font: usize, color: u32| {
                let old = SelectObject(dc, font as _);
                SetTextColor(dc, GetSysColor(color as i32));
                let mut rect = rect;
                let wide = wide(text);
                DrawTextW(dc, wide.as_ptr(), -1, &mut rect, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
                SelectObject(dc, old);
            };
            if cameras.is_empty() {
                text("No dated photos to align yet: scan and run Generate MetaData first.", RECT { left: 0, top: 0, right: w, bottom: h }, normal_font, COLOR_GRAYTEXT as u32);
                return;
            }

            let line_pen = CreatePen(PS_SOLID as i32, 3, GetSysColor(COLOR_WINDOWTEXT));
            let old_pen = SelectObject(dc, line_pen as _);
            for link in self.links.borrow().iter() {
                let (Some(a), Some(b)) = (self.camera_index(&link.a), self.camera_index(&link.b)) else { continue };
                MoveToEx(dc, positions[a].0, positions[a].1, std::ptr::null_mut());
                LineTo(dc, positions[b].0, positions[b].1);
            }
            SelectObject(dc, old_pen);
            DeleteObject(line_pen as _);

            for (index, (camera, count)) in cameras.iter().enumerate() {
                let (x, y) = positions[index];
                let is_master = master == Some(index);
                let is_selected = selected.contains(&index);
                let pen = CreatePen(PS_SOLID as i32, if is_master { 4 } else { 1 }, GetSysColor(COLOR_WINDOWTEXT));
                let brush = CreateSolidBrush(GetSysColor(if is_selected { COLOR_HIGHLIGHT } else { COLOR_WINDOW }));
                let (old_pen, old_brush) = (SelectObject(dc, pen as _), SelectObject(dc, brush as _));
                Ellipse(dc, x - CIRCLE_RADIUS, y - CIRCLE_RADIUS, x + CIRCLE_RADIUS, y + CIRCLE_RADIUS);
                SelectObject(dc, old_pen);
                SelectObject(dc, old_brush);
                DeleteObject(pen as _);
                DeleteObject(brush as _);

                let offset = offsets.get(index).copied().flatten();
                let color = if is_selected {
                    COLOR_HIGHLIGHTTEXT
                } else if offset.is_none() {
                    COLOR_GRAYTEXT
                } else {
                    COLOR_WINDOWTEXT
                } as u32;
                let row = |line: i32| RECT { left: x - CIRCLE_RADIUS + 6, top: y - 30 + line * 20, right: x + CIRCLE_RADIUS - 6, bottom: y - 10 + line * 20 };
                text(time_correction::camera_label(camera), row(0), bold_font, color);
                text(&format!("{count} photo{}", if *count == 1 { "" } else { "s" }), row(1), normal_font, color);
                text(&correction_text(is_master, offset), row(2), normal_font, color);

                if focused && index == self.focus.get() {
                    let r = CIRCLE_RADIUS + 5;
                    DrawFocusRect(dc, &RECT { left: x - r, top: y - r, right: x + r, bottom: y + r });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cameras() -> Vec<(Camera, usize)> {
        vec![(Some("50D".into()), 10), (Some("350D".into()), 8), (Some("Pixel7".into()), 3)]
    }

    fn link(a: &str, b: &str) -> CameraLink {
        CameraLink { a: Some(a.into()), b: Some(b.into()), key_a: String::new(), key_b: String::new(), offset: chrono::Duration::zero() }
    }

    #[test]
    fn a_cameras_menu_offers_master_alignment_and_its_own_lines() {
        let links = vec![link("350D", "50D")];
        let menu = camera_menu(0, &cameras(), &links, Some(0));
        assert!(!menu.set_master, "it is already the master");
        assert_eq!(menu.align_with, vec![("&1 350D".to_string(), 1), ("&2 Pixel7".to_string(), 2)]);
        assert_eq!(menu.remove_link, vec![("&1 350D".to_string(), 1)]);
        let menu = camera_menu(2, &cameras(), &links, Some(0));
        assert!(menu.set_master);
        assert!(menu.remove_link.is_empty());
        assert_eq!(numbered(9, "Ten"), "Ten", "only the first nine get a number");
    }

    #[test]
    fn the_master_is_placed_first_then_the_rest_in_order() {
        assert_eq!(display_order(3, Some(2)), vec![2, 0, 1]);
        assert_eq!(display_order(3, None), vec![0, 1, 2]);
        assert_eq!(display_order(0, Some(0)), Vec::<usize>::new());
    }

    #[test]
    fn clicking_cameras_keeps_at_most_two_selected() {
        assert_eq!(toggled(&[], 1), vec![1]);
        assert_eq!(toggled(&[1], 2), vec![1, 2]);
        assert_eq!(toggled(&[1, 2], 0), vec![2, 0], "the oldest pick gives way");
        assert_eq!(toggled(&[1, 2], 1), vec![2], "clicking a selected camera unselects it");
    }

    #[test]
    fn keys_move_the_focus_select_and_enter_aligns_or_closes() {
        assert_eq!(canvas_key(nwg::keys::LEFT), Some(CanvasKey::Previous));
        assert_eq!(canvas_key(nwg::keys::DOWN), Some(CanvasKey::Next));
        assert_eq!(canvas_key(nwg::keys::SPACE), Some(CanvasKey::Toggle));
        assert_eq!(canvas_key(nwg::keys::RETURN), None, "Enter is the dialog's");
        assert_eq!(enter_action(2), EnterAction::Align);
        assert_eq!(enter_action(1), EnterAction::Ok);
    }

    #[test]
    fn the_status_line_says_what_to_do_next() {
        assert!(status_text(&[], 1, 3).starts_with("Click two cameras"));
        assert!(status_text(&["50D"], 1, 3).starts_with("50D is selected"));
        assert!(status_text(&["50D", "350D"], 2, 3).contains("click Align Selected.   2 of 3 cameras follow the master."));
        assert_eq!(correction_text(true, None), "Master");
        assert_eq!(correction_text(false, Some(chrono::Duration::seconds(-65))), "-00:01:05");
        assert_eq!(correction_text(false, None), "Own clock");
    }
}

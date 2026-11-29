//! Docking the Image Viewer into the main window and popping it out again — a simplified,
//! Visual-Studio-like dock built only from documented Win32 pieces, since neither Win32 nor
//! NWG has a docking manager: `SetParent` plus a child/overlapped style switch to move the
//! window in and out, `WM_MOVING`/`WM_EXITSIZEMOVE` (watched by the viewer) to drag it back in,
//! and a plain semi-transparent layered window as the drop preview. The decisions are pure
//! functions so they can be unit-tested; the Win32 glue below them stays thin.

use winapi::shared::windef::{HMENU, HWND, RECT};
use winapi::um::winuser::{
    WS_CAPTION, WS_CHILD, WS_CLIPSIBLINGS, WS_MAXIMIZE, WS_MAXIMIZEBOX, WS_MINIMIZE, WS_MINIMIZEBOX, WS_POPUP,
    WS_SYSMENU, WS_THICKFRAME,
};

/// The frame bits a floating viewer has and a docked one drops (`WS_OVERLAPPEDWINDOW` minus
/// `WS_OVERLAPPED`, which is zero).
const FRAME_BITS: u32 = WS_CAPTION | WS_THICKFRAME | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX;

/// The default size of the viewer the first time it pops out.
pub const DEFAULT_FLOAT_SIZE: (i32, i32) = (1000, 750);

/// The window style for a docked (child) viewer, from its floating style: no caption/frame,
/// never minimized/maximized, `WS_CHILD` instead of `WS_POPUP`.
pub fn docked_style(style: u32) -> u32 {
    (style & !(FRAME_BITS | WS_POPUP | WS_MINIMIZE | WS_MAXIMIZE)) | WS_CHILD | WS_CLIPSIBLINGS
}

/// The window style for a floating viewer, from its docked style: a normal overlapped window
/// with caption, sizing frame, system menu and minimize/maximize boxes.
pub fn floating_style(style: u32) -> u32 {
    (style & !(WS_CHILD | WS_CLIPSIBLINGS)) | FRAME_BITS
}

/// Whether releasing a drag with the cursor at `cursor` (screen coordinates) should dock the
/// viewer into `dock_rect`. Holding Ctrl while dragging suppresses docking, as in Visual Studio.
pub fn is_dock_target(cursor: (i32, i32), dock_rect: RECT, ctrl_down: bool) -> bool {
    !ctrl_down
        && dock_rect.right > dock_rect.left
        && dock_rect.bottom > dock_rect.top
        && cursor.0 >= dock_rect.left
        && cursor.0 < dock_rect.right
        && cursor.1 >= dock_rect.top
        && cursor.1 < dock_rect.bottom
}

/// The screen area the docked viewer occupies (and that a drag must hover to dock): the main
/// window's body, minus the Library pane while it is shown.
pub fn dock_rect(body: RECT, library: Option<RECT>) -> RECT {
    match library {
        Some(library) => RECT { left: library.right.max(body.left), ..body },
        None => body,
    }
}

/// Where a docked document's merged menu (`&Image` for the viewer, `&Album` for an album) goes
/// in a menu bar of `top_level_count` menus: just before the last one (Help), as Windows'
/// menu-merging convention places document menus.
pub fn document_menu_position(top_level_count: u32) -> u32 {
    top_level_count.saturating_sub(1)
}

/// The documents that can dock into the main window. They share one dock host and only one is
/// docked and showing at a time; the other stays alive (hidden, or floating) meanwhile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DockedDoc {
    Viewer,
    Album,
}

/// The docked document to hide when `showing` is about to be shown docked: whichever other one
/// is showing in the dock host right now, if any.
pub fn docked_doc_to_hide(currently_shown: Option<DockedDoc>, showing: DockedDoc) -> Option<DockedDoc> {
    currently_shown.filter(|&doc| doc != showing)
}

/// What the dock host shows after `closing` closes or floats: nothing if it was the one
/// showing, otherwise whatever was showing before.
pub fn dock_after_closing(currently_shown: Option<DockedDoc>, closing: DockedDoc) -> Option<DockedDoc> {
    currently_shown.filter(|&doc| doc != closing)
}

/// The main window's title while a viewer is docked: Windows' "document - application" order.
pub fn docked_window_title(viewer_title: &str, app_title: &str) -> String {
    if viewer_title.is_empty() {
        app_title.to_string()
    } else {
        format!("{viewer_title} - {app_title}")
    }
}

/// Where a floating viewer appears the first time it pops out: `size`, centered over `owner`.
pub fn centered_rect(owner: RECT, size: (i32, i32)) -> RECT {
    let left = owner.left + ((owner.right - owner.left) - size.0) / 2;
    let top = owner.top + ((owner.bottom - owner.top) - size.1) / 2;
    RECT { left, top, right: left + size.0, bottom: top + size.1 }
}

/// Moves `viewer` into `host` as a child filling it. Detaches and returns the viewer's menu bar
/// (a child window can't have one) so `float` can put it back.
pub fn dock(viewer: HWND, host: HWND) -> HMENU {
    use winapi::um::winuser::{
        GetClientRect, GetMenu, GetWindowLongW, SetMenu, SetParent, SetWindowLongW, SetWindowPos, GWL_STYLE,
        SWP_FRAMECHANGED, SWP_NOZORDER, SWP_SHOWWINDOW,
    };
    unsafe {
        let menu = GetMenu(viewer);
        SetMenu(viewer, std::ptr::null_mut());
        // Per `SetParent`'s documentation: switch WS_POPUP to WS_CHILD *before* re-parenting.
        let style = GetWindowLongW(viewer, GWL_STYLE) as u32;
        SetWindowLongW(viewer, GWL_STYLE, docked_style(style) as i32);
        SetParent(viewer, host);
        let mut area: RECT = std::mem::zeroed();
        GetClientRect(host, &mut area);
        SetWindowPos(
            viewer,
            std::ptr::null_mut(),
            0,
            0,
            area.right,
            area.bottom,
            SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        );
        menu
    }
}

/// Makes `viewer` a floating top-level window again, owned by `owner` (so it stays above the
/// main window and minimizes with it), with `menu` re-attached, at `rect`.
pub fn float(viewer: HWND, owner: HWND, menu: HMENU, rect: RECT) {
    use winapi::um::winuser::{
        DrawMenuBar, GetWindowLongW, SetForegroundWindow, SetMenu, SetParent, SetWindowLongPtrW, SetWindowLongW,
        SetWindowPos, GWLP_HWNDPARENT, GWL_STYLE, SWP_FRAMECHANGED, SWP_NOZORDER, SWP_SHOWWINDOW,
    };
    unsafe {
        // Per `SetParent`'s documentation: re-parent to the desktop first, then restyle.
        SetParent(viewer, std::ptr::null_mut());
        let style = GetWindowLongW(viewer, GWL_STYLE) as u32;
        SetWindowLongW(viewer, GWL_STYLE, floating_style(style) as i32);
        SetWindowLongPtrW(viewer, GWLP_HWNDPARENT, owner as isize);
        if !menu.is_null() {
            SetMenu(viewer, menu);
            DrawMenuBar(viewer);
        }
        SetWindowPos(
            viewer,
            std::ptr::null_mut(),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOZORDER | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
        );
        SetForegroundWindow(viewer);
    }
}

/// A window's rectangle in screen coordinates (zeroed if `hwnd` is invalid).
pub fn window_rect(hwnd: HWND) -> RECT {
    let mut rect: RECT = unsafe { std::mem::zeroed() };
    unsafe {
        winapi::um::winuser::GetWindowRect(hwnd, &mut rect);
    }
    rect
}

/// The drop preview shown while a floating viewer is dragged over the dock area: a borderless,
/// click-through, never-activated layered window filled with the system highlight color at
/// about 30% opacity, kept just below the dragged window — the same look as Windows' own Snap
/// preview.
pub struct DockPreview {
    hwnd: HWND,
}

impl DockPreview {
    const CLASS: &'static str = "PhotoMaticDockPreview";
    const ALPHA: u8 = 80;

    pub fn new() -> Option<DockPreview> {
        use winapi::um::libloaderapi::GetModuleHandleW;
        use winapi::um::winuser::{
            CreateWindowExW, DefWindowProcW, RegisterClassExW, SetLayeredWindowAttributes, COLOR_HIGHLIGHT, LWA_ALPHA,
            WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT,
            WS_POPUP,
        };
        let class = wide(Self::CLASS);
        unsafe {
            let instance = GetModuleHandleW(std::ptr::null());
            let mut wc: WNDCLASSEXW = std::mem::zeroed();
            wc.cbSize = std::mem::size_of::<WNDCLASSEXW>() as u32;
            wc.lpfnWndProc = Some(DefWindowProcW);
            wc.hInstance = instance;
            wc.hbrBackground = (COLOR_HIGHLIGHT + 1) as usize as _;
            wc.lpszClassName = class.as_ptr();
            // Fails harmlessly with "class already exists" on a second preview.
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                instance,
                std::ptr::null_mut(),
            );
            if hwnd.is_null() {
                return None;
            }
            SetLayeredWindowAttributes(hwnd, 0, Self::ALPHA, LWA_ALPHA);
            Some(DockPreview { hwnd })
        }
    }

    /// Shows the preview over `rect` (screen coordinates), just below `dragged` in the z-order
    /// (so the window being dragged isn't tinted), or hides it for `None`.
    pub fn show(&self, rect: Option<RECT>, dragged: HWND) {
        use winapi::um::winuser::{SetWindowPos, ShowWindow, SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE};
        unsafe {
            match rect {
                Some(r) => {
                    SetWindowPos(
                        self.hwnd,
                        dragged,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOACTIVATE | SWP_SHOWWINDOW,
                    );
                }
                None => {
                    ShowWindow(self.hwnd, SW_HIDE);
                }
            }
        }
    }
}

impl Drop for DockPreview {
    fn drop(&mut self) {
        unsafe {
            winapi::um::winuser::DestroyWindow(self.hwnd);
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use winapi::um::winuser::{WS_CLIPCHILDREN, WS_VISIBLE};

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn docked_style_is_a_frameless_child() {
        let floating = WS_POPUP | FRAME_BITS | WS_VISIBLE | WS_CLIPCHILDREN | WS_MAXIMIZE;
        let docked = docked_style(floating);
        assert_eq!(docked & WS_CHILD, WS_CHILD);
        assert_eq!(docked & (FRAME_BITS | WS_POPUP | WS_MAXIMIZE), 0);
        assert_eq!(docked & (WS_VISIBLE | WS_CLIPCHILDREN), WS_VISIBLE | WS_CLIPCHILDREN);
    }

    #[test]
    fn floating_style_round_trips_to_an_overlapped_window() {
        let original = FRAME_BITS | WS_VISIBLE | WS_CLIPCHILDREN;
        assert_eq!(floating_style(docked_style(original)), original);
    }

    #[test]
    fn dock_target_needs_the_cursor_inside_the_rect() {
        let area = rect(100, 100, 500, 400);
        assert!(is_dock_target((100, 100), area, false));
        assert!(is_dock_target((499, 399), area, false));
        assert!(!is_dock_target((500, 200), area, false));
        assert!(!is_dock_target((50, 200), area, false));
    }

    #[test]
    fn holding_ctrl_suppresses_docking() {
        assert!(!is_dock_target((200, 200), rect(100, 100, 500, 400), true));
    }

    #[test]
    fn an_empty_dock_rect_never_docks() {
        assert!(!is_dock_target((0, 0), rect(0, 0, 0, 0), false));
    }

    #[test]
    fn dock_rect_excludes_a_shown_library_pane() {
        let body = rect(0, 50, 1000, 700);
        assert_eq!(dock_rect(body, None).left, 0);
        let docked = dock_rect(body, Some(rect(0, 50, 300, 700)));
        assert_eq!((docked.left, docked.top, docked.right, docked.bottom), (300, 50, 1000, 700));
    }

    #[test]
    fn document_menu_goes_before_help() {
        assert_eq!(document_menu_position(5), 4);
        assert_eq!(document_menu_position(0), 0);
    }

    #[test]
    fn showing_one_document_docked_hides_the_other() {
        assert_eq!(docked_doc_to_hide(Some(DockedDoc::Viewer), DockedDoc::Album), Some(DockedDoc::Viewer));
        assert_eq!(docked_doc_to_hide(Some(DockedDoc::Album), DockedDoc::Viewer), Some(DockedDoc::Album));
    }

    #[test]
    fn showing_the_document_already_docked_hides_nothing() {
        assert_eq!(docked_doc_to_hide(Some(DockedDoc::Album), DockedDoc::Album), None);
        assert_eq!(docked_doc_to_hide(None, DockedDoc::Viewer), None);
    }

    #[test]
    fn closing_the_shown_document_empties_the_dock_but_closing_another_does_not() {
        assert_eq!(dock_after_closing(Some(DockedDoc::Album), DockedDoc::Album), None);
        assert_eq!(dock_after_closing(Some(DockedDoc::Viewer), DockedDoc::Album), Some(DockedDoc::Viewer));
    }

    #[test]
    fn docked_title_puts_the_document_first() {
        assert_eq!(docked_window_title("Trip to Rome", "PhotoMatic"), "Trip to Rome - PhotoMatic");
        assert_eq!(docked_window_title("", "PhotoMatic"), "PhotoMatic");
    }

    #[test]
    fn centered_rect_centers_over_the_owner() {
        let r = centered_rect(rect(0, 0, 1200, 900), (1000, 750));
        assert_eq!((r.left, r.top, r.right, r.bottom), (100, 75, 1100, 825));
    }
}

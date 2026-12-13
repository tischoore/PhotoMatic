//! Small layout and Win32 helpers shared by the main window (`app.rs`) and the Image Viewer
//! (`image_viewer.rs`), so both lay out their panes, toolbars and status bars the same way.

use native_windows_gui as nwg;
use nwg::stretch::geometry::{Rect, Size};
use nwg::stretch::style::Dimension as D;

/// A `Rect` with every edge set to `points` — padding/margin shorthand for the layouts below.
pub fn uniform(points: f32) -> Rect<D> {
    Rect { start: D::Points(points), end: D::Points(points), top: D::Points(points), bottom: D::Points(points) }
}

/// A margin with only a bottom edge — the gap below one row of a Properties page.
pub fn below(points: f32) -> Rect<D> {
    Rect { start: D::Points(0.0), end: D::Points(0.0), top: D::Points(0.0), bottom: D::Points(points) }
}

/// A margin with only a right edge — the gap after one control in a row.
pub fn after(points: f32) -> Rect<D> {
    Rect { start: D::Points(0.0), end: D::Points(points), top: D::Points(0.0), bottom: D::Points(0.0) }
}

/// Full-width row of a fixed height.
pub fn full_row(height: f32) -> Size<D> {
    Size { width: D::Percent(1.0), height: D::Points(height) }
}

/// Fixed-size control.
pub fn fixed(width: f32, height: f32) -> Size<D> {
    Size { width: D::Points(width), height: D::Points(height) }
}

/// The status bar's height in pixels while it's shown, `0.0` while hidden. `nwg::StatusBar`
/// exposes neither its size nor its visibility, so both are read from the window directly.
pub fn status_bar_height(status_bar: &nwg::StatusBar) -> f32 {
    use winapi::shared::windef::RECT;
    use winapi::um::winuser::{GetWindowRect, IsWindowVisible};

    let Some(hwnd) = status_bar.handle.hwnd() else { return 0.0 };
    unsafe {
        if IsWindowVisible(hwnd) == 0 {
            return 0.0;
        }
        let mut rect: RECT = std::mem::zeroed();
        GetWindowRect(hwnd, &mut rect);
        (rect.bottom - rect.top).max(0) as f32
    }
}

/// Shows or hides the status bar — `nwg::StatusBar` has no `set_visible`.
pub fn set_status_bar_visible(status_bar: &nwg::StatusBar, visible: bool) {
    use winapi::um::winuser::{ShowWindow, SW_HIDE, SW_SHOW};

    if let Some(hwnd) = status_bar.handle.hwnd() {
        unsafe {
            ShowWindow(hwnd, if visible { SW_SHOW } else { SW_HIDE });
        }
    }
}

/// The standard Windows face color (`COLOR_BTNFACE`) — the background of the toolbar and of
/// both side panes, so the labels and checkboxes inside them (which paint their own background
/// in that same system color) blend in exactly as they do in any stock Win32 dialog.
pub fn system_face_color() -> [u8; 3] {
    use winapi::um::winuser::{GetSysColor, COLOR_BTNFACE};

    let color = unsafe { GetSysColor(COLOR_BTNFACE) };
    [(color & 0xFF) as u8, ((color >> 8) & 0xFF) as u8, ((color >> 16) & 0xFF) as u8]
}

/// Sets a multi-line `nwg::Label`'s text and makes it re-measure. `nwg::Label` positions its
/// text through a `WM_NCCALCSIZE` hook (that's how `v_align` works), which only re-runs when the
/// window's frame changes — so after `set_text` with a different number of lines, the label
/// would keep showing the old text height (e.g. only the first line). `SWP_FRAMECHANGED` makes
/// it recompute without moving or resizing anything.
pub fn set_multiline_text(label: &nwg::Label, text: &str) {
    use winapi::um::winuser::{SetWindowPos, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER};

    label.set_text(text);
    if let Some(hwnd) = label.handle.hwnd() {
        unsafe {
            SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
        }
    }
}

/// How a font's size is given to `nwg::FontBuilder`: Win32's `LOGFONT.lfHeight` is a character
/// (em) height when negative and a cell height when positive.
#[derive(Debug, PartialEq, Eq)]
pub enum FontHeight {
    /// `FontBuilder::size_absolute` — the character height in pixels.
    Character(u32),
    /// `FontBuilder::size` — the cell height in pixels (0 lets the font mapper pick).
    Cell(u32),
}

/// Converts a `LOGFONT.lfHeight` into the matching `nwg::FontBuilder` size.
pub fn font_height_from_lf(lf_height: i32) -> FontHeight {
    if lf_height < 0 {
        FontHeight::Character(lf_height.unsigned_abs())
    } else {
        FontHeight::Cell(lf_height as u32)
    }
}

/// Makes Windows' own dialog/message font (Settings > Personalization's UI font, normally
/// Segoe UI 9pt) the default for every NWG control, the font every stock Windows dialog uses.
/// Falls back to plain "Segoe UI" 9pt if the system metrics can't be read.
pub fn set_system_message_font() {
    use winapi::um::winuser::{SystemParametersInfoW, NONCLIENTMETRICSW, SPI_GETNONCLIENTMETRICS};

    let mut metrics: NONCLIENTMETRICSW = unsafe { std::mem::zeroed() };
    metrics.cbSize = std::mem::size_of::<NONCLIENTMETRICSW>() as u32;
    let ok = unsafe {
        SystemParametersInfoW(SPI_GETNONCLIENTMETRICS, metrics.cbSize, &mut metrics as *mut _ as *mut _, 0)
    } != 0;

    let (family, height, weight) = if ok {
        let face = &metrics.lfMessageFont.lfFaceName;
        let len = face.iter().position(|&c| c == 0).unwrap_or(face.len());
        (
            String::from_utf16_lossy(&face[..len]),
            font_height_from_lf(metrics.lfMessageFont.lfHeight),
            metrics.lfMessageFont.lfWeight.max(0) as u32,
        )
    } else {
        ("Segoe UI".to_string(), FontHeight::Character(12), 400)
    };

    let mut font = nwg::Font::default();
    let builder = nwg::Font::builder().family(&family).weight(weight);
    let builder = match height {
        FontHeight::Character(pixels) => builder.size_absolute(pixels),
        FontHeight::Cell(pixels) => builder.size(pixels),
    };
    if builder.build(&mut font).is_ok() {
        nwg::Font::set_global_default(Some(font));
    }
}

/// Splits the spare height of a single-line input (`available` client pixels after the
/// border, minus `text_height`) into top/bottom padding that centers the text. Never
/// negative: a control too short for its font keeps its full client area (and its border).
pub fn vertical_text_padding(available: i32, text_height: i32) -> (i32, i32) {
    let spare = (available - text_height).max(0);
    let top = spare / 2;
    (top, spare - top)
}

/// Handler id for `fix_text_input_frames`' subclass (ids up to 0xFFFF are reserved by NWG).
const TEXT_INPUT_FRAME_HANDLER_ID: usize = 0x5054_0001;

/// Repairs the frame of every `nwg::TextInput` under `parent`. NWG centers a TextInput's text
/// with a `WM_NCCALCSIZE` hook computing `(height - text_height) / 2 - 4`, which goes negative
/// once the font is tall relative to the control: the client area then grows over the 1px
/// border and the input loses its top border edge. This installs a subclass in front of
/// NWG's that does the centering itself (never shrinking past the border), and paints the
/// frame with the EDIT class's own procedure so it keeps the stock themed look.
///
/// Matches NWG TextInputs by class (`Edit`), `WS_BORDER`, and no `ES_MULTILINE` (a
/// `nwg::TextBox` is multi-line and has no such hook). Safe to call more than once.
pub fn fix_text_input_frames(parent: &nwg::ControlHandle) {
    use winapi::shared::minwindef::{BOOL, LPARAM, TRUE};
    use winapi::shared::windef::HWND;
    use winapi::um::winuser::{EnumChildWindows, GetClassNameW, GetWindowLongW, ES_MULTILINE, GWL_STYLE, WS_BORDER};

    unsafe extern "system" fn visit(hwnd: HWND, found: LPARAM) -> BOOL {
        let mut class = [0u16; 16];
        let len = GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) as usize;
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        if String::from_utf16_lossy(&class[..len]).eq_ignore_ascii_case("Edit")
            && style & WS_BORDER != 0
            && style & ES_MULTILINE == 0
        {
            (*(found as *mut Vec<HWND>)).push(hwnd);
        }
        TRUE
    }

    let Some(hwnd) = parent.hwnd() else { return };
    let mut inputs: Vec<HWND> = Vec::new();
    unsafe {
        EnumChildWindows(hwnd, Some(visit), &mut inputs as *mut Vec<HWND> as LPARAM);
    }
    for input in inputs {
        let handle = nwg::ControlHandle::Hwnd(input);
        if nwg::has_raw_handler(&handle, TEXT_INPUT_FRAME_HANDLER_ID) {
            continue;
        }
        let _ = nwg::bind_raw_event_handler(&handle, TEXT_INPUT_FRAME_HANDLER_ID, text_input_frame_proc);
        refresh_frame(input);
    }
}

/// The `fix_text_input_frames` subclass: answers `WM_NCCALCSIZE`/`WM_NCPAINT` itself so NWG's
/// hook behind it never runs for them, and passes every other message on.
fn text_input_frame_proc(
    hwnd: winapi::shared::windef::HWND,
    msg: u32,
    w: usize,
    l: isize,
) -> Option<isize> {
    use winapi::shared::windef::HGDIOBJ;
    use winapi::um::wingdi::{GetTextMetricsW, SelectObject, TEXTMETRICW};
    use winapi::um::winuser::{
        CallWindowProcW, GetClassLongPtrW, GetDC, ReleaseDC, SendMessageW, GCLP_WNDPROC, NCCALCSIZE_PARAMS,
        WM_GETFONT, WM_NCCALCSIZE, WM_NCPAINT,
    };

    if msg != WM_NCCALCSIZE && msg != WM_NCPAINT {
        return None;
    }
    unsafe {
        // The EDIT class's own window procedure — below both NWG's subclass and this one.
        let class_proc = GetClassLongPtrW(hwnd, GCLP_WNDPROC);
        let class_proc: winapi::um::winuser::WNDPROC = std::mem::transmute(class_proc);
        let result = CallWindowProcW(class_proc, hwnd, msg, w, l);
        if msg == WM_NCPAINT || w == 0 {
            return Some(result);
        }

        let font = SendMessageW(hwnd, WM_GETFONT, 0, 0) as HGDIOBJ;
        let dc = GetDC(hwnd);
        let old = SelectObject(dc, font);
        let mut metrics: TEXTMETRICW = std::mem::zeroed();
        GetTextMetricsW(dc, &mut metrics);
        SelectObject(dc, old);
        ReleaseDC(hwnd, dc);

        let params = &mut *(l as *mut NCCALCSIZE_PARAMS);
        let client = &mut params.rgrc[0];
        let (top, bottom) = vertical_text_padding(client.bottom - client.top, metrics.tmHeight);
        client.top += top;
        client.bottom -= bottom;
        Some(result)
    }
}

/// Makes a window recompute and repaint its frame (`SWP_FRAMECHANGED`) without moving it.
fn refresh_frame(hwnd: winapi::shared::windef::HWND) {
    use winapi::um::winuser::{SetWindowPos, SWP_FRAMECHANGED, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER};
    unsafe {
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
    }
}

/// Lets each of `labels` show its `&` access key the Windows way — the next letter underlined
/// (while Alt is held, per the system setting), Alt+letter moving focus to the control after the
/// label — instead of a literal "&". NWG creates every label with `SS_NOPREFIX`, which is right
/// for labels showing data (file names may contain "&") but not for a dialog's field captions.
pub fn show_label_mnemonics(labels: &[&nwg::Label]) {
    use winapi::um::winuser::{GetWindowLongW, InvalidateRect, SetWindowLongW, GWL_STYLE};
    for label in labels {
        let Some(hwnd) = label.handle.hwnd() else { continue };
        unsafe {
            let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
            SetWindowLongW(hwnd, GWL_STYLE, with_mnemonics(style) as i32);
            InvalidateRect(hwnd, std::ptr::null(), 1);
        }
    }
}

/// A static control's style with `&` access keys shown (`SS_NOPREFIX` cleared).
fn with_mnemonics(style: u32) -> u32 {
    style & !winapi::um::winuser::SS_NOPREFIX
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mnemonics_clear_only_the_no_prefix_style() {
        use winapi::um::winuser::{SS_LEFT, SS_NOPREFIX, WS_VISIBLE};
        assert_eq!(with_mnemonics(WS_VISIBLE | SS_NOPREFIX | SS_LEFT), WS_VISIBLE | SS_LEFT);
        assert_eq!(with_mnemonics(WS_VISIBLE), WS_VISIBLE);
    }

    #[test]
    fn a_label_shows_its_mnemonic_after_the_fix() {
        use winapi::um::winuser::{GetWindowLongW, GWL_STYLE, SS_NOPREFIX};
        nwg::init().unwrap();
        let mut window = Default::default();
        nwg::Window::builder().flags(nwg::WindowFlags::WINDOW).build(&mut window).unwrap();
        let mut label = Default::default();
        nwg::Label::builder().text("&Name:").parent(&window).build(&mut label).unwrap();
        let style = || unsafe { GetWindowLongW(label.handle.hwnd().unwrap(), GWL_STYLE) as u32 };
        assert_ne!(style() & SS_NOPREFIX, 0, "NWG's default");
        show_label_mnemonics(&[&label]);
        assert_eq!(style() & SS_NOPREFIX, 0);
    }

    #[test]
    fn text_padding_centers_the_text() {
        assert_eq!(vertical_text_padding(24, 16), (4, 4));
        assert_eq!(vertical_text_padding(23, 16), (3, 4));
    }

    #[test]
    fn text_padding_never_goes_negative() {
        assert_eq!(vertical_text_padding(16, 16), (0, 0));
        assert_eq!(vertical_text_padding(12, 20), (0, 0));
    }

    #[test]
    fn negative_lf_height_is_a_character_height() {
        assert_eq!(font_height_from_lf(-12), FontHeight::Character(12));
        assert_eq!(font_height_from_lf(16), FontHeight::Cell(16));
        assert_eq!(font_height_from_lf(0), FontHeight::Cell(0));
    }

    #[test]
    fn layout_helpers_build_the_expected_rects_and_sizes() {
        assert_eq!(below(6.0).bottom, D::Points(6.0));
        assert_eq!(below(6.0).top, D::Points(0.0));
        assert_eq!(after(4.0).end, D::Points(4.0));
        assert_eq!(after(4.0).start, D::Points(0.0));
        assert_eq!(uniform(8.0).start, D::Points(8.0));
        assert_eq!(uniform(8.0).bottom, D::Points(8.0));
        assert_eq!(full_row(26.0).width, D::Percent(1.0));
        assert_eq!(full_row(26.0).height, D::Points(26.0));
        assert_eq!(fixed(90.0, 26.0).width, D::Points(90.0));
    }
}

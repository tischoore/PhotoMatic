//! A text area's Background dialog (the text area's context menu's Background...): its
//! background colour (the standard Windows Color dialog), the background's opacity in percent
//! (0 % = no background) and the margin between the area's edge and its text, in mm.

use std::cell::{Cell, RefCell};
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;

use crate::{album_designs, album_text, ui_labels};

/// What the dialog edits: the background colour (0xRRGGBB), its opacity as an alpha byte
/// (0 = no background) and the margin in mm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextBackground {
    pub color: u32,
    pub alpha: u8,
    pub margin_mm: f64,
}

/// What the dialog hands back when it closes: the choice on OK (`None` on Cancel/Esc/close)
/// and the Color dialog's custom colours, which the album keeps for its next colour choice.
pub type Outcome = (Option<TextBackground>, [u32; 16]);

/// Opens the Background dialog on its own thread (the dialog-per-thread pattern of
/// `album_export_modal.rs`), centred on `center` (screen pixels), starting at `initial`, for a
/// text area of `area_size_mm` (which bounds the margin).
pub fn open(initial: TextBackground, area_size_mm: (f64, f64), custom_colors: [u32; 16], center: (i32, i32), sender: nwg::NoticeSender) -> thread::JoinHandle<Outcome> {
    thread::spawn(move || {
        let dialog = TextBackgroundDialog::build_ui(Default::default()).expect("Failed to build the Background dialog");
        crate::dark_mode::apply_title_bar(&dialog.window, crate::dark_mode::apps_use_dark_theme());
        crate::ui_layout::fix_text_input_frames(&dialog.window.handle);
        crate::ui_layout::show_label_mnemonics(&[&dialog.opacity_label, &dialog.margin_label]);
        *dialog.custom_colors.borrow_mut() = custom_colors;
        dialog.fill(initial, area_size_mm);
        dialog.bind_swatch();
        crate::album_export_modal::bind_dialog_keys(&dialog.window, &dialog.ok_btn);
        let (w, h) = dialog.window.size();
        dialog.window.set_position(center.0 - w as i32 / 2, center.1 - h as i32 / 2);
        dialog.window.set_visible(true);
        dialog.opacity_input.set_focus();

        nwg::dispatch_thread_events();

        if let Some((_, brush)) = dialog.swatch_brush.take() {
            unsafe {
                winapi::um::wingdi::DeleteObject(brush as _);
            }
        }
        sender.notice();
        let custom = *dialog.custom_colors.borrow();
        (dialog.result.take(), custom)
    })
}

#[derive(Default, NwgUi)]
pub struct TextBackgroundDialog {
    result: RefCell<Option<TextBackground>>,
    /// The colour the swatch shows, and OK saves.
    color: Cell<u32>,
    /// The text area's size (mm), which the margin must leave room in.
    area_size_mm: Cell<(f64, f64)>,
    custom_colors: RefCell<[u32; 16]>,
    /// The swatch's brush and the colour it was made for.
    swatch_brush: Cell<Option<(u32, winapi::shared::windef::HBRUSH)>>,

    #[nwg_control(size: (326, 202), position: (560, 300), title: ui_labels::TEXT_BACKGROUND_TITLE, flags: "WINDOW")]
    #[nwg_events(OnWindowClose: [TextBackgroundDialog::exit])]
    window: nwg::Window,

    #[nwg_control(parent: window, text: ui_labels::TEXT_BACKGROUND_COLOR_CAPTION, position: (16, 21), size: (112, 20))]
    color_label: nwg::Label,

    /// The background colour, painted through `WM_CTLCOLORSTATIC` (`bind_swatch`).
    #[nwg_control(parent: window, text: "", position: (132, 17), size: (36, 26), ex_flags: winapi::um::winuser::WS_EX_STATICEDGE)]
    color_swatch: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::TEXT_BACKGROUND_COLOR, position: (176, 15), size: (90, 30))]
    #[nwg_events(OnButtonClick: [TextBackgroundDialog::choose_color])]
    color_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::TEXT_BACKGROUND_OPACITY, position: (16, 61), size: (112, 20))]
    opacity_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (132, 58), size: (70, 24))]
    opacity_input: nwg::TextInput,

    #[nwg_control(parent: window, text: ui_labels::TEXT_BACKGROUND_HINT, position: (132, 86), size: (178, 20))]
    opacity_hint: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::TEXT_BACKGROUND_MARGIN, position: (16, 117), size: (112, 20))]
    margin_label: nwg::Label,

    #[nwg_control(parent: window, text: "", position: (132, 114), size: (70, 24))]
    margin_input: nwg::TextInput,

    #[nwg_control(parent: window, text: ui_labels::TEXT_BACKGROUND_OK, position: (124, 156), size: (90, 30))]
    #[nwg_events(OnButtonClick: [TextBackgroundDialog::ok])]
    ok_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::TEXT_BACKGROUND_CANCEL, position: (220, 156), size: (90, 30))]
    #[nwg_events(OnButtonClick: [TextBackgroundDialog::cancel])]
    cancel_btn: nwg::Button,
}

impl TextBackgroundDialog {
    fn exit(&self) {
        nwg::stop_thread_dispatch();
    }

    /// Shows `initial` in the dialog's fields.
    fn fill(&self, initial: TextBackground, area_size_mm: (f64, f64)) {
        self.color.set(initial.color);
        self.area_size_mm.set(area_size_mm);
        self.opacity_input.set_text(&album_text::percent_from_alpha(initial.alpha).to_string());
        self.margin_input.set_text(&album_designs::format_mm(initial.margin_mm));
    }

    /// The dialog's fields as a choice, or what is wrong with them.
    fn chosen(&self) -> Result<TextBackground, String> {
        let (alpha, margin_mm) = album_text::parse_background_inputs(&self.opacity_input.text(), &self.margin_input.text(), self.area_size_mm.get())?;
        Ok(TextBackground { color: self.color.get(), alpha, margin_mm })
    }

    /// Paints the swatch in the chosen colour.
    fn bind_swatch(&self) {
        const SWATCH_HANDLER_ID: usize = 0x5054_0041;
        let swatch = self.color_swatch.handle.hwnd().map_or(0, |h| h as usize);
        let color = &self.color as *const Cell<u32>;
        let brush = &self.swatch_brush as *const Cell<Option<(u32, winapi::shared::windef::HBRUSH)>>;
        let _ = nwg::bind_raw_event_handler(&self.window.handle, SWATCH_HANDLER_ID, move |_, msg, _, l| {
            if msg != winapi::um::winuser::WM_CTLCOLORSTATIC || l as usize != swatch {
                return None;
            }
            // Safety: the dialog outlives its window's message loop, which runs this handler.
            let (color, brush) = unsafe { (&*color, &*brush) };
            let rgb = color.get();
            if let Some((made_for, old)) = brush.get() {
                if made_for == rgb {
                    return Some(old as isize);
                }
                unsafe {
                    winapi::um::wingdi::DeleteObject(old as _);
                }
            }
            let made = unsafe { winapi::um::wingdi::CreateSolidBrush(album_designs::rgb_to_colorref(rgb)) };
            brush.set(Some((rgb, made)));
            Some(made as isize)
        });
    }

    /// Color...: the standard Windows Color dialog, starting at the background colour.
    fn choose_color(&self) {
        use winapi::um::commdlg::{ChooseColorW, CHOOSECOLORW, CC_FULLOPEN, CC_RGBINIT};
        let mut custom = *self.custom_colors.borrow();
        let mut cc: CHOOSECOLORW = unsafe { std::mem::zeroed() };
        cc.lStructSize = std::mem::size_of::<CHOOSECOLORW>() as u32;
        cc.hwndOwner = self.window.handle.hwnd().unwrap_or(std::ptr::null_mut());
        cc.rgbResult = album_designs::rgb_to_colorref(self.color.get());
        cc.lpCustColors = custom.as_mut_ptr();
        cc.Flags = CC_RGBINIT | CC_FULLOPEN;
        let chosen = unsafe { ChooseColorW(&mut cc) } != 0;
        *self.custom_colors.borrow_mut() = custom;
        if chosen {
            self.color.set(album_designs::colorref_to_rgb(cc.rgbResult));
            if let Some(hwnd) = self.color_swatch.handle.hwnd() {
                unsafe {
                    winapi::um::winuser::InvalidateRect(hwnd, std::ptr::null(), 1);
                }
            }
        }
    }

    /// OK: the opacity and margin must be valid; a wrong one is reported and the dialog stays.
    fn ok(&self) {
        match self.chosen() {
            Ok(choice) => {
                *self.result.borrow_mut() = Some(choice);
                self.window.close();
            }
            Err(message) => {
                nwg::modal_error_message(&self.window, "PhotoMatic", &message);
                let field = if message.contains("opacity") { &self.opacity_input } else { &self.margin_input };
                field.set_focus();
            }
        }
    }

    fn cancel(&self) {
        self.window.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dialog_shows_and_reads_back_the_background() {
        nwg::init().unwrap();
        let dialog = TextBackgroundDialog::build_ui(Default::default()).unwrap();
        let initial = TextBackground { color: 0x336699, alpha: 128, margin_mm: 2.5 };
        dialog.fill(initial, (40.0, 20.0));
        assert_eq!(dialog.opacity_input.text(), "50");
        assert_eq!(dialog.margin_input.text(), "2.5");
        assert_eq!(dialog.chosen(), Ok(initial));

        dialog.opacity_input.set_text("100");
        dialog.margin_input.set_text("0");
        assert_eq!(dialog.chosen(), Ok(TextBackground { color: 0x336699, alpha: 255, margin_mm: 0.0 }));

        dialog.margin_input.set_text("10");
        assert!(dialog.chosen().is_err(), "half the 20 mm height");
        dialog.margin_input.set_text("1");
        dialog.opacity_input.set_text("101");
        assert!(dialog.chosen().is_err());
    }
}

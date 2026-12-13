use std::cell::RefCell;
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;

use crate::ui_labels;

/// What the Settings dialog edits: the main window's startup mode and whether startup reopens
/// the most recent project.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct SettingsChoice {
    pub fullscreen: bool,
    pub open_last_project: bool,
}

/// Opens the Settings dialog on its own thread and returns a handle whose `join()` yields
/// `Some(choice)` if the user hit Accept, or `None` if they hit Cancel / closed the window.
///
/// NWG only allows one message-loop per thread (see `app.rs`), so a real dialog can't be a
/// blocking function call on the caller's thread the way `ShowDialog()` works elsewhere — this
/// is the pattern the NWG docs recommend for exactly that reason. The caller is notified that
/// the dialog finished via `sender` (an `nwg::Notice` bound to `OnNotice` on the main window).
pub fn open(initial: SettingsChoice, sender: nwg::NoticeSender) -> thread::JoinHandle<Option<SettingsChoice>> {
    thread::spawn(move || {
        let dialog = SettingsDialog::build_ui(Default::default())
            .expect("Failed to build the Settings dialog");
        crate::dark_mode::apply_title_bar(&dialog.window, crate::dark_mode::apps_use_dark_theme());

        let (windowed_state, fullscreen_state) = if initial.fullscreen {
            (nwg::RadioButtonState::Unchecked, nwg::RadioButtonState::Checked)
        } else {
            (nwg::RadioButtonState::Checked, nwg::RadioButtonState::Unchecked)
        };
        dialog.radio_windowed.set_check_state(windowed_state);
        dialog.radio_fullscreen.set_check_state(fullscreen_state);
        start_new_tab_group(&dialog.checkbox_open_last.handle);
        dialog.checkbox_open_last.set_check_state(if initial.open_last_project {
            nwg::CheckBoxState::Checked
        } else {
            nwg::CheckBoxState::Unchecked
        });

        nwg::dispatch_thread_events();

        sender.notice();
        dialog.result.take()
    })
}

/// Gives a control `WS_GROUP`, ending the radio-button group before it so the arrow keys keep
/// to the Windowed / Full screen pair (`CheckBoxFlags` has no GROUP flag to declare it with).
fn start_new_tab_group(handle: &nwg::ControlHandle) {
    use winapi::um::winuser::{GetWindowLongW, SetWindowLongW, GWL_STYLE, WS_GROUP};
    let Some(hwnd) = handle.hwnd() else { return };
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE);
        SetWindowLongW(hwnd, GWL_STYLE, style | WS_GROUP as i32);
    }
}

#[derive(Default, NwgUi)]
pub struct SettingsDialog {
    result: RefCell<Option<SettingsChoice>>,

    #[nwg_control(size: (300, 196), position: (650, 300), title: "Settings", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [SettingsDialog::exit])]
    window: nwg::Window,

    #[nwg_control(parent: window, text: "Start the main window:", position: (20, 16), size: (260, 20))]
    window_mode_label: nwg::Label,

    #[nwg_control(parent: window, text: ui_labels::SETTINGS_WINDOWED, position: (30, 40), size: (240, 24), flags: "VISIBLE|GROUP")]
    radio_windowed: nwg::RadioButton,

    #[nwg_control(parent: window, text: ui_labels::SETTINGS_FULLSCREEN, position: (30, 66), size: (240, 24), flags: "VISIBLE")]
    radio_fullscreen: nwg::RadioButton,

    #[nwg_control(parent: window, text: ui_labels::SETTINGS_OPEN_LAST_PROJECT, position: (20, 102), size: (260, 24))]
    checkbox_open_last: nwg::CheckBox,

    #[nwg_control(parent: window, text: ui_labels::SETTINGS_ACCEPT, position: (100, 150), size: (90, 30))]
    #[nwg_events(OnButtonClick: [SettingsDialog::accept])]
    accept_btn: nwg::Button,

    #[nwg_control(parent: window, text: ui_labels::SETTINGS_CANCEL, position: (200, 150), size: (90, 30))]
    #[nwg_events(OnButtonClick: [SettingsDialog::cancel])]
    cancel_btn: nwg::Button,
}

impl SettingsDialog {
    fn exit(&self) {
        nwg::stop_thread_dispatch();
    }

    fn accept(&self) {
        *self.result.borrow_mut() = Some(SettingsChoice {
            fullscreen: self.radio_fullscreen.check_state() == nwg::RadioButtonState::Checked,
            open_last_project: self.checkbox_open_last.check_state() == nwg::CheckBoxState::Checked,
        });
        self.window.close();
    }

    fn cancel(&self) {
        self.window.close();
    }
}

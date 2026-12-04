use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use native_windows_derive::NwgUi;
use native_windows_gui as nwg;
use nwg::NativeUi;

use crate::album_export::{self, AlbumExportOptions, AlbumExportOutcome, AlbumSnapshot, ExportProgress};
use crate::ui_labels;

/// Opens the album's export progress window on its own thread, which starts a worker thread
/// running `album_export::export_album` — the same two-thread shape as
/// `export_progress_modal.rs`. The window shows two progress bars (pages, and pictures on the
/// current page) and a Cancel button. The handle's `join()` yields the outcome once the window
/// closes, which it does by itself when the worker stops.
pub fn open(snapshot: AlbumSnapshot, options: AlbumExportOptions, sender: nwg::NoticeSender) -> thread::JoinHandle<AlbumExportOutcome> {
    thread::spawn(move || {
        let dialog = AlbumExportingDialog::build_ui(Default::default()).expect("Failed to build the Exporting Album dialog");
        crate::dark_mode::apply_title_bar(&dialog.window, crate::dark_mode::apps_use_dark_theme());
        crate::album_export_modal::bind_dialog_keys(&dialog.window, &dialog.cancel_btn);
        dialog.show_progress(ExportProgress::default());

        let cancel = dialog.cancel_flag.clone();
        let latest = dialog.latest.clone();
        let progress_sender = dialog.progress_notice.sender();
        let done_sender = dialog.done_notice.sender();
        let worker = thread::spawn(move || {
            unsafe {
                winapi::um::combaseapi::CoInitializeEx(std::ptr::null_mut(), winapi::um::objbase::COINIT_APARTMENTTHREADED);
            }
            let report = |p: ExportProgress| {
                if let Ok(mut slot) = latest.lock() {
                    *slot = p;
                }
                progress_sender.notice();
            };
            let outcome = album_export::export_album(&snapshot, &options, &report, &cancel);
            unsafe {
                winapi::um::combaseapi::CoUninitialize();
            }
            done_sender.notice();
            outcome
        });
        *dialog.worker.borrow_mut() = Some(worker);

        nwg::dispatch_thread_events();

        sender.notice();
        dialog.result.take().unwrap_or_default()
    })
}

#[derive(Default, NwgUi)]
pub struct AlbumExportingDialog {
    result: RefCell<Option<AlbumExportOutcome>>,
    worker: RefCell<Option<thread::JoinHandle<AlbumExportOutcome>>>,
    cancel_flag: Arc<AtomicBool>,
    /// The worker's latest progress; read whenever `progress_notice` fires (notices may
    /// coalesce, so only the newest state matters).
    latest: Arc<Mutex<ExportProgress>>,

    #[nwg_control(size: (400, 168), position: (620, 300), title: "Exporting Album", flags: "WINDOW|VISIBLE")]
    #[nwg_events(OnWindowClose: [AlbumExportingDialog::on_window_close(SELF, EVT_DATA)])]
    window: nwg::Window,

    #[nwg_control(parent: window, text: "", position: (16, 14), size: (368, 20))]
    page_label: nwg::Label,

    #[nwg_control(parent: window, position: (16, 36), size: (368, 18), range: 0..1)]
    page_bar: nwg::ProgressBar,

    #[nwg_control(parent: window, text: "", position: (16, 66), size: (368, 20))]
    picture_label: nwg::Label,

    #[nwg_control(parent: window, position: (16, 88), size: (368, 18), range: 0..1)]
    picture_bar: nwg::ProgressBar,

    #[nwg_control(parent: window, text: ui_labels::ALBUM_EXPORT_CANCEL, position: (294, 122), size: (90, 30))]
    #[nwg_events(OnButtonClick: [AlbumExportingDialog::cancel])]
    cancel_btn: nwg::Button,

    #[nwg_control]
    #[nwg_events(OnNotice: [AlbumExportingDialog::progress_changed])]
    progress_notice: nwg::Notice,

    #[nwg_control]
    #[nwg_events(OnNotice: [AlbumExportingDialog::work_finished])]
    done_notice: nwg::Notice,
}

impl AlbumExportingDialog {
    fn show_progress(&self, p: ExportProgress) {
        let (pages, pictures) = album_export::progress_labels(&p);
        self.page_label.set_text(&pages);
        self.picture_label.set_text(&pictures);
        // A page counts as done once all of its pictures are; the bar shows pages completed.
        let pages_done = p.page.saturating_sub(1) + usize::from(p.pictures > 0 && p.picture >= p.pictures);
        self.page_bar.set_range(0..p.pages.max(1) as u32);
        self.page_bar.set_pos(pages_done.min(p.pages) as u32);
        self.picture_bar.set_range(0..p.pictures.max(1) as u32);
        self.picture_bar.set_pos(p.picture.min(p.pictures) as u32);
    }

    fn progress_changed(&self) {
        let p = self.latest.lock().map(|p| *p).unwrap_or_default();
        self.show_progress(p);
    }

    /// Cancel: asks the worker to stop after the picture it's on. The window stays (showing
    /// "Cancelling...") until the worker has stopped and cleaned up, then closes itself.
    fn cancel(&self) {
        self.cancel_flag.store(true, Ordering::Relaxed);
        self.cancel_btn.set_enabled(false);
        self.picture_label.set_text("Cancelling...");
    }

    fn work_finished(&self) {
        let Some(handle) = self.worker.borrow_mut().take() else { return };
        *self.result.borrow_mut() = Some(handle.join().unwrap_or_else(|_| AlbumExportOutcome {
            failed: true,
            errors: vec!["The export stopped unexpectedly.".to_string()],
            ..Default::default()
        }));
        self.window.close();
    }

    /// The close box, Alt+F4 and Esc cancel like the Cancel button while the worker runs (the
    /// close is held back until it stops, as `ExportingDialog::on_window_close` does);
    /// `work_finished`'s own close then ends the dialog.
    fn on_window_close(&self, data: &nwg::EventData) {
        if self.worker.borrow().is_some() {
            self.cancel();
            if let nwg::EventData::OnWindowClose(close_data) = data {
                close_data.close(false);
            }
            return;
        }
        nwg::stop_thread_dispatch();
    }
}

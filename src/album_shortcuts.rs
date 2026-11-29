use native_windows_gui as nwg;

/// A keyboard action reachable inside the Album window.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum AlbumAction {
    /// File > Close (Ctrl+W, as for the Image Viewer and the Context Window's tabs).
    Close,
    /// View > Previous Pages (Page Up, the Windows-standard key for the previous page).
    PreviousPages,
    /// View > Next Pages (Page Down) — the forward page-flip control, so on the last spread of
    /// an album without a page limit it adds pages, as the "+" does.
    NextPages,
    /// Esc: abandons a half-drawn area or an in-progress move/rotation, else switches Add Photo
    /// Area off, else closes the photo-area popup.
    Cancel,
    /// Delete: deletes the photo area whose popup is open (the popup's Delete button's key).
    DeleteArea,
}

/// Maps a virtual-key code and Ctrl state to the Album action it stands for. Page Up/Page Down
/// flip spreads wherever focus is (the Properties pane's boxes are single-line, so the keys
/// have no other use there); Left/Right are deliberately not bound, since they belong to the
/// text boxes' caret, the Paper size list and the Orientation radio buttons. Kept free of NWG's
/// event system so it is unit-tested without a window, like `image_viewer_shortcuts::resolve`.
pub fn resolve(key: u32, ctrl: bool) -> Option<AlbumAction> {
    match key {
        nwg::keys::_W if ctrl => Some(AlbumAction::Close),
        nwg::keys::PRIOR if !ctrl => Some(AlbumAction::PreviousPages),
        nwg::keys::NEXT if !ctrl => Some(AlbumAction::NextPages),
        nwg::keys::ESCAPE if !ctrl => Some(AlbumAction::Cancel),
        nwg::keys::DELETE if !ctrl => Some(AlbumAction::DeleteArea),
        _ => None,
    }
}

/// Whether a raw Win32 message is a Return key-down aimed at the Album window that must bypass
/// `IsDialogMessageW` (see `keyboard::run_message_loop`): with no default push button,
/// `IsDialogMessageW` swallows Enter in a text box, and Enter is how the Name, Safe margin and
/// Pages boxes commit their value. The main window keeps standard dialog navigation.
pub fn bypasses_dialog_navigation(message: u32, virtual_key: usize, in_album: bool) -> bool {
    in_album && message == winapi::um::winuser::WM_KEYDOWN && virtual_key == nwg::keys::RETURN as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_w_closes() {
        assert_eq!(resolve(nwg::keys::_W, true), Some(AlbumAction::Close));
        assert_eq!(resolve(nwg::keys::_W, false), None);
    }

    #[test]
    fn page_up_and_page_down_flip_spreads() {
        assert_eq!(resolve(nwg::keys::PRIOR, false), Some(AlbumAction::PreviousPages));
        assert_eq!(resolve(nwg::keys::NEXT, false), Some(AlbumAction::NextPages));
    }

    #[test]
    fn ctrl_page_keys_are_left_to_the_owner() {
        assert_eq!(resolve(nwg::keys::PRIOR, true), None);
        assert_eq!(resolve(nwg::keys::NEXT, true), None);
    }

    #[test]
    fn escape_cancels_and_delete_deletes_the_area() {
        assert_eq!(resolve(nwg::keys::ESCAPE, false), Some(AlbumAction::Cancel));
        assert_eq!(resolve(nwg::keys::DELETE, false), Some(AlbumAction::DeleteArea));
        assert_eq!(resolve(nwg::keys::DELETE, true), None);
    }

    #[test]
    fn arrow_keys_are_not_album_shortcuts() {
        assert_eq!(resolve(nwg::keys::LEFT, false), None);
        assert_eq!(resolve(nwg::keys::RIGHT, false), None);
    }

    #[test]
    fn only_return_keydowns_in_the_album_bypass_dialog_navigation() {
        use winapi::um::winuser::{WM_KEYDOWN, WM_KEYUP};
        assert!(bypasses_dialog_navigation(WM_KEYDOWN, nwg::keys::RETURN as usize, true));
        assert!(!bypasses_dialog_navigation(WM_KEYDOWN, nwg::keys::RETURN as usize, false));
        assert!(!bypasses_dialog_navigation(WM_KEYUP, nwg::keys::RETURN as usize, true));
        assert!(!bypasses_dialog_navigation(WM_KEYDOWN, nwg::keys::TAB as usize, true));
    }
}

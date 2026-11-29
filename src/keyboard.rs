/// Whether the given virtual key (e.g. `VK_CONTROL`) is currently held down. Shared by
/// `App::on_key_press` and `ImageViewer::on_key_press` — `OnKeyPress`'s `EventData` carries
/// no modifier state, so both read it directly via `GetKeyState`.
pub fn key_down(vk: winapi::ctypes::c_int) -> bool {
    unsafe { winapi::um::winuser::GetKeyState(vk) & 0x8000u16 as i16 != 0 }
}

/// The UI thread's message loop, replacing `nwg::dispatch_thread_events` (which routes every
/// message through `IsDialogMessageW` on the target's top-level window). The Image Viewer and
/// the Album window live on this thread too — docked as a child of the main window or floating
/// — so messages aimed at one of them get its own dialog navigation, scoped to that window
/// rather than its root, plus the Left/Right/Enter bypass
/// `image_viewer_shortcuts::bypasses_dialog_navigation` describes (the Album's Enter bypass is
/// `album_shortcuts::bypasses_dialog_navigation`).
/// Everything else behaves exactly as `nwg::dispatch_thread_events` did. Returns on `WM_QUIT`
/// (`nwg::stop_thread_dispatch`).
///
/// One more case while a document is docked: the document-scoped dialog navigation would swallow
/// an Alt+letter meant for the main window's menu bar (Alt+F, Alt+I...), so an Alt+letter that
/// matches a menu bar item opens that menu instead (`docked_menu_key`). The viewer's own
/// control mnemonics never collide with the menu bar (see `ui_labels`' tests).
pub fn run_message_loop() {
    use winapi::um::winuser::{
        DispatchMessageW, GetAncestor, GetMessageW, IsChild, IsDialogMessageW, SendMessageW, TranslateMessage,
        GA_ROOT, MSG, SC_KEYMENU, WM_SYSCOMMAND,
    };

    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) != 0 {
            let inside = |doc: Option<winapi::shared::windef::HWND>| {
                doc.filter(|&d| msg.hwnd == d || IsChild(d, msg.hwnd) != 0)
            };
            let viewer = inside(crate::image_viewer::viewer_hwnd());
            let album = inside(crate::album_view::album_hwnd());
            // The document window (Image Viewer or Album) the message is aimed at, if any.
            let document = viewer.or(album);
            if let Some(doc) = document {
                if let Some(root) = docked_menu_key(doc, &msg) {
                    SendMessageW(root, WM_SYSCOMMAND, SC_KEYMENU, msg.wParam as isize);
                    continue;
                }
            }
            let dialog = document.unwrap_or_else(|| GetAncestor(msg.hwnd, GA_ROOT));
            let bypass = crate::image_viewer_shortcuts::bypasses_dialog_navigation(msg.message, msg.wParam, viewer.is_some())
                || crate::album_shortcuts::bypasses_dialog_navigation(msg.message, msg.wParam, album.is_some());
            let consumed = !bypass && IsDialogMessageW(dialog, &mut msg) != 0;
            if !consumed {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// For a `WM_SYSCHAR` (Alt+letter) aimed at the docked viewer `viewer`: the main window, if its
/// menu bar has an item with that mnemonic. `None` when the viewer is floating (it has its own
/// menu bar and dialog navigation then), for any other message, or for an unmatched letter.
fn docked_menu_key(viewer: winapi::shared::windef::HWND, msg: &winapi::um::winuser::MSG) -> Option<winapi::shared::windef::HWND> {
    use winapi::um::winuser::{
        GetAncestor, GetMenu, GetMenuItemCount, GetMenuStringW, GetWindowLongW, GA_ROOT, GWL_STYLE, MF_BYPOSITION,
        WM_SYSCHAR, WS_CHILD,
    };

    if msg.message != WM_SYSCHAR {
        return None;
    }
    unsafe {
        if GetWindowLongW(viewer, GWL_STYLE) as u32 & WS_CHILD == 0 {
            return None;
        }
        let root = GetAncestor(viewer, GA_ROOT);
        let bar = GetMenu(root);
        if bar.is_null() {
            return None;
        }
        let labels: Vec<String> = (0..GetMenuItemCount(bar).max(0))
            .map(|i| {
                let mut text = [0u16; 64];
                let len = GetMenuStringW(bar, i as u32, text.as_mut_ptr(), text.len() as i32, MF_BYPOSITION);
                String::from_utf16_lossy(&text[..len.max(0) as usize])
            })
            .collect();
        let key = char::from_u32(msg.wParam as u32)?;
        crate::mnemonics::find(&labels, key).map(|_| root)
    }
}

use native_windows_gui as nwg;
use winapi::shared::windef::HICON;
use winapi::um::commctrl::{
    ImageList_Create, ImageList_ReplaceIcon, HIMAGELIST, ILC_COLOR32, ILC_MASK, TVM_SETIMAGELIST, TVSIL_NORMAL,
};
use winapi::um::shellapi::{SHGetStockIconInfo, SHGSI_ICON, SHGSI_SMALLICON, SHSTOCKICONINFO};
use winapi::um::winuser::{DestroyIcon, GetSystemMetrics, SendMessageW, SM_CXSMICON, SM_CYSMICON};

use crate::nav_tree::NodeIcon;

/// `SIID_DOCNOASSOC`: the generic blank-document stock icon, used as a fallback.
const SIID_DOCNOASSOC: u32 = 0;

/// Gives `tree` a small-icon image list holding one Windows stock shell icon per `NodeIcon`
/// (in `NodeIcon::ALL` order, so `NodeIcon::index` is each one's image-list index).
///
/// Built with raw `ImageList_*` calls rather than `nwg::ImageList`, because `nwg::Icon` can't
/// wrap an `HICON` obtained from `SHGetStockIconInfo` (its `owned` field is crate-private) and
/// `nwg::ImageList::add_icon` drops the icon's mask, which leaves the stock icons' transparent
/// corners black. The image list is intentionally never destroyed: the tree it's attached to
/// lives as long as the process, the same lifetime reasoning `panel_background::paint` gives
/// for its brush. A stock icon that fails to load just leaves an empty slot, so the tree still
/// works — only without that one icon.
pub fn install(tree: &nwg::TreeView) {
    let Some(hwnd) = tree.handle.hwnd() else { return };

    unsafe {
        let (width, height) = (GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON));
        let list: HIMAGELIST = ImageList_Create(width, height, ILC_COLOR32 | ILC_MASK, NodeIcon::ALL.len() as i32, 0);
        if list.is_null() {
            return;
        }

        for icon in NodeIcon::ALL {
            // Falls back to the generic document icon so a missing stock icon never shifts
            // every later icon's image-list index.
            let mut hicon = load_stock_icon(icon.stock_icon_id());
            if hicon.is_null() {
                hicon = load_stock_icon(SIID_DOCNOASSOC);
            }
            ImageList_ReplaceIcon(list, -1, hicon);
            if !hicon.is_null() {
                DestroyIcon(hicon);
            }
        }

        SendMessageW(hwnd, TVM_SETIMAGELIST, TVSIL_NORMAL as usize, list as isize);
    }
}

/// Loads the small version of one stock shell icon (`SHSTOCKICONID`), or a null handle if
/// Windows doesn't provide it — the caller then gets an empty image-list slot.
unsafe fn load_stock_icon(stock_icon_id: u32) -> HICON {
    let mut info: SHSTOCKICONINFO = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<SHSTOCKICONINFO>() as u32;
    if SHGetStockIconInfo(stock_icon_id, SHGSI_ICON | SHGSI_SMALLICON, &mut info) < 0 {
        return std::ptr::null_mut();
    }
    info.hIcon
}

/// Gives `tree` the same look as Windows Explorer's navigation pane: expand/collapse buttons on
/// every node (root included), full-row selection, and the system "Explorer" visual theme
/// (`SetWindowTheme`, the documented way Explorer-style apps opt in) — its dark variant when
/// `dark` is set (see `dark_mode::apply_tree`). `nwg::TreeView` doesn't expose
/// `TVS_HASBUTTONS`/`TVS_LINESATROOT`/`TVS_FULLROWSELECT` as builder flags, so they're OR'd
/// into the window style here, once, right after creation.
pub fn apply_explorer_style(tree: &nwg::TreeView, dark: bool) {
    use winapi::um::commctrl::{TVS_FULLROWSELECT, TVS_HASBUTTONS, TVS_LINESATROOT};
    use winapi::um::winuser::{GetWindowLongW, SetWindowLongW, GWL_STYLE};

    let Some(hwnd) = tree.handle.hwnd() else { return };
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(hwnd, GWL_STYLE, (style | TVS_HASBUTTONS | TVS_LINESATROOT | TVS_FULLROWSELECT) as i32);
    }
    crate::dark_mode::apply_tree(tree, dark);
}

/// Shows `icon` on `item`, both normally and while selected.
pub fn set(tree: &nwg::TreeView, item: &nwg::TreeItem, icon: NodeIcon) {
    tree.set_item_image(item, icon.index(), false);
    tree.set_item_image(item, icon.index(), true);
}

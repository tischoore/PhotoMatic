use native_windows_gui as nwg;
use winapi::shared::minwindef::{BOOL, DWORD, TRUE};
use winapi::shared::windef::{COLORREF, HWND};

/// Background of the Library tree and the photo tables in dark mode (Explorer's dark pane color).
const DARK_BACKGROUND: COLORREF = rgb(32, 32, 32);
/// Text color of the Library tree and the photo tables in dark mode.
const DARK_TEXT: COLORREF = rgb(255, 255, 255);
/// `DWMWA_USE_IMMERSIVE_DARK_MODE` (documented from Windows 10 20H1 / Windows 11).
const DWMWA_USE_IMMERSIVE_DARK_MODE: DWORD = 20;
/// The tree/list views' "use the system color" value for `TVM_SET*COLOR`/`LVM_SET*COLOR`.
const CLR_DEFAULT: COLORREF = 0xFF00_0000;

const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as COLORREF | (g as COLORREF) << 8 | (b as COLORREF) << 16
}

/// Whether Windows' "Choose your default app mode" setting is Dark, given the raw
/// `AppsUseLightTheme` registry DWORD (`0` = dark). A missing value (older Windows, or the
/// setting never touched) means light.
pub fn is_dark(apps_use_light_theme: Option<u32>) -> bool {
    apps_use_light_theme == Some(0)
}

/// The visual theme class for the Library tree and the photo tables: Explorer's own dark
/// variant in dark mode, the regular Explorer theme otherwise.
pub fn tree_theme_name(dark: bool) -> &'static str {
    if dark {
        "DarkMode_Explorer"
    } else {
        "Explorer"
    }
}

/// Reads the current Windows app mode from
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme`.
pub fn apps_use_dark_theme() -> bool {
    use winapi::um::winreg::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let value = wide("AppsUseLightTheme");
    let mut data: DWORD = 0;
    let mut size = std::mem::size_of::<DWORD>() as DWORD;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut data as *mut DWORD as *mut _,
            &mut size,
        )
    };
    is_dark(if status == 0 { Some(data) } else { None })
}

/// Gives `window`'s title bar the dark (or default light) caption. Silently does nothing on a
/// Windows version without `DWMWA_USE_IMMERSIVE_DARK_MODE`.
pub fn apply_title_bar(window: &nwg::Window, dark: bool) {
    let Some(hwnd) = window.handle.hwnd() else { return };
    set_title_bar(hwnd, dark);
}

fn set_title_bar(hwnd: HWND, dark: bool) {
    use winapi::um::dwmapi::DwmSetWindowAttribute;

    let value: BOOL = if dark { TRUE } else { 0 };
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &value as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as DWORD,
        );
    }
}

/// Applies `tree_theme_name(dark)` (which also themes the scrollbars) to any control.
fn set_theme(hwnd: HWND, dark: bool) {
    use winapi::um::uxtheme::SetWindowTheme;

    let theme = wide(tree_theme_name(dark));
    unsafe {
        SetWindowTheme(hwnd, theme.as_ptr(), std::ptr::null());
    }
}

/// Themes the Library tree for `dark`: the Explorer theme variant plus matching background
/// and text colors (the theme alone leaves the tree's own background white).
pub fn apply_tree(tree: &nwg::TreeView, dark: bool) {
    use winapi::um::commctrl::{TVM_SETBKCOLOR, TVM_SETTEXTCOLOR};
    use winapi::um::winuser::SendMessageW;

    let Some(hwnd) = tree.handle.hwnd() else { return };
    set_theme(hwnd, dark);
    let (background, text) = if dark { (DARK_BACKGROUND, DARK_TEXT) } else { (CLR_DEFAULT, CLR_DEFAULT) };
    unsafe {
        SendMessageW(hwnd, TVM_SETBKCOLOR, 0, background as isize);
        SendMessageW(hwnd, TVM_SETTEXTCOLOR, 0, text as isize);
    }
}

/// Themes a photo table (Image List / event tab) for `dark`. Does nothing in light mode, so the
/// light path never touches a list view's stock colors. The caller must build a dark list with
/// NWG's `double_buffer(false)` — NWG's buffer clears to white — and this turns on the
/// control's native `LVS_EX_DOUBLEBUFFER` instead, so it still doesn't flicker. The column
/// header keeps the light look (it has no documented dark theme).
pub fn apply_list(list: &nwg::ListView, dark: bool) {
    use winapi::um::commctrl::{
        LVM_SETBKCOLOR, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETTEXTBKCOLOR, LVM_SETTEXTCOLOR, LVS_EX_DOUBLEBUFFER,
    };
    use winapi::um::winuser::SendMessageW;

    if !dark {
        return;
    }
    let Some(hwnd) = list.handle.hwnd() else { return };
    set_theme(hwnd, dark);
    unsafe {
        SendMessageW(hwnd, LVM_SETEXTENDEDLISTVIEWSTYLE, LVS_EX_DOUBLEBUFFER as usize, LVS_EX_DOUBLEBUFFER as isize);
        SendMessageW(hwnd, LVM_SETBKCOLOR, 0, DARK_BACKGROUND as isize);
        SendMessageW(hwnd, LVM_SETTEXTBKCOLOR, 0, DARK_BACKGROUND as isize);
        SendMessageW(hwnd, LVM_SETTEXTCOLOR, 0, DARK_TEXT as isize);
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_means_dark() {
        assert!(is_dark(Some(0)));
    }

    #[test]
    fn one_or_missing_means_light() {
        assert!(!is_dark(Some(1)));
        assert!(!is_dark(None));
    }

    #[test]
    fn theme_name_follows_the_mode() {
        assert_eq!(tree_theme_name(true), "DarkMode_Explorer");
        assert_eq!(tree_theme_name(false), "Explorer");
    }

    #[test]
    fn rgb_packs_red_in_the_low_byte() {
        assert_eq!(rgb(32, 32, 32), 0x0020_2020);
        assert_eq!(rgb(1, 2, 3), 0x0003_0201);
    }
}

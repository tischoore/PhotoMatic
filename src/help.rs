//! Help > How PhotoMatic Works: the guide `Assets/How PhotoMatic works.html`, compiled into the
//! exe so it is there however PhotoMatic was installed, is written to a temp folder and opened in
//! the user's default web browser.

use std::path::{Path, PathBuf};

/// The guide's HTML, embedded at build time.
pub const GUIDE_HTML: &str = include_str!("../Assets/How PhotoMatic works.html");

/// The guide's file name, as it appears in the browser's title bar and address.
pub const GUIDE_FILE_NAME: &str = "How PhotoMatic works.html";

/// Where the guide is written before it is opened: a `PhotoMatic` folder in `temp_dir`.
pub fn guide_path(temp_dir: &Path) -> PathBuf {
    temp_dir.join("PhotoMatic").join(GUIDE_FILE_NAME)
}

/// Writes the guide to `guide_path(temp_dir)` (replacing any older copy) and returns its path.
pub fn write_guide(temp_dir: &Path) -> std::io::Result<PathBuf> {
    let path = guide_path(temp_dir);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, GUIDE_HTML)?;
    Ok(path)
}

/// Writes the guide out and opens it with the default browser (the `.html` file association).
pub fn open_guide() -> Result<(), String> {
    let path = write_guide(&std::env::temp_dir()).map_err(|err| err.to_string())?;
    shell_open(&path)
}

fn shell_open(path: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
    let verb = wide("open".as_ref());
    let file = wide(path.as_os_str());
    let result = unsafe {
        winapi::um::shellapi::ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            winapi::um::winuser::SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW reports success as a value above 32.
    if result as isize > 32 {
        Ok(())
    } else {
        Err(format!("Windows could not open {} (error {}).", path.display(), result as isize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guide_is_embedded() {
        assert!(GUIDE_HTML.contains("<html"));
    }

    #[test]
    fn the_guide_explains_the_album_mouse_controls() {
        assert!(GUIDE_HTML.contains("Mouse in Album mode"));
        assert!(GUIDE_HTML.contains("<kbd>Alt</kbd>+click"));
        assert!(GUIDE_HTML.contains("<kbd>Ctrl</kbd>+drag"));
        assert!(GUIDE_HTML.contains("<kbd>Ctrl</kbd>+mouse wheel"));
        assert!(GUIDE_HTML.contains("<th>Right-click</th>"));
    }

    #[test]
    fn the_guide_goes_in_a_photomatic_temp_folder() {
        let path = guide_path(Path::new(r"C:\Temp"));
        assert_eq!(path, PathBuf::from(r"C:\Temp\PhotoMatic\How PhotoMatic works.html"));
    }

    #[test]
    fn writing_the_guide_creates_the_file_with_its_html() {
        let temp = std::env::temp_dir().join(format!("photomatic_help_test_{}", std::process::id()));
        let path = write_guide(&temp).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), GUIDE_HTML);
        // A second write replaces the first rather than failing.
        write_guide(&temp).unwrap();
        std::fs::remove_dir_all(&temp).unwrap();
    }
}

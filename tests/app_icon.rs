//! Verifies that build.rs embeds Assets/PhotoMatic.ico into photomatic.exe as its
//! application icon, by reading the icon resources back out of the built binary.

#![cfg(windows)]

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr;

use winapi::um::libloaderapi::{
    FindResourceW, FreeLibrary, LoadLibraryExW, LoadResource, LockResource, SizeofResource,
    LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_AS_IMAGE_RESOURCE,
};
use winapi::um::winuser::{MAKEINTRESOURCEW, RT_GROUP_ICON};

/// The icon group's resource ID, as declared in Assets/PhotoMatic.rc.
const ICON_ID: u16 = 1;

/// Number of images in an ICO file / RT_GROUP_ICON resource (both start with the
/// same 6-byte ICONDIR header: reserved=0, type=1, count).
fn icon_dir_count(bytes: &[u8]) -> u16 {
    assert!(bytes.len() >= 6, "icon directory too short");
    assert_eq!(u16::from_le_bytes([bytes[0], bytes[1]]), 0, "reserved field");
    assert_eq!(u16::from_le_bytes([bytes[2], bytes[3]]), 1, "type is not ICON");
    u16::from_le_bytes([bytes[4], bytes[5]])
}

/// Reads the RT_GROUP_ICON resource with the given ID out of an executable.
fn read_group_icon(exe: &Path, id: u16) -> Option<Vec<u8>> {
    let wide: Vec<u16> = OsStr::new(exe).encode_wide().chain(Some(0)).collect();
    unsafe {
        let module = LoadLibraryExW(
            wide.as_ptr(),
            ptr::null_mut(),
            LOAD_LIBRARY_AS_DATAFILE | LOAD_LIBRARY_AS_IMAGE_RESOURCE,
        );
        assert!(!module.is_null(), "could not load {}", exe.display());
        let found = FindResourceW(module, MAKEINTRESOURCEW(id), RT_GROUP_ICON);
        let data = if found.is_null() {
            None
        } else {
            let size = SizeofResource(module, found) as usize;
            let bytes = LockResource(LoadResource(module, found)) as *const u8;
            Some(std::slice::from_raw_parts(bytes, size).to_vec())
        };
        FreeLibrary(module);
        data
    }
}

#[test]
fn source_icon_is_a_valid_ico_file() {
    let ico = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("Assets/PhotoMatic.ico"))
        .expect("Assets/PhotoMatic.ico is missing");
    assert!(icon_dir_count(&ico) > 0, "Assets/PhotoMatic.ico contains no images");
}

#[test]
fn exe_embeds_the_application_icon() {
    let exe = Path::new(env!("CARGO_BIN_EXE_photomatic"));
    let group = read_group_icon(exe, ICON_ID)
        .expect("photomatic.exe has no application icon (RT_GROUP_ICON 1)");

    let ico = std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("Assets/PhotoMatic.ico"))
        .expect("Assets/PhotoMatic.ico is missing");
    assert_eq!(
        icon_dir_count(&group),
        icon_dir_count(&ico),
        "the embedded icon does not carry every image size from Assets/PhotoMatic.ico"
    );
}

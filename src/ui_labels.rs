//! Every fixed menu/control label of the main window and the Image Viewer, kept as `const`s so
//! the `#[nwg_control(text: ...)]` declarations and the mnemonic-uniqueness tests below read the
//! exact same strings. CLAUDE.md requires every menu and actionable control to carry an `&`
//! access key unique among the labels reachable by Alt+letter at the same time; the tests here
//! check that for each window's menu bar together with its controls, and for each menu's items.

// ---- Main window: menu bar ----
pub const FILE_MENU: &str = "&File";
pub const EDIT_MENU: &str = "&Edit";
pub const VIEW_MENU: &str = "&View";
pub const PROJECT_MENU: &str = "&Project";
pub const HELP_MENU: &str = "&Help";

// ---- Main window: File menu ----
pub const FILE_NEW: &str = "&New\tCtrl+N";
pub const FILE_OPEN: &str = "&Open...\tCtrl+O";
pub const FILE_SAVE: &str = "&Save\tCtrl+S";
pub const FILE_SAVE_AS: &str = "Save &As...\tCtrl+Shift+S";
/// Submenu listing the last few projects opened or saved; its items are `recent_project_label`s.
pub const FILE_RECENT: &str = "Recent &Projects";
pub const FILE_EXIT: &str = "E&xit\tAlt+F4";

/// Longest a Recent Projects path may be in the menu before `recent_project_label` shortens it.
const RECENT_PATH_MAX_CHARS: usize = 60;

/// A File > Recent Projects item: `"&1 C:\Photos\Trip.json"` for slot `index` 0 (so Alt+1..5
/// pick them, the standard Windows recent-file convention), with any `&` in the path doubled so
/// it shows literally, and a long path shortened in the middle by `shorten_path`.
pub fn recent_project_label(index: usize, path: &std::path::Path) -> String {
    let shown = shorten_path(&path.to_string_lossy(), RECENT_PATH_MAX_CHARS).replace('&', "&&");
    format!("&{} {}", index + 1, shown)
}

/// Shortens `path` to at most `max` characters (where possible) by replacing its middle
/// folders with `…`, always keeping the root (e.g. `C:`) and the file name:
/// `C:\…\Folder\Name.json`.
fn shorten_path(path: &str, max: usize) -> String {
    if path.chars().count() <= max {
        return path.to_string();
    }
    let parts: Vec<&str> = path.split(['\\', '/']).collect();
    if parts.len() < 3 {
        return path.to_string();
    }
    let head = parts[0];
    let shortened = |tail: &[&str]| format!("{head}\\\u{2026}\\{}", tail.join("\\"));
    // Keep the file name, then add folders back from the end while the result still fits.
    let mut tail: Vec<&str> = vec![parts[parts.len() - 1]];
    for part in parts[1..parts.len() - 1].iter().rev() {
        let mut candidate = vec![*part];
        candidate.extend(&tail);
        if shortened(&candidate).chars().count() > max {
            break;
        }
        tail = candidate;
    }
    shortened(&tail)
}

// ---- Add from Library dialog ----
pub const LIBRARY_DIALOG_DESIGNS: &str = "&Designs:";
pub const LIBRARY_DIALOG_ADD: &str = "&Add";
pub const LIBRARY_DIALOG_CANCEL: &str = "&Cancel";

// ---- The Album window's Pages overview dialog ----
pub const PAGES_DIALOG_PAGES: &str = "&Pages:";
pub const PAGES_DIALOG_SPREADS: &str = "&Spreads:";
pub const PAGES_DIALOG_EARLIER: &str = "Move &Earlier";
pub const PAGES_DIALOG_LATER: &str = "Move &Later";
pub const PAGES_DIALOG_INSERT_PAGE: &str = "&Insert Page";
pub const PAGES_DIALOG_INSERT_SPREAD: &str = "&Insert Spread";
/// The design inserted pages (spreads, double-sided) use.
pub const PAGES_DIALOG_DESIGN_PAGES: &str = "&Design for new pages:";
pub const PAGES_DIALOG_DESIGN_SPREADS: &str = "&Design for new spreads:";
pub const PAGES_DIALOG_APPLY: &str = "&Apply";
pub const PAGES_DIALOG_CANCEL: &str = "&Cancel";

// ---- Paper Sizes dialog ----
pub const PAPER_SIZES_LIST: &str = "&Paper sizes:";
pub const PAPER_SIZES_DELETE: &str = "&Delete";
/// Puts back every standard paper size that was deleted.
pub const PAPER_SIZES_RESTORE: &str = "Restore &Standard Sizes";
pub const PAPER_SIZES_NAME: &str = "&Name:";
pub const PAPER_SIZES_WIDTH: &str = "&Width:";
pub const PAPER_SIZES_HEIGHT: &str = "H&eight:";
pub const PAPER_SIZES_ADD: &str = "&Add";
pub const PAPER_SIZES_CLOSE: &str = "&Close";

// ---- Settings dialog ----
pub const SETTINGS_WINDOWED: &str = "&Windowed";
pub const SETTINGS_FULLSCREEN: &str = "&Full screen";
pub const SETTINGS_OPEN_LAST_PROJECT: &str = "&Open last project at startup";
/// The Settings dialog's Snap distance box's caption (its mnemonic focuses the box).
pub const SETTINGS_SNAP_DISTANCE: &str = "&Snap distance (mm):";
pub const SETTINGS_ACCEPT: &str = "&Accept";
pub const SETTINGS_CANCEL: &str = "&Cancel";

// ---- Main window: Edit menu ----
pub const EDIT_SETTINGS: &str = "&Settings...";
pub const EDIT_ADD_COLLECTION: &str = "&Add Collection...";
/// Edit > Paper Sizes...: the user's own paper sizes, kept in the central library.
pub const EDIT_PAPER_SIZES: &str = "&Paper Sizes...";
/// Makes and stores a thumbnail of every photo that lacks an up-to-date one (`thumbnails`).
pub const EDIT_GENERATE_THUMBNAILS: &str = "Generate &Thumbnails";
/// Set Time Correction's circle view (`time_links_modal`): its buttons and camera context menu.
pub const TIME_LINKS_ALIGN: &str = "&Align Selected...";
pub const TIME_LINKS_OK: &str = "OK";
pub const TIME_LINKS_CANCEL: &str = "&Cancel";
pub const TIME_LINKS_SET_MASTER: &str = "Set as &Master Camera";
pub const TIME_LINKS_ALIGN_WITH: &str = "&Align With";
pub const TIME_LINKS_REMOVE_LINK: &str = "&Remove Link To";
/// The Library tree's camera-directory menu.
pub const DIR_OPEN_IN_EXPLORER: &str = "&Open in Explorer";
pub const DIR_IMAGE_LIST: &str = "&Image List";
pub const DIR_VIEW_IMAGES: &str = "&View Images";
/// The Library tree's camera-directory menu: brings that directory's stored thumbnails up to date.
pub const DIR_UPDATE_THUMBNAILS: &str = "Update &Thumbnails";

// ---- Main window: View menu (checkable pane toggles; no Windows-standard accelerator) ----
pub const VIEW_LIBRARY_PANE: &str = "&Library Pane";
pub const VIEW_PROPERTIES_PANE: &str = "&Properties Pane";
pub const VIEW_STATUS_BAR: &str = "Status &Bar";

// ---- Main window: Project menu ----
pub const PROJECT_SCAN: &str = "&Scan Directory";
pub const PROJECT_ADD_CAMERA_DIRECTORY: &str = "Add Camera &Directory...";
pub const PROJECT_GENERATE_METADATA: &str = "Generate &MetaData";
pub const PROJECT_UPDATE_METADATA: &str = "Update &MetaData";
pub const PROJECT_SET_TIME_CORRECTION: &str = "Set &Time Correction...";
pub const PROJECT_CLEAR_ALL_TIME_CORRECTION: &str = "Clear &All Time Correction";

// ---- Main window: Image menu ----
// Merged into the menu bar (before Help) only while the Image Viewer is docked, since a docked
// viewer is a child window and has no menu bar of its own. Its items repeat the viewer's own
// Edit/View/File items, plus Pop Out.
pub const IMAGE_MENU: &str = "&Image";
pub const IMAGE_POP_OUT: &str = "Pop &Out";
pub const IMAGE_CLOSE: &str = "Clos&e Viewer\tCtrl+W";

// ---- Main window: Album menu ----
// Merged into the menu bar (before Help) only while an Album is docked, the same way the Image
// menu is for the Image Viewer; only one of the two is ever docked and showing at a time.
pub const ALBUM_MENU: &str = "&Album";
pub const ALBUM_POP_OUT: &str = "Pop &Out";
pub const ALBUM_CLOSE: &str = "Clos&e Album\tCtrl+W";

// ---- Main window: Help menu ----
// F1 is wired in `shortcuts::resolve` (the standard Windows key for an app's help).
pub const HELP_HOW_IT_WORKS: &str = "&How PhotoMatic Works\tF1";
pub const HELP_ABOUT: &str = "&About";

// ---- Main window: toolbar ----
// Toolbar buttons deliberately carry no mnemonic, the same as a standard Windows toolbar: each
// one duplicates a menu item above, which carries the mnemonic/accelerator, and its tooltip
// names that shortcut.
pub const TOOLBAR_NEW: &str = "New";
pub const TOOLBAR_OPEN: &str = "Open";
pub const TOOLBAR_SAVE: &str = "Save";
pub const TOOLBAR_SCAN: &str = "Scan Directory";
pub const TOOLBAR_GENERATE_METADATA: &str = "Generate MetaData";
pub const TOOLBAR_UPDATE_METADATA: &str = "Update MetaData";
pub const TOOLBAR_TIME_CORRECTION: &str = "Time Correction";

// ---- Main window: Properties pane pages ----
pub const PROJECT_PAGE_BROWSE: &str = "&Browse...";
pub const PROJECT_PAGE_JPG: &str = "*.&jpg";
pub const PROJECT_PAGE_CR2: &str = "*.C&R2";
pub const PROJECT_PAGE_GIF: &str = "*.&gif";
pub const PROJECT_PAGE_LINK_RAW: &str = "&Link RAW+JPG";

pub const DIRECTORY_PAGE_EXPLORER: &str = "Open in E&xplorer";
pub const DIRECTORY_PAGE_IMAGE_LIST: &str = "&Image List";
pub const DIRECTORY_PAGE_VIEW_IMAGES: &str = "View I&mages";

pub const COLLECTION_PAGE_EDIT: &str = "E&dit...";
pub const COLLECTION_PAGE_VIEW: &str = "View I&mages";
pub const COLLECTION_PAGE_EXPORT: &str = "E&xport...";
pub const COLLECTION_PAGE_DELETE: &str = "De&lete";

pub const COLLECTIONS_PAGE_ADD: &str = "&Add Collection...";

pub const ALBUM_PAGE_OPEN: &str = "&Open Album";
pub const ALBUM_PAGE_DELETE: &str = "De&lete";

// ---- Main window: Library tree context menus ----
pub const COLLECTION_MENU_EDIT: &str = "&Edit";
pub const COLLECTION_MENU_VIEW: &str = "&View";
pub const COLLECTION_MENU_DELETE: &str = "&Delete";
// "Ex&port", not "&Export": "&Edit" already claims E within this same menu.
pub const COLLECTION_MENU_EXPORT: &str = "Ex&port...";
pub const COLLECTION_MENU_CREATE_ALBUM: &str = "Create &Album";

pub const ALBUM_MENU_OPEN: &str = "&Open";
pub const ALBUM_MENU_RENAME: &str = "&Rename";
pub const ALBUM_MENU_DELETE: &str = "&Delete";

/// The Project menu's Generate/Update MetaData item: "Generate MetaData" until the project's
/// default collection has been created for the first time, then "Update MetaData", reflecting
/// that later runs only incrementally add newly scanned images to it.
pub fn metadata_menu_label(default_collection_exists: bool) -> &'static str {
    if default_collection_exists {
        PROJECT_UPDATE_METADATA
    } else {
        PROJECT_GENERATE_METADATA
    }
}

/// The toolbar counterpart of `metadata_menu_label` (no mnemonic, see the toolbar note above).
pub fn metadata_toolbar_label(default_collection_exists: bool) -> &'static str {
    if default_collection_exists {
        TOOLBAR_UPDATE_METADATA
    } else {
        TOOLBAR_GENERATE_METADATA
    }
}

// ---- Image Viewer: menu bar ----
pub const VIEWER_FILE_MENU: &str = "&File";
pub const VIEWER_EDIT_MENU: &str = "&Edit";
pub const VIEWER_VIEW_MENU: &str = "&View";
pub const VIEWER_HELP_MENU: &str = "&Help";

pub const VIEWER_FILE_CLOSE: &str = "&Close\tCtrl+W";

pub const VIEWER_EDIT_METADATA: &str = "&Meta Data...";
pub const VIEWER_EDIT_CLEAR_TIME_CORRECTION: &str = "&Clear Time Correction";
pub const VIEWER_EDIT_ROTATE: &str = "&Rotate";
pub const VIEWER_EDIT_DELETE: &str = "De&lete\tDel";

pub const VIEWER_VIEW_PREVIOUS: &str = "Pre&vious\tLeft";
pub const VIEWER_VIEW_NEXT: &str = "&Next\tRight";
pub const VIEWER_VIEW_GO_TO: &str = "&Go To Image...\tCtrl+G";
pub const VIEWER_VIEW_PROPERTIES_PANE: &str = "&Properties Pane";
pub const VIEWER_VIEW_DOCK: &str = "&Dock";

pub const VIEWER_HELP_ABOUT: &str = "&About";

// ---- Album window: menu bar ----
pub const ALBUM_FILE_MENU: &str = "&File";
pub const ALBUM_VIEW_MENU: &str = "&View";
pub const ALBUM_HELP_MENU: &str = "&Help";

pub const ALBUM_FILE_CLOSE: &str = "&Close\tCtrl+W";
pub const ALBUM_VIEW_PREVIOUS: &str = "Pre&vious Pages\tPgUp";
pub const ALBUM_VIEW_NEXT: &str = "&Next Pages\tPgDn";
pub const ALBUM_VIEW_PROPERTIES_PANE: &str = "&Properties Pane";
pub const ALBUM_VIEW_DOCK: &str = "&Dock";
/// The menu twin of the Properties pane's padlock (checked while the settings are locked).
pub const ALBUM_VIEW_LOCK_SETTINGS: &str = "&Lock Settings";
pub const ALBUM_HELP_ABOUT: &str = "&About";

// ---- Album window: toolbar and Properties pane controls ----
// Like the viewer's, these must not collide with the main window's menu bar (with the Album
// menu merged in) while docked: F/E/V/P/A/H are taken there.
pub const ALBUM_PREVIOUS: &str = "\u{25C0} Previo&us";
pub const ALBUM_NEXT: &str = "Ne&xt \u{25B6}";
/// The forward control on the last spread of an album without a page limit: the "+".
pub const ALBUM_ADD_PAGES: &str = "+ Add Pa&ges";
pub const ALBUM_PORTRAIT: &str = "Portrai&t";
pub const ALBUM_LANDSCAPE: &str = "&Landscape";
pub const ALBUM_DOUBLE_SIDED: &str = "&Double-sided";
/// The toolbar's push-button toggle that arms drawing photo areas on the pages (Design mode).
pub const ALBUM_ADD_PHOTO_AREA: &str = "Add Photo A&rea";
/// The same toggle in Album mode, where it arms drawing text areas: the button changes label
/// with the mode (as Next turns into "+ Add Pages"), so it keeps the same access key.
pub const ALBUM_ADD_TEXT_AREA: &str = "Add Text A&rea";
/// The toolbar's push-button toggle between Design mode (down) and Album mode.
pub const ALBUM_DESIGN_MODE: &str = "Desig&n Mode";
/// Design mode's forward control on the last design: the "+" that adds a design.
pub const ALBUM_ADD_DESIGN: &str = "+ Ne&w Design";

// ---- Album window: View menu and the merged Album menu's twin of the toggle ----
pub const ALBUM_VIEW_ADD_PHOTO_AREA: &str = "Add Photo &Area";
pub const ALBUM_VIEW_ADD_TEXT_AREA: &str = "Add &Text Area";
pub const ALBUM_VIEW_DESIGN_MODE: &str = "De&sign Mode";

// ---- Album window: the Designs strip's context menu, and the photo-area popup ----
/// The Designs strip's context menu (both modes; Rename and Delete Design only in Design mode). F2 is the Windows-standard rename key,
/// wired in `album_shortcuts::resolve`.
pub const ALBUM_DESIGN_RENAME: &str = "&Rename	F2";
pub const ALBUM_DESIGN_DELETE: &str = "&Delete Design";
/// Copies the design into the central design library, for use in any project's albums.
pub const ALBUM_DESIGN_SAVE_TO_LIBRARY: &str = "Save to &Library";
/// Opens the Add from Library dialog: copies a library design into this album.
pub const ALBUM_DESIGN_ADD_FROM_LIBRARY: &str = "Add from L&ibrary...";
pub const ALBUM_POPUP_DELETE: &str = "&Delete";
/// The photo-area popup's border colour button: opens the standard Windows colour dialog.
pub const ALBUM_POPUP_BORDER_COLOR: &str = "&Color...";
/// The "+ New Design" kind menu (double-sided albums).
pub const ALBUM_NEW_PAGE_DESIGN: &str = "One &Page Design";
pub const ALBUM_NEW_SPREAD_DESIGN: &str = "&Spread Design";
/// Album mode: right-clicking a filled photo area.
pub const ALBUM_REMOVE_PHOTO: &str = "&Remove Photo";
/// Removes the page (or, double-sided, the whole spread) shown; asks first.
pub const ALBUM_REMOVE_PAGE: &str = "Re&move Page...";
/// Opens the Pages overview (toolbar button; the menus' twin is `ALBUM_VIEW_PAGES`).
pub const ALBUM_PAGES: &str = "Page&s...";
/// Inserts a blank page — double-sided, a blank spread — after the one shown (toolbar button,
/// menus and the canvas context menu).
pub const ALBUM_INSERT_PAGE: &str = "&Insert Page";
/// The View menu's, the merged Album menu's and the canvas context menu's Pages overview.
pub const ALBUM_VIEW_PAGES: &str = "Pa&ges...";
/// Album mode: every canvas context menu (empty spot, photo area, text area) ends with Export,
/// as does the Library tree's album menu.
/// No Windows-standard accelerator exists for Export, so it has a mnemonic only.
pub const ALBUM_EXPORT: &str = "E&xport...";

// ---- The album's Export dialog and its progress window ----
pub const ALBUM_EXPORT_FILE: &str = "Output &file:";
pub const ALBUM_EXPORT_BROWSE: &str = "&Browse...";
/// The output paper (only sizes with the album's aspect ratio, or Custom with linked Width and
/// Height).
pub const ALBUM_EXPORT_PAPER: &str = "&Paper size:";
pub const ALBUM_EXPORT_WIDTH: &str = "&Width:";
pub const ALBUM_EXPORT_HEIGHT: &str = "H&eight:";
pub const ALBUM_EXPORT_HIGH: &str = "&High";
pub const ALBUM_EXPORT_MEDIUM: &str = "&Medium";
pub const ALBUM_EXPORT_LOW: &str = "&Low";
pub const ALBUM_EXPORT_OK: &str = "E&xport";
pub const ALBUM_EXPORT_CANCEL: &str = "&Cancel";

// ---- Album window: a text area's context menu (Album mode) ----
// Ctrl+B/I/U, Ctrl+L/E/R and Ctrl+A are wired in `album_shortcuts::resolve_text`; Cut, Copy and
// Paste are the edit box's own Ctrl+X/C/V; Delete is the album's Delete key.
pub const TEXT_MENU_FONT: &str = "&Font...";
pub const TEXT_MENU_SIZE: &str = "&Size";
pub const TEXT_MENU_ALIGNMENT: &str = "A&lignment";
pub const TEXT_MENU_ALIGN_LEFT: &str = "&Left	Ctrl+L";
pub const TEXT_MENU_ALIGN_CENTER: &str = "&Center	Ctrl+E";
pub const TEXT_MENU_ALIGN_RIGHT: &str = "&Right	Ctrl+R";
pub const TEXT_MENU_BOLD: &str = "&Bold	Ctrl+B";
pub const TEXT_MENU_ITALIC: &str = "&Italic	Ctrl+I";
pub const TEXT_MENU_UNDERLINE: &str = "&Underline	Ctrl+U";
pub const TEXT_MENU_COLOR: &str = "Text C&olor...";
pub const TEXT_MENU_BACKGROUND: &str = "Back&ground...";
pub const TEXT_MENU_CUT: &str = "Cu&t	Ctrl+X";
pub const TEXT_MENU_COPY: &str = "Cop&y	Ctrl+C";
pub const TEXT_MENU_PASTE: &str = "&Paste	Ctrl+V";
pub const TEXT_MENU_SELECT_ALL: &str = "Select &All	Ctrl+A";
pub const TEXT_MENU_DELETE: &str = "&Delete Text Area	Del";

// ---- Album window: a text area's Background dialog ----
// OK and Cancel are the dialog's Enter and Esc keys, as in every Windows dialog.
pub const TEXT_BACKGROUND_TITLE: &str = "Text Area Background";
pub const TEXT_BACKGROUND_COLOR_CAPTION: &str = "Background color:";
pub const TEXT_BACKGROUND_COLOR: &str = "&Color...";
pub const TEXT_BACKGROUND_OPACITY: &str = "&Opacity (%):";
pub const TEXT_BACKGROUND_MARGIN: &str = "&Margin (mm):";
pub const TEXT_BACKGROUND_HINT: &str = "0 % = no background, 100 % = solid.";
pub const TEXT_BACKGROUND_OK: &str = "OK";
pub const TEXT_BACKGROUND_CANCEL: &str = "Cancel";

// ---- Image Viewer: toolbar and Properties pane controls ----
// Not "&Prev": while docked, the viewer's controls share Alt+letters with the main window's
// menu bar, where Alt+P is &Project (and V/E/R are taken too).
pub const VIEWER_PREV: &str = "Previo&us";
pub const VIEWER_NEXT: &str = "Ne&xt";
pub const VIEWER_TOGGLE_RAW: &str = "Toggle RA&W";
pub const VIEWER_DELETE: &str = "De&lete";
pub const VIEWER_ROTATE: &str = "&Rotate";
pub const VIEWER_AUTO_CORRECT: &str = "Auto &Correct";
/// Enabled only while the viewer was opened from the album to pick a photo for a photo area.
pub const VIEWER_SELECT: &str = "&Select";

// ---- Image Viewer: Edit menu twin of Select (and the merged Image menu's) ----
pub const VIEWER_EDIT_SELECT: &str = "&Select for Album";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mnemonics::duplicates;

    const MAIN_MENU_BAR: [&str; 5] = [FILE_MENU, EDIT_MENU, VIEW_MENU, PROJECT_MENU, HELP_MENU];
    const VIEWER_MENU_BAR: [&str; 4] = [VIEWER_FILE_MENU, VIEWER_EDIT_MENU, VIEWER_VIEW_MENU, VIEWER_HELP_MENU];

    fn with_menu_bar(bar: &[&'static str], controls: &[&'static str]) -> Vec<&'static str> {
        bar.iter().chain(controls).copied().collect()
    }

    #[test]
    fn recent_project_items_are_numbered_one_to_five() {
        use crate::mnemonics::mnemonic;
        let path = std::path::Path::new(r"C:\Photos\Trip.json");
        assert_eq!(recent_project_label(0, path), r"&1 C:\Photos\Trip.json");
        for index in 0..5 {
            let expected = char::from_digit(index as u32 + 1, 10).unwrap();
            assert_eq!(mnemonic(&recent_project_label(index, path)), Some(expected));
        }
    }

    #[test]
    fn recent_project_label_shows_ampersands_literally() {
        let label = recent_project_label(1, std::path::Path::new(r"C:\Tom & Ann\Wedding.json"));
        assert_eq!(label, r"&2 C:\Tom && Ann\Wedding.json");
        assert_eq!(crate::mnemonics::mnemonic(&label), Some('2'));
    }

    #[test]
    fn long_recent_paths_are_shortened_in_the_middle() {
        let long = r"C:\Users\someone\Pictures\Projects\2026\Summer holiday in Denmark\Holiday.json";
        let shown = shorten_path(long, 60);
        assert!(shown.chars().count() <= 60, "{shown}");
        assert!(shown.starts_with("C:\\\u{2026}\\"), "{shown}");
        assert!(shown.ends_with(r"\Summer holiday in Denmark\Holiday.json"), "{shown}");
        assert_eq!(shorten_path(r"C:\Short\Name.json", 60), r"C:\Short\Name.json");
    }

    #[test]
    fn paper_sizes_dialog_mnemonics_are_unique() {
        let labels = [
            PAPER_SIZES_LIST,
            PAPER_SIZES_DELETE,
            PAPER_SIZES_RESTORE,
            PAPER_SIZES_NAME,
            PAPER_SIZES_WIDTH,
            PAPER_SIZES_HEIGHT,
            PAPER_SIZES_ADD,
            PAPER_SIZES_CLOSE,
        ];
        assert!(duplicates(&labels).is_empty());
    }

    #[test]
    fn library_dialog_mnemonics_are_unique() {
        assert!(duplicates(&[LIBRARY_DIALOG_DESIGNS, LIBRARY_DIALOG_ADD, LIBRARY_DIALOG_CANCEL]).is_empty());
        for list in [PAGES_DIALOG_PAGES, PAGES_DIALOG_SPREADS] {
            for insert in [PAGES_DIALOG_INSERT_PAGE, PAGES_DIALOG_INSERT_SPREAD] {
                let labels = [list, PAGES_DIALOG_DESIGN_PAGES, PAGES_DIALOG_EARLIER, PAGES_DIALOG_LATER, insert, PAGES_DIALOG_APPLY, PAGES_DIALOG_CANCEL];
                assert!(duplicates(&labels).is_empty(), "duplicate mnemonic in {labels:?}");
            }
        }
    }

    #[test]
    fn settings_dialog_mnemonics_are_unique() {
        let labels = [SETTINGS_WINDOWED, SETTINGS_FULLSCREEN, SETTINGS_OPEN_LAST_PROJECT, SETTINGS_SNAP_DISTANCE, SETTINGS_ACCEPT, SETTINGS_CANCEL];
        assert!(duplicates(&labels).is_empty());
    }

    #[test]
    fn the_time_correction_circle_view_has_unique_mnemonics() {
        assert!(duplicates(&[TIME_LINKS_ALIGN, TIME_LINKS_OK, TIME_LINKS_CANCEL]).is_empty());
        assert!(duplicates(&[TIME_LINKS_SET_MASTER, TIME_LINKS_ALIGN_WITH, TIME_LINKS_REMOVE_LINK]).is_empty());
    }

    #[test]
    fn the_directory_menu_has_unique_mnemonics() {
        assert!(duplicates(&[DIR_OPEN_IN_EXPLORER, DIR_IMAGE_LIST, DIR_VIEW_IMAGES, DIR_UPDATE_THUMBNAILS]).is_empty());
    }

    #[test]
    fn main_menu_bar_mnemonics_are_unique() {
        assert!(duplicates(&MAIN_MENU_BAR).is_empty());
    }

    #[test]
    fn every_main_menu_has_unique_item_mnemonics() {
        for items in [
            &[FILE_NEW, FILE_OPEN, FILE_SAVE, FILE_SAVE_AS, FILE_RECENT, FILE_EXIT][..],
            &[EDIT_SETTINGS, EDIT_ADD_COLLECTION, EDIT_PAPER_SIZES, EDIT_GENERATE_THUMBNAILS][..],
            &[VIEW_LIBRARY_PANE, VIEW_PROPERTIES_PANE, VIEW_STATUS_BAR][..],
            &[
                PROJECT_SCAN,
                PROJECT_ADD_CAMERA_DIRECTORY,
                PROJECT_GENERATE_METADATA,
                PROJECT_SET_TIME_CORRECTION,
                PROJECT_CLEAR_ALL_TIME_CORRECTION,
            ][..],
            &[
                PROJECT_SCAN,
                PROJECT_ADD_CAMERA_DIRECTORY,
                PROJECT_UPDATE_METADATA,
                PROJECT_SET_TIME_CORRECTION,
                PROJECT_CLEAR_ALL_TIME_CORRECTION,
            ][..],
            &[HELP_HOW_IT_WORKS, HELP_ABOUT][..],
        ] {
            assert!(duplicates(items).is_empty(), "duplicate mnemonic in {items:?}");
        }
    }

    #[test]
    fn toolbar_buttons_carry_no_mnemonics() {
        for label in [
            TOOLBAR_NEW,
            TOOLBAR_OPEN,
            TOOLBAR_SAVE,
            TOOLBAR_SCAN,
            TOOLBAR_GENERATE_METADATA,
            TOOLBAR_UPDATE_METADATA,
            TOOLBAR_TIME_CORRECTION,
        ] {
            assert_eq!(crate::mnemonics::mnemonic(label), None, "{label}");
        }
    }

    /// Only one Properties page is visible at a time, so each page is checked on its own,
    /// together with the menu bar (whose Alt+letters are live alongside it).
    #[test]
    fn each_properties_page_is_unique_against_the_menu_bar() {
        for page in [
            &[PROJECT_PAGE_BROWSE, PROJECT_PAGE_JPG, PROJECT_PAGE_CR2, PROJECT_PAGE_GIF, PROJECT_PAGE_LINK_RAW][..],
            &[DIRECTORY_PAGE_EXPLORER, DIRECTORY_PAGE_IMAGE_LIST, DIRECTORY_PAGE_VIEW_IMAGES][..],
            &[COLLECTION_PAGE_EDIT, COLLECTION_PAGE_VIEW, COLLECTION_PAGE_EXPORT, COLLECTION_PAGE_DELETE][..],
            &[COLLECTIONS_PAGE_ADD][..],
        ] {
            let labels = with_menu_bar(&MAIN_MENU_BAR, page);
            assert!(duplicates(&labels).is_empty(), "duplicate mnemonic in {labels:?}");
        }
    }

    #[test]
    fn metadata_labels_switch_once_the_default_collection_exists() {
        assert_eq!(metadata_menu_label(false), PROJECT_GENERATE_METADATA);
        assert_eq!(metadata_menu_label(true), PROJECT_UPDATE_METADATA);
        assert_eq!(metadata_toolbar_label(false), TOOLBAR_GENERATE_METADATA);
        assert_eq!(metadata_toolbar_label(true), TOOLBAR_UPDATE_METADATA);
    }

    #[test]
    fn viewer_menu_bar_and_controls_have_unique_mnemonics() {
        let labels = with_menu_bar(
            &VIEWER_MENU_BAR,
            &[VIEWER_PREV, VIEWER_NEXT, VIEWER_TOGGLE_RAW, VIEWER_DELETE, VIEWER_ROTATE, VIEWER_AUTO_CORRECT, VIEWER_SELECT],
        );
        assert!(duplicates(&labels).is_empty(), "duplicate mnemonic in {labels:?}");
    }

    /// Docked, the viewer's controls sit under the main window's menu bar with the Image menu
    /// merged in, so their Alt+letters must not collide with it.
    #[test]
    fn docked_viewer_controls_are_unique_against_the_merged_menu_bar() {
        let bar = [FILE_MENU, EDIT_MENU, VIEW_MENU, PROJECT_MENU, IMAGE_MENU, HELP_MENU];
        let labels = with_menu_bar(
            &bar,
            &[VIEWER_PREV, VIEWER_NEXT, VIEWER_TOGGLE_RAW, VIEWER_DELETE, VIEWER_ROTATE, VIEWER_AUTO_CORRECT, VIEWER_SELECT],
        );
        assert!(duplicates(&labels).is_empty(), "duplicate mnemonic in {labels:?}");
    }

    #[test]
    fn image_menu_has_unique_item_mnemonics() {
        let items = [
            VIEWER_EDIT_METADATA,
            VIEWER_EDIT_CLEAR_TIME_CORRECTION,
            VIEWER_EDIT_ROTATE,
            VIEWER_EDIT_DELETE,
            VIEWER_EDIT_SELECT,
            VIEWER_VIEW_PREVIOUS,
            VIEWER_VIEW_NEXT,
            VIEWER_VIEW_GO_TO,
            VIEWER_VIEW_PROPERTIES_PANE,
            IMAGE_POP_OUT,
            IMAGE_CLOSE,
        ];
        assert!(duplicates(&items).is_empty(), "duplicate mnemonic in {items:?}");
    }

    const ALBUM_CONTROLS: [&str; 12] = [
        ALBUM_PREVIOUS,
        ALBUM_NEXT,
        ALBUM_ADD_PAGES,
        ALBUM_ADD_DESIGN,
        ALBUM_PORTRAIT,
        ALBUM_LANDSCAPE,
        ALBUM_DOUBLE_SIDED,
        ALBUM_ADD_PHOTO_AREA,
        ALBUM_DESIGN_MODE,
        ALBUM_PAGES,
        ALBUM_INSERT_PAGE,
        ALBUM_MENU,
    ];

    #[test]
    fn floating_album_menu_bar_and_controls_have_unique_mnemonics() {
        let labels = with_menu_bar(&[ALBUM_FILE_MENU, ALBUM_VIEW_MENU, ALBUM_HELP_MENU], &ALBUM_CONTROLS[..11]);
        assert!(duplicates(&labels).is_empty(), "duplicate mnemonic in {labels:?}");
    }

    /// Docked, the album's controls sit under the main window's menu bar with the Album menu
    /// merged in (`ALBUM_CONTROLS` ends with it).
    #[test]
    fn docked_album_controls_are_unique_against_the_merged_menu_bar() {
        let labels = with_menu_bar(&MAIN_MENU_BAR, &ALBUM_CONTROLS);
        assert!(duplicates(&labels).is_empty(), "duplicate mnemonic in {labels:?}");
    }

    #[test]
    fn every_album_menu_has_unique_item_mnemonics() {
        for items in [
            &[ALBUM_FILE_CLOSE][..],
            &[
                ALBUM_VIEW_PREVIOUS,
                ALBUM_VIEW_NEXT,
                ALBUM_VIEW_ADD_PHOTO_AREA,
                ALBUM_VIEW_ADD_TEXT_AREA,
                ALBUM_VIEW_DESIGN_MODE,
                ALBUM_VIEW_PROPERTIES_PANE,
                ALBUM_VIEW_LOCK_SETTINGS,
                ALBUM_VIEW_DOCK,
                ALBUM_VIEW_PAGES,
                ALBUM_INSERT_PAGE,
            ][..],
            &[ALBUM_HELP_ABOUT][..],
            &[
                ALBUM_VIEW_PREVIOUS,
                ALBUM_VIEW_NEXT,
                ALBUM_VIEW_ADD_PHOTO_AREA,
                ALBUM_VIEW_ADD_TEXT_AREA,
                ALBUM_VIEW_DESIGN_MODE,
                ALBUM_VIEW_PROPERTIES_PANE,
                ALBUM_VIEW_LOCK_SETTINGS,
                ALBUM_VIEW_PAGES,
                ALBUM_INSERT_PAGE,
                ALBUM_POP_OUT,
                ALBUM_CLOSE,
            ][..],
            &[ALBUM_DESIGN_RENAME, ALBUM_DESIGN_DELETE, ALBUM_DESIGN_SAVE_TO_LIBRARY, ALBUM_DESIGN_ADD_FROM_LIBRARY][..],
            &[ALBUM_NEW_PAGE_DESIGN, ALBUM_NEW_SPREAD_DESIGN][..],
            &[ALBUM_REMOVE_PHOTO, ALBUM_INSERT_PAGE, ALBUM_REMOVE_PAGE, ALBUM_VIEW_PAGES, ALBUM_EXPORT][..],
            &[ALBUM_INSERT_PAGE, ALBUM_REMOVE_PAGE, ALBUM_VIEW_PAGES, ALBUM_EXPORT][..],
            &[
                TEXT_MENU_FONT,
                TEXT_MENU_SIZE,
                TEXT_MENU_ALIGNMENT,
                TEXT_MENU_BOLD,
                TEXT_MENU_ITALIC,
                TEXT_MENU_UNDERLINE,
                TEXT_MENU_COLOR,
                TEXT_MENU_BACKGROUND,
                TEXT_MENU_CUT,
                TEXT_MENU_COPY,
                TEXT_MENU_PASTE,
                TEXT_MENU_SELECT_ALL,
                TEXT_MENU_DELETE,
                ALBUM_REMOVE_PAGE,
                ALBUM_EXPORT,
            ][..],
            &[TEXT_MENU_ALIGN_LEFT, TEXT_MENU_ALIGN_CENTER, TEXT_MENU_ALIGN_RIGHT][..],
            // The Export dialog and its progress window are windows of their own.
            &[
                ALBUM_EXPORT_FILE,
                ALBUM_EXPORT_BROWSE,
                ALBUM_EXPORT_PAPER,
                ALBUM_EXPORT_WIDTH,
                ALBUM_EXPORT_HEIGHT,
                ALBUM_EXPORT_HIGH,
                ALBUM_EXPORT_MEDIUM,
                ALBUM_EXPORT_LOW,
                ALBUM_EXPORT_OK,
                ALBUM_EXPORT_CANCEL,
            ][..],
            // The photo-area popup is a window of its own, with its own access keys.
            &[ALBUM_POPUP_DELETE, ALBUM_POPUP_BORDER_COLOR][..],
            // The text area's Background dialog.
            &[TEXT_BACKGROUND_COLOR, TEXT_BACKGROUND_OPACITY, TEXT_BACKGROUND_MARGIN][..],
        ] {
            assert!(duplicates(items).is_empty(), "duplicate mnemonic in {items:?}");
        }
    }

    /// The Add Photo Area / Add Text Area toggle is one button that changes label with the
    /// mode, so in Album mode its Add Text Area label must be just as unique.
    #[test]
    fn the_album_mode_toolbar_toggle_keeps_a_unique_mnemonic() {
        let mut album_mode = ALBUM_CONTROLS;
        album_mode[7] = ALBUM_ADD_TEXT_AREA;
        let floating = with_menu_bar(&[ALBUM_FILE_MENU, ALBUM_VIEW_MENU, ALBUM_HELP_MENU], &album_mode[..11]);
        assert!(duplicates(&floating).is_empty(), "duplicate mnemonic in {floating:?}");
        let docked = with_menu_bar(&MAIN_MENU_BAR, &album_mode);
        assert!(duplicates(&docked).is_empty(), "duplicate mnemonic in {docked:?}");
    }

    #[test]
    fn the_image_and_album_menus_have_distinct_mnemonics() {
        assert!(duplicates(&[FILE_MENU, EDIT_MENU, VIEW_MENU, PROJECT_MENU, IMAGE_MENU, ALBUM_MENU, HELP_MENU]).is_empty());
    }

    #[test]
    fn library_tree_context_menus_have_unique_item_mnemonics() {
        for items in [
            &[COLLECTION_MENU_EDIT, COLLECTION_MENU_VIEW, COLLECTION_MENU_DELETE, COLLECTION_MENU_EXPORT, COLLECTION_MENU_CREATE_ALBUM][..],
            &[ALBUM_MENU_OPEN, ALBUM_MENU_RENAME, ALBUM_MENU_DELETE, ALBUM_EXPORT][..],
        ] {
            assert!(duplicates(items).is_empty(), "duplicate mnemonic in {items:?}");
        }
    }

    #[test]
    fn album_properties_page_is_unique_against_the_menu_bar() {
        let labels = with_menu_bar(&MAIN_MENU_BAR, &[ALBUM_PAGE_OPEN, ALBUM_PAGE_DELETE]);
        assert!(duplicates(&labels).is_empty(), "duplicate mnemonic in {labels:?}");
    }

    #[test]
    fn every_viewer_menu_has_unique_item_mnemonics() {
        for items in [
            &[VIEWER_FILE_CLOSE][..],
            &[VIEWER_EDIT_METADATA, VIEWER_EDIT_CLEAR_TIME_CORRECTION, VIEWER_EDIT_ROTATE, VIEWER_EDIT_DELETE][..],
            &[VIEWER_VIEW_PREVIOUS, VIEWER_VIEW_NEXT, VIEWER_VIEW_GO_TO, VIEWER_VIEW_PROPERTIES_PANE, VIEWER_VIEW_DOCK][..],
            &[VIEWER_HELP_ABOUT][..],
        ] {
            assert!(duplicates(items).is_empty(), "duplicate mnemonic in {items:?}");
        }
    }
}

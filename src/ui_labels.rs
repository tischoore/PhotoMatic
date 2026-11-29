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
pub const FILE_EXIT: &str = "E&xit\tAlt+F4";

// ---- Main window: Edit menu ----
pub const EDIT_SETTINGS: &str = "&Settings...";
pub const EDIT_ADD_COLLECTION: &str = "&Add Collection...";

// ---- Main window: View menu (checkable pane toggles; no Windows-standard accelerator) ----
pub const VIEW_LIBRARY_PANE: &str = "&Library Pane";
pub const VIEW_PROPERTIES_PANE: &str = "&Properties Pane";
pub const VIEW_STATUS_BAR: &str = "Status &Bar";

// ---- Main window: Project menu ----
pub const PROJECT_SCAN: &str = "&Scan Directory";
pub const PROJECT_ADD_CAMERA_DIRECTORY: &str = "Add Camera &Directory...";
pub const PROJECT_GENERATE_METADATA: &str = "Generate &MetaData";
pub const PROJECT_UPDATE_METADATA: &str = "Update &MetaData";
pub const PROJECT_GENERATE_EVENTS: &str = "Generate &Events";
pub const PROJECT_SET_TIME_CORRECTION: &str = "Set &Time Correction...";
pub const PROJECT_CLEAR_ALL_TIME_CORRECTION: &str = "Clear &All Time Correction";

// ---- Main window: Image menu ----
// Merged into the menu bar (before Help) only while the Image Viewer is docked, since a docked
// viewer is a child window and has no menu bar of its own. Its items repeat the viewer's own
// Edit/View/File items, plus Pop Out.
pub const IMAGE_MENU: &str = "&Image";
pub const IMAGE_POP_OUT: &str = "Pop &Out";
pub const IMAGE_CLOSE: &str = "Clos&e Viewer\tCtrl+W";

// ---- Main window: Help menu ----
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
pub const TOOLBAR_GENERATE_EVENTS: &str = "Generate Events";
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

pub const EVENT_PAGE_VIEW_IMAGES: &str = "View I&mages";
pub const EVENT_PAGE_PREVIOUS: &str = "P&revious";
pub const EVENT_PAGE_NEXT: &str = "&Next";

pub const COLLECTION_PAGE_EDIT: &str = "E&dit...";
pub const COLLECTION_PAGE_VIEW: &str = "View I&mages";
pub const COLLECTION_PAGE_EXPORT: &str = "E&xport...";
pub const COLLECTION_PAGE_DELETE: &str = "De&lete";

pub const EVENTS_PAGE_GENERATE: &str = "&Generate Events";
pub const COLLECTIONS_PAGE_ADD: &str = "&Add Collection...";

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

// ---- Image Viewer: toolbar and Properties pane controls ----
// Not "&Prev": while docked, the viewer's controls share Alt+letters with the main window's
// menu bar, where Alt+P is &Project (and V/E/R are taken too).
pub const VIEWER_PREV: &str = "Previo&us";
pub const VIEWER_NEXT: &str = "Ne&xt";
pub const VIEWER_TOGGLE_RAW: &str = "Toggle RA&W";
pub const VIEWER_DELETE: &str = "De&lete";
pub const VIEWER_ROTATE: &str = "&Rotate";
pub const VIEWER_AUTO_CORRECT: &str = "Auto &Correct";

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
    fn main_menu_bar_mnemonics_are_unique() {
        assert!(duplicates(&MAIN_MENU_BAR).is_empty());
    }

    #[test]
    fn every_main_menu_has_unique_item_mnemonics() {
        for items in [
            &[FILE_NEW, FILE_OPEN, FILE_SAVE, FILE_SAVE_AS, FILE_EXIT][..],
            &[EDIT_SETTINGS, EDIT_ADD_COLLECTION][..],
            &[VIEW_LIBRARY_PANE, VIEW_PROPERTIES_PANE, VIEW_STATUS_BAR][..],
            &[
                PROJECT_SCAN,
                PROJECT_ADD_CAMERA_DIRECTORY,
                PROJECT_GENERATE_METADATA,
                PROJECT_GENERATE_EVENTS,
                PROJECT_SET_TIME_CORRECTION,
                PROJECT_CLEAR_ALL_TIME_CORRECTION,
            ][..],
            &[
                PROJECT_SCAN,
                PROJECT_ADD_CAMERA_DIRECTORY,
                PROJECT_UPDATE_METADATA,
                PROJECT_GENERATE_EVENTS,
                PROJECT_SET_TIME_CORRECTION,
                PROJECT_CLEAR_ALL_TIME_CORRECTION,
            ][..],
            &[HELP_ABOUT][..],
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
            TOOLBAR_GENERATE_EVENTS,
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
            &[EVENT_PAGE_VIEW_IMAGES, EVENT_PAGE_PREVIOUS, EVENT_PAGE_NEXT][..],
            &[COLLECTION_PAGE_EDIT, COLLECTION_PAGE_VIEW, COLLECTION_PAGE_EXPORT, COLLECTION_PAGE_DELETE][..],
            &[EVENTS_PAGE_GENERATE][..],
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
            &[VIEWER_PREV, VIEWER_NEXT, VIEWER_TOGGLE_RAW, VIEWER_DELETE, VIEWER_ROTATE, VIEWER_AUTO_CORRECT],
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
            &[VIEWER_PREV, VIEWER_NEXT, VIEWER_TOGGLE_RAW, VIEWER_DELETE, VIEWER_ROTATE, VIEWER_AUTO_CORRECT],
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
            VIEWER_VIEW_PREVIOUS,
            VIEWER_VIEW_NEXT,
            VIEWER_VIEW_GO_TO,
            VIEWER_VIEW_PROPERTIES_PANE,
            IMAGE_POP_OUT,
            IMAGE_CLOSE,
        ];
        assert!(duplicates(&items).is_empty(), "duplicate mnemonic in {items:?}");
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

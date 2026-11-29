use crate::collection_tree::TreeNodeKind;
use crate::db::models::DirectoryRecord;
use crate::project::FileExtensions;

/// The fixed ordering of known extensions, each paired with the `FileExtensions`
/// flag that says whether it's currently selected for the project. A directory
/// node only gets a count child for the ones that are enabled.
const TYPES: [(&str, fn(&FileExtensions) -> bool); 3] =
    [("jpg", |e| e.jpg), ("cr2", |e| e.cr2), ("gif", |e| e.gif)];

/// One top-level directory node in the Left Navigation tree, with a per-type
/// image count (in `TYPES` order) for each currently-enabled File Type only —
/// a disabled type has no entry at all, not just a zero count.
#[derive(Debug, Clone, PartialEq)]
pub struct NavDirNode {
    pub dir_name: String,
    pub type_counts: Vec<(&'static str, i64)>,
}

/// Builds one `NavDirNode` per row in `dirs`, pulling each enabled `TYPES` count
/// out of `counts` (as returned by `ProjectDb::directory_type_counts`); types not
/// selected in `extensions` are omitted entirely. Pure and GUI/DB-free so this
/// shape is unit-testable on its own.
pub fn build(
    dirs: &[DirectoryRecord],
    counts: &[(Option<String>, String, i64)],
    extensions: &FileExtensions,
) -> Vec<NavDirNode> {
    dirs.iter()
        .map(|dir| {
            let type_counts = TYPES
                .iter()
                .filter(|(_, enabled)| enabled(extensions))
                .map(|&(ext, _)| {
                    let count = counts
                        .iter()
                        .find(|(dir_name, image_type, _)| {
                            dir_name.as_deref() == Some(dir.dir_name.as_str()) && image_type == ext
                        })
                        .map(|(_, _, count)| *count)
                        .unwrap_or(0);
                    (ext, count)
                })
                .collect();
            NavDirNode { dir_name: dir.dir_name.clone(), type_counts }
        })
        .collect()
}

/// Extracts the extension from a File Type leaf's label (`"jpg (12)"` -> `Some("jpg")`),
/// the inverse of the `format!("{ext} ({count})")` used to build that label in `refresh_nav_tree`.
pub fn parse_type_label(label: &str) -> Option<&str> {
    label.split_once(" (").map(|(ext, _)| ext)
}

/// The Project root node's label: the project file's name, or "Untitled project" before the
/// project has been saved for the first time.
pub fn project_label(project_name: Option<&str>) -> String {
    project_name.filter(|name| !name.is_empty()).unwrap_or("Untitled project").to_string()
}

/// A directory node's label: its name followed by its total photo count across every enabled
/// File Type (e.g. `"50D (412)"`), the same `name (n)` convention File Type and event-type nodes
/// already use.
pub fn directory_label(node: &NavDirNode) -> String {
    let total: i64 = node.type_counts.iter().map(|(_, count)| count).sum();
    format!("{} ({total})", node.dir_name)
}

/// Recovers a directory's name from its node label — the inverse of `directory_label`. Splits
/// on the *last* `" ("`, since the count suffix is always last but a directory name may itself
/// contain `" ("`. A label with no count suffix is returned unchanged.
pub fn directory_name_from_label(label: &str) -> &str {
    label.rsplit_once(" (").map(|(name, _)| name).unwrap_or(label)
}

/// A collection node's label: its name, photo count, and shortcut key (e.g.
/// `"Landscape (37) \u{b7} L"`), so a collection's size and the key that toggles it in the
/// Image Viewer are visible without opening it. The shortcut is shown upper-case, the way
/// Windows displays key names.
pub fn collection_label(name: &str, photo_count: i64, shortcut: &str) -> String {
    format!("{name} ({photo_count}) \u{b7} {}", shortcut.to_uppercase())
}

/// Which stock shell icon a tree node shows. Purely a display choice — kept as its own enum
/// (rather than mapping `TreeNodeKind` straight to a Win32 constant) so the mapping is testable
/// without any Win32 call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeIcon {
    Camera,
    Folder,
    Document,
    Stack,
    Files,
    StuffedFolder,
    Pictures,
}

impl NodeIcon {
    /// Every variant, in image-list order — `tree_icons::install` adds one icon per entry, so a
    /// variant's position here is its image-list index (`index`).
    pub const ALL: [NodeIcon; 7] = [
        NodeIcon::Camera,
        NodeIcon::Folder,
        NodeIcon::Document,
        NodeIcon::Stack,
        NodeIcon::Files,
        NodeIcon::StuffedFolder,
        NodeIcon::Pictures,
    ];

    /// This icon's index in the tree's image list (its position in `ALL`).
    pub fn index(self) -> i32 {
        Self::ALL.iter().position(|icon| *icon == self).unwrap_or(0) as i32
    }

    /// The `SHSTOCKICONID` (`SHGetStockIconInfo`) this icon is loaded from — Windows' own stock
    /// shell icons, so the tree matches Explorer and nothing needs bundling.
    pub fn stock_icon_id(self) -> u32 {
        match self {
            NodeIcon::Camera => 100,       // SIID_DEVICECAMERA
            NodeIcon::Folder => 3,         // SIID_FOLDER
            NodeIcon::Document => 1,       // SIID_DOCASSOC
            NodeIcon::Stack => 55,         // SIID_STACK
            NodeIcon::Files => 74,         // SIID_MIXEDFILES
            NodeIcon::StuffedFolder => 57, // SIID_STUFFEDFOLDER
            NodeIcon::Pictures => 72,      // SIID_IMAGEFILES
        }
    }
}

/// The icon each kind of tree node shows: a camera for the project, folders for directories, a
/// document for a File Type leaf, stacks for the event grouping nodes, a mixed-files icon for one
/// event, and picture icons for collections (albums).
pub fn node_icon(kind: TreeNodeKind) -> NodeIcon {
    match kind {
        TreeNodeKind::Project => NodeIcon::Camera,
        TreeNodeKind::Directory => NodeIcon::Folder,
        TreeNodeKind::FileType => NodeIcon::Document,
        TreeNodeKind::EventsRoot | TreeNodeKind::EventType => NodeIcon::Stack,
        TreeNodeKind::Event(_) => NodeIcon::Files,
        TreeNodeKind::CollectionsRoot => NodeIcon::StuffedFolder,
        TreeNodeKind::Collection(_) => NodeIcon::Pictures,
        TreeNodeKind::AlbumsRoot => NodeIcon::StuffedFolder,
        TreeNodeKind::Album(_) => NodeIcon::Document,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> DirectoryRecord {
        DirectoryRecord { dir_name: name.to_string(), author: String::new(), camera_type: String::new() }
    }

    #[test]
    fn no_directories_produces_no_nodes() {
        assert_eq!(build(&[], &[], &FileExtensions::default()), vec![]);
    }

    #[test]
    fn directory_with_no_images_shows_all_enabled_types_at_zero() {
        let nodes = build(&[dir("sub")], &[], &FileExtensions::default());
        assert_eq!(nodes, vec![NavDirNode { dir_name: "sub".to_string(), type_counts: vec![("jpg", 0), ("cr2", 0), ("gif", 0)] }]);
    }

    #[test]
    fn counts_land_on_the_matching_type_in_fixed_order() {
        let counts = vec![
            (Some("sub".to_string()), "gif".to_string(), 3),
            (Some("sub".to_string()), "jpg".to_string(), 12),
        ];
        let nodes = build(&[dir("sub")], &counts, &FileExtensions::default());
        assert_eq!(nodes[0].type_counts, vec![("jpg", 12), ("cr2", 0), ("gif", 3)]);
    }

    #[test]
    fn counts_do_not_leak_across_directories_or_from_root_level_files() {
        let counts = vec![
            (None, "jpg".to_string(), 5),                        // root-level files, no directory
            (Some("other".to_string()), "jpg".to_string(), 7),    // a different directory
        ];
        let nodes = build(&[dir("sub")], &counts, &FileExtensions::default());
        assert_eq!(nodes[0].type_counts, vec![("jpg", 0), ("cr2", 0), ("gif", 0)]);
    }

    #[test]
    fn disabled_type_is_omitted_even_when_it_has_counts() {
        let counts = vec![(Some("sub".to_string()), "gif".to_string(), 9)];
        let extensions = FileExtensions { jpg: true, cr2: true, gif: false };
        let nodes = build(&[dir("sub")], &counts, &extensions);
        assert_eq!(nodes[0].type_counts, vec![("jpg", 0), ("cr2", 0)]);
    }

    #[test]
    fn all_types_disabled_produces_empty_type_counts_but_keeps_the_directory() {
        let extensions = FileExtensions { jpg: false, cr2: false, gif: false };
        let nodes = build(&[dir("sub")], &[], &extensions);
        assert_eq!(nodes, vec![NavDirNode { dir_name: "sub".to_string(), type_counts: vec![] }]);
    }

    #[test]
    fn parse_type_label_extracts_extension_from_count_suffix() {
        assert_eq!(parse_type_label("jpg (12)"), Some("jpg"));
    }

    #[test]
    fn parse_type_label_returns_none_for_a_bare_string() {
        assert_eq!(parse_type_label("50D"), None);
    }

    #[test]
    fn project_label_falls_back_to_untitled() {
        assert_eq!(project_label(Some("Holiday")), "Holiday");
        assert_eq!(project_label(None), "Untitled project");
        assert_eq!(project_label(Some("")), "Untitled project");
    }

    #[test]
    fn directory_label_sums_the_enabled_type_counts() {
        let node = NavDirNode { dir_name: "50D".to_string(), type_counts: vec![("jpg", 400), ("cr2", 12)] };
        assert_eq!(directory_label(&node), "50D (412)");
    }

    #[test]
    fn directory_name_from_label_inverts_directory_label_even_with_parentheses_in_the_name() {
        let node = NavDirNode { dir_name: "Trip (day 1)".to_string(), type_counts: vec![("jpg", 3)] };
        assert_eq!(directory_name_from_label(&directory_label(&node)), "Trip (day 1)");
        assert_eq!(directory_name_from_label("bare"), "bare");
    }

    #[test]
    fn collection_label_shows_count_and_upper_case_shortcut() {
        assert_eq!(collection_label("Landscape", 37, "l"), "Landscape (37) \u{b7} L");
    }

    #[test]
    fn node_icon_maps_every_kind() {
        assert_eq!(node_icon(TreeNodeKind::Project), NodeIcon::Camera);
        assert_eq!(node_icon(TreeNodeKind::Directory), NodeIcon::Folder);
        assert_eq!(node_icon(TreeNodeKind::FileType), NodeIcon::Document);
        assert_eq!(node_icon(TreeNodeKind::EventsRoot), NodeIcon::Stack);
        assert_eq!(node_icon(TreeNodeKind::EventType), NodeIcon::Stack);
        assert_eq!(node_icon(TreeNodeKind::Event(4)), NodeIcon::Files);
        assert_eq!(node_icon(TreeNodeKind::CollectionsRoot), NodeIcon::StuffedFolder);
        assert_eq!(node_icon(TreeNodeKind::Collection(2)), NodeIcon::Pictures);
        assert_eq!(node_icon(TreeNodeKind::AlbumsRoot), NodeIcon::StuffedFolder);
        assert_eq!(node_icon(TreeNodeKind::Album(2)), NodeIcon::Document);
    }

    #[test]
    fn node_icon_indices_are_distinct_positions_in_all() {
        for (position, icon) in NodeIcon::ALL.iter().enumerate() {
            assert_eq!(icon.index(), position as i32);
        }
    }
}

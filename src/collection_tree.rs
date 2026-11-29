/// What kind of `nav_tree` node an item represents, decoded from its `lParam` (plus, for the
/// two kinds that carry no `lParam` of their own, its parent's). An event leaf rides a positive
/// id (see `event_tree.rs`); a collection leaf rides the *negative* of its id, so the two never
/// collide even though `events.id` and `collections.id` are independent sequences that can both
/// start at 1. The fixed structural nodes (Project root, Events/Collections roots, event-type
/// nodes) ride reserved sentinel values at the very bottom of the `isize` range, far below any
/// real collection id's negation. A directory node and a File Type leaf carry no id at all
/// (`lParam` 0, NWG's default for a plain `insert_item`) and are told apart by their parent: a
/// directory hangs directly off the Project root, a File Type leaf off a directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TreeNodeKind {
    Project,
    Directory,
    FileType,
    EventsRoot,
    EventType,
    Event(i64),
    CollectionsRoot,
    Collection(i64),
    AlbumsRoot,
    Album(i64),
}

/// `lParam` of the single Project root node every other node hangs off.
pub const PROJECT_PARAM: isize = isize::MIN;
/// `lParam` of the fixed "Events" root node.
pub const EVENTS_ROOT_PARAM: isize = isize::MIN + 1;
/// `lParam` of the fixed "Collections" root node.
pub const COLLECTIONS_ROOT_PARAM: isize = isize::MIN + 2;
/// `lParam` of every event-type node (Tight Burst/Session/Multi-hour) under the Events root.
pub const EVENT_TYPE_PARAM: isize = isize::MIN + 3;
/// `lParam` of the fixed "Albums" root node. Its album leaves carry their (positive) album id,
/// told apart from an event leaf's positive id by this parent — see `classify`.
pub const ALBUMS_ROOT_PARAM: isize = isize::MIN + 4;

/// Encodes a collection id as a tree item's `lParam`. `collections.id` (an `INTEGER PRIMARY
/// KEY`) is always >= 1, so this can never produce `0` and collide with a node that carries
/// no id at all.
pub fn encode_collection_param(id: i64) -> isize {
    -(id as isize)
}

/// Decodes a tree item's `lParam` (and its parent's, for the id-less kinds) back into what kind
/// of node it represents — used by `nav_tree_click`/`nav_tree_right_click` and by the
/// Properties pane's page selection. `parent_param` is `None` for a top-level item.
pub fn classify(param: isize, parent_param: Option<isize>) -> TreeNodeKind {
    match param {
        PROJECT_PARAM => TreeNodeKind::Project,
        EVENTS_ROOT_PARAM => TreeNodeKind::EventsRoot,
        COLLECTIONS_ROOT_PARAM => TreeNodeKind::CollectionsRoot,
        EVENT_TYPE_PARAM => TreeNodeKind::EventType,
        ALBUMS_ROOT_PARAM => TreeNodeKind::AlbumsRoot,
        // Checked before the event arm: an album leaf's id is positive too.
        p if p > 0 && parent_param == Some(ALBUMS_ROOT_PARAM) => TreeNodeKind::Album(p as i64),
        p if p > 0 => TreeNodeKind::Event(p as i64),
        p if p < 0 => TreeNodeKind::Collection(-p as i64),
        _ if parent_param == Some(PROJECT_PARAM) || parent_param.is_none() => TreeNodeKind::Directory,
        _ => TreeNodeKind::FileType,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positive_param_decodes_as_an_event() {
        assert_eq!(classify(7, Some(EVENT_TYPE_PARAM)), TreeNodeKind::Event(7));
    }

    #[test]
    fn negative_param_decodes_as_a_collection() {
        assert_eq!(classify(encode_collection_param(3), Some(COLLECTIONS_ROOT_PARAM)), TreeNodeKind::Collection(3));
    }

    #[test]
    fn encode_collection_param_is_the_negative_of_the_id() {
        assert_eq!(encode_collection_param(5), -5);
    }

    #[test]
    fn sentinels_decode_as_their_structural_node() {
        assert_eq!(classify(PROJECT_PARAM, None), TreeNodeKind::Project);
        assert_eq!(classify(EVENTS_ROOT_PARAM, Some(PROJECT_PARAM)), TreeNodeKind::EventsRoot);
        assert_eq!(classify(COLLECTIONS_ROOT_PARAM, Some(PROJECT_PARAM)), TreeNodeKind::CollectionsRoot);
        assert_eq!(classify(EVENT_TYPE_PARAM, Some(EVENTS_ROOT_PARAM)), TreeNodeKind::EventType);
    }

    #[test]
    fn zero_param_under_the_project_root_is_a_directory() {
        assert_eq!(classify(0, Some(PROJECT_PARAM)), TreeNodeKind::Directory);
    }

    #[test]
    fn zero_param_under_a_directory_is_a_file_type() {
        assert_eq!(classify(0, Some(0)), TreeNodeKind::FileType);
    }

    #[test]
    fn a_positive_param_under_the_albums_root_is_an_album_not_an_event() {
        assert_eq!(classify(7, Some(ALBUMS_ROOT_PARAM)), TreeNodeKind::Album(7));
        assert_eq!(classify(7, Some(EVENT_TYPE_PARAM)), TreeNodeKind::Event(7));
    }

    #[test]
    fn the_albums_root_sentinel_decodes_as_the_albums_root() {
        assert_eq!(classify(ALBUMS_ROOT_PARAM, Some(PROJECT_PARAM)), TreeNodeKind::AlbumsRoot);
    }

    #[test]
    fn sentinels_never_collide_with_a_realistic_collection_id() {
        let id = i64::from(i32::MAX);
        assert_eq!(classify(encode_collection_param(id), Some(COLLECTIONS_ROOT_PARAM)), TreeNodeKind::Collection(id));
    }
}

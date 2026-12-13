//! The rules of the Album window's Pages overview and Insert Page, pure and unit-tested.
//!
//! Pages are moved and inserted in *units*: a whole spread in a double-sided album (so a spread
//! design and what's on it never come apart), a page in a single-sided one. Everything stored on
//! a unit is keyed by its first page, so a new order is carried out by renumbering those keys
//! (`page_mapping`, then `db::albums::rearrange_pages`). Two units never move: the cover (page 1)
//! and, double-sided, a lone last page (moving it would leave a one-page spread in the middle and
//! turn every later page to the other side).

use crate::album_layout;
use crate::db::models::AlbumRecord;

/// One page (single-sided) or spread (double-sided) of the album as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unit {
    pub first_page: i64,
    pub last_page: i64,
    /// The cover, or a lone last page of a double-sided album: stays where it is.
    pub fixed: bool,
}

impl Unit {
    fn pages(&self) -> i64 {
        self.last_page - self.first_page + 1
    }
}

/// One place in a new page order: a unit the album has, or a blank one inserted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Existing(Unit),
    /// A blank page (single-sided) or spread (double-sided): no photos or text, and the design
    /// chosen for it in the Pages overview (`None`: none yet).
    New(Option<i64>),
}

impl Slot {
    fn fixed(&self) -> bool {
        matches!(self, Slot::Existing(u) if u.fixed)
    }

    fn pages(&self, double_sided: bool) -> i64 {
        match self {
            Slot::Existing(unit) => unit.pages(),
            Slot::New(_) if double_sided => 2,
            Slot::New(_) => 1,
        }
    }
}

/// The album's units, in order.
pub fn units(album: &AlbumRecord) -> Vec<Unit> {
    let count = album_layout::spread_count(album.page_count, album.double_sided);
    (0..count)
        .map(|index| {
            let spread = album_layout::spread_at(index, album.page_count, album.double_sided);
            let first_page = album_layout::first_page(spread);
            let last_page = spread.right.or(spread.left).unwrap_or(first_page).max(first_page);
            let lone_last = album.double_sided && index > 0 && spread.right.is_none();
            Unit { first_page, last_page, fixed: index == 0 || lone_last }
        })
        .collect()
}

/// The album's order as it is.
pub fn current_order(album: &AlbumRecord) -> Vec<Slot> {
    units(album).into_iter().map(Slot::Existing).collect()
}

/// The places (indices into `order`, before which a unit goes) where units may be dropped or
/// inserted, as (lowest, highest): after the cover and, when the last unit is fixed, before it.
pub fn drop_limits(order: &[Slot]) -> (usize, usize) {
    let last_fixed = order.len() > 1 && order.last().is_some_and(Slot::fixed);
    (1, if last_fixed { order.len() - 1 } else { order.len() })
}

/// Whether the unit at `index` may be selected to move.
pub fn movable(order: &[Slot], index: usize) -> bool {
    order.get(index).is_some_and(|slot| !slot.fixed())
}

/// Moves the `selected` units (fixed ones are ignored) together, in their order, to just before
/// `drop_index` of `order` (clamped after the cover and before a fixed last unit). Returns the
/// new order and the moved units' new indices, or `None` when nothing movable is selected.
pub fn move_units(order: &[Slot], selected: &[usize], drop_index: usize) -> Option<(Vec<Slot>, Vec<usize>)> {
    let mut picked: Vec<usize> = selected.iter().copied().filter(|&i| movable(order, i)).collect();
    picked.sort_unstable();
    picked.dedup();
    if picked.is_empty() {
        return None;
    }
    let (low, high) = drop_limits(order);
    let drop_index = drop_index.clamp(low, high);
    let moving: Vec<Slot> = picked.iter().map(|&i| order[i]).collect();
    let mut rest: Vec<Slot> = order.iter().enumerate().filter(|(i, _)| !picked.contains(i)).map(|(_, s)| *s).collect();
    let at = drop_index - picked.iter().filter(|&&i| i < drop_index).count();
    rest.splice(at..at, moving);
    Some((rest, (at..at + picked.len()).collect()))
}

/// Moves the selection one place earlier (`-1`) or later (`1`) — the keyboard's way of
/// dragging. `None` when it can't go further.
pub fn nudge(order: &[Slot], selected: &[usize], step: i64) -> Option<(Vec<Slot>, Vec<usize>)> {
    let mut picked: Vec<usize> = selected.iter().copied().filter(|&i| movable(order, i)).collect();
    picked.sort_unstable();
    let (first, last) = (*picked.first()?, *picked.last()?);
    let (low, high) = drop_limits(order);
    let drop_index = if step < 0 {
        first.checked_sub(1).filter(|&d| d >= low)?
    } else {
        let d = last + 2;
        if d > high {
            return None;
        }
        d
    };
    move_units(order, &picked, drop_index)
}

/// Whether a blank unit may be inserted before `index` of `order`: never before the cover or
/// after a lone last page, and not at all in an album with a fixed page count (as "+ Add Pages"
/// is greyed out there).
pub fn can_insert_at(album: &AlbumRecord, order: &[Slot], index: usize) -> bool {
    let (low, high) = drop_limits(order);
    album.page_limit.is_none() && (low..=high).contains(&index)
}

/// `order` with a blank unit using `design` (`None`: no design) before `index`, if allowed
/// (`can_insert_at`).
pub fn insert_at(album: &AlbumRecord, order: &[Slot], index: usize, design: Option<i64>) -> Option<Vec<Slot>> {
    if !can_insert_at(album, order, index) {
        return None;
    }
    let mut order = order.to_vec();
    order.insert(index, Slot::New(design));
    Some(order)
}

/// `order` with `design` chosen for every inserted unit among `selected`; `None` when none of
/// them is an inserted one (the album's own pages keep their designs).
pub fn with_new_design(order: &[Slot], selected: &[usize], design: Option<i64>) -> Option<Vec<Slot>> {
    let mut order = order.to_vec();
    let mut changed = false;
    for &index in selected {
        if let Some(slot @ Slot::New(_)) = order.get_mut(index) {
            *slot = Slot::New(design);
            changed = true;
        }
    }
    changed.then_some(order)
}

/// The design shared by the inserted units among `selected`: `Some(design)` when there is at
/// least one and they all use the same one (`design` itself may be `None`: no design).
pub fn selected_new_design(order: &[Slot], selected: &[usize]) -> Option<Option<i64>> {
    let mut designs = selected.iter().filter_map(|&i| match order.get(i) {
        Some(Slot::New(design)) => Some(*design),
        _ => None,
    });
    let first = designs.next()?;
    designs.all(|d| d == first).then_some(first)
}

/// The designs to select for the inserted units once `order` is applied: (their first page,
/// design), for those that have one.
pub fn new_designs(album: &AlbumRecord, order: &[Slot]) -> Vec<(i64, i64)> {
    let (firsts, _) = first_pages(album, order);
    order
        .iter()
        .zip(firsts)
        .filter_map(|(slot, first)| match slot {
            Slot::New(Some(design)) => Some((first, *design)),
            _ => None,
        })
        .collect()
}

/// Where Insert puts a blank unit: after the last selected unit, or at the end when nothing is
/// selected. `None` where that isn't allowed (`can_insert_at`).
pub fn insert_index(album: &AlbumRecord, order: &[Slot], selected: &[usize]) -> Option<usize> {
    let index = selected.iter().max().map_or(drop_limits(order).1, |&last| last + 1);
    can_insert_at(album, order, index).then_some(index)
}

/// The first page each slot of `order` gets, and the album's new page count.
pub fn first_pages(album: &AlbumRecord, order: &[Slot]) -> (Vec<i64>, i64) {
    let mut next = 1;
    let firsts = order
        .iter()
        .map(|slot| {
            let first = next;
            next += slot.pages(album.double_sided);
            first
        })
        .collect();
    (firsts, next - 1)
}

/// What Apply does to the stored pages: every unit's (old first page, new first page) that
/// changes, and the album's new page count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mapping {
    pub moves: Vec<(i64, i64)>,
    pub page_count: i64,
}

pub fn page_mapping(album: &AlbumRecord, order: &[Slot]) -> Mapping {
    let (firsts, page_count) = first_pages(album, order);
    let moves = order
        .iter()
        .zip(firsts)
        .filter_map(|(slot, new)| match slot {
            Slot::Existing(unit) if unit.first_page != new => Some((unit.first_page, new)),
            _ => None,
        })
        .collect();
    Mapping { moves, page_count }
}

/// Where page `old_first` (a unit's first page before the change) is afterwards.
pub fn moved_page(mapping: &Mapping, old_first: i64) -> i64 {
    mapping.moves.iter().find(|(old, _)| *old == old_first).map_or(old_first, |(_, new)| *new)
}

/// `album` after `mapping`: its new page count, still showing the unit it showed (at its new
/// place), or `show_first_page` when given.
pub fn album_after(album: &AlbumRecord, mapping: &Mapping, show_first_page: Option<i64>) -> AlbumRecord {
    let shown = album_layout::first_page(album_layout::spread_at(album_layout::album_spread_index(album), album.page_count, album.double_sided));
    let current_page = show_first_page.unwrap_or_else(|| moved_page(mapping, shown));
    AlbumRecord { page_count: mapping.page_count, current_page, ..album.clone() }
}

/// Whether `order` differs from the album as it is.
pub fn is_changed(album: &AlbumRecord, order: &[Slot]) -> bool {
    order != current_order(album).as_slice()
}

/// The thumbnail captions for `order`, by the pages each unit will have: "Cover",
/// "Pages 4–5", "Page 6", with "(new)" on inserted ones.
pub fn captions(album: &AlbumRecord, order: &[Slot]) -> Vec<String> {
    let (firsts, _) = first_pages(album, order);
    order
        .iter()
        .zip(firsts)
        .enumerate()
        .map(|(index, (slot, first))| {
            let last = first + slot.pages(album.double_sided) - 1;
            let text = if index == 0 {
                "Cover".to_string()
            } else if last > first {
                format!("Pages {first}\u{2013}{last}")
            } else {
                format!("Page {first}")
            };
            if matches!(slot, Slot::New(_)) {
                format!("{text} (new)")
            } else {
                text
            }
        })
        .collect()
}

/// Insert Page: the order with a blank unit right after the one shown, and that new unit's
/// first page. `None` where inserting isn't allowed (`can_insert_at`).
pub fn insert_after_shown(album: &AlbumRecord) -> Option<(Vec<Slot>, i64)> {
    let order = current_order(album);
    let index = album_layout::album_spread_index(album) as usize + 1;
    let order = insert_at(album, &order, index, None)?;
    let (firsts, _) = first_pages(album, &order);
    Some((order, firsts[index]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn album(page_count: i64, double_sided: bool) -> AlbumRecord {
        AlbumRecord {
            id: 1,
            guid: "g".into(),
            collection_id: 1,
            name: "Trip".into(),
            paper_size: "A4".into(),
            orientation: "portrait".into(),
            margin_mm: 10.0,
            page_count,
            page_limit: None,
            double_sided,
            current_page: 1,
            settings_locked: false,
            default_border_width_mm: 0.0,
            default_corner_radius_mm: 0.0,
            paper: None,
        }
    }

    fn firsts(order: &[Slot]) -> Vec<i64> {
        order.iter().map(|s| if let Slot::Existing(u) = s { u.first_page } else { 0 }).collect()
    }

    #[test]
    fn a_double_sided_album_is_cut_into_the_cover_and_spreads() {
        let u = units(&album(6, true));
        let ranges: Vec<(i64, i64, bool)> = u.iter().map(|u| (u.first_page, u.last_page, u.fixed)).collect();
        assert_eq!(ranges, [(1, 1, true), (2, 3, false), (4, 5, false), (6, 6, true)], "a lone last page is fixed");
        let even: Vec<bool> = units(&album(5, true)).iter().map(|u| u.fixed).collect();
        assert_eq!(even, [true, false, false]);
    }

    #[test]
    fn a_single_sided_album_is_cut_into_pages_with_the_cover_fixed() {
        let u = units(&album(3, false));
        assert_eq!(u.iter().map(|u| (u.first_page, u.last_page, u.fixed)).collect::<Vec<_>>(), [(1, 1, true), (2, 2, false), (3, 3, false)]);
    }

    #[test]
    fn selected_units_move_together_and_keep_their_order() {
        let order = current_order(&album(5, false)); // 1 2 3 4 5
        let (moved, sel) = move_units(&order, &[3, 1], 5).unwrap();
        assert_eq!(firsts(&moved), [1, 3, 5, 2, 4]);
        assert_eq!(sel, [3, 4]);
        let (moved, sel) = move_units(&order, &[4], 1).unwrap();
        assert_eq!(firsts(&moved), [1, 5, 2, 3, 4]);
        assert_eq!(sel, [1]);
    }

    #[test]
    fn nothing_lands_before_the_cover_or_after_a_lone_last_page() {
        let order = current_order(&album(6, true)); // cover, 2-3, 4-5, 6
        let (moved, _) = move_units(&order, &[2], 0).unwrap();
        assert_eq!(firsts(&moved), [1, 4, 2, 6]);
        let (moved, _) = move_units(&order, &[1], 99).unwrap();
        assert_eq!(firsts(&moved), [1, 4, 2, 6]);
        assert_eq!(move_units(&order, &[0, 3], 2), None, "fixed units can't be moved");
    }

    #[test]
    fn nudging_moves_one_place_and_stops_at_the_ends() {
        let order = current_order(&album(4, false));
        assert_eq!(firsts(&nudge(&order, &[2], -1).unwrap().0), [1, 3, 2, 4]);
        assert_eq!(firsts(&nudge(&order, &[2], 1).unwrap().0), [1, 2, 4, 3]);
        assert_eq!(nudge(&order, &[1], -1), None);
        assert_eq!(nudge(&order, &[3], 1), None);
    }

    #[test]
    fn blank_units_are_inserted_only_where_allowed() {
        let a = album(6, true);
        let order = current_order(&a);
        assert!(!can_insert_at(&a, &order, 0), "before the cover");
        assert!(can_insert_at(&a, &order, 1));
        assert!(can_insert_at(&a, &order, 3), "before the lone last page");
        assert!(!can_insert_at(&a, &order, 4), "after the lone last page");
        let fixed = AlbumRecord { page_limit: Some(6), ..a.clone() };
        assert!(!can_insert_at(&fixed, &order, 1), "a fixed page count");
        assert_eq!(insert_at(&a, &order, 2, Some(7)).unwrap()[2], Slot::New(Some(7)));
    }

    #[test]
    fn a_design_is_chosen_only_for_inserted_units() {
        let a = album(3, false);
        let order = insert_at(&a, &current_order(&a), 1, None).unwrap(); // 1, new, 2, 3
        let order = insert_at(&a, &order, 4, Some(5)).unwrap(); // 1, new, 2, 3, new(5)
        assert_eq!(selected_new_design(&order, &[1, 2]), Some(None));
        assert_eq!(selected_new_design(&order, &[1, 4]), None, "different designs");
        assert_eq!(selected_new_design(&order, &[2]), None, "not an inserted page");
        assert_eq!(with_new_design(&order, &[2], Some(3)), None, "the album's own pages keep theirs");
        let order = with_new_design(&order, &[1, 2, 4], Some(3)).unwrap();
        assert_eq!((order[1], order[2], order[4]), (Slot::New(Some(3)), current_order(&a)[1], Slot::New(Some(3))));
        assert_eq!(new_designs(&a, &order), [(2, 3), (5, 3)]);
    }

    #[test]
    fn insert_goes_after_the_selection_or_at_the_end() {
        let a = album(6, true); // cover, 2-3, 4-5, 6
        let order = current_order(&a);
        assert_eq!(insert_index(&a, &order, &[1]), Some(2));
        assert_eq!(insert_index(&a, &order, &[0]), Some(1), "after the cover");
        assert_eq!(insert_index(&a, &order, &[]), Some(3), "the end, before the lone last page");
        assert_eq!(insert_index(&a, &order, &[3]), None, "after the lone last page");
        assert_eq!(drop_limits(&order), (1, 3));
    }

    #[test]
    fn the_mapping_renumbers_moved_units_and_counts_new_pages() {
        let a = album(5, true); // cover, 2-3, 4-5
        let order = current_order(&a);
        let order = insert_at(&a, &order, 1, Some(9)).unwrap(); // cover, new, 2-3, 4-5
        let (order, _) = move_units(&order, &[3], 1).unwrap(); // cover, 4-5, new, 2-3
        let mapping = page_mapping(&a, &order);
        assert_eq!(mapping, Mapping { moves: vec![(4, 2), (2, 6)], page_count: 7 });
        assert_eq!(new_designs(&a, &order), [(4, 9)], "the inserted spread gets its design at its new place");
        assert_eq!(captions(&a, &order), ["Cover", "Pages 2\u{2013}3", "Pages 4\u{2013}5 (new)", "Pages 6\u{2013}7"]);
        assert!(is_changed(&a, &order));
        assert!(!is_changed(&a, &current_order(&a)));
    }

    #[test]
    fn the_album_keeps_showing_the_same_spread_after_a_move() {
        let a = AlbumRecord { current_page: 4, ..album(5, true) };
        let (order, _) = move_units(&current_order(&a), &[2], 1).unwrap();
        let after = album_after(&a, &page_mapping(&a, &order), None);
        assert_eq!((after.current_page, after.page_count), (2, 5));
    }

    #[test]
    fn insert_page_adds_a_blank_unit_after_the_one_shown() {
        let a = AlbumRecord { current_page: 2, ..album(5, true) };
        let (order, first) = insert_after_shown(&a).unwrap();
        assert_eq!(firsts(&order), [1, 2, 0, 4]);
        assert_eq!(first, 4);
        assert_eq!(page_mapping(&a, &order), Mapping { moves: vec![(4, 6)], page_count: 7 });

        let single = AlbumRecord { current_page: 1, ..album(2, false) };
        assert_eq!(insert_after_shown(&single).unwrap().1, 2, "after the cover");
        let lone = AlbumRecord { current_page: 4, ..album(4, true) };
        assert_eq!(insert_after_shown(&lone), None, "after a lone last page");
    }
}

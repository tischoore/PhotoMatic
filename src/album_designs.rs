//! The rules of an album's designs and their photo areas, kept free of NWG and SQLite so they
//! are unit-tested on their own: design kinds and where a design sits on the canvas, the
//! geometry of rotated photo areas (hit-testing, staying on the pages), snapping, letter order
//! and layers, rescaling on a paper change, which designs a page/spread can select, and the
//! Album canvas's mouse interaction as a small state machine.
//!
//! Every coordinate here is in mm, in **design coordinates**: measured from the design's
//! top-left corner, which is the top-left of its (left) page.

use crate::album_layout::{self, CanvasLayout, PxRect, Spread};
use crate::db::models::{AreaPhotoRecord, DesignAreaRecord, DesignRecord};

/// A point in mm (or, for the pixel helpers, in canvas pixels).
pub type Point = (f64, f64);

// ---- Design kinds and placement ----

/// Whether a design lays out one page or two facing pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesignKind {
    Page,
    Spread,
}

impl DesignKind {
    /// The `album_designs.kind` text.
    pub fn key(self) -> &'static str {
        match self {
            DesignKind::Page => "page",
            DesignKind::Spread => "spread",
        }
    }

    /// Parses `album_designs.kind`; anything unknown is a page design.
    pub fn from_key(key: &str) -> DesignKind {
        if key == "spread" {
            DesignKind::Spread
        } else {
            DesignKind::Page
        }
    }
}

/// The kind of design a spread takes: a spread design only where two facing pages are shown
/// (so never on the front page, a lone last page, or in a single-sided album).
pub fn kind_for(spread: Spread, double_sided: bool) -> DesignKind {
    if double_sided && spread.left.is_some() && spread.right.is_some() {
        DesignKind::Spread
    } else {
        DesignKind::Page
    }
}

/// A design's width and height in mm.
pub fn design_extent(kind: DesignKind, page_mm: (f64, f64)) -> (f64, f64) {
    match kind {
        DesignKind::Page => page_mm,
        DesignKind::Spread => (page_mm.0 * 2.0, page_mm.1),
    }
}

/// The canvas pixel where the design's top-left corner sits: the top-left of the spread's first
/// shown page (the right slot for the front page, the left slot for a lone last page).
pub fn design_origin_px(layout: &CanvasLayout) -> Point {
    let page = layout.pages.first().map(|(_, r)| *r).unwrap_or(layout.spread);
    (page.left as f64, page.top as f64)
}

/// A design point in mm to canvas pixels.
pub fn mm_to_px(origin: Point, scale: f64, p: Point) -> Point {
    (origin.0 + p.0 * scale, origin.1 + p.1 * scale)
}

/// A canvas pixel to a design point in mm.
pub fn px_to_mm(origin: Point, scale: f64, p: Point) -> Point {
    let scale = scale.max(1e-9);
    ((p.0 - origin.0) / scale, (p.1 - origin.1) / scale)
}

// ---- Geometry ----

/// A photo area's geometry: centre and size in mm, and its rotation about the centre in
/// degrees (clockwise on screen, 0 ≤ rotation < 360).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geom {
    pub center: Point,
    pub size: (f64, f64),
    pub rotation_deg: f64,
}

/// The geometry stored in an area row.
pub fn geom(area: &DesignAreaRecord) -> Geom {
    Geom { center: (area.center_x_mm, area.center_y_mm), size: (area.width_mm, area.height_mm), rotation_deg: area.rotation_deg }
}

/// `area` with its geometry replaced by `g`.
pub fn with_geom(area: &DesignAreaRecord, g: Geom) -> DesignAreaRecord {
    DesignAreaRecord {
        center_x_mm: g.center.0,
        center_y_mm: g.center.1,
        width_mm: g.size.0,
        height_mm: g.size.1,
        rotation_deg: g.rotation_deg,
        ..area.clone()
    }
}

/// An axis-aligned rectangle in mm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MmRect {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Geom {
    /// The four corners, in order top-left, top-right, bottom-right, bottom-left (before
    /// rotation), so the first is where the area's letter goes.
    pub fn corners(&self) -> [Point; 4] {
        let (hw, hh) = (self.size.0 / 2.0, self.size.1 / 2.0);
        let (sin, cos) = self.rotation_deg.to_radians().sin_cos();
        [(-hw, -hh), (hw, -hh), (hw, hh), (-hw, hh)]
            .map(|(x, y)| (self.center.0 + x * cos - y * sin, self.center.1 + x * sin + y * cos))
    }

    /// The axis-aligned box around the (rotated) area.
    pub fn bounding_box(&self) -> MmRect {
        let c = self.corners();
        let xs = c.map(|p| p.0);
        let ys = c.map(|p| p.1);
        MmRect {
            left: xs.iter().cloned().fold(f64::INFINITY, f64::min),
            top: ys.iter().cloned().fold(f64::INFINITY, f64::min),
            right: xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
            bottom: ys.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
        }
    }

    /// Whether `p` lies inside the (rotated) area.
    pub fn contains_point(&self, p: Point) -> bool {
        let (sin, cos) = self.rotation_deg.to_radians().sin_cos();
        let (dx, dy) = (p.0 - self.center.0, p.1 - self.center.1);
        let (x, y) = (dx * cos + dy * sin, -dx * sin + dy * cos);
        x.abs() <= self.size.0 / 2.0 && y.abs() <= self.size.1 / 2.0
    }

    fn translated(&self, dx: f64, dy: f64) -> Geom {
        Geom { center: (self.center.0 + dx, self.center.1 + dy), ..*self }
    }
}

/// The areas in paint order: furthest back first (by layer, then creation order).
pub fn paint_order(areas: &[DesignAreaRecord]) -> Vec<&DesignAreaRecord> {
    let mut sorted: Vec<&DesignAreaRecord> = areas.iter().collect();
    sorted.sort_by_key(|a| (a.layer, a.id));
    sorted
}

/// The topmost area under `p` (highest layer, then the newest), if any.
pub fn hit_test(areas: &[DesignAreaRecord], p: Point) -> Option<i64> {
    paint_order(areas).into_iter().rev().find(|a| geom(a).contains_point(p)).map(|a| a.id)
}

/// Something the canvas's mouse can draw, move and rotate: a design's photo area (Design mode)
/// or a page's text area (Album mode).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shape {
    pub id: i64,
    pub geom: Geom,
    /// Higher is in front; ties go to the newer (higher id).
    pub layer: i64,
}

/// A design's photo areas as `Shape`s.
pub fn area_shapes(areas: &[DesignAreaRecord]) -> Vec<Shape> {
    areas.iter().map(|a| Shape { id: a.id, geom: geom(a), layer: a.layer }).collect()
}

/// The topmost shape under `p` (highest layer, then the newest), if any.
pub fn hit_test_shapes(shapes: &[Shape], p: Point) -> Option<i64> {
    let mut sorted: Vec<&Shape> = shapes.iter().collect();
    sorted.sort_by_key(|s| (s.layer, s.id));
    sorted.into_iter().rev().find(|s| s.geom.contains_point(p)).map(|s| s.id)
}

// ---- Staying on the pages ----

const EPSILON: f64 = 1e-6;

/// Whether every corner of `g` lies on the design's pages (`extent`, from the top-left). A
/// spread design's two pages are adjacent, so an area may cross the gutter.
pub fn fits(g: &Geom, extent: (f64, f64)) -> bool {
    let b = g.bounding_box();
    b.left >= -EPSILON && b.top >= -EPSILON && b.right <= extent.0 + EPSILON && b.bottom <= extent.1 + EPSILON
}

/// `g` shifted back onto the pages, if it sticks out (its size and rotation unchanged).
pub fn clamp_translation(g: &Geom, extent: (f64, f64)) -> Geom {
    let b = g.bounding_box();
    let shift = |low: f64, high: f64, max: f64| {
        if high - low > max {
            max / 2.0 - (low + high) / 2.0
        } else if low < 0.0 {
            -low
        } else if high > max {
            max - high
        } else {
            0.0
        }
    };
    g.translated(shift(b.left, b.right, extent.0), shift(b.top, b.bottom, extent.1))
}

/// `g` made to fit the pages: shrunk (keeping its proportions) if its box is larger than them,
/// then shifted back on. Used after rescaling.
pub fn fit_into(g: &Geom, extent: (f64, f64)) -> Geom {
    let b = g.bounding_box();
    let (bw, bh) = ((b.right - b.left).max(EPSILON), (b.bottom - b.top).max(EPSILON));
    let shrink = (extent.0 / bw).min(extent.1 / bh).min(1.0);
    let sized = Geom { size: (g.size.0 * shrink, g.size.1 * shrink), ..*g };
    clamp_translation(&sized, extent)
}

/// `p` moved onto the pages.
pub fn clamp_point(p: Point, extent: (f64, f64)) -> Point {
    (p.0.clamp(0.0, extent.0), p.1.clamp(0.0, extent.1))
}

/// Whether `p` is on the design's pages.
pub fn on_pages(p: Point, extent: (f64, f64)) -> bool {
    (0.0..=extent.0).contains(&p.0) && (0.0..=extent.1).contains(&p.1)
}

// ---- Snapping ----

/// The lines an area snaps to: vertical lines (x positions) and horizontal lines (y positions).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SnapTargets {
    pub xs: Vec<f64>,
    pub ys: Vec<f64>,
}

/// Every line a design's areas snap to: each page's edges (the gutter included), each page's
/// safe-margin lines, and the bounding-box edges of the design's other areas (all but
/// `except`, the area being moved). The canvas builds the same lines from its `Context`'s
/// shapes (`snap_targets_for`); this design-area form is what the snapping tests read.
#[cfg(test)]
pub fn snap_targets(kind: DesignKind, page_mm: (f64, f64), margin_mm: f64, areas: &[DesignAreaRecord], except: Option<i64>) -> SnapTargets {
    let boxes: Vec<MmRect> = areas.iter().filter(|a| Some(a.id) != except).map(|a| geom(a).bounding_box()).collect();
    snap_targets_for(kind, page_mm, margin_mm, &boxes)
}

/// Every line something on a `kind` page/spread snaps to: each page's edges (the gutter
/// included), each page's safe-margin lines, and the edges of `boxes` (the other things on it).
pub fn snap_targets_for(kind: DesignKind, page_mm: (f64, f64), margin_mm: f64, boxes: &[MmRect]) -> SnapTargets {
    let pages = match kind {
        DesignKind::Page => 1,
        DesignKind::Spread => 2,
    };
    let mut t = SnapTargets::default();
    for i in 0..pages {
        let left = page_mm.0 * i as f64;
        t.xs.extend([left, left + page_mm.0, left + margin_mm, left + page_mm.0 - margin_mm]);
    }
    t.ys.extend([0.0, page_mm.1, margin_mm, page_mm.1 - margin_mm]);
    for b in boxes {
        t.xs.extend([b.left, b.right]);
        t.ys.extend([b.top, b.bottom]);
    }
    t
}

/// The nearest line to `v` within `threshold`, if any.
fn nearest(v: f64, lines: &[f64], threshold: f64) -> Option<f64> {
    if threshold <= 0.0 {
        return None;
    }
    lines
        .iter()
        .copied()
        .filter(|l| (l - v).abs() <= threshold + EPSILON)
        .min_by(|a, b| (a - v).abs().partial_cmp(&(b - v).abs()).unwrap_or(std::cmp::Ordering::Equal))
}

/// `p` with each coordinate snapped to the nearest line within `threshold` — a drawn corner.
pub fn snap_point(p: Point, t: &SnapTargets, threshold: f64) -> Point {
    (nearest(p.0, &t.xs, threshold).unwrap_or(p.0), nearest(p.1, &t.ys, threshold).unwrap_or(p.1))
}

/// The snap guides for box `b`: the edges of `others` (the other photo areas) that `b`'s edges
/// lie on — vertical guides (x) where `b`'s left or right edge meets another area's left or
/// right edge, horizontal guides (y) likewise for top and bottom. Page edges and margins are
/// not guides; each line appears once.
pub fn area_guides(b: MmRect, others: &[MmRect]) -> SnapTargets {
    let mut t = SnapTargets::default();
    let add = |lines: &mut Vec<f64>, edges: [f64; 2], candidates: [f64; 2]| {
        for c in candidates {
            if edges.iter().any(|e| (e - c).abs() <= EPSILON) && !lines.iter().any(|l| (l - c).abs() <= EPSILON) {
                lines.push(c);
            }
        }
    };
    for o in others {
        add(&mut t.xs, [b.left, b.right], [o.left, o.right]);
        add(&mut t.ys, [b.top, b.bottom], [o.top, o.bottom]);
    }
    t
}

/// The shift that snaps a moving box's nearest edge to a line, per axis (0 where nothing is in
/// reach).
pub fn snap_box(b: MmRect, t: &SnapTargets, threshold: f64) -> (f64, f64) {
    let axis = |low: f64, high: f64, lines: &[f64]| {
        [low, high]
            .iter()
            .filter_map(|&edge| nearest(edge, lines, threshold).map(|l| l - edge))
            .min_by(|a, b| a.abs().partial_cmp(&b.abs()).unwrap_or(std::cmp::Ordering::Equal))
            .unwrap_or(0.0)
    };
    (axis(b.left, b.right, &t.xs), axis(b.top, b.bottom, &t.ys))
}

// ---- Resizing and size snapping ----

/// One of the 8 handles around the selected photo area, PowerPoint-style: its 4 corners and
/// the middles of its 4 sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeHandle {
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
    NW,
}

impl ResizeHandle {
    pub const ALL: [ResizeHandle; 8] =
        [ResizeHandle::NW, ResizeHandle::N, ResizeHandle::NE, ResizeHandle::E, ResizeHandle::SE, ResizeHandle::S, ResizeHandle::SW, ResizeHandle::W];

    /// Which way the handle points along the area's own axes: −1, 0 or 1 for x (right) and y
    /// (down).
    pub fn dir(self) -> (i8, i8) {
        match self {
            ResizeHandle::N => (0, -1),
            ResizeHandle::NE => (1, -1),
            ResizeHandle::E => (1, 0),
            ResizeHandle::SE => (1, 1),
            ResizeHandle::S => (0, 1),
            ResizeHandle::SW => (-1, 1),
            ResizeHandle::W => (-1, 0),
            ResizeHandle::NW => (-1, -1),
        }
    }
}

/// A point in `g`'s own frame (mm from its centre, along its turned axes) to design mm.
fn from_local(g: &Geom, local: Point) -> Point {
    let (sin, cos) = g.rotation_deg.to_radians().sin_cos();
    (g.center.0 + local.0 * cos - local.1 * sin, g.center.1 + local.0 * sin + local.1 * cos)
}

/// A design point in mm to `g`'s own frame (mm from its centre, along its turned axes).
fn to_local(g: &Geom, p: Point) -> Point {
    let (sin, cos) = g.rotation_deg.to_radians().sin_cos();
    let (dx, dy) = (p.0 - g.center.0, p.1 - g.center.1);
    (dx * cos + dy * sin, -dx * sin + dy * cos)
}

/// Where `g`'s 8 handles are (design mm), on its turned outline.
pub fn handle_points(g: &Geom) -> [(ResizeHandle, Point); 8] {
    let (hw, hh) = (g.size.0 / 2.0, g.size.1 / 2.0);
    ResizeHandle::ALL.map(|h| {
        let (dx, dy) = h.dir();
        (h, from_local(g, (dx as f64 * hw, dy as f64 * hh)))
    })
}

/// The handle of `g` within `tolerance` mm of `p` (the nearest, if several).
pub fn handle_at(g: &Geom, p: Point, tolerance: f64) -> Option<ResizeHandle> {
    handle_points(g)
        .into_iter()
        .map(|(h, q)| (h, (q.0 - p.0).hypot(q.1 - p.1)))
        .filter(|(_, d)| *d <= tolerance)
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(h, _)| h)
}

/// The double-arrow cursor for a handle: which way it resizes on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandleCursor {
    /// Up–down (`IDC_SIZENS`).
    NS,
    /// Left–right (`IDC_SIZEWE`).
    EW,
    /// Top-left–bottom-right (`IDC_SIZENWSE`).
    NWSE,
    /// Top-right–bottom-left (`IDC_SIZENESW`).
    NESW,
}

/// The cursor for `handle` on an area turned `rotation_deg`: the handle's direction, turned with
/// the area and rounded to the nearest 45°.
pub fn handle_cursor(handle: ResizeHandle, rotation_deg: f64) -> HandleCursor {
    let (dx, dy) = handle.dir();
    let angle = normalize_deg((dy as f64).atan2(dx as f64).to_degrees() + rotation_deg);
    match ((angle / 45.0).round() as i64).rem_euclid(4) {
        0 => HandleCursor::EW,
        1 => HandleCursor::NWSE,
        2 => HandleCursor::NS,
        _ => HandleCursor::NESW,
    }
}

/// `v` snapped to the nearest of `lengths` within `threshold` (unchanged if none is that close).
pub fn snap_length(v: f64, lengths: &[f64], threshold: f64) -> f64 {
    nearest(v, lengths, threshold).unwrap_or(v)
}

/// The widths and heights (their own, unturned) of every shape but `except` — what a resized
/// or drawn area's size snaps to.
pub fn other_sizes(shapes: &[Shape], except: Option<i64>) -> (Vec<f64>, Vec<f64>) {
    shapes.iter().filter(|s| Some(s.id) != except).map(|s| s.geom.size).unzip()
}

/// The shapes (other than `except`) with the same width or height as `g` — the ones the canvas
/// outlines dashed while resizing, to show what was matched.
pub fn size_matches(g: &Geom, shapes: &[Shape], except: i64) -> Vec<i64> {
    let same = |a: f64, b: f64| (a - b).abs() <= EPSILON * 1000.0;
    shapes
        .iter()
        .filter(|s| s.id != except && (same(s.geom.size.0, g.size.0) || same(s.geom.size.1, g.size.1)))
        .map(|s| s.id)
        .collect()
}

/// Whether `g` is not turned at all: only an unturned area snaps its edges to the lines while
/// resizing (a turned edge isn't parallel to them).
fn is_unturned(g: &Geom) -> bool {
    let d = normalize_deg(g.rotation_deg);
    d < EPSILON || (360.0 - d) < EPSILON
}

/// `start` resized by dragging `handle` to `cursor`: the opposite side(s) stay put and only the
/// handle's axes change. The new width/height snaps to the other shapes' widths/heights, and an
/// unturned area's moving edge also snaps to the lines (page edges, margins, other areas'
/// edges), whichever is the smaller adjustment; no side gets shorter than `MIN_AREA_MM`. `None`
/// when the result would leave the pages (the drag keeps its last good size).
pub fn resize(start: &Geom, handle: ResizeHandle, cursor: Point, ctx: &Context, except: i64) -> Option<Geom> {
    let local = to_local(start, cursor);
    let (widths, heights) = other_sizes(&ctx.shapes, Some(except));
    let lines = ctx.targets(Some(except));
    let threshold = ctx.threshold();
    let unturned = is_unturned(start);
    // One axis: (new length, new centre offset along the axis).
    let axis = |dir: i8, half: f64, cursor_local: f64, sizes: &[f64], lines: &[f64], centre: f64| -> (f64, f64) {
        if dir == 0 {
            return (half * 2.0, 0.0);
        }
        let d = dir as f64;
        let fixed = -d * half;
        let raw = (cursor_local - fixed) * d;
        let by_size = snap_length(raw, sizes, threshold);
        let by_line = if unturned {
            let edge = centre + fixed + d * raw;
            nearest(edge, lines, threshold).map_or(raw, |l| (l - centre - fixed) * d)
        } else {
            raw
        };
        let snapped = closer_snap(raw, by_line, by_size);
        let length = snapped.max(MIN_AREA_MM);
        (length, fixed + d * length / 2.0)
    };
    let (dx, dy) = handle.dir();
    let (w, cx) = axis(dx, start.size.0 / 2.0, local.0, &widths, &lines.xs, start.center.0);
    let (h, cy) = axis(dy, start.size.1 / 2.0, local.1, &heights, &lines.ys, start.center.1);
    let resized = Geom { center: from_local(start, (cx, cy)), size: (w, h), rotation_deg: start.rotation_deg };
    fits(&resized, ctx.extent()).then_some(resized)
}

/// `g` given `size`, keeping its own top-left corner where it is (for a turned area, the corner
/// that is top-left before turning) — the popup's Width and Height boxes.
pub fn resized_keeping_top_left(g: &Geom, size: (f64, f64)) -> Geom {
    let top_left = g.corners()[0];
    let probe = Geom { center: (0.0, 0.0), size, rotation_deg: g.rotation_deg };
    let offset = from_local(&probe, (size.0 / 2.0, size.1 / 2.0));
    Geom { center: (top_left.0 + offset.0, top_left.1 + offset.1), size, rotation_deg: g.rotation_deg }
}

/// Parses the popup's Width or Height box: a number of mm (`.` or `,` as the decimal separator),
/// at least `MIN_AREA_MM`.
pub fn parse_area_size(text: &str) -> Result<f64, ()> {
    match text.trim().replace(',', ".").parse::<f64>() {
        Ok(mm) if mm.is_finite() && mm >= MIN_AREA_MM => Ok(mm),
        _ => Err(()),
    }
}

// ---- Drawing and rotating ----

/// The smallest side (mm) a drawn area may have; anything smaller is treated as a stray click.
pub const MIN_AREA_MM: f64 = 1.0;

/// The unrotated area spanned by two opposite corners, or `None` if it is too small.
pub fn rect_from_corners(a: Point, b: Point) -> Option<Geom> {
    let (w, h) = ((a.0 - b.0).abs(), (a.1 - b.1).abs());
    (w >= MIN_AREA_MM && h >= MIN_AREA_MM).then(|| Geom { center: ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0), size: (w, h), rotation_deg: 0.0 })
}

/// Normalises an angle to 0 ≤ deg < 360.
pub fn normalize_deg(deg: f64) -> f64 {
    let d = deg % 360.0;
    if d < 0.0 {
        d + 360.0
    } else {
        d
    }
}

/// How close (degrees) a rotation must come to a right angle to snap straight.
pub const ANGLE_SNAP_DEG: f64 = 2.0;

/// `deg` snapped to the nearest multiple of 90° when within `ANGLE_SNAP_DEG` of it.
pub fn snap_angle(deg: f64) -> f64 {
    let right = (deg / 90.0).round() * 90.0;
    normalize_deg(if (deg - right).abs() <= ANGLE_SNAP_DEG { right } else { deg })
}

/// The rotation after dragging the cursor from `start` to `cursor` around `center`, starting at
/// `base_deg`: the base plus the angle the cursor swept.
pub fn rotation_from_drag(center: Point, start: Point, cursor: Point, base_deg: f64) -> f64 {
    let angle = |p: Point| (p.1 - center.1).atan2(p.0 - center.0).to_degrees();
    snap_angle(base_deg + angle(cursor) - angle(start))
}

// ---- Letter order and layers ----

/// The highest layer; 1 is furthest back.
pub const MAX_LAYER: i64 = 100;

/// A letter-order index as letters: 0 → "A", 25 → "Z", 26 → "AA", 27 → "AB", …
pub fn order_letter(index: i64) -> String {
    let mut n = index.max(0) + 1;
    let mut letters = Vec::new();
    while n > 0 {
        n -= 1;
        letters.push((b'A' + (n % 26) as u8) as char);
        n /= 26;
    }
    letters.iter().rev().collect()
}

/// The layer a new area gets: on top of the design's others (capped at `MAX_LAYER`, where the
/// newer area still paints on top).
pub fn next_layer(areas: &[DesignAreaRecord]) -> i64 {
    areas.iter().map(|a| a.layer).max().map_or(1, |m| (m + 1).min(MAX_LAYER))
}

/// The letter-order index a new area gets: after the design's others.
pub fn next_letter(areas: &[DesignAreaRecord]) -> i64 {
    areas.iter().map(|a| a.letter_order + 1).max().unwrap_or(0)
}

/// Gives area `id` letter `letter`, swapping with the area that had it, so letters stay
/// unique. Returns the changed areas (none if `id` already had it or isn't in `areas`).
pub fn swap_letter(areas: &[DesignAreaRecord], id: i64, letter: i64) -> Vec<DesignAreaRecord> {
    let Some(area) = areas.iter().find(|a| a.id == id) else { return Vec::new() };
    if area.letter_order == letter {
        return Vec::new();
    }
    let mut changed = vec![DesignAreaRecord { letter_order: letter, ..area.clone() }];
    if let Some(holder) = areas.iter().find(|a| a.letter_order == letter && a.id != id) {
        changed.push(DesignAreaRecord { letter_order: area.letter_order, ..holder.clone() });
    }
    changed
}

/// Gives area `id` layer `layer`. When another area already has that layer, every other area
/// on that layer or above is pushed up one, so `id` ends up just behind the area it collided
/// with. If a push would go past `MAX_LAYER`, the areas on that layer and below move down one
/// instead and `id` takes the layer below (still just behind its collider); only a design with
/// every layer in use falls back to clamping. Returns the changed areas (none if `id` already
/// has the layer or isn't in `areas`).
pub fn set_layer(areas: &[DesignAreaRecord], id: i64, layer: i64) -> Vec<DesignAreaRecord> {
    let layer = layer.clamp(1, MAX_LAYER);
    let Some(area) = areas.iter().find(|a| a.id == id) else { return Vec::new() };
    if area.layer == layer {
        return Vec::new();
    }
    let others: Vec<&DesignAreaRecord> = areas.iter().filter(|a| a.id != id).collect();
    if !others.iter().any(|a| a.layer == layer) {
        return vec![DesignAreaRecord { layer, ..area.clone() }];
    }
    let top = others.iter().map(|a| a.layer).max().unwrap_or(layer);
    let bottom = others.iter().map(|a| a.layer).min().unwrap_or(layer);
    let (own, shift): (i64, Box<dyn Fn(i64) -> Option<i64>>) = if top < MAX_LAYER || bottom <= 1 {
        (layer, Box::new(move |l| (l >= layer).then(|| (l + 1).min(MAX_LAYER))))
    } else {
        (layer - 1, Box::new(move |l| (l < layer).then(|| (l - 1).max(1))))
    };
    let mut changed = vec![DesignAreaRecord { layer: own, ..area.clone() }];
    for other in others {
        if let Some(moved) = shift(other.layer).filter(|m| *m != other.layer) {
            changed.push(DesignAreaRecord { layer: moved, ..other.clone() });
        }
    }
    changed
}

/// Re-letters the areas A, B, C… in their current order, closing gaps (after a delete).
/// Returns the changed areas.
pub fn renumber_letters(areas: &[DesignAreaRecord]) -> Vec<DesignAreaRecord> {
    let mut sorted: Vec<&DesignAreaRecord> = areas.iter().collect();
    sorted.sort_by_key(|a| (a.letter_order, a.id));
    sorted
        .into_iter()
        .enumerate()
        .filter(|(i, a)| a.letter_order != *i as i64)
        .map(|(i, a)| DesignAreaRecord { letter_order: i as i64, ..a.clone() })
        .collect()
}

/// Parses the popup's Layer box: a whole number from 1 to `MAX_LAYER`.
pub fn parse_layer(text: &str) -> Result<i64, ()> {
    match text.trim().parse::<i64>() {
        Ok(n) if (1..=MAX_LAYER).contains(&n) => Ok(n),
        _ => Err(()),
    }
}

// ---- Paper changes ----

/// `area` scaled with its page from `old_page_mm` to `new_page_mm` (each axis on its own), then
/// kept on the pages of a `kind` design.
pub fn rescale(area: &DesignAreaRecord, kind: DesignKind, old_page_mm: (f64, f64), new_page_mm: (f64, f64)) -> DesignAreaRecord {
    let (sx, sy) = (new_page_mm.0 / old_page_mm.0.max(EPSILON), new_page_mm.1 / old_page_mm.1.max(EPSILON));
    let g = geom(area);
    let scaled = Geom { center: (g.center.0 * sx, g.center.1 * sy), size: (g.size.0 * sx, g.size.1 * sy), ..g };
    // A rounded corner stays round and a border stays even: both follow the smaller scaling.
    let scaled_record = DesignAreaRecord {
        corner_radius_mm: area.corner_radius_mm * sx.min(sy),
        border_width_mm: area.border_width_mm * sx.min(sy),
        ..area.clone()
    };
    with_geom(&scaled_record, fit_into(&scaled, design_extent(kind, new_page_mm)))
}

// ---- The design library ----

/// A library design's areas, saved on a `from_page_mm` page, as photo areas of the album design
/// `design_id` of `kind` on the album's `to_page_mm` page: scaled exactly as a paper change
/// scales them (`rescale`), so a design keeps its layout on any paper.
pub fn from_library(areas: &[DesignAreaRecord], kind: DesignKind, from_page_mm: (f64, f64), to_page_mm: (f64, f64), design_id: i64) -> Vec<DesignAreaRecord> {
    areas
        .iter()
        .map(|a| DesignAreaRecord { design_id, ..rescale(a, kind, from_page_mm, to_page_mm) })
        .collect()
}

/// The library designs an album can use: those of a kind it has (`design_kinds_offered`) — a
/// single-sided album has no spreads.
pub fn usable_library_designs(designs: &[crate::library::LibraryDesign], double_sided: bool) -> Vec<crate::library::LibraryDesign> {
    let kinds = design_kinds_offered(double_sided);
    designs.iter().filter(|d| kinds.contains(&DesignKind::from_key(&d.kind))).cloned().collect()
}

// ---- Paint order ----

/// What the canvas and the Designs strip thumbnails draw, bottom to top.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanvasLayer {
    /// The white pages and their frames.
    Pages,
    /// The photo areas: placed photos, borders, outlines and letters.
    Areas,
    /// Album mode's text areas, in front of the photos.
    Text,
    /// The red safe-margin lines, always on top so they stay visible over photos and borders.
    SafeMargin,
}

/// The order `CanvasLayer`s are drawn in.
pub const CANVAS_PAINT_ORDER: [CanvasLayer; 4] = [CanvasLayer::Pages, CanvasLayer::Areas, CanvasLayer::Text, CanvasLayer::SafeMargin];

// ---- Rounded corners ----

/// The largest corner radius an area of `size` (mm) can take: half its shorter side, where
/// the short ends become semicircles.
pub fn max_corner_radius(size: (f64, f64)) -> f64 {
    (size.0.min(size.1) / 2.0).max(0.0)
}

/// Parses the popup's Corner radius box: a number of mm, 0 or more (`.` or `,` as the decimal
/// separator), capped at `max_corner_radius(size)`.
pub fn parse_corner_radius(text: &str, size: (f64, f64)) -> Result<f64, ()> {
    match text.trim().replace(',', ".").parse::<f64>() {
        Ok(mm) if mm.is_finite() && mm >= 0.0 => Ok(mm.min(max_corner_radius(size))),
        _ => Err(()),
    }
}

/// A length in mm as the popup shows it: "0", "3", "2.5" (at most two decimals).
pub fn format_mm(mm: f64) -> String {
    let text = format!("{:.2}", (mm * 100.0).round() / 100.0);
    text.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Parses the popup's Border width box: a number of mm, 0 or more (`.` or `,` as the decimal
/// separator), capped at half the area's shorter side (the border is centred on the edge, so at
/// that width its inside half reaches a quarter of the way across).
pub fn parse_border_width(text: &str, size: (f64, f64)) -> Result<f64, ()> {
    parse_corner_radius(text, size)
}

/// Area `g`'s border, `width` mm wide and centred on its edge (half inside, half outside), following
/// its corners rounded by `radii`: the outer outline (the area grown by `width / 2` on every side,
/// each rounded corner's radius grown with it, a square corner staying square) and, unless the
/// border fills the whole area, the inner one (the area inset by `width / 2`, each corner rounded
/// by what is left of its radius). Two areas touching along an edge with the same border thus
/// paint the same band there: one line of `width`, not two. `None` when there is no border.
pub fn border_rings(g: &Geom, radii: Radii, width: f64) -> Option<(Vec<Point>, Option<Vec<Point>>)> {
    if !(width >= 0.01) {
        return None;
    }
    let half = width / 2.0;
    let radii = radii.map(|r| r.min(max_corner_radius(g.size)));
    let grown = Geom { size: (g.size.0 + width, g.size.1 + width), ..*g };
    let outer = rounded_outline(&grown, radii.map(|r| if r >= 0.01 { r + half } else { 0.0 }));
    let inner_size = (g.size.0 - width, g.size.1 - width);
    if inner_size.0 < 0.01 || inner_size.1 < 0.01 {
        return Some((outer, None));
    }
    let inner = Geom { size: inner_size, ..*g };
    Some((outer, Some(rounded_outline(&inner, radii.map(|r| (r - half).max(0.0))))))
}

/// A 0xRRGGBB colour as a Win32 COLORREF (0x00BBGGRR).
pub fn rgb_to_colorref(rgb: u32) -> u32 {
    ((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF)
}

/// A Win32 COLORREF (0x00BBGGRR) as a 0xRRGGBB colour.
pub fn colorref_to_rgb(colorref: u32) -> u32 {
    rgb_to_colorref(colorref & 0xFF_FFFF)
}

/// Segments per rounded corner in `rounded_outline`.
const CORNER_SEGMENTS: usize = 8;

/// Each corner's radius in mm, in `Geom::corners()` order: top-left, top-right, bottom-right,
/// bottom-left.
pub type Radii = [f64; 4];

/// How close (mm) a corner must be to another area to count as touching it: snapping puts
/// edges exactly together, so this only absorbs rounding.
pub const TOUCH_MM: f64 = 0.05;

/// Whether point `p` lies on area `other`'s edge (within `TOUCH_MM` either side) — not well
/// inside it.
pub fn touches(other: &Geom, p: Point) -> bool {
    let grown = Geom { size: (other.size.0 + 2.0 * TOUCH_MM, other.size.1 + 2.0 * TOUCH_MM), ..*other };
    let shrunk = Geom { size: ((other.size.0 - 2.0 * TOUCH_MM).max(0.0), (other.size.1 - 2.0 * TOUCH_MM).max(0.0)), ..*other };
    grown.contains_point(p) && !shrunk.contains_point(p)
}

/// Area `g`'s corner radii: `radius` on every corner, except a corner on the edge of one of
/// `others` (the design's other areas) beside it — sharing an edge, or the corner lying on the
/// other's edge — stays square, so areas put together form one block with rounded outer
/// corners. An area on top of another (one's centre inside the other, e.g. a photo on a
/// full-page background) is not beside it, and corners well inside another area still round.
pub fn corner_radii(g: &Geom, radius: f64, others: &[Geom]) -> Radii {
    let beside: Vec<&Geom> = others.iter().filter(|o| !o.contains_point(g.center) && !g.contains_point(o.center)).collect();
    g.corners().map(|corner| if beside.iter().any(|o| touches(o, corner)) { 0.0 } else { radius })
}

/// Area `g`'s outline in design mm with each corner rounded by its radius in `radii` (capped
/// at `max_corner_radius`), turned with the area: clockwise from the top-left corner, each
/// rounded corner a quarter circle and a square one (radius nearly 0) just its corner point.
/// All radii 0 gives just `g.corners()`.
pub fn rounded_outline(g: &Geom, radii: Radii) -> Vec<Point> {
    let (hw, hh) = (g.size.0 / 2.0, g.size.1 / 2.0);
    let max = max_corner_radius(g.size);
    // Each corner (in the area's own frame), which way its arc centre lies from it, and the
    // angle its arc starts at, going clockwise on screen (y down).
    let corners = [((-hw, -hh), (1.0, 1.0), 180.0f64), ((hw, -hh), (-1.0, 1.0), 270.0), ((hw, hh), (-1.0, -1.0), 0.0), ((-hw, hh), (1.0, -1.0), 90.0)];
    let (sin, cos) = g.rotation_deg.to_radians().sin_cos();
    let turn = |(x, y): Point| (g.center.0 + x * cos - y * sin, g.center.1 + x * sin + y * cos);
    let mut points = Vec::with_capacity(4 * (CORNER_SEGMENTS + 1));
    for (((x, y), (sx, sy), start), r) in corners.into_iter().zip(radii) {
        let r = r.min(max);
        if !(r >= 0.01) {
            points.push(turn((x, y)));
            continue;
        }
        let (cx, cy) = (x + sx * r, y + sy * r);
        for i in 0..=CORNER_SEGMENTS {
            let a = (start + 90.0 * i as f64 / CORNER_SEGMENTS as f64).to_radians();
            points.push(turn((cx + r * a.cos(), cy + r * a.sin())));
        }
    }
    points
}

// ---- Which design a page/spread uses ----

/// The design selected for the page/spread starting at `first_page`, if any and if its kind
/// still fits `kind`.
pub fn selected_design<'a>(first_page: i64, kind: DesignKind, selections: &[(i64, i64)], designs: &'a [DesignRecord]) -> Option<&'a DesignRecord> {
    let (_, id) = selections.iter().find(|(page, _)| *page == first_page)?;
    designs.iter().find(|d| d.id == *id && DesignKind::from_key(&d.kind) == kind)
}

/// The designs a `kind` page/spread can select — the Designs strip's items.
pub fn offered_designs(kind: DesignKind, designs: &[DesignRecord]) -> Vec<&DesignRecord> {
    designs.iter().filter(|d| DesignKind::from_key(&d.kind) == kind).collect()
}

/// How many pages/spreads select design `id`.
pub fn usage_count(id: i64, selections: &[(i64, i64)]) -> usize {
    selections.iter().filter(|(_, d)| *d == id).count()
}

/// The selections (by first page) that no longer apply to the album: their page no longer
/// starts a page/spread, or their design is gone or no longer of the right kind — e.g. after a
/// Pages or Double-sided change. Removing them leaves the designs themselves intact.
pub fn stale_selections(page_count: i64, double_sided: bool, selections: &[(i64, i64)], designs: &[DesignRecord]) -> Vec<i64> {
    selections
        .iter()
        .filter(|(page, id)| {
            let index = album_layout::spread_index_for_page(*page, page_count, double_sided);
            let spread = album_layout::spread_at(index, page_count, double_sided);
            let kind = kind_for(spread, double_sided);
            *page > page_count
                || album_layout::first_page(spread) != *page
                || !designs.iter().any(|d| d.id == *id && DesignKind::from_key(&d.kind) == kind)
        })
        .map(|(page, _)| *page)
        .collect()
}

// ---- Default designs and design names ----

/// The name a new album's Default Page design gets.
pub const DEFAULT_PAGE_NAME: &str = "Default Page";
/// The name a double-sided album's Default Spread design gets.
pub const DEFAULT_SPREAD_NAME: &str = "Default Spread";
/// The longest design name the strip accepts, in characters.
pub const MAX_DESIGN_NAME_CHARS: usize = 60;

/// The name a new default `kind` design gets.
pub fn default_name(kind: DesignKind) -> &'static str {
    match kind {
        DesignKind::Page => DEFAULT_PAGE_NAME,
        DesignKind::Spread => DEFAULT_SPREAD_NAME,
    }
}

/// The default design kinds an album needs: Default Page always (a single-sided album's every
/// page, a double-sided album's front and lone last page), Default Spread when double-sided.
pub fn default_kinds(double_sided: bool) -> Vec<DesignKind> {
    design_kinds_offered(double_sided)
}

/// The album's default `kind` design, if it has one.
pub fn default_for(kind: DesignKind, designs: &[DesignRecord]) -> Option<&DesignRecord> {
    designs.iter().find(|d| d.is_default && DesignKind::from_key(&d.kind) == kind)
}

/// The name a new design gets: "Design N", one past the highest "Design N" the album already
/// has (so a deleted design's number isn't reused while a later one exists).
pub fn next_design_name(designs: &[DesignRecord]) -> String {
    let highest = designs
        .iter()
        .filter_map(|d| d.name.strip_prefix("Design ").and_then(|n| n.parse::<u32>().ok()))
        .max()
        .unwrap_or(0);
    format!("Design {}", highest + 1)
}

/// A design name typed in the strip: trimmed, at most `MAX_DESIGN_NAME_CHARS` characters (the
/// rest is cut off); `None` when nothing is left, which keeps the old name.
pub fn parse_design_name(text: &str) -> Option<String> {
    let name: String = text.trim().chars().take(MAX_DESIGN_NAME_CHARS).collect();
    let name = name.trim_end().to_string();
    (!name.is_empty()).then_some(name)
}

/// Every page/spread (first page, kind) of an album with `page_count` pages that has no design
/// of its kind selected — the ones its default design fills.
pub fn pages_missing_design(page_count: i64, double_sided: bool, selections: &[(i64, i64)], designs: &[DesignRecord]) -> Vec<(i64, DesignKind)> {
    (0..album_layout::spread_count(page_count, double_sided))
        .map(|index| album_layout::spread_at(index, page_count, double_sided))
        .map(|spread| (album_layout::first_page(spread), kind_for(spread, double_sided)))
        .filter(|(page, kind)| selected_design(*page, *kind, selections, designs).is_none())
        .collect()
}

// ---- Thumbnails ----

/// Where a `kind` design's pages go in a `cell` (width, height) pixel thumbnail, centred with
/// a small border: the scale (px per mm) and the page rectangles.
pub fn thumbnail_layout(kind: DesignKind, page_mm: (f64, f64), cell: (i32, i32)) -> (f64, Vec<PxRect>) {
    const BORDER: f64 = 4.0;
    let extent = design_extent(kind, page_mm);
    let scale = ((cell.0 as f64 - 2.0 * BORDER) / extent.0).min((cell.1 as f64 - 2.0 * BORDER) / extent.1).max(0.01);
    let (w, h) = ((extent.0 * scale).round() as i32, (extent.1 * scale).round() as i32);
    let (left, top) = ((cell.0 - w) / 2, (cell.1 - h) / 2);
    let page_w = (page_mm.0 * scale).round() as i32;
    let pages = match kind {
        DesignKind::Page => 1,
        DesignKind::Spread => 2,
    };
    let rects = (0..pages)
        .map(|i| PxRect { left: left + i * page_w, top, right: if i == pages - 1 { left + w } else { left + (i + 1) * page_w }, bottom: top + h })
        .collect();
    (scale, rects)
}

// ---- Canvas interaction ----

/// What the Album canvas's mouse is doing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tool {
    /// Nothing: a click on an area opens its popup.
    Idle,
    /// Add Photo Area is on: the next click starts a new area.
    AddArmed,
    /// The first corner is placed; `corner` follows the (snapped) cursor until the second click.
    Drawing { anchor: Point, corner: Point },
    /// Ctrl+drag: area `id` follows the cursor, keeping the grab offset.
    Moving { id: i64, grab: Point, current: Geom, armed: bool },
    /// Shift+drag: area `id` turns about its centre as the cursor sweeps from `start`.
    Rotating { id: i64, start: Point, cursor: Point, base_deg: f64, current: Geom, armed: bool },
    /// Dragging one of the selected area's handles: area `id` resizes from `start`.
    Resizing { id: i64, handle: ResizeHandle, start: Geom, current: Geom, armed: bool },
}

impl Default for Tool {
    fn default() -> Tool {
        Tool::Idle
    }
}

/// Whether Add Photo Area is on in `tool` (armed, or drawing with it).
pub fn is_armed(tool: Tool) -> bool {
    match tool {
        Tool::Idle => false,
        Tool::AddArmed | Tool::Drawing { .. } => true,
        Tool::Moving { armed, .. } | Tool::Rotating { armed, .. } | Tool::Resizing { armed, .. } => armed,
    }
}

/// `tool` with Add Photo Area switched on or off (an in-progress move or rotation keeps going,
/// and returns to the new state when released; a half-drawn area is dropped when switching off).
pub fn set_armed(tool: Tool, on: bool) -> Tool {
    match tool {
        Tool::Moving { id, grab, current, .. } => Tool::Moving { id, grab, current, armed: on },
        Tool::Rotating { id, start, cursor, base_deg, current, .. } => Tool::Rotating { id, start, cursor, base_deg, current, armed: on },
        Tool::Resizing { id, handle, start, current, .. } => Tool::Resizing { id, handle, start, current, armed: on },
        Tool::Drawing { .. } if on => tool,
        _ if on => Tool::AddArmed,
        _ => Tool::Idle,
    }
}

/// What the Album window does after a mouse/key input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Effect {
    None,
    /// Repaint with the tool's live geometry.
    Preview,
    /// Add an area with this geometry.
    Create(Geom),
    /// Save area `id`'s new geometry.
    Commit(i64, Geom),
    /// Show area `id`'s popup.
    OpenPopup(i64),
    /// An in-progress draw/move/rotate was abandoned; repaint from the saved areas.
    Cancel,
    /// Add Photo Area was switched off.
    Disarm,
    /// A plain click on empty canvas: the selected area (and its handles) is deselected.
    Deselect,
}

/// What the canvas looks like right now, for the state machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Context {
    pub kind: DesignKind,
    pub page_mm: (f64, f64),
    pub margin_mm: f64,
    /// What the mouse can move and rotate: the design's photo areas in Design mode (empty when
    /// the page/spread has no design yet), the page/spread's text areas in Album mode.
    pub shapes: Vec<Shape>,
    /// Fixed boxes that moved and drawn shapes also snap to (Album mode: the photo areas).
    pub snap_boxes: Vec<MmRect>,
    /// The selected shape, whose resize handles a press can grab (Design mode).
    pub selected: Option<i64>,
    /// How close (mm) a press must come to a handle to grab it.
    pub handle_tolerance_mm: f64,
    /// How close (mm) an edge must come to a line to snap (the global Snap distance setting);
    /// 0 turns snapping off.
    pub snap_mm: f64,
}

impl Context {
    /// Design mode's context: the design's photo areas are the shapes.
    pub fn for_areas(kind: DesignKind, page_mm: (f64, f64), margin_mm: f64, snap_mm: f64, areas: &[DesignAreaRecord]) -> Context {
        Context { kind, page_mm, margin_mm, shapes: area_shapes(areas), snap_boxes: Vec::new(), selected: None, handle_tolerance_mm: 0.0, snap_mm }
    }

    /// This context with shape `selected`'s handles grabbable within `tolerance_mm`.
    pub fn with_selection(self, selected: Option<i64>, tolerance_mm: f64) -> Context {
        Context { selected, handle_tolerance_mm: tolerance_mm, ..self }
    }

    fn extent(&self) -> (f64, f64) {
        design_extent(self.kind, self.page_mm)
    }

    fn targets(&self, except: Option<i64>) -> SnapTargets {
        let mut boxes: Vec<MmRect> = self.shapes.iter().filter(|s| Some(s.id) != except).map(|s| s.geom.bounding_box()).collect();
        boxes.extend(self.snap_boxes.iter().copied());
        snap_targets_for(self.kind, self.page_mm, self.margin_mm, &boxes)
    }

    fn threshold(&self) -> f64 {
        self.snap_mm.max(0.0)
    }

    /// The snap guides to draw for `tool`: where the area being drawn, moved or resized (an
    /// unturned one only, as only those snap their edges) lines up with the other shapes and
    /// snap boxes (`area_guides`). None for any other tool.
    pub fn guides(&self, tool: Tool) -> SnapTargets {
        let (b, except) = match tool {
            Tool::Drawing { anchor, corner } => (
                MmRect { left: anchor.0.min(corner.0), top: anchor.1.min(corner.1), right: anchor.0.max(corner.0), bottom: anchor.1.max(corner.1) },
                None,
            ),
            Tool::Moving { id, current, .. } => (current.bounding_box(), Some(id)),
            Tool::Resizing { id, current, .. } if is_unturned(&current) => (current.bounding_box(), Some(id)),
            _ => return SnapTargets::default(),
        };
        let mut others: Vec<MmRect> = self.shapes.iter().filter(|s| Some(s.id) != except).map(|s| s.geom.bounding_box()).collect();
        others.extend(self.snap_boxes.iter().copied());
        area_guides(b, &others)
    }

    fn corner(&self, p: Point) -> Point {
        clamp_point(snap_point(p, &self.targets(None), self.threshold()), self.extent())
    }

    /// A new shape's second corner at `p`, drawn from `anchor`: snapped to the lines as any
    /// corner is, or — where that is the closer adjustment — so its width or height matches
    /// another shape's (`snap_drawn_corner`).
    fn drawn_corner(&self, anchor: Point, p: Point) -> Point {
        let (widths, heights) = other_sizes(&self.shapes, None);
        let lined = snap_point(p, &self.targets(None), self.threshold());
        clamp_point(snap_drawn_corner(anchor, p, lined, &widths, &heights, self.threshold()), self.extent())
    }
}

/// Of two snapped values for `raw` (the line snap and the size snap, each `raw` itself when
/// nothing was in reach), the one that moved and is closer; the line snap on a tie.
fn closer_snap(raw: f64, by_line: f64, by_size: f64) -> f64 {
    let line_moved = (by_line - raw).abs() > EPSILON;
    let size_moved = (by_size - raw).abs() > EPSILON;
    match (line_moved, size_moved) {
        (true, true) if (by_size - raw).abs() < (by_line - raw).abs() => by_size,
        (false, true) => by_size,
        _ => by_line,
    }
}

/// A drawn shape's second corner: `raw` is where the cursor is, `lined` the same point snapped
/// to the lines. Per axis, the corner goes to whichever is nearer `raw` of the line snap and the
/// position that makes the side as long as one of `widths`/`heights` (within `threshold`).
pub fn snap_drawn_corner(anchor: Point, raw: Point, lined: Point, widths: &[f64], heights: &[f64], threshold: f64) -> Point {
    let axis = |a: f64, r: f64, l: f64, lengths: &[f64]| {
        let length = (r - a).abs();
        let sized = a + (r - a).signum() * snap_length(length, lengths, threshold);
        closer_snap(r, l, sized)
    };
    (axis(anchor.0, raw.0, lined.0, widths), axis(anchor.1, raw.1, lined.1, heights))
}

/// Whether `tool` is a press-drag-release operation (the canvas captures the mouse for it).
pub fn is_dragging(tool: Tool) -> bool {
    matches!(tool, Tool::Moving { .. } | Tool::Rotating { .. } | Tool::Resizing { .. })
}

/// The shape being moved, rotated or resized and its live geometry, if any.
pub fn live_geom(tool: Tool) -> Option<(i64, Geom)> {
    match tool {
        Tool::Moving { id, current, .. } | Tool::Rotating { id, current, .. } | Tool::Resizing { id, current, .. } => Some((id, current)),
        _ => None,
    }
}

/// The mouse button went down at `p` (mm), with Ctrl/Shift as given.
pub fn press(tool: Tool, ctx: &Context, p: Point, ctrl: bool, shift: bool) -> (Tool, Effect) {
    let armed = !matches!(tool, Tool::Idle);
    match tool {
        Tool::Drawing { anchor, .. } => match rect_from_corners(anchor, ctx.drawn_corner(anchor, p)) {
            Some(g) => (Tool::AddArmed, Effect::Create(g)),
            None => (Tool::AddArmed, Effect::Cancel),
        },
        Tool::Moving { .. } | Tool::Rotating { .. } | Tool::Resizing { .. } => (tool, Effect::None),
        Tool::Idle | Tool::AddArmed => {
            // The selected shape's handles come first: they sit on (and just outside) its edge.
            let selected = ctx.selected.and_then(|id| ctx.shapes.iter().find(|s| s.id == id));
            if let Some(shape) = selected.filter(|_| !ctrl && !shift) {
                if let Some(handle) = handle_at(&shape.geom, p, ctx.handle_tolerance_mm) {
                    let g = shape.geom;
                    return (Tool::Resizing { id: shape.id, handle, start: g, current: g, armed }, Effect::Preview);
                }
            }
            let hit = hit_test_shapes(&ctx.shapes, p).and_then(|id| ctx.shapes.iter().find(|s| s.id == id));
            match hit {
                Some(area) if ctrl => {
                    let g = area.geom;
                    (Tool::Moving { id: area.id, grab: (g.center.0 - p.0, g.center.1 - p.1), current: g, armed }, Effect::Preview)
                }
                Some(area) if shift => {
                    let g = area.geom;
                    (Tool::Rotating { id: area.id, start: p, cursor: p, base_deg: g.rotation_deg, current: g, armed }, Effect::Preview)
                }
                _ if armed && on_pages(p, ctx.extent()) => {
                    let anchor = ctx.corner(p);
                    (Tool::Drawing { anchor, corner: anchor }, Effect::Preview)
                }
                Some(area) if !armed => (tool, Effect::OpenPopup(area.id)),
                None if !armed => (tool, Effect::Deselect),
                _ => (tool, Effect::None),
            }
        }
    }
}

/// The mouse moved to `p` (mm).
pub fn drag(tool: Tool, ctx: &Context, p: Point) -> (Tool, Effect) {
    match tool {
        Tool::Drawing { anchor, .. } => (Tool::Drawing { anchor, corner: ctx.drawn_corner(anchor, p) }, Effect::Preview),
        Tool::Resizing { id, handle, start, current, armed } => {
            let current = resize(&start, handle, p, ctx, id).unwrap_or(current);
            (Tool::Resizing { id, handle, start, current, armed }, Effect::Preview)
        }
        Tool::Moving { id, grab, current, armed } => {
            let moved = Geom { center: (p.0 + grab.0, p.1 + grab.1), ..current };
            let (dx, dy) = snap_box(moved.bounding_box(), &ctx.targets(Some(id)), ctx.threshold());
            let placed = clamp_translation(&moved.translated(dx, dy), ctx.extent());
            (Tool::Moving { id, grab, current: placed, armed }, Effect::Preview)
        }
        Tool::Rotating { id, start, base_deg, current, armed, .. } => {
            let turned = Geom { rotation_deg: rotation_from_drag(current.center, start, p, base_deg), ..current };
            let current = if fits(&turned, ctx.extent()) { turned } else { current };
            (Tool::Rotating { id, start, cursor: p, base_deg, current, armed }, Effect::Preview)
        }
        Tool::Idle | Tool::AddArmed => (tool, Effect::None),
    }
}

/// The mouse button came up: a move or rotation is saved (drawing is click, click instead).
pub fn release(tool: Tool) -> (Tool, Effect) {
    match tool {
        Tool::Moving { id, current, armed, .. } | Tool::Rotating { id, current, armed, .. } | Tool::Resizing { id, current, armed, .. } => {
            (if armed { Tool::AddArmed } else { Tool::Idle }, Effect::Commit(id, current))
        }
        _ => (tool, Effect::None),
    }
}

/// Esc (or the canvas losing the mouse capture): abandons a draw/move/rotate, or else switches
/// Add Photo Area off.
pub fn escape(tool: Tool) -> (Tool, Effect) {
    match tool {
        Tool::Drawing { .. } => (Tool::AddArmed, Effect::Cancel),
        Tool::Moving { armed, .. } | Tool::Rotating { armed, .. } | Tool::Resizing { armed, .. } => {
            (if armed { Tool::AddArmed } else { Tool::Idle }, Effect::Cancel)
        }
        Tool::AddArmed => (Tool::Idle, Effect::Disarm),
        Tool::Idle => (Tool::Idle, Effect::None),
    }
}

// ---- Design mode and Album mode ----

/// What the Album window is for right now: making designs, or filling the album's pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlbumMode {
    /// Designs are made and edited; Previous/Next step through them, "+" adds one, and the
    /// album's pages aren't shown.
    Design,
    /// The album's pages: each page/spread chooses a design, and clicking a photo area picks
    /// the photo for it. Designs can't be edited. Always the mode an album opens in.
    #[default]
    Album,
}

/// Design mode's position text, e.g. "Beach — 2 of 5 (spread)"; "No designs yet" without any.
pub fn design_position_label(index: usize, designs: &[DesignRecord]) -> String {
    match designs.get(index) {
        None => "No designs yet".to_string(),
        Some(design) => {
            let kind = match DesignKind::from_key(&design.kind) {
                DesignKind::Page => "one page",
                DesignKind::Spread => "spread",
            };
            format!("{} \u{2014} {} of {} ({kind})", design.name, index + 1, designs.len())
        }
    }
}

/// What Design mode's forward control does on design `index` of `count`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesignForward {
    /// Show the next design.
    Next,
    /// The "+": add a design (on the last one, or when there are none).
    AddDesign,
}

pub fn design_forward(index: usize, count: usize) -> DesignForward {
    if index + 1 < count {
        DesignForward::Next
    } else {
        DesignForward::AddDesign
    }
}

/// The kinds of design an album can use: a single-sided album has only one-page designs.
pub fn design_kinds_offered(double_sided: bool) -> Vec<DesignKind> {
    if double_sided {
        vec![DesignKind::Page, DesignKind::Spread]
    } else {
        vec![DesignKind::Page]
    }
}

/// How Design mode lays a `kind` design out on the canvas: the `Spread` and double-sided flag
/// to hand `album_layout::canvas_layout` (one page slot for a page design, two for a spread).
pub fn design_canvas_spread(kind: DesignKind) -> (Spread, bool) {
    match kind {
        DesignKind::Page => (Spread { left: None, right: Some(1) }, false),
        DesignKind::Spread => (Spread { left: Some(2), right: Some(3) }, true),
    }
}

/// The photo placed in area `area_id` on the page/spread starting at `first_page`.
pub fn photo_for(photos: &[AreaPhotoRecord], first_page: i64, area_id: i64) -> Option<&AreaPhotoRecord> {
    photos.iter().find(|p| p.first_page == first_page && p.area_id == area_id)
}

/// How many of `areas` have a photo on the page/spread starting at `first_page`.
pub fn filled_count(areas: &[DesignAreaRecord], photos: &[AreaPhotoRecord], first_page: i64) -> usize {
    areas.iter().filter(|a| photo_for(photos, first_page, a.id).is_some()).count()
}

/// Album mode's status text for a page/spread, e.g. "Design 1, 2 of 3 photo areas filled".
pub fn fill_status_text(design_label: Option<&str>, areas: usize, filled: usize) -> String {
    match design_label {
        None => "No design: choose one in the Designs strip".to_string(),
        Some(label) if areas == 0 => format!("{label}, no photo areas"),
        Some(label) => format!("{label}, {filled} of {areas} photo areas filled"),
    }
}

/// Album mode's mouse press at `p`: the area clicked (topmost), whose photo is then picked.
pub fn fill_press(areas: &[DesignAreaRecord], p: Point) -> Option<i64> {
    hit_test(areas, p)
}

/// What a left-button press on a photo area does in Album mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumClick {
    /// Ctrl+press on a filled area: drag its photo inside the area.
    PanPhoto,
    /// Alt+press on an area: choose its photo in the Image Viewer.
    PickPhoto,
    /// Anything else: nothing happens, so a stray click never starts a pick.
    Nothing,
}

/// Album mode's press on a photo area, from the modifier keys held and whether the area
/// already holds a photo. Ctrl wins when both Ctrl and Alt are held.
pub fn album_click(ctrl: bool, alt: bool, filled: bool) -> AlbumClick {
    if ctrl {
        if filled { AlbumClick::PanPhoto } else { AlbumClick::Nothing }
    } else if alt {
        AlbumClick::PickPhoto
    } else {
        AlbumClick::Nothing
    }
}

/// How far a placed photo can be zoomed in, relative to just covering its area.
pub const MAX_ZOOM: f64 = 10.0;

/// Which part of a placed photo shows in its area: `zoom` (1 = the whole area just covered,
/// up to `MAX_ZOOM`) and the visible part's centre as fractions (0–1) of the photo's width and
/// height — independent of the photo's resolution, so any decode size draws the same crop.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crop {
    pub zoom: f64,
    pub center: Point,
}

impl Default for Crop {
    fn default() -> Crop {
        Crop { zoom: 1.0, center: (0.5, 0.5) }
    }
}

/// The visible part's size in image pixels at `zoom`: the area's shape, just covering the
/// image's shorter fit at zoom 1.
fn visible_size(image: (f64, f64), area: (f64, f64), zoom: f64) -> (f64, f64) {
    let (iw, ih) = image;
    let aspect = if area.0 > 0.0 && area.1 > 0.0 { area.0 / area.1 } else { 1.0 };
    let (w, h) = if iw / ih > aspect { (ih * aspect, ih) } else { (iw, iw / aspect) };
    (w / zoom, h / zoom)
}

fn image_f(image: (u32, u32)) -> (f64, f64) {
    (image.0.max(1) as f64, image.1.max(1) as f64)
}

/// `crop` made valid: zoom within 1..=`MAX_ZOOM`, and the centre moved so the visible part
/// lies wholly inside the photo — so the photo always fills its whole area.
pub fn clamp_crop(image: (u32, u32), area: (f64, f64), crop: Crop) -> Crop {
    let (iw, ih) = image_f(image);
    let zoom = if crop.zoom.is_finite() { crop.zoom.clamp(1.0, MAX_ZOOM) } else { 1.0 };
    let (w, h) = visible_size((iw, ih), area, zoom);
    let cx = if crop.center.0.is_finite() { crop.center.0 } else { 0.5 };
    let cy = if crop.center.1.is_finite() { crop.center.1 } else { 0.5 };
    let cx = (cx * iw).clamp(w / 2.0, iw - w / 2.0) / iw;
    let cy = (cy * ih).clamp(h / 2.0, ih - h / 2.0) / ih;
    Crop { zoom, center: (cx, cy) }
}

/// The part of `image` (width, height in pixels) that `crop` shows in an area of `area`'s
/// shape (width, height, any unit), without distortion: (x, y, width, height) in image pixels,
/// always inside the image. The default crop is the image's centre, just covering the area.
pub fn crop_rect(image: (u32, u32), area: (f64, f64), crop: Crop) -> (i32, i32, i32, i32) {
    let (iw, ih) = image_f(image);
    let c = clamp_crop(image, area, crop);
    let (w, h) = visible_size((iw, ih), area, c.zoom);
    let (w, h) = (w.round().clamp(1.0, iw), h.round().clamp(1.0, ih));
    let x = (c.center.0 * iw - w / 2.0).round().clamp(0.0, iw - w);
    let y = (c.center.1 * ih - h / 2.0).round().clamp(0.0, ih - h);
    (x as i32, y as i32, w as i32, h as i32)
}

/// Ctrl+drag: `start` moved so the photo follows a drag of `delta_px` screen pixels across an
/// area `area_px_width` pixels wide, turned `rotation_deg` (the drag is taken in the area's own
/// frame), stopping where the photo's edge would come inside the area.
pub fn pan_crop(image: (u32, u32), area: (f64, f64), area_px_width: f64, rotation_deg: f64, start: Crop, delta_px: Point) -> Crop {
    let (iw, ih) = image_f(image);
    let start = clamp_crop(image, area, start);
    let (sin, cos) = rotation_deg.to_radians().sin_cos();
    let (dx, dy) = (delta_px.0 * cos + delta_px.1 * sin, -delta_px.0 * sin + delta_px.1 * cos);
    let (w, _) = visible_size((iw, ih), area, start.zoom);
    let per_px = w / area_px_width.max(1e-9);
    let center = (start.center.0 - dx * per_px / iw, start.center.1 - dy * per_px / ih);
    clamp_crop(image, area, Crop { center, ..start })
}

/// Ctrl+wheel: `crop` zoomed by `factor`, keeping the photo point under `anchor` (a position
/// in the area, as fractions of its width and height in its own frame) where it is.
pub fn zoom_crop(image: (u32, u32), area: (f64, f64), crop: Crop, factor: f64, anchor: Point) -> Crop {
    let (iw, ih) = image_f(image);
    let c = clamp_crop(image, area, crop);
    let (w, h) = visible_size((iw, ih), area, c.zoom);
    let (u, v) = (anchor.0.clamp(0.0, 1.0), anchor.1.clamp(0.0, 1.0));
    let point = (c.center.0 * iw - w / 2.0 + u * w, c.center.1 * ih - h / 2.0 + v * h);
    let zoom = (c.zoom * factor).clamp(1.0, MAX_ZOOM);
    let (w2, h2) = visible_size((iw, ih), area, zoom);
    let center = ((point.0 - u * w2 + w2 / 2.0) / iw, (point.1 - v * h2 + h2 / 2.0) / ih);
    clamp_crop(image, area, Crop { zoom, center })
}

/// Where design point `p` lies inside area `g`, in its own (rotated) frame: (0, 0) at its
/// top-left corner, (1, 1) at its bottom-right.
pub fn area_uv(g: &Geom, p: Point) -> Point {
    let (sin, cos) = g.rotation_deg.to_radians().sin_cos();
    let (dx, dy) = (p.0 - g.center.0, p.1 - g.center.1);
    let (x, y) = (dx * cos + dy * sin, -dx * sin + dy * cos);
    (x / g.size.0.max(1e-9) + 0.5, y / g.size.1.max(1e-9) + 0.5)
}

/// A placement's crop.
pub fn photo_crop(photo: &AreaPhotoRecord) -> Crop {
    Crop { zoom: photo.crop_zoom, center: (photo.crop_x, photo.crop_y) }
}

/// The three corners `PlgBlt` maps an image's top-left, top-right and bottom-left onto, for
/// drawing a photo into a (rotated) area.
pub fn placed_corners(g: &Geom) -> [Point; 3] {
    let c = g.corners();
    [c[0], c[1], c[3]]
}

/// The pixel size to decode a photo at for an area `size_px` big on screen: rounded up to a
/// power-of-two step so small zooms and resizes reuse the cached decode.
pub fn decode_bucket(size_px: (f64, f64)) -> u32 {
    let longest = size_px.0.max(size_px.1).max(16.0).min(4096.0);
    longest.log2().ceil().exp2() as u32
}

/// Which commands of the Designs strip's context menu are available.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StripMenuState {
    pub rename: bool,
    pub delete: bool,
    pub save_to_library: bool,
}

/// The strip's context menu for a right-click in `design_mode` (else Album mode) on a design
/// (`on_design`; else New Design or empty space), `is_default` if it's a default design. Designs
/// are renamed and deleted only in Design mode, and a default design can't be deleted; Save to
/// Library works on any design in either mode, and Add from Library is always available.
pub fn strip_menu_state(design_mode: bool, on_design: bool, is_default: bool) -> StripMenuState {
    StripMenuState {
        rename: design_mode && on_design,
        delete: design_mode && on_design && !is_default,
        save_to_library: on_design,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_menu_offers_the_library_in_both_modes() {
        let state = |d, o, f| strip_menu_state(d, o, f);
        assert_eq!(state(true, true, false), StripMenuState { rename: true, delete: true, save_to_library: true });
        assert_eq!(state(true, true, true), StripMenuState { rename: true, delete: false, save_to_library: true }, "a default design");
        assert_eq!(state(false, true, false), StripMenuState { rename: false, delete: false, save_to_library: true }, "Album mode");
        assert_eq!(state(true, false, false), StripMenuState { rename: false, delete: false, save_to_library: false }, "New Design or empty space");
        assert_eq!(state(false, false, false), StripMenuState { rename: false, delete: false, save_to_library: false });
    }

    const A4: (f64, f64) = (210.0, 297.0);

    fn area(id: i64, center: Point, size: (f64, f64), layer: i64, letter: i64) -> DesignAreaRecord {
        DesignAreaRecord {
            id,
            guid: String::new(),
            design_id: 1,
            center_x_mm: center.0,
            center_y_mm: center.1,
            width_mm: size.0,
            height_mm: size.1,
            rotation_deg: 0.0,
            layer,
            letter_order: letter,
            corner_radius_mm: 0.0,
            border_width_mm: 0.0,
            border_color: 0,
        }
    }

    fn design(id: i64, kind: &str) -> DesignRecord {
        DesignRecord { id, album_id: 1, kind: kind.into(), name: format!("Design {id}"), ..Default::default() }
    }

    fn close(a: Point, b: Point) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    // ---- kinds and placement ----

    #[test]
    fn only_two_facing_pages_take_a_spread_design() {
        assert_eq!(kind_for(Spread { left: None, right: Some(1) }, true), DesignKind::Page);
        assert_eq!(kind_for(Spread { left: Some(2), right: Some(3) }, true), DesignKind::Spread);
        assert_eq!(kind_for(Spread { left: Some(4), right: None }, true), DesignKind::Page);
        assert_eq!(kind_for(Spread { left: None, right: Some(3) }, false), DesignKind::Page);
    }

    #[test]
    fn kind_keys_round_trip() {
        for kind in [DesignKind::Page, DesignKind::Spread] {
            assert_eq!(DesignKind::from_key(kind.key()), kind);
        }
        assert_eq!(DesignKind::from_key("?"), DesignKind::Page);
    }

    #[test]
    fn a_spread_design_is_two_pages_wide() {
        assert_eq!(design_extent(DesignKind::Page, A4), A4);
        assert_eq!(design_extent(DesignKind::Spread, A4), (420.0, 297.0));
    }

    #[test]
    fn the_front_page_design_starts_at_the_right_slot() {
        let layout = album_layout::canvas_layout((1000, 600), A4, Spread { left: None, right: Some(1) }, true);
        let right = layout.pages[0].1;
        assert_eq!(design_origin_px(&layout), (right.left as f64, right.top as f64));
        assert!(right.left > layout.spread.left);
    }

    #[test]
    fn a_spread_design_starts_at_the_spread() {
        let layout = album_layout::canvas_layout((1000, 600), A4, Spread { left: Some(2), right: Some(3) }, true);
        assert_eq!(design_origin_px(&layout), (layout.spread.left as f64, layout.spread.top as f64));
    }

    #[test]
    fn pixel_and_mm_conversions_are_inverse() {
        let origin = (30.0, 40.0);
        let p = (12.5, 7.25);
        assert!(close(px_to_mm(origin, 2.0, mm_to_px(origin, 2.0, p)), p));
        assert!(close(mm_to_px(origin, 2.0, (10.0, 5.0)), (50.0, 50.0)));
    }

    // ---- geometry ----

    #[test]
    fn an_unrotated_area_has_its_corners_around_the_centre() {
        let g = Geom { center: (50.0, 40.0), size: (20.0, 10.0), rotation_deg: 0.0 };
        assert_eq!(g.corners(), [(40.0, 35.0), (60.0, 35.0), (60.0, 45.0), (40.0, 45.0)]);
        assert_eq!(g.bounding_box(), MmRect { left: 40.0, top: 35.0, right: 60.0, bottom: 45.0 });
    }

    #[test]
    fn a_quarter_turn_swaps_the_bounding_box_sides() {
        let g = Geom { center: (50.0, 40.0), size: (20.0, 10.0), rotation_deg: 90.0 };
        let b = g.bounding_box();
        assert!((b.right - b.left - 10.0).abs() < 1e-9 && (b.bottom - b.top - 20.0).abs() < 1e-9);
        // Clockwise on screen: the top-left corner turns to the top-right.
        assert!(close(g.corners()[0], (55.0, 30.0)));
    }

    #[test]
    fn contains_point_follows_the_rotation() {
        let g = Geom { center: (50.0, 50.0), size: (40.0, 4.0), rotation_deg: 45.0 };
        assert!(g.contains_point((60.0, 60.0)));
        assert!(!g.contains_point((60.0, 40.0)));
        assert!(!g.contains_point((70.0, 50.0)));
    }

    #[test]
    fn hit_test_picks_the_topmost_area() {
        let areas = vec![area(1, (50.0, 50.0), (40.0, 40.0), 5, 0), area(2, (55.0, 55.0), (40.0, 40.0), 3, 1)];
        assert_eq!(hit_test(&areas, (55.0, 55.0)), Some(1));
        assert_eq!(hit_test(&areas, (72.0, 72.0)), Some(2));
        assert_eq!(hit_test(&areas, (150.0, 150.0)), None);
    }

    #[test]
    fn equal_layers_put_the_newer_area_on_top() {
        let areas = vec![area(1, (50.0, 50.0), (40.0, 40.0), 100, 0), area(2, (50.0, 50.0), (40.0, 40.0), 100, 1)];
        assert_eq!(hit_test(&areas, (50.0, 50.0)), Some(2));
        assert_eq!(paint_order(&areas).iter().map(|a| a.id).collect::<Vec<_>>(), vec![1, 2]);
    }

    // ---- staying on the pages ----

    #[test]
    fn a_spread_design_area_may_cross_the_gutter() {
        let g = Geom { center: (210.0, 100.0), size: (60.0, 40.0), rotation_deg: 0.0 };
        assert!(fits(&g, design_extent(DesignKind::Spread, A4)));
        assert!(!fits(&g, design_extent(DesignKind::Page, A4)));
    }

    #[test]
    fn a_rotated_corner_off_the_page_does_not_fit() {
        let straight = Geom { center: (15.0, 100.0), size: (30.0, 30.0), rotation_deg: 0.0 };
        assert!(fits(&straight, A4));
        assert!(!fits(&Geom { rotation_deg: 45.0, ..straight }, A4));
    }

    #[test]
    fn clamp_translation_shifts_an_area_back_onto_the_page() {
        let g = Geom { center: (5.0, 290.0), size: (20.0, 20.0), rotation_deg: 0.0 };
        assert_eq!(clamp_translation(&g, A4).center, (10.0, 287.0));
    }

    #[test]
    fn fit_into_shrinks_an_area_larger_than_the_page() {
        let g = Geom { center: (105.0, 150.0), size: (420.0, 100.0), rotation_deg: 0.0 };
        let fitted = fit_into(&g, A4);
        assert!(fits(&fitted, A4));
        assert!((fitted.size.0 - 210.0).abs() < 1e-9 && (fitted.size.1 - 50.0).abs() < 1e-9);
    }

    // ---- snapping ----

    #[test]
    fn the_snap_distance_comes_from_the_setting_not_the_margin() {
        let areas = vec![area(1, (100.0, 100.0), (20.0, 20.0), 1, 0)];
        // A 25 mm margin no longer widens the reach: 1.5 mm off doesn't snap at 1 mm…
        let c = Context::for_areas(DesignKind::Page, A4, 25.0, 1.0, &areas);
        let (tool, _) = press(Tool::AddArmed, &c, (50.0, 50.0), false, false);
        let (tool, _) = drag(tool, &c, (50.0, 88.5));
        assert!(matches!(tool, Tool::Drawing { corner, .. } if close(corner, (50.0, 88.5))));
        // …but does at a 2 mm snap distance (to the other area's top edge at 90).
        let c = Context { snap_mm: 2.0, ..c };
        let (tool, _) = drag(tool, &c, (50.0, 88.5));
        assert!(matches!(tool, Tool::Drawing { corner, .. } if close(corner, (50.0, 90.0))));
        // 0 turns snapping off.
        let c = Context { snap_mm: 0.0, ..c };
        let (tool, _) = drag(tool, &c, (50.0, 89.9));
        assert!(matches!(tool, Tool::Drawing { corner, .. } if close(corner, (50.0, 89.9))));
    }

    #[test]
    fn area_guides_are_the_other_areas_edges_a_box_lies_on() {
        let others = [MmRect { left: 10.0, top: 20.0, right: 50.0, bottom: 60.0 }, MmRect { left: 50.0, top: 100.0, right: 80.0, bottom: 120.0 }];
        // Left edge on the first's right edge (and the second's left — the same line, once);
        // bottom edge on the first's top edge.
        let t = area_guides(MmRect { left: 50.0, top: 0.0, right: 70.0, bottom: 20.0 }, &others);
        assert_eq!(t.xs, vec![50.0]);
        assert_eq!(t.ys, vec![20.0]);
        // Close but not on a line: no guides.
        let t = area_guides(MmRect { left: 50.4, top: 0.0, right: 70.0, bottom: 19.6 }, &others);
        assert_eq!(t, SnapTargets::default());
        // Both edges on lines of different areas.
        let t = area_guides(MmRect { left: 10.0, top: 30.0, right: 80.0, bottom: 120.0 }, &others);
        assert_eq!(t.xs, vec![10.0, 80.0]);
        assert_eq!(t.ys, vec![120.0]);
    }

    #[test]
    fn snap_targets_include_page_edges_gutter_margins_and_other_areas() {
        let areas = vec![area(1, (100.0, 100.0), (40.0, 20.0), 1, 0), area(2, (300.0, 200.0), (10.0, 10.0), 1, 1)];
        let t = snap_targets(DesignKind::Spread, A4, 10.0, &areas, Some(2));
        for x in [0.0, 10.0, 200.0, 210.0, 220.0, 410.0, 420.0, 80.0, 120.0] {
            assert!(t.xs.contains(&x), "missing x {x}");
        }
        for y in [0.0, 10.0, 287.0, 297.0, 90.0, 110.0] {
            assert!(t.ys.contains(&y), "missing y {y}");
        }
        assert!(!t.xs.contains(&295.0), "the moving area itself is not a target");
    }

    #[test]
    fn a_corner_snaps_to_a_margin_line_within_the_distance() {
        let t = snap_targets(DesignKind::Page, A4, 10.0, &[], None);
        assert_eq!(snap_point((10.8, 50.0), &t, 1.0), (10.0, 50.0));
        assert_eq!(snap_point((11.2, 50.0), &t, 1.0), (11.2, 50.0));
    }

    #[test]
    fn a_corner_snaps_to_another_areas_edge_and_the_page_edge() {
        let areas = vec![area(1, (100.0, 100.0), (40.0, 20.0), 1, 0)];
        let t = snap_targets(DesignKind::Page, A4, 10.0, &areas, None);
        assert_eq!(snap_point((120.6, 109.5), &t, 1.0), (120.0, 110.0));
        assert_eq!(snap_point((209.4, 296.5), &t, 1.0), (210.0, 297.0));
    }

    #[test]
    fn the_nearest_line_wins() {
        let t = SnapTargets { xs: vec![10.0, 10.8], ys: vec![] };
        assert_eq!(snap_point((10.6, 0.0), &t, 1.0).0, 10.8);
    }

    #[test]
    fn no_snapping_with_a_zero_snap_distance() {
        let t = snap_targets(DesignKind::Page, A4, 0.0, &[], None);
        assert_eq!(snap_point((0.3, 0.3), &t, 0.0), (0.3, 0.3));
    }

    #[test]
    fn a_moving_box_snaps_its_nearest_edge_to_the_gutter() {
        let t = snap_targets(DesignKind::Spread, A4, 10.0, &[], None);
        let b = MmRect { left: 150.0, top: 50.0, right: 209.4, bottom: 80.0 };
        let (dx, dy) = snap_box(b, &t, 1.0);
        assert!((dx - 0.6).abs() < 1e-9);
        assert_eq!(dy, 0.0);
    }

    // ---- drawing and rotating ----

    #[test]
    fn rect_from_corners_works_in_any_direction() {
        let g = rect_from_corners((60.0, 80.0), (20.0, 40.0)).unwrap();
        assert_eq!((g.center, g.size, g.rotation_deg), ((40.0, 60.0), (40.0, 40.0), 0.0));
    }

    #[test]
    fn a_tiny_rect_is_a_stray_click() {
        assert_eq!(rect_from_corners((10.0, 10.0), (10.5, 40.0)), None);
    }

    #[test]
    fn angles_near_a_right_angle_snap_straight() {
        assert_eq!(snap_angle(88.5), 90.0);
        assert_eq!(snap_angle(-1.0), 0.0);
        assert_eq!(snap_angle(359.0), 0.0);
        assert_eq!(snap_angle(30.0), 30.0);
    }

    #[test]
    fn rotation_follows_the_swept_angle() {
        let deg = rotation_from_drag((0.0, 0.0), (10.0, 0.0), (10.0, 10.0), 0.0);
        assert!((deg - 45.0).abs() < 1e-9);
        let back = rotation_from_drag((0.0, 0.0), (10.0, 0.0), (10.0, -10.0), 0.0);
        assert!((back - 315.0).abs() < 1e-9);
    }

    // ---- letters and layers ----

    #[test]
    fn letters_run_past_z() {
        assert_eq!(order_letter(0), "A");
        assert_eq!(order_letter(4), "E");
        assert_eq!(order_letter(25), "Z");
        assert_eq!(order_letter(26), "AA");
        assert_eq!(order_letter(27), "AB");
    }

    #[test]
    fn a_new_area_goes_on_top_capped_at_100() {
        assert_eq!(next_layer(&[]), 1);
        assert_eq!(next_layer(&[area(1, (0.0, 0.0), (1.0, 1.0), 7, 0)]), 8);
        assert_eq!(next_layer(&[area(1, (0.0, 0.0), (1.0, 1.0), 100, 0)]), 100);
    }

    #[test]
    fn a_new_area_takes_the_next_letter() {
        assert_eq!(next_letter(&[]), 0);
        assert_eq!(next_letter(&[area(1, (0.0, 0.0), (1.0, 1.0), 1, 0), area(2, (0.0, 0.0), (1.0, 1.0), 1, 1)]), 2);
    }

    #[test]
    fn choosing_a_letter_swaps_it_with_its_holder() {
        let areas = vec![area(1, (0.0, 0.0), (1.0, 1.0), 1, 0), area(2, (0.0, 0.0), (1.0, 1.0), 1, 1), area(3, (0.0, 0.0), (1.0, 1.0), 1, 2)];
        let changed = swap_letter(&areas, 3, 0);
        assert_eq!(changed.iter().map(|a| (a.id, a.letter_order)).collect::<Vec<_>>(), vec![(3, 0), (1, 2)]);
        assert!(swap_letter(&areas, 2, 1).is_empty());
    }

    fn layers(changed: &[DesignAreaRecord]) -> Vec<(i64, i64)> {
        changed.iter().map(|a| (a.id, a.layer)).collect()
    }

    #[test]
    fn a_free_layer_is_simply_taken() {
        let areas = vec![area(1, (0.0, 0.0), (1.0, 1.0), 1, 0), area(2, (0.0, 0.0), (1.0, 1.0), 5, 1)];
        assert_eq!(layers(&set_layer(&areas, 1, 3)), vec![(1, 3)]);
        assert!(set_layer(&areas, 2, 5).is_empty());
    }

    #[test]
    fn a_colliding_layer_pushes_that_layer_and_those_above_up_one() {
        let areas = vec![
            area(1, (0.0, 0.0), (1.0, 1.0), 1, 0),
            area(2, (0.0, 0.0), (1.0, 1.0), 2, 1),
            area(3, (0.0, 0.0), (1.0, 1.0), 3, 2),
            area(4, (0.0, 0.0), (1.0, 1.0), 4, 3),
        ];
        // Area 4 to layer 2: areas 2 and 3 move up, so 4 sits just behind 2.
        assert_eq!(layers(&set_layer(&areas, 4, 2)), vec![(4, 2), (2, 3), (3, 4)]);
        // Area 1 to layer 3: only 3 and 4 move.
        assert_eq!(layers(&set_layer(&areas, 1, 3)), vec![(1, 3), (3, 4), (4, 5)]);
    }

    #[test]
    fn a_collision_at_the_top_layer_pushes_the_others_down_instead() {
        let areas = vec![area(1, (0.0, 0.0), (1.0, 1.0), 98, 0), area(2, (0.0, 0.0), (1.0, 1.0), 100, 1), area(3, (0.0, 0.0), (1.0, 1.0), 50, 2)];
        let changed = set_layer(&areas, 3, 100);
        assert_eq!(layers(&changed), vec![(3, 99), (1, 97)]);
        // Area 3 still paints just behind area 2.
        let mut after = areas.clone();
        for c in &changed {
            *after.iter_mut().find(|a| a.id == c.id).unwrap() = c.clone();
        }
        let order: Vec<i64> = paint_order(&after).iter().map(|a| a.id).collect();
        assert_eq!(order, vec![1, 3, 2]);
    }

    #[test]
    fn renumbering_closes_gaps_in_order() {
        let areas = vec![area(1, (0.0, 0.0), (1.0, 1.0), 1, 0), area(3, (0.0, 0.0), (1.0, 1.0), 1, 2), area(4, (0.0, 0.0), (1.0, 1.0), 1, 3)];
        let changed = renumber_letters(&areas);
        assert_eq!(changed.iter().map(|a| (a.id, a.letter_order)).collect::<Vec<_>>(), vec![(3, 1), (4, 2)]);
    }

    #[test]
    fn layer_text_must_be_1_to_100() {
        assert_eq!(parse_layer(" 42 "), Ok(42));
        assert_eq!(parse_layer("1"), Ok(1));
        assert_eq!(parse_layer("100"), Ok(100));
        assert!(parse_layer("0").is_err());
        assert!(parse_layer("101").is_err());
        assert!(parse_layer("x").is_err());
    }

    // ---- paper changes ----

    #[test]
    fn areas_scale_with_the_page() {
        let a = area(1, (105.0, 148.5), (100.0, 50.0), 1, 0);
        let scaled = rescale(&a, DesignKind::Page, A4, (297.0, 420.0));
        let g = geom(&scaled);
        assert!(close(g.center, (148.5, 210.0)));
        assert!(close(g.size, (100.0 * 297.0 / 210.0, 50.0 * 420.0 / 297.0)));
    }

    #[test]
    fn a_rotated_area_stays_on_the_page_after_rescaling() {
        let a = DesignAreaRecord { rotation_deg: 30.0, ..area(1, (105.0, 60.0), (150.0, 100.0), 1, 0) };
        let scaled = rescale(&a, DesignKind::Page, A4, (297.0, 210.0));
        assert!(fits(&geom(&scaled), (297.0, 210.0)));
    }

    // ---- the design library ----

    #[test]
    fn a_library_design_scales_to_the_albums_page_and_joins_its_design() {
        let a = area(5, (105.0, 148.5), (100.0, 50.0), 2, 1);
        let placed = from_library(&[a.clone()], DesignKind::Page, A4, (297.0, 420.0), 42);
        assert_eq!(placed.len(), 1);
        assert_eq!(placed[0].design_id, 42);
        assert_eq!((placed[0].layer, placed[0].letter_order), (2, 1));
        assert_eq!(geom(&placed[0]), geom(&rescale(&a, DesignKind::Page, A4, (297.0, 420.0))));
    }

    #[test]
    fn a_library_design_on_the_same_paper_is_unchanged() {
        let a = area(5, (60.0, 80.0), (40.0, 30.0), 1, 0);
        let placed = from_library(&[a.clone()], DesignKind::Page, A4, A4, 9);
        assert!(close(geom(&placed[0]).center, (60.0, 80.0)));
        assert!(close(geom(&placed[0]).size, (40.0, 30.0)));
    }

    #[test]
    fn a_single_sided_album_is_offered_only_page_designs() {
        let lib = |id: i64, kind: &str| crate::library::LibraryDesign { id, name: format!("D{id}"), kind: kind.into(), page_mm: A4, area_count: 0 };
        let designs = [lib(1, "page"), lib(2, "spread")];
        assert_eq!(usable_library_designs(&designs, false).iter().map(|d| d.id).collect::<Vec<_>>(), [1]);
        assert_eq!(usable_library_designs(&designs, true).len(), 2);
    }

    // ---- selections ----

    #[test]
    fn a_selection_of_the_wrong_kind_is_ignored() {
        let designs = vec![design(1, "spread"), design(2, "page")];
        let selections = vec![(2, 1), (1, 2), (4, 2)];
        assert_eq!(selected_design(2, DesignKind::Spread, &selections, &designs).map(|d| d.id), Some(1));
        assert_eq!(selected_design(1, DesignKind::Page, &selections, &designs).map(|d| d.id), Some(2));
        assert_eq!(selected_design(4, DesignKind::Spread, &selections, &designs), None);
        assert_eq!(selected_design(6, DesignKind::Spread, &selections, &designs), None);
    }

    #[test]
    fn only_designs_of_the_spreads_kind_are_offered() {
        let designs = vec![design(1, "spread"), design(2, "page"), design(3, "spread")];
        assert_eq!(offered_designs(DesignKind::Spread, &designs).iter().map(|d| d.id).collect::<Vec<_>>(), vec![1, 3]);
        assert_eq!(usage_count(1, &[(2, 1), (4, 1), (6, 3)]), 2);
    }

    #[test]
    fn fewer_pages_make_selections_past_the_end_stale() {
        let designs = vec![design(1, "spread"), design(2, "page")];
        let selections = vec![(1, 2), (2, 1), (4, 1), (6, 1)];
        assert_eq!(stale_selections(5, true, &selections, &designs), vec![6]);
        // At 4 pages, 4 is a lone last page: a spread design no longer fits it.
        assert_eq!(stale_selections(4, true, &selections, &designs), vec![4, 6]);
    }

    #[test]
    fn going_single_sided_makes_spread_selections_stale() {
        let designs = vec![design(1, "spread"), design(2, "page")];
        let selections = vec![(1, 2), (2, 1), (3, 2)];
        assert_eq!(stale_selections(5, false, &selections, &designs), vec![2]);
    }

    #[test]
    fn a_selection_of_a_missing_design_is_stale() {
        assert_eq!(stale_selections(3, true, &[(2, 9)], &[]), vec![2]);
    }

    // ---- thumbnails ----

    #[test]
    fn a_thumbnail_centres_the_designs_pages() {
        let (scale, pages) = thumbnail_layout(DesignKind::Spread, A4, (100, 80));
        assert_eq!(pages.len(), 2);
        assert!(pages[0].left >= 4 && pages[1].right <= 96);
        assert_eq!(pages[0].right, pages[1].left);
        assert!((pages[1].right - pages[0].left) as f64 - 420.0 * scale <= 1.0);
        let (_, single) = thumbnail_layout(DesignKind::Page, A4, (100, 80));
        assert_eq!(single.len(), 1);
        assert!(single[0].top >= 4 && single[0].bottom <= 76);
    }

    // ---- interaction ----

    fn ctx(areas: &[DesignAreaRecord]) -> Context {
        Context::for_areas(DesignKind::Spread, A4, 10.0, 1.0, areas)
    }

    // ---- resizing ----

    fn close_pt(a: Point, b: Point) -> bool {
        (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
    }

    fn plain(center: Point, size: (f64, f64)) -> Geom {
        Geom { center, size, rotation_deg: 0.0 }
    }

    #[test]
    fn handles_sit_on_the_corners_and_side_middles_and_turn_with_the_area() {
        let g = plain((100.0, 100.0), (40.0, 20.0));
        let at = |h: ResizeHandle| handle_points(&g).into_iter().find(|(k, _)| *k == h).unwrap().1;
        assert!(close_pt(at(ResizeHandle::NW), (80.0, 90.0)));
        assert!(close_pt(at(ResizeHandle::E), (120.0, 100.0)));
        assert!(close_pt(at(ResizeHandle::S), (100.0, 110.0)));
        assert_eq!(handle_at(&g, (119.0, 101.0), 2.0), Some(ResizeHandle::E));
        assert_eq!(handle_at(&g, (100.0, 100.0), 2.0), None);
        // Turned 90° clockwise, the E handle points down.
        let turned = Geom { rotation_deg: 90.0, ..g };
        assert_eq!(handle_at(&turned, (100.0, 120.0), 2.0), Some(ResizeHandle::E));
    }

    #[test]
    fn handle_cursors_follow_the_handles_direction_on_screen() {
        assert_eq!(handle_cursor(ResizeHandle::E, 0.0), HandleCursor::EW);
        assert_eq!(handle_cursor(ResizeHandle::N, 0.0), HandleCursor::NS);
        assert_eq!(handle_cursor(ResizeHandle::SE, 0.0), HandleCursor::NWSE);
        assert_eq!(handle_cursor(ResizeHandle::NE, 0.0), HandleCursor::NESW);
        assert_eq!(handle_cursor(ResizeHandle::E, 90.0), HandleCursor::NS);
        assert_eq!(handle_cursor(ResizeHandle::E, 45.0), HandleCursor::NWSE);
    }

    #[test]
    fn dragging_a_side_handle_moves_only_that_side() {
        let g = plain((100.0, 100.0), (40.0, 20.0));
        let c = ctx(&[]);
        let r = resize(&g, ResizeHandle::E, (133.3, 50.0), &c, 1).unwrap();
        assert!((r.size.0 - 53.3).abs() < 1e-9 && r.size.1 == 20.0);
        assert!(close_pt(r.corners()[0], g.corners()[0]), "the left side stays put");
        // A corner handle moves both sides; the opposite corner stays put.
        let r = resize(&g, ResizeHandle::NW, (70.3, 80.3), &c, 1).unwrap();
        assert!(close_pt(r.corners()[2], g.corners()[2]));
        assert!(close_pt(r.corners()[0], (70.3, 80.3)));
    }

    #[test]
    fn a_resized_area_keeps_a_minimum_size_and_stays_on_the_pages() {
        let g = plain((100.0, 100.0), (40.0, 20.0));
        let c = ctx(&[]);
        // Dragged past the opposite side: the minimum size, not a flip.
        let r = resize(&g, ResizeHandle::E, (10.0, 100.0), &c, 1).unwrap();
        assert!((r.size.0 - MIN_AREA_MM).abs() < 1e-9);
        assert!(close_pt(r.corners()[0], g.corners()[0]));
        // Off the pages: refused.
        assert_eq!(resize(&g, ResizeHandle::N, (100.0, -30.0), &c, 1), None);
    }

    #[test]
    fn a_turned_area_resizes_along_its_own_axes() {
        let g = Geom { center: (150.0, 150.0), size: (40.0, 20.0), rotation_deg: 30.0 };
        let c = ctx(&[]);
        let se = g.corners()[2];
        let (sin, cos) = 30f64.to_radians().sin_cos();
        // Pull the SE corner 10 mm further along the area's own x axis.
        let r = resize(&g, ResizeHandle::SE, (se.0 + 10.0 * cos, se.1 + 10.0 * sin), &c, 1).unwrap();
        assert!((r.size.0 - 50.0).abs() < 1e-6 && (r.size.1 - 20.0).abs() < 1e-6);
        assert!(close_pt(r.corners()[0], g.corners()[0]), "the NW corner stays put");
    }

    #[test]
    fn a_resized_side_snaps_to_another_areas_width_or_height() {
        // Another area 30 × 25 mm well away from everything.
        let other = area(2, (300.0, 200.0), (30.0, 25.0), 1, 1);
        let c = ctx(std::slice::from_ref(&other));
        let g = plain((100.13, 100.17), (40.0, 20.0));
        // Shrink the width to 30.6 mm (0.6 short): it snaps to 30.
        let left = g.corners()[0].0;
        let r = resize(&g, ResizeHandle::E, (left + 30.6, 100.0), &c, 1).unwrap();
        assert!((r.size.0 - 30.0).abs() < 1e-9, "{r:?}");
        // Grow the height to 25.4 mm: it snaps to 25.
        let top = g.corners()[0].1;
        let r = resize(&g, ResizeHandle::S, (100.0, top + 25.4), &c, 1).unwrap();
        assert!((r.size.1 - 25.0).abs() < 1e-9);
        let resized_shape = Shape { id: 1, geom: r, layer: 1 };
        assert_eq!(size_matches(&resized_shape.geom, &area_shapes(&[other]), 1), vec![2]);
    }

    #[test]
    fn a_resized_edge_still_snaps_to_lines_when_that_is_closer() {
        // The safe margin's right line on page 1 is at 200 mm.
        let other = area(2, (300.0, 200.0), (30.0, 25.0), 1, 1);
        let c = ctx(std::slice::from_ref(&other));
        let g = plain((160.0, 100.0), (40.0, 20.0));
        let r = resize(&g, ResizeHandle::E, (199.4, 100.0), &c, 1).unwrap();
        assert!((r.corners()[1].0 - 200.0).abs() < 1e-9);
    }

    #[test]
    fn a_drawn_area_snaps_its_size_to_another_areas() {
        // Line snapping left the corner alone; 0.5 mm off a 30 mm width snaps to it.
        assert_eq!(snap_drawn_corner((50.0, 50.0), (80.5, 70.0), (80.5, 70.0), &[30.0], &[25.0], 1.0), (80.0, 70.0));
        // Drawing up and left works the same way.
        assert_eq!(snap_drawn_corner((50.0, 50.0), (20.4, 25.3), (20.4, 25.3), &[30.0], &[25.0], 1.0), (20.0, 25.0));
        // A line closer than the size wins.
        assert_eq!(snap_drawn_corner((50.0, 50.0), (80.9, 70.0), (81.0, 70.0), &[30.0], &[], 1.0), (81.0, 70.0));
    }

    #[test]
    fn typing_a_size_keeps_the_top_left_corner() {
        let g = plain((100.0, 100.0), (40.0, 20.0));
        let r = resized_keeping_top_left(&g, (60.0, 30.0));
        assert!(close_pt(r.corners()[0], (80.0, 90.0)));
        assert_eq!(r.size, (60.0, 30.0));
        let turned = Geom { rotation_deg: 30.0, ..g };
        let r = resized_keeping_top_left(&turned, (60.0, 10.0));
        assert!(close_pt(r.corners()[0], turned.corners()[0]));
        assert_eq!(r.rotation_deg, 30.0);
        assert_eq!(parse_area_size("42,5"), Ok(42.5));
        assert!(parse_area_size("0.5").is_err() && parse_area_size("").is_err() && parse_area_size("x").is_err());
    }

    #[test]
    fn pressing_a_handle_of_the_selected_area_resizes_it() {
        let a = area(1, (100.0, 100.0), (40.0, 20.0), 1, 0);
        let c = ctx(std::slice::from_ref(&a)).with_selection(Some(1), 2.0);
        let (tool, effect) = press(Tool::Idle, &c, (120.5, 100.0), false, false);
        assert_eq!(effect, Effect::Preview);
        assert!(matches!(tool, Tool::Resizing { id: 1, handle: ResizeHandle::E, .. }));
        let (tool, _) = drag(tool, &c, (130.0, 100.0));
        let (tool, effect) = release(tool);
        assert_eq!(tool, Tool::Idle);
        let Effect::Commit(1, g) = effect else { panic!("{effect:?}") };
        assert!((g.size.0 - 50.0).abs() < 1e-9);
        // Esc abandons a resize.
        let (tool, _) = press(Tool::Idle, &c, (120.5, 100.0), false, false);
        assert_eq!(escape(tool), (Tool::Idle, Effect::Cancel));
        // Without a selection the same press opens the popup instead (inside the area).
        let unselected = ctx(std::slice::from_ref(&a));
        assert_eq!(press(Tool::Idle, &unselected, (119.5, 100.0), false, false).1, Effect::OpenPopup(1));
    }

    #[test]
    fn a_click_on_empty_canvas_deselects() {
        let a = area(1, (100.0, 100.0), (40.0, 20.0), 1, 0);
        let c = ctx(std::slice::from_ref(&a)).with_selection(Some(1), 2.0);
        assert_eq!(press(Tool::Idle, &c, (300.0, 250.0), false, false), (Tool::Idle, Effect::Deselect));
    }

    #[test]
    fn two_clicks_while_armed_create_an_area() {
        let c = ctx(&[]);
        let (tool, effect) = press(Tool::AddArmed, &c, (50.0, 50.0), false, false);
        assert_eq!(effect, Effect::Preview);
        let (tool, _) = drag(tool, &c, (100.0, 120.0));
        let (tool, effect) = press(tool, &c, (100.0, 120.0), false, false);
        assert_eq!(tool, Tool::AddArmed, "stays armed for the next area");
        let Effect::Create(g) = effect else { panic!("expected Create, got {effect:?}") };
        assert_eq!((g.center, g.size), ((75.0, 85.0), (50.0, 70.0)));
    }

    #[test]
    fn the_second_corner_is_snapped_and_kept_on_the_pages() {
        let c = ctx(&[]);
        let (tool, _) = press(Tool::AddArmed, &c, (50.0, 50.0), false, false);
        let (_, effect) = press(tool, &c, (500.0, 286.6), false, false);
        let Effect::Create(g) = effect else { panic!() };
        let b = g.bounding_box();
        assert_eq!((b.right, b.bottom), (420.0, 287.0));
    }

    #[test]
    fn an_armed_click_off_the_pages_does_nothing() {
        assert_eq!(press(Tool::AddArmed, &ctx(&[]), (-5.0, 50.0), false, false), (Tool::AddArmed, Effect::None));
    }

    #[test]
    fn drawing_may_start_on_top_of_another_area() {
        let areas = vec![area(1, (100.0, 100.0), (60.0, 60.0), 1, 0)];
        let (tool, _) = press(Tool::AddArmed, &ctx(&areas), (100.0, 100.0), false, false);
        assert!(matches!(tool, Tool::Drawing { .. }));
    }

    #[test]
    fn a_plain_click_on_an_area_opens_its_popup() {
        let areas = vec![area(7, (100.0, 100.0), (60.0, 60.0), 1, 0)];
        assert_eq!(press(Tool::Idle, &ctx(&areas), (100.0, 100.0), false, false), (Tool::Idle, Effect::OpenPopup(7)));
        // A click beside it deselects whatever was selected.
        assert_eq!(press(Tool::Idle, &ctx(&areas), (300.0, 100.0), false, false), (Tool::Idle, Effect::Deselect));
    }

    #[test]
    fn ctrl_drag_moves_an_area_and_release_saves_it() {
        let areas = vec![area(7, (100.0, 100.0), (60.0, 60.0), 1, 0)];
        let c = ctx(&areas);
        let (tool, _) = press(Tool::Idle, &c, (110.0, 100.0), true, false);
        assert!(is_dragging(tool));
        let (tool, _) = drag(tool, &c, (160.5, 150.5));
        let (tool, effect) = release(tool);
        assert_eq!(tool, Tool::Idle);
        let Effect::Commit(7, g) = effect else { panic!("{effect:?}") };
        assert!(close(g.center, (150.5, 150.5)));
    }

    #[test]
    fn a_moved_area_snaps_and_stays_on_the_pages() {
        let areas = vec![area(7, (100.0, 100.0), (60.0, 60.0), 1, 0)];
        let c = ctx(&areas);
        let (tool, _) = press(Tool::Idle, &c, (100.0, 100.0), true, false);
        let (tool, _) = drag(tool, &c, (40.6, 100.0));
        let Tool::Moving { current, .. } = tool else { panic!() };
        assert!(close(current.center, (40.0, 100.0)), "left edge snapped to the 10 mm margin line");
        let (tool, _) = drag(tool, &c, (-50.0, 100.0));
        let Tool::Moving { current, .. } = tool else { panic!() };
        assert!(close(current.center, (30.0, 100.0)), "kept on the page");
    }

    #[test]
    fn shift_drag_rotates_about_the_centre() {
        let areas = vec![area(7, (200.0, 150.0), (40.0, 20.0), 1, 0)];
        let c = ctx(&areas);
        let (tool, _) = press(Tool::AddArmed, &c, (210.0, 150.0), false, true);
        let (tool, _) = drag(tool, &c, (210.0, 160.0));
        let Tool::Rotating { current, cursor, .. } = tool else { panic!() };
        assert!((current.rotation_deg - 45.0).abs() < 1e-9);
        assert_eq!(cursor, (210.0, 160.0));
        let (tool, effect) = release(tool);
        assert_eq!(tool, Tool::AddArmed, "returns to the armed tool it came from");
        assert!(matches!(effect, Effect::Commit(7, _)));
    }

    #[test]
    fn a_rotation_that_leaves_the_page_keeps_the_last_fitting_angle() {
        // A wide, flat area 1 mm below the page's top: any real tilt pokes a corner off it.
        let areas = vec![area(7, (100.0, 6.0), (48.0, 10.0), 1, 0)];
        let c = Context { kind: DesignKind::Page, ..ctx(&areas) };
        let (tool, _) = press(Tool::Idle, &c, (110.0, 6.0), false, true);
        let (tool, _) = drag(tool, &c, (110.0, 16.0));
        let Tool::Rotating { current, cursor, .. } = tool else { panic!() };
        assert_eq!(current.rotation_deg, 0.0);
        assert_eq!(cursor, (110.0, 16.0), "the guide line still follows the cursor");
    }

    #[test]
    fn switching_add_photo_area_on_and_off() {
        assert_eq!(set_armed(Tool::Idle, true), Tool::AddArmed);
        assert_eq!(set_armed(Tool::AddArmed, false), Tool::Idle);
        let drawing = Tool::Drawing { anchor: (1.0, 1.0), corner: (2.0, 2.0) };
        assert_eq!(set_armed(drawing, true), drawing);
        assert_eq!(set_armed(drawing, false), Tool::Idle);
        assert!(is_armed(drawing) && is_armed(Tool::AddArmed) && !is_armed(Tool::Idle));
        let g = Geom { center: (0.0, 0.0), size: (1.0, 1.0), rotation_deg: 0.0 };
        let moving = Tool::Moving { id: 1, grab: (0.0, 0.0), current: g, armed: false };
        assert!(is_armed(set_armed(moving, true)));
        assert_eq!(Tool::default(), Tool::Idle);
    }

    #[test]
    fn escape_cancels_then_disarms() {
        let c = ctx(&[]);
        let (tool, _) = press(Tool::AddArmed, &c, (50.0, 50.0), false, false);
        assert_eq!(escape(tool), (Tool::AddArmed, Effect::Cancel));
        assert_eq!(escape(Tool::AddArmed), (Tool::Idle, Effect::Disarm));
        assert_eq!(escape(Tool::Idle), (Tool::Idle, Effect::None));
    }

    #[test]
    fn escape_during_a_move_restores_the_area() {
        let areas = vec![area(7, (100.0, 100.0), (60.0, 60.0), 1, 0)];
        let c = ctx(&areas);
        let (tool, _) = press(Tool::Idle, &c, (100.0, 100.0), true, false);
        let (tool, _) = drag(tool, &c, (150.0, 150.0));
        assert_eq!(escape(tool), (Tool::Idle, Effect::Cancel));
    }

    fn named(id: i64, kind: &str, name: &str, is_default: bool) -> DesignRecord {
        DesignRecord { id, album_id: 1, kind: kind.into(), name: name.into(), is_default, ..Default::default() }
    }

    #[test]
    fn an_album_opens_in_album_mode() {
        assert_eq!(AlbumMode::default(), AlbumMode::Album);
    }

    #[test]
    fn design_mode_names_the_design_shown_and_its_kind() {
        let designs = vec![named(4, "page", "Default Page", true), named(7, "spread", "Beach", false)];
        assert_eq!(design_position_label(0, &designs), "Default Page \u{2014} 1 of 2 (one page)");
        assert_eq!(design_position_label(1, &designs), "Beach \u{2014} 2 of 2 (spread)");
        assert_eq!(design_position_label(0, &[]), "No designs yet");
    }

    #[test]
    fn design_mode_steps_forward_until_the_last_design_then_adds_one() {
        assert_eq!(design_forward(0, 3), DesignForward::Next);
        assert_eq!(design_forward(2, 3), DesignForward::AddDesign);
        assert_eq!(design_forward(0, 0), DesignForward::AddDesign);
    }

    #[test]
    fn a_single_sided_album_offers_only_page_designs() {
        assert_eq!(design_kinds_offered(true), vec![DesignKind::Page, DesignKind::Spread]);
        assert_eq!(design_kinds_offered(false), vec![DesignKind::Page]);
    }

    #[test]
    fn a_design_is_shown_on_one_slot_or_two() {
        let (page, page_double) = design_canvas_spread(DesignKind::Page);
        assert!(!page_double);
        assert_eq!(kind_for(page, page_double), DesignKind::Page);
        let (spread, spread_double) = design_canvas_spread(DesignKind::Spread);
        assert_eq!(kind_for(spread, spread_double), DesignKind::Spread);
    }

    #[test]
    fn an_album_needs_a_default_page_and_when_double_sided_a_default_spread() {
        assert_eq!(default_kinds(false), vec![DesignKind::Page]);
        assert_eq!(default_kinds(true), vec![DesignKind::Page, DesignKind::Spread]);
        assert_eq!((default_name(DesignKind::Page), default_name(DesignKind::Spread)), ("Default Page", "Default Spread"));
        let designs = vec![named(1, "page", "Design 1", false), named(2, "page", "Default Page", true), named(3, "spread", "Default Spread", true)];
        assert_eq!(default_for(DesignKind::Page, &designs).map(|d| d.id), Some(2));
        assert_eq!(default_for(DesignKind::Spread, &designs).map(|d| d.id), Some(3));
        assert_eq!(default_for(DesignKind::Spread, &designs[..2]), None);
    }

    #[test]
    fn a_new_design_is_numbered_past_the_highest_design_number() {
        assert_eq!(next_design_name(&[]), "Design 1");
        let designs = vec![named(1, "page", "Default Page", true), named(2, "page", "Design 1", false), named(3, "page", "Design 4", false), named(4, "page", "Beach", false)];
        assert_eq!(next_design_name(&designs), "Design 5");
        assert_eq!(next_design_name(&designs[..1]), "Design 1");
    }

    #[test]
    fn a_typed_design_name_is_trimmed_and_never_empty() {
        assert_eq!(parse_design_name("  Beach  "), Some("Beach".to_string()));
        assert_eq!(parse_design_name("   "), None);
        assert_eq!(parse_design_name(""), None);
        let long = "x".repeat(MAX_DESIGN_NAME_CHARS + 10);
        assert_eq!(parse_design_name(&long).unwrap().chars().count(), MAX_DESIGN_NAME_CHARS);
    }

    #[test]
    fn pages_without_a_design_of_their_kind_are_the_ones_to_fill() {
        let designs = vec![named(1, "page", "Default Page", true), named(2, "spread", "Default Spread", true)];
        // Double-sided, 5 pages: [1] [2 3] [4 5]. Page 1 has one; 4-5 has a page design (wrong kind).
        assert_eq!(pages_missing_design(5, true, &[(1, 1), (4, 1)], &designs), vec![(2, DesignKind::Spread), (4, DesignKind::Spread)]);
        // Double-sided, 4 pages: [1] [2 3] [4]: the front and the lone last page are pages.
        assert_eq!(pages_missing_design(4, true, &[], &designs), vec![(1, DesignKind::Page), (2, DesignKind::Spread), (4, DesignKind::Page)]);
        // Single-sided: every page.
        assert_eq!(pages_missing_design(3, false, &[(2, 1)], &designs), vec![(1, DesignKind::Page), (3, DesignKind::Page)]);
    }

    fn photo(first_page: i64, area_id: i64) -> AreaPhotoRecord {
        AreaPhotoRecord { first_page, area_id, image_key: format!("k{area_id}"), crop_zoom: 1.0, crop_x: 0.5, crop_y: 0.5 }
    }

    const PHOTO: (u32, u32) = (4000, 3000);
    const SQUARE: (f64, f64) = (50.0, 50.0);

    #[test]
    fn a_corner_radius_is_a_non_negative_number_capped_at_half_the_short_side() {
        assert_eq!(parse_corner_radius(" 3 ", (40.0, 20.0)), Ok(3.0));
        assert_eq!(parse_corner_radius("2,5", (40.0, 20.0)), Ok(2.5));
        assert_eq!(parse_corner_radius("0", (40.0, 20.0)), Ok(0.0));
        assert_eq!(parse_corner_radius("50", (40.0, 20.0)), Ok(10.0));
        assert!(parse_corner_radius("-1", (40.0, 20.0)).is_err());
        assert!(parse_corner_radius("abc", (40.0, 20.0)).is_err());
        assert_eq!(max_corner_radius((40.0, 20.0)), 10.0);
    }

    #[test]
    fn corner_radii_are_shown_without_trailing_zeros() {
        assert_eq!(format_mm(0.0), "0");
        assert_eq!(format_mm(3.0), "3");
        assert_eq!(format_mm(2.5), "2.5");
        assert_eq!(format_mm(1.234), "1.23");
    }

    #[test]
    fn a_border_width_is_a_non_negative_number_capped_at_half_the_short_side() {
        assert_eq!(parse_border_width("1,5", (40.0, 20.0)), Ok(1.5));
        assert_eq!(parse_border_width("0", (40.0, 20.0)), Ok(0.0));
        assert_eq!(parse_border_width("30", (40.0, 20.0)), Ok(10.0));
        assert!(parse_border_width("-2", (40.0, 20.0)).is_err());
        assert!(parse_border_width("thick", (40.0, 20.0)).is_err());
    }

    #[test]
    fn no_width_means_no_border() {
        let g = Geom { center: (50.0, 50.0), size: (40.0, 20.0), rotation_deg: 0.0 };
        assert!(border_rings(&g, [0.0; 4], 0.0).is_none());
    }

    #[test]
    fn a_border_is_centred_on_the_area_edge() {
        let g = Geom { center: (50.0, 50.0), size: (40.0, 20.0), rotation_deg: 0.0 };
        let (outer, inner) = border_rings(&g, [0.0; 4], 2.0).unwrap();
        assert_eq!(outer, Geom { size: (42.0, 22.0), ..g }.corners().to_vec());
        assert_eq!(inner.unwrap(), Geom { size: (38.0, 18.0), ..g }.corners().to_vec());
    }

    #[test]
    fn a_borders_corners_are_rounded_about_the_areas_corner() {
        let g = Geom { center: (50.0, 50.0), size: (40.0, 20.0), rotation_deg: 0.0 };
        let (outer, inner) = border_rings(&g, [5.0; 4], 2.0).unwrap();
        assert_eq!(outer, rounded_outline(&Geom { size: (42.0, 22.0), ..g }, [6.0; 4]));
        assert_eq!(inner.unwrap(), rounded_outline(&Geom { size: (38.0, 18.0), ..g }, [4.0; 4]));
        // A border wider than twice the radius leaves square inner corners.
        let (_, inner) = border_rings(&g, [1.0; 4], 3.0).unwrap();
        assert_eq!(inner.unwrap(), Geom { size: (37.0, 17.0), ..g }.corners().to_vec());
    }

    #[test]
    fn a_border_turns_with_its_area_and_can_fill_it() {
        let g = Geom { center: (50.0, 50.0), size: (40.0, 20.0), rotation_deg: 30.0 };
        let (_, inner) = border_rings(&g, [0.0; 4], 2.0).unwrap();
        assert_eq!(inner.unwrap(), Geom { size: (38.0, 18.0), ..g }.corners().to_vec());
        let (_, inner) = border_rings(&g, [0.0; 4], 20.0).unwrap();
        assert!(inner.is_none());
    }

    #[test]
    fn touching_areas_with_the_same_border_share_one_line() {
        // Two areas side by side, meeting at x = 50.
        let left = Geom { center: (30.0, 50.0), size: (40.0, 20.0), rotation_deg: 0.0 };
        let right = Geom { center: (70.0, 50.0), size: (40.0, 20.0), rotation_deg: 0.0 };
        let (left_outer, left_inner) = border_rings(&left, [0.0; 4], 2.0).unwrap();
        let (right_outer, right_inner) = border_rings(&right, [0.0; 4], 2.0).unwrap();
        let max_x = |ring: &[Point]| ring.iter().map(|p| p.0).fold(f64::MIN, f64::max);
        let min_x = |ring: &[Point]| ring.iter().map(|p| p.0).fold(f64::MAX, f64::min);
        // Left's band on the shared edge spans 49..51, and so does right's.
        assert_eq!((max_x(&left_inner.unwrap()), max_x(&left_outer)), (49.0, 51.0));
        assert_eq!((min_x(&right_outer), min_x(&right_inner.unwrap())), (49.0, 51.0));
    }

    #[test]
    fn colours_convert_to_and_from_colorref() {
        assert_eq!(rgb_to_colorref(0x112233), 0x332211);
        assert_eq!(colorref_to_rgb(0x332211), 0x112233);
        assert_eq!(colorref_to_rgb(rgb_to_colorref(0xABCDEF)), 0xABCDEF);
        assert_eq!(rgb_to_colorref(0), 0);
    }

    #[test]
    fn rescaling_keeps_a_border_even() {
        let a = DesignAreaRecord { border_width_mm: 3.0, ..area(1, (50.0, 50.0), (20.0, 20.0), 1, 0) };
        let turned = rescale(&a, DesignKind::Page, A4, (297.0, 210.0));
        assert!((turned.border_width_mm - 3.0 * 210.0 / 297.0).abs() < 1e-9);
    }

    fn rect(center: Point, size: (f64, f64), rotation_deg: f64) -> Geom {
        Geom { center, size, rotation_deg }
    }

    #[test]
    fn the_safe_margin_is_drawn_on_top_of_everything() {
        assert_eq!(CANVAS_PAINT_ORDER.last(), Some(&CanvasLayer::SafeMargin));
        let at = |layer| CANVAS_PAINT_ORDER.iter().position(|l| *l == layer).unwrap();
        assert!(at(CanvasLayer::Pages) < at(CanvasLayer::Areas));
    }

    #[test]
    fn text_is_drawn_over_the_photo_areas() {
        let at = |layer| CANVAS_PAINT_ORDER.iter().position(|l| *l == layer).unwrap();
        assert!(at(CanvasLayer::Areas) < at(CanvasLayer::Text));
    }

    #[test]
    fn shapes_snap_to_the_extra_snap_boxes() {
        let shape = Shape { id: 1, geom: rect((100.0, 100.0), (20.0, 20.0), 0.0), layer: 1 };
        let c = Context {
            kind: DesignKind::Page,
            page_mm: A4,
            margin_mm: 10.0,
            shapes: vec![shape],
            snap_boxes: vec![MmRect { left: 120.0, top: 150.0, right: 180.0, bottom: 200.0 }],
            selected: None,
            handle_tolerance_mm: 0.0,
            snap_mm: 1.0,
        };
        let (tool, _) = press(Tool::Idle, &c, (100.0, 100.0), true, false);
        // Right edge lands at 119.4, within 1 mm of the box's left edge at 120.
        let (tool, _) = drag(tool, &c, (109.4, 100.0));
        let Tool::Moving { current, .. } = tool else { panic!() };
        assert!(close(current.center, (110.0, 100.0)), "{:?}", current.center);
    }

    #[test]
    fn guides_show_where_a_drawn_area_lines_up_with_another() {
        let areas = vec![area(1, (60.0, 60.0), (40.0, 40.0), 1, 0)]; // 40..80 both ways
        let c = Context::for_areas(DesignKind::Page, A4, 10.0, 1.0, &areas);
        let t = c.guides(Tool::Drawing { anchor: (100.0, 40.0), corner: (130.0, 70.0) });
        assert_eq!(t.xs, Vec::<f64>::new());
        assert_eq!(t.ys, vec![40.0]);
        // No guides while idle or armed.
        assert_eq!(c.guides(Tool::AddArmed), SnapTargets::default());
        assert_eq!(c.guides(Tool::Idle), SnapTargets::default());
    }

    #[test]
    fn a_moved_area_gets_guides_from_the_others_not_itself() {
        let areas = vec![area(1, (60.0, 60.0), (40.0, 40.0), 1, 0), area(2, (150.0, 150.0), (20.0, 20.0), 2, 1)];
        let c = Context::for_areas(DesignKind::Page, A4, 10.0, 1.0, &areas);
        // Area 1, unmoved, would line up with itself everywhere: no guides.
        let own = geom(&areas[0]);
        assert_eq!(c.guides(Tool::Moving { id: 1, grab: (0.0, 0.0), current: own, armed: false }), SnapTargets::default());
        // Moved so its right edge (160) meets area 2's right edge.
        let moved = Geom { center: (140.0, 60.0), ..own };
        let t = c.guides(Tool::Moving { id: 1, grab: (0.0, 0.0), current: moved, armed: false });
        assert_eq!(t.xs, vec![160.0]);
        assert!(t.ys.is_empty());
    }

    #[test]
    fn a_turned_area_being_resized_gets_no_guides() {
        let areas = vec![area(1, (60.0, 60.0), (40.0, 40.0), 1, 0), area(2, (150.0, 60.0), (20.0, 40.0), 2, 1)];
        let c = Context::for_areas(DesignKind::Page, A4, 10.0, 1.0, &areas);
        let straight = geom(&areas[0]);
        let t = c.guides(Tool::Resizing { id: 1, handle: ResizeHandle::E, start: straight, current: straight, armed: false });
        assert_eq!(t.ys, vec![40.0, 80.0]);
        let turned = Geom { rotation_deg: 30.0, ..straight };
        let t = c.guides(Tool::Resizing { id: 1, handle: ResizeHandle::E, start: turned, current: turned, armed: false });
        assert_eq!(t, SnapTargets::default());
    }

    #[test]
    fn on_a_spread_guides_cross_from_one_page_to_the_other() {
        // An area on the left page; one drawn on the right page lines up with its top.
        let areas = vec![area(1, (60.0, 60.0), (40.0, 40.0), 1, 0)];
        let c = Context::for_areas(DesignKind::Spread, A4, 10.0, 1.0, &areas);
        // Drawing near (within the snap distance) snaps the corner onto the other area's top…
        let (tool, _) = press(Tool::AddArmed, &c, (300.0, 100.0), false, false);
        let (tool, _) = drag(tool, &c, (350.0, 40.6));
        let Tool::Drawing { corner, .. } = tool else { panic!() };
        assert!(close(corner, (350.0, 40.0)), "{corner:?}");
        // …and that line is a guide.
        assert_eq!(c.guides(tool).ys, vec![40.0]);
    }

    #[test]
    fn the_topmost_shape_is_hit() {
        let g = rect((50.0, 50.0), (40.0, 40.0), 0.0);
        let shapes = [Shape { id: 1, geom: g, layer: 2 }, Shape { id: 2, geom: g, layer: 1 }, Shape { id: 3, geom: g, layer: 2 }];
        assert_eq!(hit_test_shapes(&shapes, (50.0, 50.0)), Some(3));
        assert_eq!(hit_test_shapes(&shapes, (150.0, 50.0)), None);
    }

    #[test]
    fn a_free_area_rounds_every_corner() {
        let g = rect((50.0, 50.0), (40.0, 20.0), 0.0);
        assert_eq!(corner_radii(&g, 5.0, &[]), [5.0; 4]);
        // 1 mm away from its neighbour is not touching.
        assert_eq!(corner_radii(&g, 5.0, &[rect((91.0, 50.0), (40.0, 20.0), 0.0)]), [5.0; 4]);
    }

    #[test]
    fn areas_side_by_side_keep_their_shared_corners_square() {
        let left = rect((50.0, 50.0), (40.0, 20.0), 0.0);
        let right = rect((90.0, 50.0), (40.0, 20.0), 0.0);
        assert_eq!(corner_radii(&left, 5.0, &[right]), [5.0, 0.0, 0.0, 5.0]);
        assert_eq!(corner_radii(&right, 5.0, &[left]), [0.0, 5.0, 5.0, 0.0]);
    }

    #[test]
    fn a_corner_on_another_areas_edge_stays_square() {
        // A small area whose top-left corner sits on the middle of a wide area's bottom edge.
        let wide = rect((50.0, 50.0), (60.0, 20.0), 0.0);
        let below = rect((60.0, 70.0), (20.0, 20.0), 0.0);
        assert_eq!(corner_radii(&below, 4.0, &[wide]), [0.0, 0.0, 4.0, 4.0]);
        // The wide area's corners are nowhere near the small one: all round.
        assert_eq!(corner_radii(&wide, 4.0, &[below]), [4.0; 4]);
    }

    #[test]
    fn an_area_on_top_of_a_larger_one_keeps_its_rounded_corners() {
        // A full-page background with a photo area placed inside it.
        let background = rect((105.0, 148.5), (210.0, 297.0), 0.0);
        let inside = rect((80.0, 100.0), (60.0, 40.0), 0.0);
        assert_eq!(corner_radii(&inside, 5.0, &[background]), [5.0; 4]);
        assert_eq!(corner_radii(&background, 5.0, &[inside]), [5.0; 4]);
        // Inside it but flush with its left edge: still on top of it, not beside it.
        let flush = rect((30.0, 100.0), (60.0, 40.0), 0.0);
        assert_eq!(corner_radii(&flush, 5.0, &[background]), [5.0; 4]);
    }

    #[test]
    fn overlapping_neighbours_round_corners_that_are_not_on_an_edge() {
        // The right area overlaps the left by 5 mm and sits 5 mm lower: the left's bottom-right
        // corner is well inside it, not on its edge.
        let left = rect((50.0, 50.0), (40.0, 20.0), 0.0);
        let right = rect((85.0, 55.0), (40.0, 20.0), 0.0);
        assert_eq!(corner_radii(&left, 5.0, &[right])[2], 5.0);
    }

    #[test]
    fn touching_allows_only_a_tiny_gap() {
        let left = rect((50.0, 50.0), (40.0, 20.0), 0.0);
        assert_eq!(corner_radii(&left, 5.0, &[rect((90.04, 50.0), (40.0, 20.0), 0.0)])[1], 0.0);
        assert_eq!(corner_radii(&left, 5.0, &[rect((90.1, 50.0), (40.0, 20.0), 0.0)])[1], 5.0);
    }

    #[test]
    fn turned_areas_sharing_an_edge_keep_those_corners_square() {
        // Two 40x20 areas side by side, the pair turned 30 degrees about the first's centre.
        let (sin, cos) = 30f64.to_radians().sin_cos();
        let left = rect((50.0, 50.0), (40.0, 20.0), 30.0);
        let right = rect((50.0 + 40.0 * cos, 50.0 + 40.0 * sin), (40.0, 20.0), 30.0);
        assert_eq!(corner_radii(&left, 5.0, &[right]), [5.0, 0.0, 0.0, 5.0]);
    }

    #[test]
    fn a_square_corner_in_a_rounded_outline_is_just_its_point() {
        let g = rect((50.0, 50.0), (40.0, 20.0), 0.0);
        let outline = rounded_outline(&g, [5.0, 0.0, 0.0, 5.0]);
        assert_eq!(outline.len(), 2 * (CORNER_SEGMENTS + 1) + 2);
        assert!(outline.contains(&(70.0, 40.0)) && outline.contains(&(70.0, 60.0)));
        assert!(!outline.iter().any(|p| close(*p, (30.0, 40.0))));
        // The border's rings keep the square corners square.
        let (outer, inner) = border_rings(&g, [5.0, 0.0, 0.0, 5.0], 2.0).unwrap();
        assert!(inner.unwrap().iter().any(|p| close(*p, (69.0, 41.0))));
        assert!(outer.iter().any(|p| close(*p, (71.0, 39.0))) && outer.iter().any(|p| close(*p, (71.0, 61.0))));
    }

    #[test]
    fn square_corners_are_just_the_corners() {
        let g = Geom { center: (50.0, 50.0), size: (40.0, 20.0), rotation_deg: 30.0 };
        assert_eq!(rounded_outline(&g, [0.0; 4]), g.corners().to_vec());
    }

    #[test]
    fn a_rounded_outline_stays_inside_the_area_and_touches_its_edges() {
        let g = Geom { center: (50.0, 50.0), size: (40.0, 20.0), rotation_deg: 0.0 };
        let outline = rounded_outline(&g, [5.0; 4]);
        assert_eq!(outline.len(), 4 * (CORNER_SEGMENTS + 1));
        assert!(outline.iter().all(|p| (30.0 - 1e-9..=70.0 + 1e-9).contains(&p.0) && (40.0 - 1e-9..=60.0 + 1e-9).contains(&p.1)));
        // The corner itself is cut off: no point at (30, 40).
        assert!(outline.iter().all(|p| !close(*p, (30.0, 40.0))));
        // The straight edges are reached: the top edge runs from x 35 to 65.
        assert!(outline.iter().any(|p| close(*p, (35.0, 40.0))) && outline.iter().any(|p| close(*p, (65.0, 40.0))));
    }

    #[test]
    fn a_rounded_outline_turns_with_its_area() {
        let g = Geom { center: (50.0, 50.0), size: (40.0, 20.0), rotation_deg: 90.0 };
        // Every point lies inside the turned area.
        let inside = Geom { size: (40.0 + 1e-6, 20.0 + 1e-6), ..g };
        assert!(rounded_outline(&g, [6.0; 4]).iter().all(|p| inside.contains_point(*p)));
        // An oversized radius is capped at half the short side.
        assert_eq!(rounded_outline(&g, [100.0; 4]), rounded_outline(&g, [10.0; 4]));
    }

    #[test]
    fn rescaling_keeps_a_rounded_corner_round() {
        let a = DesignAreaRecord { corner_radius_mm: 4.0, ..area(1, (50.0, 50.0), (20.0, 20.0), 1, 0) };
        // A4 to A3: both sides scale by about 1.414; the height (420/297) slightly less.
        let scaled = rescale(&a, DesignKind::Page, A4, (297.0, 420.0));
        assert!((scaled.corner_radius_mm - 4.0 * 420.0 / 297.0).abs() < 1e-9);
        // Portrait to landscape: the smaller scaling wins.
        let turned = rescale(&a, DesignKind::Page, A4, (297.0, 210.0));
        assert!((turned.corner_radius_mm - 4.0 * 210.0 / 297.0).abs() < 1e-9);
    }

    #[test]
    fn the_default_crop_is_the_cover_crop() {
        assert_eq!(crop_rect(PHOTO, SQUARE, Crop::default()), (500, 0, 3000, 3000));
    }

    #[test]
    fn zooming_in_shows_a_smaller_part_about_the_centre() {
        assert_eq!(crop_rect(PHOTO, SQUARE, Crop { zoom: 2.0, center: (0.5, 0.5) }), (1250, 750, 1500, 1500));
    }

    #[test]
    fn zoom_is_kept_between_cover_and_the_maximum() {
        assert_eq!(clamp_crop(PHOTO, SQUARE, Crop { zoom: 0.3, center: (0.5, 0.5) }).zoom, 1.0);
        assert_eq!(clamp_crop(PHOTO, SQUARE, Crop { zoom: 50.0, center: (0.5, 0.5) }).zoom, MAX_ZOOM);
    }

    #[test]
    fn the_visible_part_never_leaves_the_photo() {
        // At zoom 1 a square area can only slide sideways in a landscape photo.
        let c = clamp_crop(PHOTO, SQUARE, Crop { zoom: 1.0, center: (0.0, 0.9) });
        assert!(close(c.center, (0.375, 0.5)));
        assert_eq!(crop_rect(PHOTO, SQUARE, Crop { zoom: 1.0, center: (1.0, 0.5) }), (1000, 0, 3000, 3000));
    }

    #[test]
    fn panning_moves_the_photo_with_the_mouse_and_stops_at_its_edge() {
        // 3000 image px shown over 300 screen px: 10 image px per screen px.
        let start = Crop { zoom: 1.0, center: (0.5, 0.5) };
        let moved = pan_crop(PHOTO, SQUARE, 300.0, 0.0, start, (40.0, 0.0));
        assert!(close(moved.center, (0.5 - 400.0 / 4000.0, 0.5)));
        let stopped = pan_crop(PHOTO, SQUARE, 300.0, 0.0, start, (1000.0, 1000.0));
        assert!(close(stopped.center, (0.375, 0.5)));
    }

    #[test]
    fn panning_a_turned_area_follows_its_frame() {
        let start = Crop { zoom: 2.0, center: (0.5, 0.5) };
        // Turned 90° clockwise, dragging down the screen is dragging right in the area's frame.
        let turned = pan_crop(PHOTO, SQUARE, 300.0, 90.0, start, (0.0, 30.0));
        let straight = pan_crop(PHOTO, SQUARE, 300.0, 0.0, start, (30.0, 0.0));
        assert!(close(turned.center, straight.center));
    }

    #[test]
    fn zooming_at_a_point_keeps_that_photo_point_still() {
        let start = Crop::default();
        let anchor = (0.25, 0.75);
        let point_at = |c: Crop| {
            let (x, y, w, h) = crop_rect(PHOTO, SQUARE, c);
            (x as f64 + anchor.0 * w as f64, y as f64 + anchor.1 * h as f64)
        };
        let zoomed = zoom_crop(PHOTO, SQUARE, start, 2.0, anchor);
        assert_eq!(zoomed.zoom, 2.0);
        let (a, b) = (point_at(start), point_at(zoomed));
        assert!((a.0 - b.0).abs() <= 1.0 && (a.1 - b.1).abs() <= 1.0);
        assert_eq!(zoom_crop(PHOTO, SQUARE, zoomed, 0.1, anchor).zoom, 1.0);
    }

    #[test]
    fn area_uv_measures_in_the_areas_own_frame() {
        let g = Geom { center: (50.0, 50.0), size: (20.0, 10.0), rotation_deg: 0.0 };
        assert!(close(area_uv(&g, (40.0, 45.0)), (0.0, 0.0)));
        assert!(close(area_uv(&g, (50.0, 50.0)), (0.5, 0.5)));
        assert!(close(area_uv(&g, (60.0, 55.0)), (1.0, 1.0)));
        let turned = Geom { rotation_deg: 90.0, ..g };
        // Its top-left corner is where `corners()` puts it.
        assert!(close(area_uv(&turned, turned.corners()[0]), (0.0, 0.0)));
    }

    #[test]
    fn photos_are_counted_per_page_or_spread() {
        let areas = vec![area(1, (50.0, 50.0), (10.0, 10.0), 1, 0), area(2, (80.0, 50.0), (10.0, 10.0), 1, 1)];
        let photos = vec![photo(2, 1), photo(4, 1), photo(4, 2)];
        assert_eq!(filled_count(&areas, &photos, 2), 1);
        assert_eq!(filled_count(&areas, &photos, 4), 2);
        assert_eq!(photo_for(&photos, 4, 2).map(|p| p.image_key.as_str()), Some("k2"));
        assert!(photo_for(&photos, 2, 2).is_none());
    }

    #[test]
    fn the_fill_status_names_the_design_and_counts() {
        assert_eq!(fill_status_text(Some("Design 1"), 3, 2), "Design 1, 2 of 3 photo areas filled");
        assert_eq!(fill_status_text(Some("Design 1"), 0, 0), "Design 1, no photo areas");
        assert!(fill_status_text(None, 0, 0).contains("choose one"));
    }

    #[test]
    fn album_mode_clicks_pick_the_topmost_area() {
        let areas = vec![area(1, (50.0, 50.0), (40.0, 40.0), 1, 0), area(2, (60.0, 60.0), (40.0, 40.0), 2, 1)];
        assert_eq!(fill_press(&areas, (65.0, 65.0)), Some(2));
        assert_eq!(fill_press(&areas, (35.0, 35.0)), Some(1));
        assert_eq!(fill_press(&areas, (150.0, 150.0)), None);
    }

    #[test]
    fn only_alt_click_picks_a_photo_in_album_mode() {
        // A plain click does nothing, empty or filled.
        assert_eq!(album_click(false, false, false), AlbumClick::Nothing);
        assert_eq!(album_click(false, false, true), AlbumClick::Nothing);
        // Alt+click picks, empty or filled (replacing the photo).
        assert_eq!(album_click(false, true, false), AlbumClick::PickPhoto);
        assert_eq!(album_click(false, true, true), AlbumClick::PickPhoto);
        // Ctrl+click pans a filled area's photo and does nothing on an empty one, Alt or not.
        assert_eq!(album_click(true, false, true), AlbumClick::PanPhoto);
        assert_eq!(album_click(true, true, true), AlbumClick::PanPhoto);
        assert_eq!(album_click(true, false, false), AlbumClick::Nothing);
        assert_eq!(album_click(true, true, false), AlbumClick::Nothing);
    }

    #[test]
    fn a_photo_is_cropped_to_the_areas_shape_about_its_centre() {
        // A 4000x3000 photo in a square area: the middle 3000x3000.
        assert_eq!(crop_rect((4000, 3000), (50.0, 50.0), Crop::default()), (500, 0, 3000, 3000));
        // In a tall 1:2 area: 1500 wide, full height.
        assert_eq!(crop_rect((4000, 3000), (20.0, 40.0), Crop::default()), (1250, 0, 1500, 3000));
        // In a wide 2:1 area: full width, 2000 high.
        assert_eq!(crop_rect((4000, 3000), (80.0, 40.0), Crop::default()), (0, 500, 4000, 2000));
        // Same shape: the whole photo.
        assert_eq!(crop_rect((400, 300), (40.0, 30.0), Crop::default()), (0, 0, 400, 300));
    }

    #[test]
    fn placed_corners_follow_the_areas_rotation() {
        let g = Geom { center: (50.0, 50.0), size: (20.0, 10.0), rotation_deg: 0.0 };
        assert_eq!(placed_corners(&g), [(40.0, 45.0), (60.0, 45.0), (40.0, 55.0)]);
        let turned = placed_corners(&Geom { rotation_deg: 90.0, ..g });
        // Turned a quarter clockwise, the image's top-left lands at the right, above centre.
        assert!((turned[0].0 - 55.0).abs() < 1e-9 && (turned[0].1 - 40.0).abs() < 1e-9);
    }

    #[test]
    fn decodes_are_bucketed_to_powers_of_two() {
        assert_eq!(decode_bucket((100.0, 60.0)), 128);
        assert_eq!(decode_bucket((128.0, 10.0)), 128);
        assert_eq!(decode_bucket((5.0, 5.0)), 16);
        assert_eq!(decode_bucket((9000.0, 10.0)), 4096);
    }
}

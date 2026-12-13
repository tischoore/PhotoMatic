use std::collections::BTreeMap;

use chrono::Duration;

use crate::db::models::ImageRecord;

/// One lane's photo list, as shown by the Set Time Correction dialog. `toplevel_dir: None`
/// is the project-root bucket (images with no subfolder, sitting directly in the Source
/// Directory) — a normal grouping value here, same as everywhere else `toplevel_dir` is used
/// (directory counts, the Left Nav tree).
#[derive(Debug, Clone, PartialEq)]
pub struct LaneImages {
    pub toplevel_dir: Option<String>,
    pub photos: Vec<ImageRecord>,
}

/// Groups `images` (expected to be `ProjectDb::list_images_for_time_correction`'s result —
/// already RAW/compressed-linking aware, since `linked_key` is only ever set while Link RAW+JPG
/// is on) into one `LaneImages` per distinct `toplevel_dir`, each internally sorted
/// `(corrected_date_taken, path)` — the same ordering `db::images::list_images_by_directory`
/// uses, with `None` sorting first to match SQLite's default NULLS-first ascending order.
/// Groups themselves come back sorted by photo count descending — directories with more photos
/// (more likely alignment references) surface first in the Set Time Correction dialog's card
/// grid — with ties broken by `toplevel_dir` ascending (`None`/root first, then alphabetical);
/// that tie-break is a stable sort over the initial `BTreeMap` order. A
/// directory with no images in `images` (e.g. its only photo is a linked RAW with no independent
/// slide) simply never produces an entry, so it never gets a lane.
pub fn group_lanes(images: Vec<ImageRecord>) -> Vec<LaneImages> {
    let mut groups: BTreeMap<Option<String>, Vec<ImageRecord>> = BTreeMap::new();
    for image in images {
        groups.entry(image.toplevel_dir.clone()).or_default().push(image);
    }

    let mut lanes: Vec<LaneImages> = groups
        .into_iter()
        .map(|(toplevel_dir, mut photos)| {
            photos.sort_by(|a, b| (a.corrected_date_taken, &a.path).cmp(&(b.corrected_date_taken, &b.path)));
            LaneImages { toplevel_dir, photos }
        })
        .collect();
    lanes.sort_by(|a, b| b.photos.len().cmp(&a.photos.len()));
    lanes
}

/// A camera — a top-level directory of the source directory; `None` is the project-root bucket.
pub type Camera = Option<String>;

/// A camera's name for display: its directory, or "(root)".
pub fn camera_label(camera: &Camera) -> &str {
    camera.as_deref().unwrap_or("(root)")
}

/// Two cameras brought into relation by a photo of the same moment in each (Set Time
/// Correction's pair view): `offset` is what to add to camera `b`'s `date_taken` to put it on
/// camera `a`'s clock. Kept with `a < b` (`None`, the root, first), so a pair has one form.
#[derive(Debug, Clone, PartialEq)]
pub struct CameraLink {
    pub a: Camera,
    pub b: Camera,
    pub key_a: String,
    pub key_b: String,
    pub offset: Duration,
}

impl CameraLink {
    /// The link the user's two photos of one moment make, from their original `date_taken`
    /// (so it doesn't depend on any earlier correction). Errors when a photo has no date yet or
    /// both are from the same camera.
    pub fn between(photo_a: &ImageRecord, photo_b: &ImageRecord) -> Result<CameraLink, String> {
        if photo_a.toplevel_dir == photo_b.toplevel_dir {
            return Err("Choose photos from two different cameras.".to_string());
        }
        let date = |photo: &ImageRecord| photo.date_taken.ok_or_else(|| missing_date_message(&photo.toplevel_dir));
        let (date_a, date_b) = (date(photo_a)?, date(photo_b)?);
        let link = CameraLink {
            a: photo_a.toplevel_dir.clone(),
            b: photo_b.toplevel_dir.clone(),
            key_a: photo_a.key.clone(),
            key_b: photo_b.key.clone(),
            offset: date_a - date_b,
        };
        Ok(if link.a > link.b { link.reversed() } else { link })
    }

    fn reversed(self) -> CameraLink {
        CameraLink { a: self.b, b: self.a, key_a: self.key_b, key_b: self.key_a, offset: -self.offset }
    }

    /// Whether this link joins cameras `x` and `y` (in either order).
    pub fn joins(&self, x: &Camera, y: &Camera) -> bool {
        (&self.a == x && &self.b == y) || (&self.a == y && &self.b == x)
    }

    /// The camera at the other end from `camera`, with what to add to the offset (to the master's
    /// clock) of `camera` to get the other's — `None` when `camera` isn't on this link.
    fn step_from(&self, camera: &Camera) -> Option<(&Camera, Duration)> {
        if &self.a == camera {
            Some((&self.b, self.offset))
        } else if &self.b == camera {
            Some((&self.a, -self.offset))
        } else {
            None
        }
    }

    /// The photo key this link chose in `camera`, if it's one of its ends.
    pub fn key_for(&self, camera: &Camera) -> Option<&str> {
        if &self.a == camera {
            Some(&self.key_a)
        } else if &self.b == camera {
            Some(&self.key_b)
        } else {
            None
        }
    }
}

/// Each of `cameras`' correction: what to add to its photos' `date_taken` to put them on the
/// `master`'s clock, found by following `links` out from the master (which gets zero). A camera
/// no link path reaches gets `None` — it keeps its own clock.
pub fn camera_offsets(master: &Camera, cameras: &[Camera], links: &[CameraLink]) -> Vec<(Camera, Option<Duration>)> {
    let mut found: BTreeMap<Camera, Duration> = BTreeMap::new();
    found.insert(master.clone(), Duration::zero());
    let mut queue = std::collections::VecDeque::from([master.clone()]);
    while let Some(camera) = queue.pop_front() {
        let here = found[&camera];
        for link in links {
            if let Some((other, step)) = link.step_from(&camera) {
                if !found.contains_key(other) {
                    found.insert(other.clone(), here + step);
                    queue.push_back(other.clone());
                }
            }
        }
    }
    cameras.iter().map(|camera| (camera.clone(), found.get(camera).copied())).collect()
}

/// What relating cameras `a` and `b` would do to `links`.
#[derive(Debug, Clone, PartialEq)]
pub enum LinkCheck {
    /// They aren't related yet: a new line.
    New,
    /// They already have a line of their own, which the new one replaces.
    Replaces,
    /// They're already related through these cameras; a direct line would close a loop.
    Loop(Vec<Camera>),
}

/// Whether `a` and `b` can be linked — only one path may join any two cameras.
pub fn link_check(links: &[CameraLink], a: &Camera, b: &Camera) -> LinkCheck {
    if links.iter().any(|link| link.joins(a, b)) {
        return LinkCheck::Replaces;
    }
    let mut came_from: BTreeMap<Camera, Camera> = BTreeMap::new();
    let mut queue = std::collections::VecDeque::from([a.clone()]);
    came_from.insert(a.clone(), a.clone());
    while let Some(camera) = queue.pop_front() {
        if &camera == b {
            let mut via = Vec::new();
            let mut step = came_from[b].clone();
            while &step != a {
                via.push(step.clone());
                step = came_from[&step].clone();
            }
            via.reverse();
            return LinkCheck::Loop(via);
        }
        for link in links {
            if let Some((other, _)) = link.step_from(&camera) {
                if !came_from.contains_key(other) {
                    came_from.insert(other.clone(), camera.clone());
                    queue.push_back(other.clone());
                }
            }
        }
    }
    LinkCheck::New
}

/// The message for a refused link that would close a loop.
pub fn loop_message(a: &Camera, b: &Camera, via: &[Camera]) -> String {
    let names: Vec<&str> = via.iter().map(camera_label).collect();
    format!(
        "{} and {} are already related through {}. Remove one of those links first (right-click a camera > Remove Link).",
        camera_label(a),
        camera_label(b),
        names.join(", ")
    )
}

/// `links` with `link` added, replacing any earlier line between the same two cameras.
pub fn with_link(links: &[CameraLink], link: CameraLink) -> Vec<CameraLink> {
    let mut out: Vec<CameraLink> = links.iter().filter(|l| !l.joins(&link.a, &link.b)).cloned().collect();
    out.push(link);
    out
}

/// `links` without the line between `a` and `b`.
pub fn remove_link(links: &[CameraLink], a: &Camera, b: &Camera) -> Vec<CameraLink> {
    links.iter().filter(|l| !l.joins(a, b)).cloned().collect()
}

/// The cameras `camera` has a line to, in link order.
pub fn linked_cameras<'a>(links: &'a [CameraLink], camera: &Camera) -> Vec<&'a Camera> {
    links.iter().filter_map(|link| link.step_from(camera).map(|(other, _)| other)).collect()
}

/// The master camera when none has been chosen: the one with the most photos, ties going to the
/// directory name that sorts first (the root before any named directory). `None` without cameras.
pub fn default_master(cameras: &[(Camera, usize)]) -> Option<Camera> {
    cameras.iter().max_by(|(a, na), (b, nb)| na.cmp(nb).then_with(|| b.cmp(a))).map(|(camera, _)| camera.clone())
}

/// The master to use: `chosen` while it's still one of `cameras`, else `default_master`.
pub fn effective_master(chosen: Option<&Camera>, cameras: &[(Camera, usize)]) -> Option<Camera> {
    match chosen {
        Some(chosen) if cameras.iter().any(|(camera, _)| camera == chosen) => Some(chosen.clone()),
        _ => default_master(cameras),
    }
}

/// Where the circle view draws its cameras in an area of `size`: the master at the centre (first)
/// and the `others` evenly around a ring, starting at the top and going clockwise, kept
/// `circle_radius` plus a margin inside the area.
pub fn circle_layout(others: usize, size: (i32, i32), circle_radius: i32) -> Vec<(i32, i32)> {
    let centre = (size.0 / 2, size.1 / 2);
    let ring = ((size.0.min(size.1) / 2) - circle_radius - 12).max(circle_radius * 2);
    let mut points = vec![centre];
    for i in 0..others {
        let angle = -std::f64::consts::FRAC_PI_2 + i as f64 * std::f64::consts::TAU / others as f64;
        points.push((centre.0 + (ring as f64 * angle.cos()).round() as i32, centre.1 + (ring as f64 * angle.sin()).round() as i32));
    }
    points
}

/// The camera (index into `points`) whose circle of `radius` contains `point`.
pub fn camera_at(point: (i32, i32), points: &[(i32, i32)], radius: i32) -> Option<usize> {
    points.iter().position(|&(x, y)| {
        let (dx, dy) = ((point.0 - x) as i64, (point.1 - y) as i64);
        dx * dx + dy * dy <= (radius as i64) * (radius as i64)
    })
}

/// How far `point` is from the segment `from`–`to`, in pixels.
pub fn distance_to_segment(point: (i32, i32), from: (i32, i32), to: (i32, i32)) -> f64 {
    let (px, py) = (point.0 as f64, point.1 as f64);
    let (ax, ay, bx, by) = (from.0 as f64, from.1 as f64, to.0 as f64, to.1 as f64);
    let (dx, dy) = (bx - ax, by - ay);
    let length = dx * dx + dy * dy;
    let t = if length == 0.0 { 0.0 } else { (((px - ax) * dx + (py - ay) * dy) / length).clamp(0.0, 1.0) };
    ((px - ax - t * dx).powi(2) + (py - ay - t * dy).powi(2)).sqrt()
}

/// Formats a `Duration` as a signed `HH:MM:SS`, e.g. `+01:23:45` or `-00:05:00` — hours are not
/// capped at 24, so a multi-day offset still renders as a single (larger) hour count rather than
/// wrapping.
pub fn format_offset(duration: Duration) -> String {
    let total_seconds = duration.num_seconds();
    let sign = if total_seconds < 0 { '-' } else { '+' };
    let magnitude = total_seconds.abs();
    format!("{sign}{:02}:{:02}:{:02}", magnitude / 3600, (magnitude % 3600) / 60, magnitude % 60)
}

fn missing_date_message(toplevel_dir: &Option<String>) -> String {
    format!("\"{}\" has no date yet on the selected photo — run Generate MetaData first.", camera_label(toplevel_dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDateTime;

    fn image(path: &str, toplevel_dir: Option<&str>, corrected_date_taken: Option<&str>) -> ImageRecord {
        ImageRecord {
            path: path.to_string(),
            toplevel_dir: toplevel_dir.map(|s| s.to_string()),
            corrected_date_taken: corrected_date_taken.map(|s| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap()),
            ..ImageRecord::default()
        }
    }

    #[test]
    fn group_lanes_breaks_a_photo_count_tie_by_directory_name_with_root_first() {
        let images = vec![
            image("50D/b.jpg", Some("50D"), None),
            image("root.jpg", None, None),
            image("40D/a.jpg", Some("40D"), None),
        ];

        let lanes = group_lanes(images);

        // All three directories are tied at 1 photo each, so the tie-break (name ascending,
        // root first) decides the order.
        let dirs: Vec<Option<String>> = lanes.iter().map(|l| l.toplevel_dir.clone()).collect();
        assert_eq!(dirs, vec![None, Some("40D".to_string()), Some("50D".to_string())]);
    }

    #[test]
    fn group_lanes_orders_by_photo_count_descending_overriding_directory_name_order() {
        let images = vec![
            image("40D/a.jpg", Some("40D"), None),
            image("50D/a.jpg", Some("50D"), None),
            image("50D/b.jpg", Some("50D"), None),
        ];

        let lanes = group_lanes(images);

        // 50D has more photos than 40D, so it comes first despite sorting after alphabetically.
        let dirs: Vec<Option<String>> = lanes.iter().map(|l| l.toplevel_dir.clone()).collect();
        assert_eq!(dirs, vec![Some("50D".to_string()), Some("40D".to_string())]);
    }

    #[test]
    fn group_lanes_sorts_each_lanes_photos_by_corrected_date_taken_then_path() {
        let images = vec![
            image("50D/b.jpg", Some("50D"), Some("2026-01-01 10:00:00")),
            image("50D/a.jpg", Some("50D"), Some("2026-01-01 09:00:00")),
            image("50D/c.jpg", Some("50D"), None),
        ];

        let lanes = group_lanes(images);

        let paths: Vec<&str> = lanes[0].photos.iter().map(|p| p.path.as_str()).collect();
        // NULL corrected_date_taken sorts first, matching SQLite's ORDER BY default.
        assert_eq!(paths, vec!["50D/c.jpg", "50D/a.jpg", "50D/b.jpg"]);
    }

    fn cam(name: &str) -> Camera {
        Some(name.to_string())
    }

    fn link(a: &str, b: &str, seconds: i64) -> CameraLink {
        CameraLink { a: cam(a), b: cam(b), key_a: format!("{a}-key"), key_b: format!("{b}-key"), offset: Duration::seconds(seconds) }
    }

    fn dated(key: &str, dir: Option<&str>, date: &str) -> ImageRecord {
        ImageRecord {
            key: key.to_string(),
            toplevel_dir: dir.map(|s| s.to_string()),
            date_taken: Some(NaiveDateTime::parse_from_str(date, "%Y-%m-%d %H:%M:%S").unwrap()),
            ..ImageRecord::default()
        }
    }

    #[test]
    fn a_link_is_made_from_the_two_photos_original_dates_in_one_order() {
        let fast = dated("p", Some("Pixel7"), "2026-01-01 10:05:00");
        let slow = dated("c", Some("50D"), "2026-01-01 10:00:00");
        let link = CameraLink::between(&fast, &slow).unwrap();
        // 50D sorts first, so it's `a`: Pixel7 (b) runs 5 minutes ahead of it.
        assert_eq!((link.a.as_deref(), link.b.as_deref(), link.offset), (Some("50D"), Some("Pixel7"), Duration::minutes(-5)));
        assert_eq!((link.key_a.as_str(), link.key_b.as_str()), ("c", "p"));
        assert_eq!(CameraLink::between(&slow, &fast).unwrap(), link, "either order gives the same link");
        assert!(CameraLink::between(&slow, &dated("d", Some("50D"), "2026-01-01 09:00:00")).is_err());
        assert!(CameraLink::between(&slow, &ImageRecord { toplevel_dir: cam("X"), ..ImageRecord::default() }).unwrap_err().contains("no date"));
    }

    #[test]
    fn offsets_follow_the_links_out_from_the_master_in_both_directions() {
        // A–B: +60 s puts B on A's clock; B–C: +30 s puts C on B's clock.
        let links = vec![link("A", "B", 60), link("B", "C", 30)];
        let cameras = vec![cam("A"), cam("B"), cam("C"), cam("D")];
        let from_a = camera_offsets(&cam("A"), &cameras, &links);
        let secs = |offsets: &[(Camera, Option<Duration>)]| offsets.iter().map(|(_, o)| o.map(|d| d.num_seconds())).collect::<Vec<_>>();
        assert_eq!(secs(&from_a), vec![Some(0), Some(60), Some(90), None], "D has no link: its own clock");
        let from_c = camera_offsets(&cam("C"), &cameras, &links);
        assert_eq!(secs(&from_c), vec![Some(-90), Some(-30), Some(0), None], "a new master turns the signs");
    }

    #[test]
    fn only_one_path_may_join_two_cameras() {
        let links = vec![link("A", "B", 1), link("B", "C", 1)];
        assert_eq!(link_check(&links, &cam("A"), &cam("D")), LinkCheck::New);
        assert_eq!(link_check(&links, &cam("B"), &cam("A")), LinkCheck::Replaces);
        assert_eq!(link_check(&links, &cam("A"), &cam("C")), LinkCheck::Loop(vec![cam("B")]));
        assert!(loop_message(&cam("A"), &cam("C"), &[cam("B")]).starts_with("A and C are already related through B."));
    }

    #[test]
    fn links_are_replaced_removed_and_listed_per_camera() {
        let links = vec![link("A", "B", 1), link("B", "C", 1)];
        let replaced = with_link(&links, link("A", "B", 7));
        assert_eq!(replaced.len(), 2);
        assert_eq!(replaced.iter().find(|l| l.joins(&cam("B"), &cam("A"))).unwrap().offset, Duration::seconds(7));
        let removed = remove_link(&links, &cam("C"), &cam("B"));
        assert_eq!(removed, vec![link("A", "B", 1)]);
        assert_eq!(linked_cameras(&links, &cam("B")), vec![&cam("A"), &cam("C")]);
        assert_eq!(links[0].key_for(&cam("B")), Some("B-key"));
    }

    #[test]
    fn the_master_is_the_chosen_camera_or_the_one_with_most_photos() {
        let cameras = vec![(cam("50D"), 10), (cam("40D"), 10), (None, 3)];
        assert_eq!(default_master(&cameras), Some(cam("40D")), "a tie goes to the name sorting first");
        assert_eq!(effective_master(Some(&None), &cameras), Some(None));
        assert_eq!(effective_master(Some(&cam("gone")), &cameras), Some(cam("40D")), "a vanished choice falls back");
        assert_eq!(default_master(&[]), None);
    }

    #[test]
    fn the_circle_puts_the_master_in_the_middle_and_the_others_around_it() {
        let points = circle_layout(4, (400, 300), 40);
        assert_eq!(points[0], (200, 150));
        assert_eq!(points.len(), 5);
        assert_eq!(points[1].0, 200, "the first camera is straight above");
        assert!(points[1].1 < 150 && points[3].1 > 150);
        assert_eq!(camera_at((205, 150), &points, 40), Some(0));
        assert_eq!(camera_at((5, 5), &points, 40), None);
        assert!(distance_to_segment((5, 5), (0, 0), (10, 0)) - 5.0 < 1e-9);
        assert!(distance_to_segment((20, 0), (0, 0), (10, 0)) - 10.0 < 1e-9);
    }

    #[test]
    fn format_offset_pads_and_signs_hh_mm_ss() {
        assert_eq!(format_offset(Duration::zero()), "+00:00:00");
        assert_eq!(format_offset(Duration::seconds(3665)), "+01:01:05");
        assert_eq!(format_offset(Duration::seconds(-3665)), "-01:01:05");
    }

    #[test]
    fn format_offset_does_not_cap_hours_at_24() {
        assert_eq!(format_offset(Duration::hours(30)), "+30:00:00");
    }
}

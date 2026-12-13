//! The standard paper sizes PhotoMatic starts with: the ISO 216 A and B series, the ISO 269 C
//! series and the North American (ANSI) sizes. They are data, not rules: they're copied into the
//! central settings database by `initialize_photomatic_settings_db` (or when PhotoMatic first
//! finds no paper sizes there), after which the database alone decides what's offered and any of
//! them may be deleted. The app itself only uses this list to give an album from before paper
//! copies its paper (`ProjectDb::open`) and as the last-resort page size (`default_paper`).

use crate::db::models::PaperSize;

/// One standard paper size, portrait (width <= height), in mm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DefaultPaper {
    /// What `album_settings.paper_size` stores (and the library's `paper_sizes.key`).
    pub key: &'static str,
    pub name: &'static str,
    pub width_mm: f64,
    pub height_mm: f64,
}

impl DefaultPaper {
    pub fn to_paper(self) -> PaperSize {
        PaperSize { key: self.key.to_string(), name: self.name.to_string(), width_mm: self.width_mm, height_mm: self.height_mm }
    }
}

/// The standard sizes, in the order paper lists show them.
pub const DEFAULT_PAPER_SIZES: [DefaultPaper; 38] = [
    DefaultPaper { key: "A0", name: "A0", width_mm: 841.0, height_mm: 1189.0 },
    DefaultPaper { key: "A1", name: "A1", width_mm: 594.0, height_mm: 841.0 },
    DefaultPaper { key: "A2", name: "A2", width_mm: 420.0, height_mm: 594.0 },
    DefaultPaper { key: "A3", name: "A3", width_mm: 297.0, height_mm: 420.0 },
    DefaultPaper { key: "A4", name: "A4", width_mm: 210.0, height_mm: 297.0 },
    DefaultPaper { key: "A5", name: "A5", width_mm: 148.0, height_mm: 210.0 },
    DefaultPaper { key: "A6", name: "A6", width_mm: 105.0, height_mm: 148.0 },
    DefaultPaper { key: "A7", name: "A7", width_mm: 74.0, height_mm: 105.0 },
    DefaultPaper { key: "A8", name: "A8", width_mm: 52.0, height_mm: 74.0 },
    DefaultPaper { key: "A9", name: "A9", width_mm: 37.0, height_mm: 52.0 },
    DefaultPaper { key: "A10", name: "A10", width_mm: 26.0, height_mm: 37.0 },
    DefaultPaper { key: "B0", name: "B0", width_mm: 1000.0, height_mm: 1414.0 },
    DefaultPaper { key: "B1", name: "B1", width_mm: 707.0, height_mm: 1000.0 },
    DefaultPaper { key: "B2", name: "B2", width_mm: 500.0, height_mm: 707.0 },
    DefaultPaper { key: "B3", name: "B3", width_mm: 353.0, height_mm: 500.0 },
    DefaultPaper { key: "B4", name: "B4", width_mm: 250.0, height_mm: 353.0 },
    DefaultPaper { key: "B5", name: "B5", width_mm: 176.0, height_mm: 250.0 },
    DefaultPaper { key: "B6", name: "B6", width_mm: 125.0, height_mm: 176.0 },
    DefaultPaper { key: "B7", name: "B7", width_mm: 88.0, height_mm: 125.0 },
    DefaultPaper { key: "B8", name: "B8", width_mm: 62.0, height_mm: 88.0 },
    DefaultPaper { key: "B9", name: "B9", width_mm: 44.0, height_mm: 62.0 },
    DefaultPaper { key: "B10", name: "B10", width_mm: 31.0, height_mm: 44.0 },
    DefaultPaper { key: "C0", name: "C0", width_mm: 917.0, height_mm: 1297.0 },
    DefaultPaper { key: "C1", name: "C1", width_mm: 648.0, height_mm: 917.0 },
    DefaultPaper { key: "C2", name: "C2", width_mm: 458.0, height_mm: 648.0 },
    DefaultPaper { key: "C3", name: "C3", width_mm: 324.0, height_mm: 458.0 },
    DefaultPaper { key: "C4", name: "C4", width_mm: 229.0, height_mm: 324.0 },
    DefaultPaper { key: "C5", name: "C5", width_mm: 162.0, height_mm: 229.0 },
    DefaultPaper { key: "C6", name: "C6", width_mm: 114.0, height_mm: 162.0 },
    DefaultPaper { key: "C7", name: "C7", width_mm: 81.0, height_mm: 114.0 },
    DefaultPaper { key: "C8", name: "C8", width_mm: 57.0, height_mm: 81.0 },
    DefaultPaper { key: "C9", name: "C9", width_mm: 40.0, height_mm: 57.0 },
    DefaultPaper { key: "C10", name: "C10", width_mm: 28.0, height_mm: 40.0 },
    DefaultPaper { key: "LETTER", name: "Letter", width_mm: 215.9, height_mm: 279.4 },
    DefaultPaper { key: "LEGAL", name: "Legal", width_mm: 215.9, height_mm: 355.6 },
    DefaultPaper { key: "TABLOID", name: "Tabloid / Ledger", width_mm: 279.4, height_mm: 431.8 },
    DefaultPaper { key: "EXECUTIVE", name: "Executive", width_mm: 184.15, height_mm: 266.7 },
    DefaultPaper { key: "STATEMENT", name: "Statement", width_mm: 139.7, height_mm: 215.9 },
];

/// The paper a new album starts on.
pub const DEFAULT_PAPER_KEY: &str = "A4";

/// The standard paper stored as `key` (ignoring case), if it is one.
pub fn default_for_key(key: &str) -> Option<PaperSize> {
    DEFAULT_PAPER_SIZES.iter().find(|p| p.key.eq_ignore_ascii_case(key)).map(|p| p.to_paper())
}

/// A4 — a new album's paper, and the page size of last resort.
pub fn default_paper() -> PaperSize {
    default_for_key(DEFAULT_PAPER_KEY).expect("A4 is a standard paper size")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn size(key: &str) -> (f64, f64) {
        let p = default_for_key(key).unwrap();
        (p.width_mm, p.height_mm)
    }

    #[test]
    fn iso_and_ansi_paper_sizes_have_their_standard_dimensions() {
        assert_eq!(size("A4"), (210.0, 297.0));
        assert_eq!(size("A0"), (841.0, 1189.0));
        assert_eq!(size("A10"), (26.0, 37.0));
        assert_eq!(size("B5"), (176.0, 250.0));
        assert_eq!(size("C4"), (229.0, 324.0));
        assert_eq!(size("LETTER"), (215.9, 279.4));
        assert_eq!(size("LEGAL"), (215.9, 355.6));
        assert_eq!(size("TABLOID"), (279.4, 431.8));
    }

    #[test]
    fn every_paper_size_is_portrait_and_has_a_unique_key_and_name() {
        for (i, paper) in DEFAULT_PAPER_SIZES.iter().enumerate() {
            assert!(paper.width_mm <= paper.height_mm, "{}", paper.key);
            assert_eq!(DEFAULT_PAPER_SIZES.iter().position(|p| p.key == paper.key), Some(i), "{}", paper.key);
            assert_eq!(DEFAULT_PAPER_SIZES.iter().position(|p| p.name == paper.name), Some(i), "{}", paper.name);
        }
    }

    #[test]
    fn the_iso_series_are_complete_from_0_to_10() {
        for series in ["A", "B", "C"] {
            for n in 0..=10 {
                assert!(default_for_key(&format!("{series}{n}")).is_some(), "{series}{n}");
            }
        }
    }

    #[test]
    fn keys_match_ignoring_case_and_a4_is_the_default() {
        assert_eq!(default_for_key("a5").unwrap().key, "A5");
        assert_eq!(default_for_key("nonsense"), None);
        assert_eq!(default_paper().name, "A4");
    }
}

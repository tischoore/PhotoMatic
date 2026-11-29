/// The access-key character a Win32 control/menu label declares with `&` (e.g. `"&File"` ->
/// `'f'`, `"Save &As..."` -> `'a'`), lower-cased since Alt+letter matching is case-insensitive.
/// A doubled `&&` is a literal ampersand, not a mnemonic, and any `\t`-suffixed accelerator
/// text (e.g. `"&New\tCtrl+N"`) is ignored. `None` when the label declares no mnemonic.
pub fn mnemonic(label: &str) -> Option<char> {
    let text = label.split('\t').next().unwrap_or(label);
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '&' {
            match chars.next() {
                Some('&') => continue,
                Some(next) => return Some(next.to_ascii_lowercase()),
                None => return None,
            }
        }
    }
    None
}

/// Every mnemonic character claimed by more than one label in `labels`, in first-seen order.
/// Callers pass every label that is reachable by Alt+letter at the same time (a window's menu
/// bar plus its visible controls, or one menu's items), since CLAUDE.md requires mnemonics to
/// be unique among siblings. Labels without a mnemonic are ignored.
#[cfg(test)]
pub fn duplicates(labels: &[&str]) -> Vec<char> {
    let mut seen = Vec::new();
    let mut dupes = Vec::new();
    for c in labels.iter().filter_map(|label| mnemonic(label)) {
        if seen.contains(&c) {
            if !dupes.contains(&c) {
                dupes.push(c);
            }
        } else {
            seen.push(c);
        }
    }
    dupes
}

/// Which of `labels` (e.g. a menu bar's top-level items) Alt+`key` selects, if any — matched
/// case-insensitively against each label's `&` mnemonic.
pub fn find(labels: &[String], key: char) -> Option<usize> {
    let key = key.to_lowercase().next()?;
    labels.iter().position(|label| mnemonic(label) == Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mnemonic_is_the_lowercased_character_after_the_ampersand() {
        assert_eq!(mnemonic("&File"), Some('f'));
        assert_eq!(mnemonic("Save &As..."), Some('a'));
    }

    #[test]
    fn mnemonic_ignores_accelerator_text() {
        assert_eq!(mnemonic("&New\tCtrl+N"), Some('n'));
        assert_eq!(mnemonic("Close\tCtrl+&W"), None);
    }

    #[test]
    fn doubled_ampersand_is_a_literal_not_a_mnemonic() {
        assert_eq!(mnemonic("Fish && Chips"), None);
        assert_eq!(mnemonic("Fish && &Chips"), Some('c'));
    }

    #[test]
    fn label_without_ampersand_has_no_mnemonic() {
        assert_eq!(mnemonic("Plain"), None);
        assert_eq!(mnemonic("Trailing&"), None);
    }

    #[test]
    fn find_matches_a_label_by_its_mnemonic_case_insensitively() {
        let bar: Vec<String> = ["&File", "&Edit", "&Image", "&Help"].iter().map(|s| s.to_string()).collect();
        assert_eq!(find(&bar, 'i'), Some(2));
        assert_eq!(find(&bar, 'H'), Some(3));
        assert_eq!(find(&bar, 'x'), None);
    }

    #[test]
    fn duplicates_reports_each_repeated_character_once() {
        assert_eq!(duplicates(&["&File", "&Find", "&Edit", "&Fold"]), vec!['f']);
    }

    #[test]
    fn duplicates_is_case_insensitive() {
        assert_eq!(duplicates(&["&Edit", "&exit"]), vec!['e']);
    }

    #[test]
    fn duplicates_is_empty_for_unique_mnemonics_and_ignores_plain_labels() {
        assert!(duplicates(&["&File", "&Edit", "Plain", "Also plain"]).is_empty());
    }
}

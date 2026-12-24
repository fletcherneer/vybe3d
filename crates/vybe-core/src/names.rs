//! Which names are worth showing. Many presets on the CD were never named: they're called
//! "Untitled Preset", "Untiteld_Material", "Preset Name 5" or nothing at all, and dozens share
//! each of those. The Library shows no caption for them, and places that need some label use
//! the library and the preset's number instead.

/// Words that only ever make up a placeholder name, compared after dropping everything but
/// letters. A name starting with "untit" covers "Untitled" and its misspellings.
const PLACEHOLDERS: [&str; 6] = [
    "presetname",
    "newpreset",
    "newmaterial",
    "newsky",
    "noname",
    "unnamed",
];

/// Whether `name` is a placeholder that says nothing about the preset or file.
pub fn is_placeholder(name: &str) -> bool {
    let letters: String = name
        .chars()
        .filter(|c| c.is_alphabetic())
        .flat_map(char::to_lowercase)
        .collect();
    letters.is_empty() || letters.starts_with("untit") || PLACEHOLDERS.contains(&letters.as_str())
}

/// The name worth showing, or `None` for a placeholder.
pub fn meaningful(name: &str) -> Option<&str> {
    let n = name.trim();
    (!is_placeholder(n)).then_some(n)
}

/// A preset's label where one is needed: its name, or "<library> · <number>" (counting from 1)
/// when it only has a placeholder.
pub fn preset_label(library: &str, index: usize, name: &str) -> String {
    match meaningful(name) {
        Some(n) => n.to_owned(),
        None => format!("{} · {}", library.trim(), index + 1),
    }
}

/// A file name (without its extension) made readable: underscores become spaces, runs of spaces
/// close up, a trailing " copy" goes, and an all-lower-case name gets a capital first letter.
/// A placeholder comes back empty.
pub fn tidy_file_name(stem: &str) -> String {
    let spaced = stem.replace('_', " ");
    let mut words: Vec<&str> = spaced.split_whitespace().collect();
    if words.len() > 1 && words.last().is_some_and(|w| w.eq_ignore_ascii_case("copy")) {
        words.pop();
    }
    let joined = words.join(" ");
    if is_placeholder(&joined) {
        return String::new();
    }
    if joined.chars().any(char::is_uppercase) {
        return joined;
    }
    let mut c = joined.chars();
    match c.next() {
        Some(first) => first.to_uppercase().chain(c).collect(),
        None => joined,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_are_recognised() {
        for n in [
            "Untitled Preset",
            "Untiteld_Material",
            "untitled",
            "Preset Name 5",
            "preset name #12",
            "New Material",
            "",
            "   ",
            "#2",
        ] {
            assert!(is_placeholder(n), "{n:?}");
        }
        for n in [
            "Polished Gold",
            "Caribbean Clear",
            "New Mexico Cliffs",
            "New Age Whale Picture",
            "Bryce Shortcut #2",
            "t1",
            "Presets of Doom",
        ] {
            assert!(!is_placeholder(n), "{n:?}");
        }
    }

    #[test]
    fn labels_fall_back_to_the_library_and_number() {
        assert_eq!(
            preset_label("Metals", 3, " Polished Gold "),
            "Polished Gold"
        );
        assert_eq!(preset_label("Sky 10", 3, "Untitled Preset"), "Sky 10 · 4");
        assert_eq!(preset_label("Sky 10", 0, ""), "Sky 10 · 1");
        assert_eq!(meaningful("  Dusk "), Some("Dusk"));
        assert_eq!(meaningful("Untiteld_Material"), None);
    }

    #[test]
    fn file_names_are_tidied() {
        assert_eq!(tidy_file_name("wheelbarl"), "Wheelbarl");
        assert_eq!(tidy_file_name("river 3 "), "River 3");
        assert_eq!(tidy_file_name("Prison Bars copy"), "Prison Bars");
        assert_eq!(tidy_file_name("old_rustic  iron"), "Old rustic iron");
        assert_eq!(tidy_file_name("ABIES1"), "ABIES1");
        assert_eq!(tidy_file_name("kk lib Maya Pyramid"), "kk lib Maya Pyramid");
        assert_eq!(
            tidy_file_name("copy"),
            "Copy",
            "a name that is only \"copy\" stays"
        );
        assert_eq!(tidy_file_name("Untitled-1"), "");
        assert_eq!(tidy_file_name(""), "");
        assert_eq!(tidy_file_name("élan"), "Élan");
    }
}

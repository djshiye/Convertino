//! Output file names: clean and readable. Publishing them without ever
//! clobbering an existing file is done by [`crate::publish`].

use std::path::Path;

/// Longest stem kept, in bytes, leaving room for " (999).extension".
const MAX_STEM_BYTES: usize = 200;

/// Makes a safe, readable file stem from the source file name.
///
/// Keeps Unicode and spaces, removes path separators and control characters,
/// stops names from starting with a dot or dash, and limits the length.
pub fn clean_stem(source: &Path) -> String {
    let raw = source
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut s: String = raw
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect();
    s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_start_matches(['.', '-', ' ']);
    let mut s = s.to_owned();
    if s.len() > MAX_STEM_BYTES {
        let mut cut = MAX_STEM_BYTES;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s = s.trim_end().to_owned();
    }
    if s.is_empty() {
        "Converted".to_owned()
    } else {
        s
    }
}

/// The `n`th candidate name: `stem.ext`, then `stem (1).ext`, `stem (2).ext`, ...
/// An empty `ext` gives a folder name.
pub fn candidate(stem: &str, ext: &str, n: u32) -> String {
    let base = if n == 0 {
        stem.to_owned()
    } else {
        format!("{stem} ({n})")
    };
    if ext.is_empty() {
        base
    } else {
        format!("{base}.{ext}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems_are_cleaned() {
        assert_eq!(
            clean_stem(Path::new("/x/Holiday photo.HEIC")),
            "Holiday photo"
        );
        assert_eq!(clean_stem(Path::new("über café 🎉.png")), "über café 🎉");
        assert_eq!(clean_stem(Path::new("-rf.txt")), "rf");
        assert_eq!(clean_stem(Path::new(".hidden.txt")), "hidden");
        assert_eq!(clean_stem(Path::new("a\nb\tc.txt")), "a b c");
        assert_eq!(clean_stem(Path::new("---.txt")), "Converted");
        assert_eq!(clean_stem(Path::new("")), "Converted");
        let long = format!("{}.txt", "é".repeat(300));
        let s = clean_stem(Path::new(&long));
        assert!(s.len() <= MAX_STEM_BYTES && s.chars().all(|c| c == 'é'));
    }

    #[test]
    fn candidates_count_up() {
        assert_eq!(candidate("a", "png", 0), "a.png");
        assert_eq!(candidate("a", "png", 2), "a (2).png");
        assert_eq!(candidate("a", "", 1), "a (1)");
    }
}

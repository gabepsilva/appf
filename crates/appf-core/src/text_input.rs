use std::io::Read;
use std::path::Path;

use crate::{Error, Result};

const BYTE_ORDER_MARK: char = '\u{feff}';

pub fn without_byte_order_mark(text: String) -> String {
    match text.strip_prefix(BYTE_ORDER_MARK) {
        Some(rest) => rest.to_string(),
        None => text,
    }
}

pub fn read_text_file(path: &Path) -> Result<String> {
    std::fs::read_to_string(path)
        .map(without_byte_order_mark)
        .map_err(|e| Error::Other(format!("Cannot read {}: {e}", path.display())))
}

pub fn read_text_from(source: impl Read) -> Result<String> {
    Ok(without_byte_order_mark(std::io::read_to_string(source)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_byte_order_mark_at_the_start_is_dropped() {
        for (given, kept) in [
            ("\u{feff}# New\n", "# New\n"),
            ("# New\n", "# New\n"),
            ("a\u{feff}b", "a\u{feff}b"),
            ("\u{feff}", ""),
            ("", ""),
        ] {
            assert_eq!(read_text_from(given.as_bytes()).unwrap(), kept, "{given:?}");
        }
    }

    #[test]
    fn a_file_is_read_without_its_byte_order_mark() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("page.md");
        std::fs::write(&path, "\u{feff}# New\n").unwrap();
        assert_eq!(read_text_file(&path).unwrap(), "# New\n");
        let missing = read_text_file(&dir.path().join("none.md"))
            .unwrap_err()
            .to_string();
        assert!(missing.starts_with("Cannot read "), "{missing}");
    }
}

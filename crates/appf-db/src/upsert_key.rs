use appf_core::sha256::sha256;
use appf_core::{Error, Result};
use uuid::Uuid;

pub const SALT_MARK: char = '\u{1f}';
const MAX_SALTS: u32 = 100_000;
pub const EMPTY_KEY: &str = "The upsert key must not be empty. \
     Give --key a text that stays the same for this row, for example a ticket number.";

pub fn server_row_id(workspace: &Uuid, database: &Uuid, pre_hash: &str) -> Uuid {
    let mut input = Vec::with_capacity(32 + pre_hash.len());
    input.extend_from_slice(workspace.as_bytes());
    input.extend_from_slice(database.as_bytes());
    input.extend_from_slice(pre_hash.as_bytes());
    let digest = sha256(&input);
    let mut bytes = [0u8; 16];
    for (target, source) in bytes.iter_mut().zip(digest.iter()) {
        *target = *source;
    }
    Uuid::from_bytes(bytes)
}

pub fn shown_by_the_web_app(id: &Uuid) -> bool {
    let bytes = id.as_bytes();
    let version = bytes[6] >> 4;
    let variant = bytes[8] >> 6;
    version == 4 && variant == 0b10
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpsertKey {
    pub pre_hash: String,
    pub row_id: Uuid,
    pub plain_row_id: Uuid,
    pub salt: u32,
}

fn parse_id(text: &str, what: &str) -> Result<Uuid> {
    Uuid::parse_str(text)
        .map_err(|_| Error::Validation(format!("The {what} id {text:?} is not a UUID.")))
}

pub fn refuse_bad_key(key: &str) -> Result<()> {
    if key.is_empty() {
        return Err(Error::Validation(EMPTY_KEY.into()));
    }
    if key.contains(SALT_MARK) {
        return Err(Error::Validation(
            "The upsert key must not hold the control character U+001F; appf uses it to mark its own suffix. \
             Remove that character from the key."
                .into(),
        ));
    }
    Ok(())
}

pub fn raw_key_row_id(workspace: &str, database: &str, key: &str) -> Result<Uuid> {
    let workspace = parse_id(workspace, "workspace")?;
    let database = parse_id(database, "database")?;
    Ok(server_row_id(&workspace, &database, key))
}

pub fn web_safe_key(workspace: &str, database: &str, key: &str) -> Result<UpsertKey> {
    refuse_bad_key(key)?;
    let workspace = parse_id(workspace, "workspace")?;
    let database = parse_id(database, "database")?;
    let plain_row_id = server_row_id(&workspace, &database, key);
    if shown_by_the_web_app(&plain_row_id) {
        return Ok(UpsertKey {
            pre_hash: key.to_string(),
            row_id: plain_row_id,
            plain_row_id,
            salt: 0,
        });
    }
    for salt in 1..=MAX_SALTS {
        let pre_hash = format!("{key}{SALT_MARK}{salt}");
        let row_id = server_row_id(&workspace, &database, &pre_hash);
        if shown_by_the_web_app(&row_id) {
            return Ok(UpsertKey {
                pre_hash,
                row_id,
                plain_row_id,
                salt,
            });
        }
    }
    Err(Error::Other(format!(
        "No form of the key {key:?} gives a row id the web app shows. Use another key."
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_id_follows_the_formula_of_the_server() {
        let workspace = Uuid::parse_str("a0000001-0000-4000-8000-000000000001").unwrap();
        let database = Uuid::parse_str("a000000e-0000-4000-8000-00000000000e").unwrap();
        assert_eq!(
            server_row_id(&workspace, &database, "probe-1").to_string(),
            "33f65fcb-d632-3b9d-8026-157fe092e1c7"
        );
    }

    #[test]
    fn only_ids_shaped_like_random_uuids_count_as_shown() {
        let shown = Uuid::parse_str("a000000d-0000-4000-8000-00000000000d").unwrap();
        let wrong_variant = Uuid::parse_str("33f65fcb-d632-3b9d-8026-157fe092e1c7").unwrap();
        let wrong_version = Uuid::parse_str("c0000000-0000-9000-a000-000000000001").unwrap();
        assert!(shown_by_the_web_app(&shown));
        assert!(!shown_by_the_web_app(&wrong_variant));
        assert!(!shown_by_the_web_app(&wrong_version));
    }

    #[test]
    fn the_same_key_gives_the_same_shown_row_id_every_time() {
        let workspace = "a0000001-0000-4000-8000-000000000001";
        let database = "a000000e-0000-4000-8000-00000000000e";
        let first = web_safe_key(workspace, database, "probe-1").unwrap();
        let second = web_safe_key(workspace, database, "probe-1").unwrap();
        assert_eq!(first, second);
        assert!(shown_by_the_web_app(&first.row_id));
        assert!(first.salt > 0);
        assert_eq!(first.pre_hash, format!("probe-1{SALT_MARK}{}", first.salt));
        assert_eq!(
            first.plain_row_id.to_string(),
            "33f65fcb-d632-3b9d-8026-157fe092e1c7"
        );
    }

    #[test]
    fn many_keys_all_get_a_shown_row_id_and_stay_apart() {
        let workspace = "a0000001-0000-4000-8000-000000000001";
        let database = "a000000e-0000-4000-8000-00000000000e";
        let mut seen = std::collections::HashSet::new();
        for n in 0..300 {
            let key = web_safe_key(workspace, database, &format!("key-{n}")).unwrap();
            assert!(shown_by_the_web_app(&key.row_id));
            assert!(seen.insert(key.row_id));
        }
    }

    #[test]
    fn a_key_with_the_salt_mark_or_no_text_is_refused() {
        let workspace = "a0000001-0000-4000-8000-000000000001";
        let database = "a000000e-0000-4000-8000-00000000000e";
        assert!(web_safe_key(workspace, database, "a\u{1f}1").is_err());
        assert!(web_safe_key(workspace, database, "").is_err());
        assert!(web_safe_key("not-a-uuid", database, "a").is_err());
    }
}

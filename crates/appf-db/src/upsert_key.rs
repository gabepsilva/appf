use appf_core::{Error, Result};
use uuid::Uuid;

pub const SALT_MARK: char = '\u{1f}';
const MAX_SALTS: u32 = 100_000;
pub const EMPTY_KEY: &str = "The upsert key must not be empty. \
     Give --key a text that stays the same for this row, for example a ticket number.";

const ROUND: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4, 0xab1c_5ed5,
    0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe, 0x9bdc_06a7, 0xc19b_f174,
    0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f, 0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da,
    0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7, 0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967,
    0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc, 0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85,
    0xa2bf_e8a1, 0xa81a_664b, 0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070,
    0x19a4_c116, 0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7, 0xc671_78f2,
];

const START: [u32; 8] = [
    0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19,
];

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut state = START;
    let mut message = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bits.to_be_bytes());
    for block in message.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (word, bytes) in w.iter_mut().zip(block.as_chunks::<4>().0) {
            *word = u32::from_be_bytes(*bytes);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for (constant, word) in ROUND.iter().zip(w.iter()) {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let choice = (e & f) ^ (!e & g);
            let first = h
                .wrapping_add(s1)
                .wrapping_add(choice)
                .wrapping_add(*constant)
                .wrapping_add(*word);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let majority = (a & b) ^ (a & c) ^ (b & c);
            let second = s0.wrapping_add(majority);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(first);
            d = c;
            c = b;
            b = a;
            a = first.wrapping_add(second);
        }
        for (total, part) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *total = total.wrapping_add(part);
        }
    }
    let mut digest = [0u8; 32];
    for (chunk, word) in digest.as_chunks_mut::<4>().0.iter_mut().zip(state.iter()) {
        *chunk = word.to_be_bytes();
    }
    digest
}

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

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_matches_the_published_test_values() {
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            hex(&sha256(&[b'a'; 1000])),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
    }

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
        assert_eq!(first.plain_row_id.to_string(), "33f65fcb-d632-3b9d-8026-157fe092e1c7");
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

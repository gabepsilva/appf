const URL_SAFE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64url_encode(input: &[u8]) -> String {
    encode_with(input, URL_SAFE)
}

pub fn base64_encode(input: &[u8]) -> String {
    let mut out = encode_with(input, STANDARD);
    while !out.len().is_multiple_of(4) {
        out.push('=');
    }
    out
}

fn encode_with(input: &[u8], alphabet: &[u8; 64]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let mut bytes = [0u8; 3];
        for (target, source) in bytes.iter_mut().zip(chunk) {
            *target = *source;
        }
        let group = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
        for index in 0..=chunk.len() {
            let sextet = (group >> (18 - 6 * index)) & 0x3f;
            out.push(char::from(alphabet[sextet as usize]));
        }
    }
    out
}

pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(input.len() / 4 * 3 + 3);
    let mut quad = [0u8; 4];
    let mut filled = 0usize;
    let mut padded = false;
    for &b in input.as_bytes() {
        quad[filled] = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                padded = true;
                continue;
            }
            _ => continue,
        };
        filled += 1;
        if filled == 4 {
            out.extend_from_slice(&[
                (quad[0] << 2) | (quad[1] >> 4),
                (quad[1] << 4) | (quad[2] >> 2),
                (quad[2] << 6) | quad[3],
            ]);
            filled = 0;
        }
    }
    match (filled, padded) {
        (0, _) => {}
        (2, true) => out.push((quad[0] << 2) | (quad[1] >> 4)),
        (3, true) => {
            out.push((quad[0] << 2) | (quad[1] >> 4));
            out.push((quad[1] << 4) | (quad[2] >> 2));
        }
        _ => return None,
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn standard_base64_is_padded_and_reads_back() {
        for input in [&b""[..], b"f", b"fo", b"foo", b"\xff\xfe\xfd\xfc"] {
            let encoded = super::base64_encode(input);
            assert_eq!(encoded.len() % 4, 0);
            assert_eq!(super::base64_decode(&encoded).as_deref(), Some(input));
        }
        assert_eq!(super::base64_encode(b"\xfb\xff"), "+/8=");
    }

    use super::*;

    #[test]
    fn encodes_url_safe_without_padding() {
        assert_eq!(base64url_encode(b""), "");
        assert_eq!(base64url_encode(b"f"), "Zg");
        assert_eq!(base64url_encode(b"fo"), "Zm8");
        assert_eq!(base64url_encode(b"foo"), "Zm9v");
        assert_eq!(base64url_encode(b"foob"), "Zm9vYg");
        assert_eq!(base64url_encode(&[0xfb, 0xff]), "-_8");
    }

    #[test]
    fn decodes_standard_and_lenient_inputs() {
        assert_eq!(base64_decode("SGVsbG8="), Some(b"Hello".to_vec()));
        assert_eq!(
            base64_decode("aGVsbG8=").as_deref(),
            Some(b"hello".as_slice())
        );
        assert_eq!(base64_decode("aGk=").as_deref(), Some(b"hi".as_slice()));
        assert_eq!(base64_decode("PQ=="), Some(vec![b'=']));
        assert_eq!(base64_decode(""), Some(Vec::new()));
        assert_eq!(base64_decode("SGVs bG8=\n"), Some(b"Hello".to_vec()));
        assert_eq!(base64_decode("aG VsbG8!@#="), Some(b"hello".to_vec()));
        assert_eq!(base64_decode("QQ==="), Some(b"A".to_vec()));
        assert_eq!(base64_decode("SGVsbG8"), None);
        assert_eq!(base64_decode("aGVsbG8"), None);
        assert_eq!(base64_decode("a"), None);
        assert_eq!(base64_decode("QQ"), None);
        assert_eq!(base64_decode("QUJDREVGRw=="), Some(b"ABCDEFG".to_vec()));
    }
}

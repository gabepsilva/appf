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
    use super::*;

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

//! RC4, deprecated in PDF 2.0. Needed to read and update earlier files.

/// Encrypts or decrypts `data`. An empty key leaves it unchanged.
#[must_use]
pub fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    if key.is_empty() {
        return data.to_vec();
    }
    let mut s: [u8; 256] = std::array::from_fn(|i| i as u8);
    let mut j = 0u8;
    for i in 0..256 {
        j = j.wrapping_add(s[i]).wrapping_add(key[i % key.len()]);
        s.swap(i, usize::from(j));
    }
    let (mut i, mut j) = (0u8, 0u8);
    data.iter()
        .map(|b| {
            i = i.wrapping_add(1);
            j = j.wrapping_add(s[usize::from(i)]);
            s.swap(usize::from(i), usize::from(j));
            b ^ s[usize::from(s[usize::from(i)].wrapping_add(s[usize::from(j)]))]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hex;

    /// The start of the key streams in RFC 6229 section 2.
    #[test]
    fn rfc_6229_key_streams() {
        let key: Vec<u8> = (1..=16).collect();
        assert_eq!(hex(&rc4(&key[..5], &[0; 16])), "b2396305f03dc027ccc3524a0a1118a8");
        assert_eq!(hex(&rc4(&key, &[0; 16])), "9ac7cc9a609d1ef7b2932899cde41b97");
        assert_eq!(rc4(&key, &rc4(&key, b"round trip")), b"round trip");
        assert_eq!(rc4(&[], b"x"), b"x");
    }
}

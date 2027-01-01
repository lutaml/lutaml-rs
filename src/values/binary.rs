//! Ruby-compatible binary codec helpers for the `Base64Binary` and
//! `HexBinary` builtin types.
//!
//! `base64_encode` and `base64_decode` mirror Ruby's
//! `Base64.strict_encode64` / `Base64.strict_decode64`, which back
//! `Lutaml::Model::Type::Base64Binary.encode` and `.decode`.
//! `hex_encode` and `hex_decode` mirror `String#unpack1("H*")` and
//! `Array#pack("H*")`, which back
//! `Lutaml::Model::Type::HexBinary.encode` and `.decode`.
//!
//! Ruby's helpers take `nil` and return `nil`; the Rust helpers take byte
//! slices and strings, so absence is handled by the caller's `Option`.

const BASE64_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// `Base64.strict_encode64`: RFC 4648 standard alphabet with `=` padding.
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let first = chunk[0];
        let second = chunk.get(1).copied();
        let third = chunk.get(2).copied();
        out.push(BASE64_ALPHABET[(first >> 2) as usize] as char);
        let first_low = (first & 0x03) << 4;
        match (second, third) {
            (Some(second), Some(third)) => {
                out.push(BASE64_ALPHABET[(first_low | (second >> 4)) as usize] as char);
                out.push(BASE64_ALPHABET[(((second & 0x0f) << 2) | (third >> 6)) as usize] as char);
                out.push(BASE64_ALPHABET[(third & 0x3f) as usize] as char);
            }
            (Some(second), None) => {
                out.push(BASE64_ALPHABET[(first_low | (second >> 4)) as usize] as char);
                out.push(BASE64_ALPHABET[((second & 0x0f) << 2) as usize] as char);
                out.push('=');
            }
            _ => {
                out.push(BASE64_ALPHABET[first_low as usize] as char);
                out.push('=');
                out.push('=');
            }
        }
    }
    out
}

fn base64_value(byte: u8) -> Option<u8> {
    match byte {
        b'A'..=b'Z' => Some(byte - b'A'),
        b'a'..=b'z' => Some(byte - b'a' + 26),
        b'0'..=b'9' => Some(byte - b'0' + 52),
        b'+' => Some(62),
        b'/' => Some(63),
        _ => None,
    }
}

/// `Base64.strict_decode64`: the strict RFC 4648 decoder behind Ruby's
/// `Base64Binary.decode`. It rejects non-alphabet characters, whitespace,
/// misplaced or overlong padding (`"A==="`, `"AA=A"`, `"SGVsbG8=\n"`),
/// truncated quanta (`"abc"`), and non-zero unused pad bits (`"AB=="`).
pub fn base64_decode(encoded: &str) -> Result<Vec<u8>, String> {
    let bytes = encoded.as_bytes();
    if bytes.len() % 4 != 0 {
        return Err("invalid base64".into());
    }
    let chunks = bytes.len() / 4;
    let mut out = Vec::with_capacity(chunks * 3);
    for (index, chunk) in bytes.chunks_exact(4).enumerate() {
        let last = index + 1 == chunks;
        let padding = chunk.iter().rev().take_while(|byte| **byte == b'=').count();
        if padding > 2 || (padding > 0 && !last) {
            return Err("invalid base64".into());
        }
        let mut values = [0u8; 4];
        for (slot, byte) in chunk.iter().take(4 - padding).enumerate() {
            values[slot] = base64_value(*byte).ok_or_else(|| "invalid base64".to_string())?;
        }
        match padding {
            0 => {
                out.push((values[0] << 2) | (values[1] >> 4));
                out.push((values[1] << 4) | (values[2] >> 2));
                out.push((values[2] << 6) | values[3]);
            }
            1 => {
                if values[2] & 0x03 != 0 {
                    return Err("invalid base64".into());
                }
                out.push((values[0] << 2) | (values[1] >> 4));
                out.push((values[1] << 4) | (values[2] >> 2));
            }
            _ => {
                if values[1] & 0x0f != 0 {
                    return Err("invalid base64".into());
                }
                out.push((values[0] << 2) | (values[1] >> 4));
            }
        }
    }
    Ok(out)
}

/// `String#unpack1("H*")`: lowercase hexadecimal, two digits per byte.
pub fn hex_encode(data: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(data.len() * 2);
    for byte in data {
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// The high nibble `Array#pack("H*")` assigns to one byte of input.
///
/// Ruby's `unpack`/`pack` treats `0-9`, `a-f` and `A-F` as hex digits. Every
/// other byte still yields a nibble: letters are folded
/// `(letter - 'a' + 10) & 0x0f` (which keeps `a-f`/`A-F` at 10-15 and wraps
/// the remaining letters), and the remaining bytes use
/// `(byte - '0') & 0x0f`. The table reproduces MRI for all 256 byte values,
/// including the invalid-character behavior Ruby's `HexBinary.decode`
/// documents as passthrough (`"abc"` -> `"\xAB\xC0"`, `"zz"` -> `"3"`).
fn pack_hex_nibble(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'z' => (byte - b'a' + 10) & 0x0f,
        b'A'..=b'Z' => (byte - b'A' + 10) & 0x0f,
        _ => byte.wrapping_sub(b'0') & 0x0f,
    }
}

/// `Array#pack("H*")`: the exact decoder behind Ruby's `HexBinary.decode`.
/// Odd-length input pads the final low nibble with zero and non-hex bytes use
/// Ruby's nibble table instead of raising; `valid_hex` is the separate strict
/// lexical predicate matching even-length hexadecimal.
pub fn hex_decode(encoded: &str) -> Vec<u8> {
    let bytes = encoded.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().div_ceil(2));
    let mut index = 0;
    while index < bytes.len() {
        let high = pack_hex_nibble(bytes[index]);
        let low = bytes
            .get(index + 1)
            .map_or(0, |byte| pack_hex_nibble(*byte));
        out.push((high << 4) | low);
        index += 2;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_strict_round_trips_every_byte() {
        let data: Vec<u8> = (0..=255u8).collect();
        let encoded = base64_encode(&data);
        assert_eq!(base64_decode(&encoded).unwrap(), data);
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_decode("").unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn base64_strict_rejects_non_canonical_encodings() {
        for bad in [
            "abc",
            "SGVsbG8",
            "A===",
            "====",
            "!!!!",
            "AB==",
            "AC==",
            "AA=A",
            "AAAA====",
            "SGVsbG8=\n",
            "SGVsbG8===",
            "QB==",
            "-_8=",
            "AA",
            "AA=",
            "AAAAA",
            "SGVs bG8=",
        ] {
            assert_eq!(base64_decode(bad).unwrap_err(), "invalid base64", "{bad}");
        }
    }

    #[test]
    fn hex_round_trips_and_matches_ruby_pack_semantics() {
        let data: Vec<u8> = (0..=255u8).collect();
        let encoded = hex_encode(&data);
        assert_eq!(hex_decode(&encoded), data);
        assert_eq!(hex_encode(b"Hello"), "48656c6c6f");
        assert_eq!(hex_decode("48656C6C6F"), b"Hello".to_vec());
        assert_eq!(hex_decode("abc"), vec![0xab, 0xc0]);
        assert_eq!(hex_decode("zz"), vec![0x33]);
        assert_eq!(hex_decode("0x41"), vec![0x01, 0x41]);
        assert_eq!(hex_decode("4g"), vec![0x40]);
        assert_eq!(hex_decode("a b"), vec![0xa0, 0xb0]);
        assert_eq!(hex_decode("AB CD"), vec![0xab, 0x0c, 0xd0]);
        assert_eq!(hex_decode("4"), vec![0x40]);
        assert_eq!(hex_decode(""), Vec::<u8>::new());
    }
}

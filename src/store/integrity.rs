//! Ruby `Lutaml::Store::Integrity` parity: checksums, integrity metadata,
//! verification and corruption repair.

use super::{StoreError, StoreResult};
use sha2::{Digest, Sha512};
use std::time::{SystemTime, UNIX_EPOCH};

/// The integrity metadata record created by
/// `Integrity.create_integrity_metadata`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrityMetadata {
    pub checksum: String,
    pub algorithm: String,
    pub size: usize,
    pub created_at: String,
    pub version: String,
}

impl IntegrityMetadata {
    pub fn to_value(&self) -> crate::value::Value {
        crate::value::Value::object([
            (
                "checksum",
                crate::value::Value::string(self.checksum.clone()),
            ),
            (
                "algorithm",
                crate::value::Value::string(self.algorithm.clone()),
            ),
            ("size", crate::value::Value::number(self.size.to_string())),
            (
                "created_at",
                crate::value::Value::string(self.created_at.clone()),
            ),
            ("version", crate::value::Value::string(self.version.clone())),
        ])
    }
}

/// Calculate a lowercase hex checksum for `data` with the named algorithm.
/// Supports `sha256` (default), `sha512`, `sha1`, and `md5`.
pub fn calculate_checksum(data: &[u8], algorithm: &str) -> StoreResult<String> {
    match algorithm.to_ascii_lowercase().as_str() {
        "sha256" => {
            use sha2::Sha256;
            let mut hasher = Sha256::new();
            hasher.update(data);
            Ok(hex(&hasher.finalize()))
        }
        "sha512" => {
            let mut hasher = Sha512::new();
            hasher.update(data);
            Ok(hex(&hasher.finalize()))
        }
        "sha1" => Ok(hex(&sha1_digest(data))),
        "md5" => Ok(hex(&md5_digest(data))),
        other => Err(StoreError::UnsupportedAlgorithm(format!(
            "Unsupported checksum algorithm: {other}"
        ))),
    }
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Verify a checksum, refusing with [`StoreError::ChecksumMismatch`].
pub fn verify_checksum(data: &[u8], expected_checksum: &str, algorithm: &str) -> StoreResult<bool> {
    let actual = calculate_checksum(data, algorithm)?;
    if actual != expected_checksum {
        return Err(StoreError::ChecksumMismatch(format!(
            "Checksum mismatch: expected {expected_checksum}, got {actual}"
        )));
    }
    Ok(true)
}

/// Build integrity metadata for `data` (Ruby
/// `Integrity.create_integrity_metadata`).
pub fn create_integrity_metadata(data: &[u8], algorithm: &str) -> StoreResult<IntegrityMetadata> {
    Ok(IntegrityMetadata {
        checksum: calculate_checksum(data, algorithm)?,
        algorithm: algorithm.to_string(),
        size: data.len(),
        created_at: rfc3339_now(),
        version: "1.0".into(),
    })
}

/// Verify size and checksum fields from a metadata map. Missing fields are
/// skipped, mirroring Ruby `verify_integrity_metadata`.
pub fn verify_integrity_metadata(data: &[u8], metadata: &crate::value::Value) -> StoreResult<bool> {
    let object = metadata
        .as_object()
        .ok_or_else(|| StoreError::Corruption("integrity metadata must be an object".into()))?;
    if let Some(size) = object
        .get("size")
        .and_then(crate::value::Value::as_number)
        .and_then(|text| text.parse::<usize>().ok())
    {
        if size != data.len() {
            return Err(StoreError::Corruption(format!(
                "Size mismatch: expected {size}, got {}",
                data.len()
            )));
        }
    }
    if let (Some(checksum), Some(algorithm)) = (
        object.get("checksum").and_then(crate::value::Value::as_str),
        object
            .get("algorithm")
            .and_then(crate::value::Value::as_str),
    ) {
        verify_checksum(data, checksum, algorithm)?;
    }
    Ok(true)
}

/// Attempt basic repair: prefer valid backup data, otherwise strip null bytes
/// and close a truncated JSON object/array (Ruby `Integrity.repair_data`).
pub fn repair_data(corrupted_data: &str, backup_data: Option<&str>) -> String {
    if let Some(backup) = backup_data {
        if valid_data(backup) {
            return backup.to_string();
        }
    }
    let mut cleaned = corrupted_data.replace('\0', "");
    let trimmed = cleaned.trim();
    if trimmed.starts_with('{') && !trimmed.ends_with('}') {
        cleaned.push('}');
    } else if trimmed.starts_with('[') && !trimmed.ends_with(']') {
        cleaned.push(']');
    }
    cleaned
}

/// Ruby `Integrity.valid_data?`: non-empty, no null bytes, valid UTF-8.
pub fn valid_data(data: &str) -> bool {
    !data.is_empty() && !data.contains('\0')
}

fn rfc3339_now() -> String {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let seconds = duration.as_secs() as i64;
    let (year, month, day, hour, minute, second) = civil_from_epoch(seconds);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

/// Convert Unix seconds to a UTC calendar date/time (Howard Hinnant's
/// `civil_from_days`).
fn civil_from_epoch(seconds: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = seconds.div_euclid(86_400);
    let secs_of_day = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    let hour = (secs_of_day / 3600) as u32;
    let minute = ((secs_of_day % 3600) / 60) as u32;
    let second = (secs_of_day % 60) as u32;
    (year, m as u32, d as u32, hour, minute, second)
}

// ---------------------------------------------------------------------------
// SHA-1 (FIPS 180-4)
// ---------------------------------------------------------------------------

fn sha1_digest(data: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;
    let mut message = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_be_bytes());
    for block in message.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (index, word) in block.chunks_exact(4).enumerate() {
            w[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..80 {
            w[index] = (w[index - 3] ^ w[index - 8] ^ w[index - 14] ^ w[index - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (index, word) in w.iter().enumerate() {
            let (f, k) = match index {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (index, word) in [h0, h1, h2, h3, h4].iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// MD5 (RFC 1321)
// ---------------------------------------------------------------------------

const MD5_SHIFTS: [u32; 64] = [
    7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9,
    14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15,
    21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
];

const MD5_CONSTANTS: [u32; 64] = [
    0xD76A_A478,
    0xE8C7_B756,
    0x2420_70DB,
    0xC1BD_CEEE,
    0xF57C_0FAF,
    0x4787_C62A,
    0xA830_4613,
    0xFD46_9501,
    0x6980_98D8,
    0x8B44_F7AF,
    0xFFFF_5BB1,
    0x895C_D7BE,
    0x6B90_1122,
    0xFD98_7193,
    0xA679_438E,
    0x49B4_0821,
    0xF61E_2562,
    0xC040_B340,
    0x265E_5A51,
    0xE9B6_C7AA,
    0xD62F_105D,
    0x0244_1453,
    0xD8A1_E681,
    0xE7D3_FBC8,
    0x21E1_CDE6,
    0xC337_07D6,
    0xF4D5_0D87,
    0x455A_14ED,
    0xA9E3_E905,
    0xFCEF_A3F8,
    0x676F_02D9,
    0x8D2A_4C8A,
    0xFFFA_3942,
    0x8771_F681,
    0x6D9D_6122,
    0xFDE5_380C,
    0xA4BE_EA44,
    0x4BDE_CFA9,
    0xF6BB_4B60,
    0xBEBF_BC70,
    0x289B_7EC6,
    0xEAA1_27FA,
    0xD4EF_3085,
    0x0488_1D05,
    0xD9D4_D039,
    0xE6DB_99E5,
    0x1FA2_7CF8,
    0xC4AC_5665,
    0xF429_2244,
    0x432A_FF97,
    0xAB94_23A7,
    0xFC93_A039,
    0x655B_59C3,
    0x8F0C_CC92,
    0xFFEF_F47D,
    0x8584_5DD1,
    0x6FA8_7E4F,
    0xFE2C_E6E0,
    0xA301_4314,
    0x4E08_11A1,
    0xF753_7E82,
    0xBD3A_F235,
    0x2AD7_D2BB,
    0xEB86_D391,
];

fn md5_digest(data: &[u8]) -> [u8; 16] {
    let mut a0: u32 = 0x6745_2301;
    let mut b0: u32 = 0xEFCD_AB89;
    let mut c0: u32 = 0x98BA_DCFE;
    let mut d0: u32 = 0x1032_5476;
    let mut message = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bit_len.to_le_bytes());
    for block in message.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (index, word) in block.chunks_exact(4).enumerate() {
            m[index] = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let f = f
                .wrapping_add(a)
                .wrapping_add(MD5_CONSTANTS[i])
                .wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(MD5_SHIFTS[i]));
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    for (index, word) in [a0, b0, c0, d0].iter().enumerate() {
        out[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    out
}

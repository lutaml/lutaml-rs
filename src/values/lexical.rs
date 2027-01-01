//! Ruby-compatible lexical validation and wire rendering for builtin scalar
//! types. Both the plan executor's cast pipeline and generated models share
//! these rules.

use crate::contracts::BuiltinType;
use std::net::IpAddr;
use std::str::FromStr;

mod temporal {
    #![allow(dead_code)]
    include!("temporal_codec.rs.txt");
}

pub use temporal::{DurationComponents, PartialValues};

fn failure(detail: impl Into<String>) -> String {
    detail.into()
}

fn digits_only(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

pub fn valid_ip(text: &str) -> bool {
    IpAddr::from_str(text).is_ok()
}

pub fn valid_uri_reference(text: &str) -> bool {
    valid_trimmed_text(text)
}

fn cast_detail(error: temporal::CastFailure) -> String {
    error.detail().to_string()
}

pub fn canonical_date(text: &str) -> Result<String, String> {
    temporal::date_cast(text).map_err(cast_detail)
}

pub fn canonical_date_with_timezone(text: &str) -> Result<String, String> {
    temporal::date_with_timezone_cast(text).map_err(cast_detail)
}

pub fn canonical_datetime(text: &str, _require_zone: bool) -> Result<String, String> {
    temporal::datetime_cast(text).map_err(cast_detail)
}

pub fn canonical_time(text: &str) -> Result<String, String> {
    temporal::time_cast(text).map_err(cast_detail)
}

pub fn canonical_time_without_date(text: &str) -> Result<String, String> {
    temporal::time_without_date_cast(text).map_err(cast_detail)
}

/// Ruby cast outcome for a temporal builtin, used by generated codecs on the
/// `ruby-native-v1` wire profile: `Nil` becomes an omitted field, while
/// `HostDependent` is a named refusal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RubyCast {
    Text(String),
    Nil,
    HostDependent(String),
}

pub fn ruby_temporal_cast(builtin: &BuiltinType, text: &str) -> Option<RubyCast> {
    let kind = match builtin {
        BuiltinType::Date => "date",
        BuiltinType::DateWithTimezone => "date_with_timezone",
        BuiltinType::DateTime => "date_time",
        BuiltinType::DateTimeWithTimezone => "date_time_with_timezone",
        BuiltinType::Time => "time",
        BuiltinType::TimeWithoutDate => "time_without_date",
        _ => return None,
    };
    Some(match temporal::builtin_cast(kind, text) {
        Ok(value) => RubyCast::Text(value),
        Err(temporal::CastFailure::Nil) => RubyCast::Nil,
        Err(error @ temporal::CastFailure::HostDate) => {
            RubyCast::HostDependent(error.detail().to_string())
        }
    })
}

pub fn duration_components(text: &str) -> Option<DurationComponents> {
    temporal::duration_components(text)
}

pub fn partial_values<'a>(kind: &str, text: &'a str) -> Option<(PartialValues, Option<&'a str>)> {
    temporal::partial_values(kind, text)
}

pub fn partial_zone_offset_minutes(zone: &str) -> Option<i64> {
    temporal::partial_zone_offset_minutes(zone)
}

/// Split a canonical Time wire value into (date, HH:MM:SS, fraction digits, zone).
fn split_time_wire(text: &str) -> Option<(&str, &str, &str, &str)> {
    let (date, rest) = text.split_once('T')?;
    let (clock, zone) = if let Some(body) = rest.strip_suffix('Z') {
        (body, "Z")
    } else if rest.len() >= 6 {
        let start = rest.len() - 6;
        let tail = &rest.as_bytes()[start..];
        if matches!(tail[0], b'+' | b'-')
            && tail[3] == b':'
            && tail[1].is_ascii_digit()
            && tail[2].is_ascii_digit()
            && tail[4].is_ascii_digit()
            && tail[5].is_ascii_digit()
        {
            (&rest[..start], &rest[start..])
        } else {
            (rest, "")
        }
    } else {
        (rest, "")
    };
    if zone.is_empty() {
        return None;
    }
    let (hms, fraction) = match clock.split_once('.') {
        Some((hms, fraction)) => (hms, fraction),
        None => (clock, ""),
    };
    let bytes = hms.as_bytes();
    if bytes.len() != 8
        || bytes[2] != b':'
        || bytes[5] != b':'
        || !bytes[0].is_ascii_digit()
        || !bytes[1].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
        || !bytes[4].is_ascii_digit()
        || !bytes[6].is_ascii_digit()
        || !bytes[7].is_ascii_digit()
    {
        return None;
    }
    if !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((date, hms, fraction, zone))
}

/// Ruby `Time#to_s` as emitted by `to_lml` (the LML adapter writes the Ruby
/// Time object, not `Lutaml::Model::Type::Time.serialize`).
pub fn ruby_time_lml_text(canonical: &str) -> Option<String> {
    let (date, hms, _fraction, zone) = split_time_wire(canonical)?;
    let zone = if zone == "Z" {
        "UTC".to_string()
    } else {
        format!("{}{}{}", &zone[..1], &zone[1..3], &zone[4..6])
    };
    Some(format!("{date} {hms} {zone}"))
}

/// toml-rb renders a Ruby Time value as local time-of-day with milliseconds.
pub fn ruby_time_toml_text(canonical: &str) -> Option<String> {
    let (_date, hms, fraction, _zone) = split_time_wire(canonical)?;
    let mut ms: String = fraction.chars().take(3).collect();
    while ms.len() < 3 {
        ms.push('0');
    }
    Some(format!("{hms}.{ms}"))
}

fn valid_hms_text(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 8
        && bytes[2] == b':'
        && bytes[5] == b':'
        && bytes[0].is_ascii_digit()
        && bytes[1].is_ascii_digit()
        && bytes[3].is_ascii_digit()
        && bytes[4].is_ascii_digit()
        && bytes[6].is_ascii_digit()
        && bytes[7].is_ascii_digit()
}

/// Psych and LML serialize DateTime and Time scalars at second resolution,
/// dropping fractional seconds from the canonical wire form.
pub fn ruby_second_resolution_datetime_text(canonical: &str) -> Option<String> {
    let (date, hms, _fraction, zone) = split_time_wire(canonical)?;
    Some(format!("{date}T{hms}{zone}"))
}

/// LML `to_lml` writes the neutral Ruby Time object of a time_without_date.
pub fn ruby_time_without_date_lml_text(text: &str) -> Option<String> {
    if !valid_hms_text(text) {
        return None;
    }
    Some(format!("0001-01-01 {text} +0000"))
}

/// toml-rb renders a time_without_date Ruby Time as local time with milliseconds.
pub fn ruby_time_without_date_toml_text(text: &str) -> Option<String> {
    if !valid_hms_text(text) {
        return None;
    }
    Some(format!("{text}.000"))
}

pub fn valid_duration(text: &str) -> bool {
    temporal::valid_duration(text)
}

pub fn valid_day_time_duration(text: &str) -> bool {
    temporal::valid_day_time_duration(text)
}

pub fn valid_year_month_duration(text: &str) -> bool {
    temporal::valid_year_month_duration(text)
}

pub fn validate_duration(text: &str) -> Result<(), String> {
    if valid_duration(text) {
        Ok(())
    } else {
        Err(failure("invalid duration"))
    }
}

pub fn validate_day_time_duration(text: &str) -> Result<(), String> {
    if valid_day_time_duration(text) {
        Ok(())
    } else {
        Err(failure("invalid day-time duration"))
    }
}

pub fn validate_year_month_duration(text: &str) -> Result<(), String> {
    if valid_year_month_duration(text) {
        Ok(())
    } else {
        Err(failure("invalid year-month duration"))
    }
}

pub fn valid_date_with_timezone(text: &str) -> bool {
    temporal::valid_date_with_timezone(text)
}

pub fn valid_date_time_with_timezone(text: &str) -> bool {
    temporal::valid_date_time_with_timezone(text)
}

pub fn valid_g_year(text: &str) -> bool {
    temporal::valid_g_year(text)
}

pub fn valid_g_year_month(text: &str) -> bool {
    temporal::valid_g_year_month(text)
}

pub fn valid_g_month(text: &str) -> bool {
    temporal::valid_g_month(text)
}

pub fn valid_g_month_day(text: &str) -> bool {
    temporal::valid_g_month_day(text)
}

pub fn valid_g_day(text: &str) -> bool {
    temporal::valid_g_day(text)
}

pub fn valid_uuid(text: &str) -> bool {
    let bytes = text.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    for (index, byte) in bytes.iter().enumerate() {
        match index {
            8 | 13 | 18 | 23 => {
                if *byte != b'-' {
                    return false;
                }
            }
            14 => {
                if !matches!(*byte, b'4' | b'5') {
                    return false;
                }
            }
            19 => {
                if !matches!(*byte, b'8' | b'9' | b'a' | b'b' | b'A' | b'B') {
                    return false;
                }
            }
            _ => {
                if !byte.is_ascii_hexdigit() {
                    return false;
                }
            }
        }
    }
    true
}

pub fn valid_base64(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    let bytes = text.as_bytes();
    if bytes.len() % 4 != 0 {
        return false;
    }
    let first_padding = bytes.iter().position(|byte| *byte == b'=');
    let data = first_padding.unwrap_or(bytes.len());
    if bytes[..data]
        .iter()
        .any(|byte| !(byte.is_ascii_alphanumeric() || *byte == b'+' || *byte == b'/'))
    {
        return false;
    }
    if let Some(position) = first_padding {
        let padding = bytes.len() - position;
        if padding > 2 {
            return false;
        }
        if bytes[position..].iter().any(|byte| *byte != b'=') {
            return false;
        }
    }
    true
}

pub fn valid_hex(text: &str) -> bool {
    text.len() % 2 == 0 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn valid_qname(text: &str) -> bool {
    let mut parts = text.split(':');
    let first = parts.next().unwrap_or("");
    if !valid_ncname(first) {
        return false;
    }
    match parts.next() {
        None => true,
        Some(local) => parts.next().is_none() && valid_ncname(local),
    }
}

fn valid_ncname(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

pub fn valid_email(text: &str) -> bool {
    let mut parts = text.split('@');
    let Some(local) = parts.next() else {
        return false;
    };
    let Some(domain) = parts.next() else {
        return false;
    };
    if parts.next().is_some() || local.is_empty() || domain.is_empty() {
        return false;
    }
    !local
        .chars()
        .chain(domain.chars())
        .any(|ch| ch.is_control() || ch.is_whitespace())
}

pub fn valid_email_address(text: &str) -> bool {
    !text.contains('\n')
        && text
            .find('@')
            .is_some_and(|at| at > 0 && at + 1 < text.len())
}

pub fn valid_trimmed_text(text: &str) -> bool {
    text == text.trim_matches(|c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c'))
        && !text.is_empty()
        && !text.contains('\n')
}

pub fn valid_hostname(text: &str) -> bool {
    valid_trimmed_text(text)
}

pub fn valid_token(text: &str) -> bool {
    // Ruby Type::Token PATTERN: /\A(\p{L}|_)(\p{L}|\p{N}|[.\-_])*\z/.
    // Rust's `char::is_alphabetic` includes Other_Alphabetic marks that Ruby's
    // General_Category Letter class excludes, so use the same Unicode classes
    // as the regex engine.
    static TOKEN: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    TOKEN
        .get_or_init(|| {
            regex::Regex::new(r"\A[\p{L}_][\p{L}\p{N}.\-_]*\z").expect("valid token regex")
        })
        .is_match(text)
}

pub fn valid_ipv4(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|part| {
        if part.is_empty() || part.len() > 3 || !digits_only(part) {
            return false;
        }
        if part.len() > 1 && part.starts_with('0') {
            return false;
        }
        part.parse::<u32>().is_ok_and(|value| value <= 255)
    })
}

fn is_hex4(text: &str) -> bool {
    !text.is_empty() && text.len() <= 4 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_ipv6_zone(text: &str) -> bool {
    let Some(percent) = text.find('%') else {
        return false;
    };
    let (address, zone) = text.split_at(percent);
    let zone = &zone[1..];
    if zone.is_empty() || !zone.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return false;
    }
    let bytes = address.as_bytes();
    if bytes.len() < 5
        || !matches!(bytes[0], b'f' | b'F')
        || !matches!(bytes[1], b'e' | b'E')
        || bytes[2] != b'8'
        || bytes[3] != b'0'
        || bytes[4] != b':'
    {
        return false;
    }
    let mut rest = &address[5..];
    let mut groups = 0;
    while !rest.is_empty() {
        if groups == 4 {
            return false;
        }
        let Some(after_colon) = rest.strip_prefix(':') else {
            return false;
        };
        let hex_len = after_colon
            .bytes()
            .take_while(|b| b.is_ascii_hexdigit())
            .count();
        if hex_len > 4 {
            return false;
        }
        rest = &after_colon[hex_len..];
        groups += 1;
    }
    true
}

pub fn valid_ipv6(text: &str) -> bool {
    if text.contains('%') {
        return valid_ipv6_zone(text);
    }
    if let Some(position) = text.find("::") {
        let left = &text[..position];
        let right = &text[position + 2..];
        if right.contains("::") {
            return false;
        }
        if right.contains('.') {
            let mut tokens: Vec<&str> = if right.is_empty() {
                Vec::new()
            } else {
                right.split(':').collect()
            };
            let Some(last) = tokens.pop() else {
                return false;
            };
            if !valid_ipv4(last) {
                return false;
            }
            if left.is_empty() {
                return match tokens.as_slice() {
                    [] => true,
                    [prefix] => prefix.eq_ignore_ascii_case("ffff"),
                    [prefix, zeros] => {
                        prefix.eq_ignore_ascii_case("ffff")
                            && !zeros.is_empty()
                            && zeros.len() <= 4
                            && zeros.bytes().all(|b| b == b'0')
                    }
                    _ => false,
                };
            }
            if !tokens.is_empty() {
                return false;
            }
            let groups: Vec<&str> = left.split(':').collect();
            return (1..=4).contains(&groups.len()) && groups.iter().all(|g| is_hex4(g));
        }
        let left_ok = left.is_empty() || left.split(':').all(is_hex4);
        let right_ok = right.is_empty() || right.split(':').all(is_hex4);
        if !left_ok || !right_ok {
            return false;
        }
        let left_count = if left.is_empty() {
            0
        } else {
            left.split(':').count()
        };
        let right_count = if right.is_empty() {
            0
        } else {
            right.split(':').count()
        };
        return left_count + right_count <= 7;
    }
    if text.contains('.') {
        return false;
    }
    let groups: Vec<&str> = text.split(':').collect();
    groups.len() == 8 && groups.iter().all(|g| is_hex4(g))
}

fn valid_idref_token(token: &str) -> bool {
    let mut bytes = token.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == b'_') {
        return false;
    }
    bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

pub fn tokenize_idrefs(text: &str) -> Option<Vec<&str>> {
    crate::values::facets::split_list(text, valid_idref_token)
}

pub fn valid_idrefs(text: &str) -> bool {
    tokenize_idrefs(text).is_some()
}

fn valid_nmtoken_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

pub fn tokenize_nmtokens(text: &str) -> Option<Vec<&str>> {
    crate::values::facets::split_list(text, valid_nmtoken_token)
}

pub fn valid_nmtokens(text: &str) -> bool {
    tokenize_nmtokens(text).is_some()
}

pub fn canonical_builtin_text(builtin: &BuiltinType, text: &str) -> Result<String, String> {
    match builtin {
        BuiltinType::Date => canonical_date(text),
        BuiltinType::DateWithTimezone => canonical_date_with_timezone(text),
        BuiltinType::DateTime => canonical_datetime(text, false),
        BuiltinType::DateTimeWithTimezone => canonical_datetime(text, true),
        BuiltinType::Time => canonical_time(text),
        BuiltinType::TimeWithoutDate => canonical_time_without_date(text),
        BuiltinType::Duration
        | BuiltinType::DayTimeDuration
        | BuiltinType::YearMonthDuration
        | BuiltinType::Uri
        | BuiltinType::UriReference
        | BuiltinType::EmailAddress
        | BuiltinType::IpV4Address
        | BuiltinType::IpV6Address
        | BuiltinType::Uuid
        | BuiltinType::Base64Binary
        | BuiltinType::HexBinary
        | BuiltinType::Qname
        | BuiltinType::GYear
        | BuiltinType::GYearMonth
        | BuiltinType::GMonth
        | BuiltinType::GMonthDay
        | BuiltinType::GDay => {
            // Ruby's string-backed builtins cast and serialize any string
            // verbatim; lexical acceptance is exposed by the valid_* predicates
            // (and generated validation for the pattern-facet types).
            Ok(text.to_owned())
        }
        BuiltinType::Token => {
            if valid_token(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid token"))
            }
        }
        BuiltinType::Email => {
            if valid_email(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid email address"))
            }
        }
        BuiltinType::Hostname => {
            if valid_hostname(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid hostname"))
            }
        }
        BuiltinType::Ip => {
            if valid_ip(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid IP address"))
            }
        }
        BuiltinType::IdRefs => {
            if valid_idrefs(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid IDREFS"))
            }
        }
        BuiltinType::NmTokens => {
            if valid_nmtokens(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid NMTOKENS"))
            }
        }
        _ => Err(failure("not a lexical string builtin")),
    }
}

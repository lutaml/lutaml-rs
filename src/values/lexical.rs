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

/// Ruby `Lutaml::Model::Type::Uri.valid_uri?`: `URI.parse(value.to_s)` with
/// Ruby's default RFC 3986 parser succeeds.
///
/// The parser requires ASCII-only input and the RFC 3986 URI / relative-ref
/// grammar, including bracketed IPv6/IPvFuture hosts and `%HH` escapes in
/// every component except the query (which excludes only `#`), matching
/// Ruby's parser regex. Ruby then constructs the scheme's URI class:
/// non-opaque queries reject `%` followed by two non-hex bytes after removing
/// tabs and newlines (`URI::Generic#query=`, e.g. `?%gg`); `URI::FTP` rejects
/// an opaque path; `URI::LDAP`/`URI::LDAPS` reject opaque paths and any
/// fragment. For the `mailto` scheme Ruby constructs a `URI::MailTo`, which
/// raises `URI::InvalidComponentError` for opaque parts that fail its
/// address-list pattern (`"mailto:x"`, `"mailto:"`); Rust has no exception to
/// escape from a predicate, so those inputs return `false` (named
/// `component_error` vectors in the helper fixture).
pub fn valid_uri(text: &str) -> bool {
    if !text.is_ascii() {
        return false;
    }
    match split_rfc3986_scheme(text) {
        Some((scheme, rest)) => {
            let Some(layout) = parse_rfc3986_reference(rest, true) else {
                return false;
            };
            if layout.path_rootless.is_none()
                && layout
                    .query
                    .is_some_and(|query| !valid_query_percent_escapes(query))
            {
                return false;
            }
            if scheme.eq_ignore_ascii_case("ftp") {
                return layout.path_rootless.is_none();
            }
            if scheme.eq_ignore_ascii_case("ldap") || scheme.eq_ignore_ascii_case("ldaps") {
                return !layout.has_fragment && layout.path_rootless.is_none();
            }
            if scheme.eq_ignore_ascii_case("mailto") {
                return valid_mailto_layout(layout);
            }
            true
        }
        None => parse_rfc3986_reference(text, false)
            .is_some_and(|layout| layout.query.is_none_or(valid_query_percent_escapes)),
    }
}

/// Ruby `URI::Generic#query=` rejects `/%\H\H/` after deleting `\t`, `\r`
/// and `\n` from the query (non-opaque URIs only; opaque URIs fold the query
/// into the opaque part, where no check runs).
fn valid_query_percent_escapes(query: &str) -> bool {
    let cleaned: Vec<u8> = query
        .bytes()
        .filter(|byte| !matches!(byte, b'\t' | b'\r' | b'\n'))
        .collect();
    let mut index = 0;
    while index < cleaned.len() {
        if cleaned[index] == b'%'
            && index + 2 < cleaned.len()
            && !cleaned[index + 1].is_ascii_hexdigit()
            && !cleaned[index + 2].is_ascii_hexdigit()
        {
            return false;
        }
        index += 1;
    }
    true
}

struct Rfc3986Layout<'a> {
    path_rootless: Option<&'a str>,
    query: Option<&'a str>,
    has_fragment: bool,
}

fn split_rfc3986_scheme(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let mut index = 1;
    while index < bytes.len()
        && (bytes[index].is_ascii_alphanumeric() || matches!(bytes[index], b'+' | b'-' | b'.'))
    {
        index += 1;
    }
    (index < bytes.len() && bytes[index] == b':').then(|| (&text[..index], &text[index + 1..]))
}

/// Characters allowed literally in Ruby's RFC 3986 parser `SEG` class (the
/// `pchar` set plus `/`); `%HH` escapes are handled by
/// [`valid_rfc3986_text`].
fn is_rfc3986_segment(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'!' | b'$'
                | b'&'
                | b'\''
                | b'('
                | b')'
                | b'*'
                | b'+'
                | b','
                | b'-'
                | b'.'
                | b':'
                | b';'
                | b'='
                | b'@'
                | b'_'
                | b'~'
                | b'/'
        )
}

fn is_rfc3986_segment_nc(byte: u8) -> bool {
    is_rfc3986_segment(byte) && !matches!(byte, b':' | b'/')
}

fn is_rfc3986_fragment(byte: u8) -> bool {
    is_rfc3986_segment(byte) || byte == b'?'
}

fn is_rfc3986_userinfo(byte: u8) -> bool {
    is_rfc3986_segment(byte) && !matches!(byte, b'/' | b'@')
}

fn is_rfc3986_reg_name(byte: u8) -> bool {
    is_rfc3986_segment(byte) && !matches!(byte, b':' | b'/' | b'@')
}

/// Ruby's `(?:%\h\h|[...])*` component: literal characters plus `%HH`.
fn valid_rfc3986_text(text: &str, allowed: fn(u8) -> bool) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'%' {
            if index + 2 >= bytes.len()
                || !bytes[index + 1].is_ascii_hexdigit()
                || !bytes[index + 2].is_ascii_hexdigit()
            {
                return false;
            }
            index += 3;
        } else if allowed(byte) {
            index += 1;
        } else {
            return false;
        }
    }
    true
}

fn parse_rfc3986_reference(text: &str, has_scheme: bool) -> Option<Rfc3986Layout<'_>> {
    let (body, fragment) = match text.split_once('#') {
        Some((body, fragment)) => (body, Some(fragment)),
        None => (text, None),
    };
    let has_fragment = fragment.is_some();
    if fragment.is_some_and(|fragment| !valid_rfc3986_text(fragment, is_rfc3986_fragment)) {
        return None;
    }
    let (hier, query) = match body.split_once('?') {
        Some((hier, query)) => (hier, Some(query)),
        None => (body, None),
    };
    // Ruby's query group is `[^#]*`; the `#` split already delimited it, so
    // any remaining characters (including spaces and newlines) are allowed.
    let mut path_rootless = None;
    if let Some(rest) = hier.strip_prefix("//") {
        let (authority, path) = match rest.find('/') {
            Some(index) => (&rest[..index], &rest[index..]),
            None => (rest, ""),
        };
        if !valid_rfc3986_authority(authority) {
            return None;
        }
        if !valid_rfc3986_text(path, is_rfc3986_segment) {
            return None;
        }
    } else if let Some(rest) = hier.strip_prefix('/') {
        // path-absolute: "/" or "/" followed by a non-"/" segment.
        if !rest.is_empty()
            && (rest.starts_with('/') || !valid_rfc3986_text(hier, is_rfc3986_segment))
        {
            return None;
        }
    } else if has_scheme {
        // path-rootless or path-empty.
        if !hier.is_empty() {
            if !valid_rfc3986_text(hier, is_rfc3986_segment) {
                return None;
            }
            path_rootless = Some(hier);
        }
    } else if !hier.is_empty() {
        // path-noscheme or path-empty: the first segment has no colon.
        let (first, rest) = match hier.find('/') {
            Some(index) => (&hier[..index], &hier[index..]),
            None => (hier, ""),
        };
        if first.is_empty()
            || !valid_rfc3986_text(first, is_rfc3986_segment_nc)
            || !valid_rfc3986_text(rest, is_rfc3986_segment)
        {
            return None;
        }
    }
    Some(Rfc3986Layout {
        path_rootless,
        query,
        has_fragment,
    })
}

fn valid_rfc3986_authority(authority: &str) -> bool {
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    if userinfo.is_some_and(|userinfo| !valid_rfc3986_text(userinfo, is_rfc3986_userinfo)) {
        return false;
    }
    if hostport.contains('@') {
        return false;
    }
    if let Some(rest) = hostport.strip_prefix('[') {
        let Some((literal, tail)) = rest.split_once(']') else {
            return false;
        };
        let literal_ok = match literal.strip_prefix('v') {
            Some(version_tail) => valid_rfc3986_ipvfuture(version_tail),
            None => valid_rfc3986_ipv6(literal),
        };
        if !literal_ok {
            return false;
        }
        if tail.is_empty() {
            return true;
        }
        return tail
            .strip_prefix(':')
            .is_some_and(|port| port.bytes().all(|byte| byte.is_ascii_digit()));
    }
    let (host, port) = match hostport.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (hostport, None),
    };
    if port
        .is_some_and(|port| port.contains(':') || !port.bytes().all(|byte| byte.is_ascii_digit()))
    {
        return false;
    }
    valid_rfc3986_text(host, is_rfc3986_reg_name)
}

fn valid_rfc3986_ipvfuture(text: &str) -> bool {
    let Some((version, tail)) = text.split_once('.') else {
        return false;
    };
    !version.is_empty()
        && version.bytes().all(|byte| byte.is_ascii_hexdigit())
        && !tail.is_empty()
        && tail.bytes().all(is_rfc3986_userinfo)
}

fn is_rfc3986_h16(text: &str) -> bool {
    !text.is_empty() && text.len() <= 4 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn is_rfc3986_ipv4(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    parts.iter().all(|part| {
        let bytes = part.as_bytes();
        if bytes.is_empty() || bytes.len() > 3 || !bytes.iter().all(|byte| byte.is_ascii_digit()) {
            return false;
        }
        if bytes.len() > 1 && bytes[0] == b'0' {
            return false;
        }
        matches!(part.parse::<u16>(), Ok(value) if value <= 255)
    })
}

/// Count IPv6 16-bit groups on one side of `::`; a trailing embedded IPv4
/// address counts as two groups when allowed.
fn ipv6_group_count(side: &str, allow_ipv4: bool) -> Option<usize> {
    if side.is_empty() {
        return Some(0);
    }
    let parts: Vec<&str> = side.split(':').collect();
    let mut count = 0;
    for (index, part) in parts.iter().enumerate() {
        let last = index + 1 == parts.len();
        if allow_ipv4 && last && part.contains('.') {
            if !is_rfc3986_ipv4(part) {
                return None;
            }
            count += 2;
        } else if is_rfc3986_h16(part) {
            count += 1;
        } else {
            return None;
        }
    }
    Some(count)
}

/// RFC 3986 `IPv6address` as Ruby's URI parser accepts it (no zone
/// identifiers; `::` compresses at least one group; embedded IPv4 counts as
/// two groups).
fn valid_rfc3986_ipv6(text: &str) -> bool {
    if text.is_empty() || !text.is_ascii() {
        return false;
    }
    match text.split_once("::") {
        Some((left, right)) => {
            if right.contains("::") {
                return false;
            }
            let (Some(left_count), Some(right_count)) =
                (ipv6_group_count(left, false), ipv6_group_count(right, true))
            else {
                return false;
            };
            left_count + right_count <= 7
        }
        None => ipv6_group_count(text, true) == Some(8),
    }
}

fn valid_mailto_layout(layout: Rfc3986Layout<'_>) -> bool {
    // `RFC3986_Parser#split` returns the path-rootless part as the opaque
    // component (appending `?query`), or `?query` alone for authority/path
    // forms; `URI::MailTo#initialize` then splits at the first `?`.
    let to = match (layout.path_rootless, layout.query) {
        (Some(path), _) => path,
        (None, Some(_)) => "",
        (None, None) => return false,
    };
    valid_mailto_to(to)
}

/// Ruby `URI::MailTo` address-list check:
/// `\A(?:[^@,;]+@[^@,;]+(?:\z|[,;]))*\z`.
fn valid_mailto_to(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && !matches!(bytes[index], b'@' | b',' | b';') {
            index += 1;
        }
        if index == start || index >= bytes.len() || bytes[index] != b'@' {
            return false;
        }
        index += 1;
        let start = index;
        while index < bytes.len() && !matches!(bytes[index], b'@' | b',' | b';') {
            index += 1;
        }
        if index == start {
            return false;
        }
        if index < bytes.len() && !matches!(bytes[index], b',' | b';') {
            return false;
        }
        if index < bytes.len() {
            index += 1;
        }
    }
    true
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
        | BuiltinType::Hostname
        | BuiltinType::Token
        | BuiltinType::IdRefs
        | BuiltinType::NmTokens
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
        BuiltinType::Email => {
            if valid_email(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid email address"))
            }
        }
        BuiltinType::Ip => {
            if valid_ip(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid IP address"))
            }
        }
        _ => Err(failure("not a lexical string builtin")),
    }
}

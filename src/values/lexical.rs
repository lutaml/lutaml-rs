//! Ruby-compatible lexical validation and wire rendering for builtin scalar
//! types. Both the plan executor's cast pipeline and generated models share
//! these rules.

use crate::contracts::BuiltinType;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

fn failure(detail: impl Into<String>) -> String {
    detail.into()
}

fn ascii_digit(byte: u8) -> bool {
    byte.is_ascii_digit()
}

fn parse_two_digits(text: &str) -> Result<u32, String> {
    if text.len() != 2 || !text.bytes().all(ascii_digit) {
        return Err(failure("expected two digits"));
    }
    Ok(text.parse::<u32>().expect("validated digits"))
}

fn parse_unsigned(text: &str) -> Result<u32, String> {
    if text.is_empty() || !text.bytes().all(ascii_digit) {
        return Err(failure("expected digits"));
    }
    text.parse::<u32>()
        .map_err(|_| failure("numeric component is out of range"))
}

fn year_leap(year: &str) -> bool {
    let digits = year.trim_start_matches('-');
    let mut modulo = 0u32;
    for byte in digits.bytes() {
        modulo = (modulo * 10 + u32::from(byte - b'0')) % 400;
    }
    (modulo % 4 == 0 && modulo % 100 != 0) || modulo % 400 == 0
}

struct DateParts {
    year: String,
    month: u32,
    day: u32,
}

fn parse_date(text: &str) -> Result<DateParts, String> {
    let bytes = text.as_bytes();
    let sign_len = usize::from(bytes.first() == Some(&b'-'));
    let rest = &text[sign_len..];
    let separator = rest
        .find('-')
        .ok_or_else(|| failure("expected an ISO date YYYY-MM-DD"))?;
    let year_digits = &rest[..separator];
    if year_digits.len() < 4 || !year_digits.bytes().all(ascii_digit) {
        return Err(failure("expected an ISO date YYYY-MM-DD"));
    }
    let after_year = &rest[separator + 1..];
    if after_year.len() != 5 || after_year.as_bytes()[2] != b'-' {
        return Err(failure("expected an ISO date YYYY-MM-DD"));
    }
    let month = parse_two_digits(&after_year[..2])?;
    let day = parse_two_digits(&after_year[3..])?;
    if !(1..=12).contains(&month) {
        return Err(failure("month is out of range"));
    }
    let leap = year_leap(&text[..sign_len + year_digits.len()]);
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => unreachable!(),
    };
    if !(1..=max_day).contains(&day) {
        return Err(failure("day is out of range"));
    }
    Ok(DateParts {
        year: format!("{}{}", &text[..sign_len], year_digits),
        month,
        day,
    })
}

struct TimeParts {
    hour: u32,
    minute: u32,
    second: u32,
    fraction: String,
}

fn parse_time(text: &str) -> Result<TimeParts, String> {
    let (clock, fraction) = match text.split_once('.') {
        Some((clock, fraction)) => {
            if fraction.is_empty() || !fraction.bytes().all(ascii_digit) {
                return Err(failure("fraction has no digits"));
            }
            (clock, fraction.to_owned())
        }
        None => (text, String::new()),
    };
    let fields: Vec<&str> = clock.split(':').collect();
    if fields.len() != 2 && fields.len() != 3 {
        return Err(failure("expected an ISO time HH:MM:SS"));
    }
    let hour = parse_unsigned(fields[0])?;
    let minute = parse_unsigned(fields[1])?;
    let second = if fields.len() == 3 {
        parse_unsigned(fields[2])?
    } else {
        0
    };
    if hour > 23 {
        return Err(failure("hour is out of range"));
    }
    if minute > 59 {
        return Err(failure("minute is out of range"));
    }
    if second > 60 {
        return Err(failure("second is out of range"));
    }
    Ok(TimeParts {
        hour,
        minute,
        second,
        fraction,
    })
}

fn strip_offset(text: &str) -> Result<(&str, Option<i32>), String> {
    if let Some(body) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
        return Ok((body, Some(0)));
    }
    if text.len() >= 6 {
        let tail = &text[text.len() - 6..];
        let bytes = tail.as_bytes();
        if (bytes[0] == b'+' || bytes[0] == b'-')
            && bytes[3] == b':'
            && bytes[1..3].iter().all(|b| ascii_digit(*b))
            && bytes[4..6].iter().all(|b| ascii_digit(*b))
        {
            let hours = parse_two_digits(&tail[1..3])?;
            let minutes = parse_two_digits(&tail[4..6])?;
            if minutes > 59 || hours > 24 || (hours == 24 && minutes != 0) {
                return Err(failure("timezone offset is out of range"));
            }
            let total = if hours == 24 {
                0
            } else {
                (hours * 60 + minutes) as i32 * 60
            };
            let signed = if bytes[0] == b'-' { -total } else { total };
            return Ok((&text[..text.len() - 6], Some(signed)));
        }
    }
    Ok((text, None))
}

fn format_offset(offset: i32) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.unsigned_abs();
    format!("{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60)
}

fn format_datetime_fraction(fraction: &str) -> String {
    if fraction.is_empty() || fraction.bytes().all(|b| b == b'0') {
        return String::new();
    }
    let mut digits: String = fraction.chars().take(6).collect();
    while digits.len() < 6 {
        digits.push('0');
    }
    if digits.ends_with("000") {
        digits.truncate(3);
    }
    format!(".{digits}")
}

fn format_time_fraction(fraction: &str, utc: bool) -> String {
    if fraction.is_empty() || fraction.bytes().all(|b| b == b'0') {
        return String::new();
    }
    let mut digits: String = fraction.chars().take(6).collect();
    while digits.len() < 6 {
        digits.push('0');
    }
    if !utc && digits.ends_with("000") {
        digits.truncate(3);
    }
    format!(".{digits}")
}

struct Calendar {
    date: Option<DateParts>,
    time: TimeParts,
    offset: Option<i32>,
}

fn parse_calendar(text: &str) -> Result<Calendar, String> {
    let (body, offset) = strip_offset(text)?;
    if !body.contains('-') {
        let time = parse_time(body)?;
        return Ok(Calendar {
            date: None,
            time,
            offset,
        });
    }
    let (date_part, time_part) = match body.find(['T', 't', ' ']) {
        Some(index) => (&body[..index], Some(&body[index + 1..])),
        None => (body, None),
    };
    let date = parse_date(date_part)?;
    let time = match time_part {
        Some(time) => parse_time(time)?,
        None => TimeParts {
            hour: 0,
            minute: 0,
            second: 0,
            fraction: String::new(),
        },
    };
    Ok(Calendar {
        date: Some(date),
        time,
        offset,
    })
}

fn render_datetime(calendar: &Calendar, offset: i32, time_style_offset: bool) -> String {
    let DateParts { year, month, day } = calendar
        .date
        .as_ref()
        .expect("calendar rendering requires a date");
    let TimeParts {
        hour,
        minute,
        second,
        fraction,
    } = &calendar.time;
    let fraction = if time_style_offset {
        format_time_fraction(fraction, offset == 0)
    } else {
        format_datetime_fraction(fraction)
    };
    let zone = if time_style_offset && offset == 0 {
        "Z".to_owned()
    } else {
        format_offset(offset)
    };
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{fraction}{zone}")
}

fn rendered_date(calendar: &Calendar) -> Result<String, String> {
    let date = calendar
        .date
        .as_ref()
        .ok_or_else(|| failure("expected an ISO date"))?;
    Ok(format!("{}-{:02}-{:02}", date.year, date.month, date.day))
}

pub fn canonical_date(text: &str) -> Result<String, String> {
    let calendar = parse_calendar(text)?;
    if let Some(offset) = calendar.offset {
        Ok(render_datetime(&calendar, offset, false))
    } else {
        rendered_date(&calendar)
    }
}

pub fn canonical_date_with_timezone(text: &str) -> Result<String, String> {
    let calendar = parse_calendar(text)?;
    let offset = calendar
        .offset
        .ok_or_else(|| failure("date requires a timezone"))?;
    Ok(render_datetime(&calendar, offset, false))
}

pub fn canonical_datetime(text: &str, require_zone: bool) -> Result<String, String> {
    let calendar = parse_calendar(text)?;
    if calendar.date.is_none() {
        return Err(failure("expected a date and time"));
    }
    match (calendar.offset, require_zone) {
        (None, true) => Err(failure("date-time requires a timezone offset")),
        (offset, _) => Ok(render_datetime(&calendar, offset.unwrap_or(0), false)),
    }
}

pub fn canonical_time(text: &str) -> Result<String, String> {
    let calendar = parse_calendar(text)?;
    if calendar.date.is_some() {
        Ok(render_datetime(
            &calendar,
            calendar.offset.unwrap_or(0),
            true,
        ))
    } else {
        Ok(text.to_owned())
    }
}

pub fn canonical_time_without_date(text: &str) -> Result<String, String> {
    let calendar = parse_calendar(text)?;
    let TimeParts {
        mut hour,
        mut minute,
        mut second,
        ..
    } = calendar.time;
    if second == 60 {
        second = 0;
        minute += 1;
        if minute == 60 {
            minute = 0;
            hour = (hour + 1) % 24;
        }
    }
    if hour > 23 || minute > 59 || second > 59 {
        return Err(failure("time is out of range"));
    }
    Ok(format!("{hour:02}:{minute:02}:{second:02}"))
}

pub fn validate_duration(text: &str) -> Result<(), String> {
    if !text.starts_with('P') {
        return Err(failure("duration must start with P"));
    }
    let rest = &text[1..];
    if rest.is_empty() {
        return Err(failure("duration has no components"));
    }
    let (date_part, time_part) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    if date_part.is_empty() && time_part.is_none() {
        return Err(failure("duration has no components"));
    }
    let mut seen = [false; 3];
    let mut any_date = false;
    parse_duration_components(date_part, &mut seen, "YMD", &mut any_date)?;
    if let Some(time) = time_part {
        if time.is_empty() {
            return Err(failure("duration T has no time components"));
        }
        let mut any_time = false;
        parse_time_duration_components(time, &mut any_time)?;
        if !any_time {
            return Err(failure("duration T has no time components"));
        }
    } else if !any_date {
        return Err(failure("duration has no components"));
    }
    Ok(())
}

fn parse_duration_components(
    text: &str,
    seen: &mut [bool; 3],
    markers: &str,
    any: &mut bool,
) -> Result<(), String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut last_marker = 0usize;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start || index >= bytes.len() {
            return Err(failure("invalid duration component"));
        }
        let marker = bytes[index] as char;
        let Some(position) = markers.find(marker) else {
            return Err(failure("invalid duration component marker"));
        };
        if position < last_marker || seen[position] {
            return Err(failure("duration components out of order"));
        }
        seen[position] = true;
        last_marker = position;
        *any = true;
        index += 1;
    }
    Ok(())
}

fn parse_time_duration_components(text: &str, any: &mut bool) -> Result<(), String> {
    let bytes = text.as_bytes();
    let mut index = 0;
    let mut stage = 0u8;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start {
            return Err(failure("invalid time duration component"));
        }
        if index < bytes.len() && bytes[index] == b'.' {
            index += 1;
            let frac_start = index;
            while index < bytes.len() && bytes[index].is_ascii_digit() {
                index += 1;
            }
            if index == frac_start {
                return Err(failure("invalid duration fraction"));
            }
        }
        if index >= bytes.len() {
            return Err(failure("missing duration unit"));
        }
        let marker = bytes[index] as char;
        let next = match marker {
            'H' => 1,
            'M' => 2,
            'S' => 3,
            _ => return Err(failure("invalid time duration unit")),
        };
        if next <= stage {
            return Err(failure("time duration components out of order"));
        }
        if marker != 'S' && index > start && bytes[start..index].contains(&b'.') {
            return Err(failure("only seconds may carry a fraction"));
        }
        stage = next;
        *any = true;
        index += 1;
    }
    Ok(())
}

pub fn validate_day_time_duration(text: &str) -> Result<(), String> {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let Some(rest) = rest.strip_prefix('P') else {
        return Err(failure("day-time duration must start with P"));
    };
    if rest.is_empty() {
        return Err(failure("day-time duration has no components"));
    }
    let (date, time) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    let mut days = false;
    if !date.is_empty() {
        let Some(number) = date.strip_suffix('D') else {
            return Err(failure("day-time duration only allows D before T"));
        };
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err(failure("invalid day component"));
        }
        days = true;
    }
    if let Some(time) = time {
        if time.is_empty() {
            return Err(failure("T has no time components"));
        }
        let mut seen = false;
        parse_time_duration_components(time, &mut seen)?;
        if !seen {
            return Err(failure("T has no time components"));
        }
    } else if !days {
        return Err(failure("day-time duration has no components"));
    }
    Ok(())
}

pub fn validate_year_month_duration(text: &str) -> Result<(), String> {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let Some(rest) = rest.strip_prefix('P') else {
        return Err(failure("year-month duration must start with P"));
    };
    if rest.is_empty() {
        return Err(failure("year-month duration has no components"));
    }
    let bytes = rest.as_bytes();
    let mut index = 0;
    let mut stage = 0u8;
    while index < bytes.len() {
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == start || index >= bytes.len() {
            return Err(failure("invalid year-month component"));
        }
        let marker = bytes[index] as char;
        let next = match marker {
            'Y' => 1u8,
            'M' => 2u8,
            _ => return Err(failure("year-month duration allows only Y and M")),
        };
        if next <= stage {
            return Err(failure("year-month components out of order"));
        }
        stage = next;
        index += 1;
    }
    Ok(())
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
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_alphabetic() || first == '_') {
        return false;
    }
    chars.all(|ch| ch.is_alphabetic() || ch.is_numeric() || matches!(ch, '.' | '-' | '_'))
}

pub fn valid_ipv4(text: &str) -> bool {
    Ipv4Addr::from_str(text).is_ok()
}

pub fn valid_ipv6(text: &str) -> bool {
    if let Some((address, zone)) = text.split_once('%') {
        if zone.is_empty() || !zone.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
        let Ok(parsed) = address.parse::<Ipv6Addr>() else {
            return false;
        };
        return parsed.segments()[0] == 0xfe80;
    }
    Ipv6Addr::from_str(text).is_ok()
}

pub fn valid_ip(text: &str) -> bool {
    IpAddr::from_str(text).is_ok()
}

fn split_partial_calendar_zone(text: &str) -> (&str, bool) {
    if let Some(body) = text.strip_suffix('Z') {
        return (body, true);
    }
    if text.len() >= 6 {
        let tail = &text[text.len() - 6..];
        let bytes = tail.as_bytes();
        if (bytes[0] == b'+' || bytes[0] == b'-')
            && bytes[3] == b':'
            && bytes[1..3].iter().all(|b| ascii_digit(*b))
            && bytes[4..6].iter().all(|b| ascii_digit(*b))
        {
            return (&text[..text.len() - 6], true);
        }
    }
    (text, false)
}

fn digits_at_least(text: &str, minimum: usize) -> bool {
    text.len() >= minimum && text.bytes().all(ascii_digit)
}

pub fn valid_g_year(text: &str) -> bool {
    let (body, _) = split_partial_calendar_zone(text);
    let body = body.strip_prefix('-').unwrap_or(body);
    digits_at_least(body, 4)
}

pub fn valid_g_year_month(text: &str) -> bool {
    let (body, _) = split_partial_calendar_zone(text);
    let body = body.strip_prefix('-').unwrap_or(body);
    if body.len() < 7 {
        return false;
    }
    let split = body.len() - 3;
    if body.as_bytes()[split] != b'-' {
        return false;
    }
    let (year, month) = (&body[..split], &body[split + 1..]);
    if !digits_at_least(year, 4) {
        return false;
    }
    match parse_two_digits(month) {
        Ok(value) => (1..=12).contains(&value),
        Err(_) => false,
    }
}

pub fn valid_g_month(text: &str) -> bool {
    let (body, _) = split_partial_calendar_zone(text);
    let Some(month) = body.strip_prefix("--") else {
        return false;
    };
    match parse_two_digits(month) {
        Ok(value) => (1..=12).contains(&value),
        Err(_) => false,
    }
}

pub fn valid_g_month_day(text: &str) -> bool {
    let (body, _) = split_partial_calendar_zone(text);
    let Some(rest) = body.strip_prefix("--") else {
        return false;
    };
    if rest.len() != 5 || rest.as_bytes()[2] != b'-' {
        return false;
    }
    match (parse_two_digits(&rest[..2]), parse_two_digits(&rest[3..])) {
        (Ok(month), Ok(day)) => (1..=12).contains(&month) && (1..=31).contains(&day),
        _ => false,
    }
}

pub fn valid_g_day(text: &str) -> bool {
    let (body, _) = split_partial_calendar_zone(text);
    let Some(day) = body.strip_prefix("---") else {
        return false;
    };
    match parse_two_digits(day) {
        Ok(value) => (1..=31).contains(&value),
        Err(_) => false,
    }
}

fn is_ascii_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn valid_space_separated(text: &str, token: impl Fn(&str) -> bool) -> bool {
    let bytes = text.as_bytes();
    if bytes.is_empty() || is_ascii_space(bytes[0]) || is_ascii_space(bytes[bytes.len() - 1]) {
        return false;
    }
    let mut start = 0usize;
    let mut index = 0usize;
    while index <= bytes.len() {
        if index == bytes.len() || is_ascii_space(bytes[index]) {
            if !token(&text[start..index]) {
                return false;
            }
            while index < bytes.len() && is_ascii_space(bytes[index]) {
                index += 1;
            }
            start = index;
        }
        index += 1;
    }
    true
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

pub fn valid_idrefs(text: &str) -> bool {
    valid_space_separated(text, valid_idref_token)
}

fn valid_nmtoken_token(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'-'))
}

pub fn valid_nmtokens(text: &str) -> bool {
    valid_space_separated(text, valid_nmtoken_token)
}

pub fn canonical_builtin_text(builtin: &BuiltinType, text: &str) -> Result<String, String> {
    match builtin {
        BuiltinType::Date => canonical_date(text),
        BuiltinType::DateWithTimezone => canonical_date_with_timezone(text),
        BuiltinType::DateTime => canonical_datetime(text, false),
        BuiltinType::DateTimeWithTimezone => canonical_datetime(text, true),
        BuiltinType::Time => canonical_time(text),
        BuiltinType::TimeWithoutDate => canonical_time_without_date(text),
        BuiltinType::Duration => {
            validate_duration(text)?;
            Ok(text.to_owned())
        }
        BuiltinType::DayTimeDuration => {
            validate_day_time_duration(text)?;
            Ok(text.to_owned())
        }
        BuiltinType::YearMonthDuration => {
            validate_year_month_duration(text)?;
            Ok(text.to_owned())
        }
        BuiltinType::Token => {
            if valid_token(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid token"))
            }
        }
        BuiltinType::Uri => {
            if text.is_empty() || text.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
                Err(failure("invalid URI text"))
            } else {
                Ok(text.to_owned())
            }
        }
        BuiltinType::UriReference => {
            if valid_trimmed_text(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid URI reference"))
            }
        }
        BuiltinType::Email => {
            if valid_email(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid email address"))
            }
        }
        BuiltinType::EmailAddress => {
            if valid_email_address(text) {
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
        BuiltinType::IpV4Address => {
            if valid_ipv4(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid IPv4 address"))
            }
        }
        BuiltinType::IpV6Address => {
            if valid_ipv6(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid IPv6 address"))
            }
        }
        BuiltinType::Uuid => {
            if valid_uuid(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid UUID"))
            }
        }
        BuiltinType::Base64Binary => {
            if valid_base64(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid base64 text"))
            }
        }
        BuiltinType::HexBinary => {
            if valid_hex(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid hexadecimal text"))
            }
        }
        BuiltinType::Qname => {
            if valid_qname(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid QName"))
            }
        }
        BuiltinType::GYear => {
            if valid_g_year(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid gYear"))
            }
        }
        BuiltinType::GYearMonth => {
            if valid_g_year_month(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid gYearMonth"))
            }
        }
        BuiltinType::GMonth => {
            if valid_g_month(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid gMonth"))
            }
        }
        BuiltinType::GMonthDay => {
            if valid_g_month_day(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid gMonthDay"))
            }
        }
        BuiltinType::GDay => {
            if valid_g_day(text) {
                Ok(text.to_owned())
            } else {
                Err(failure("invalid gDay"))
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

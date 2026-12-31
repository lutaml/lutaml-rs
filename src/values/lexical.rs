//! Ruby-compatible lexical validation and wire rendering for builtin scalar
//! types. Both the plan executor's cast pipeline and generated models share
//! these rules.

use crate::contracts::BuiltinType;
use std::net::IpAddr;
use std::str::FromStr;

fn failure(detail: impl Into<String>) -> String {
    detail.into()
}

fn ascii_digit(byte: u8) -> bool {
    byte.is_ascii_digit()
}

fn is_ruby_space(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\x0b' | '\x0c')
}

fn trim_ruby_space(text: &str) -> &str {
    text.trim_matches(is_ruby_space)
}

fn digits_only(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(ascii_digit)
}

fn parse_small_u32(text: &str, min_len: usize, max_len: usize) -> Result<u32, String> {
    if text.len() < min_len || text.len() > max_len || !digits_only(text) {
        return Err(failure("expected digits"));
    }
    text.parse::<u32>()
        .map_err(|_| failure("numeric component is out of range"))
}

fn parse_two_digits(text: &str) -> Result<u32, String> {
    if text.len() != 2 || !text.bytes().all(ascii_digit) {
        return Err(failure("expected two digits"));
    }
    Ok(text.parse::<u32>().expect("validated digits"))
}

fn parse_year_digits(text: &str) -> Result<i32, String> {
    if text.len() < 4 || !digits_only(text) {
        return Err(failure("expected a four-digit year"));
    }
    text.parse::<i32>()
        .map_err(|_| failure("year is out of range"))
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            let leap = (year % 4 == 0 && year % 100 != 0) || year % 400 == 0;
            if leap {
                29
            } else {
                28
            }
        }
        _ => 0,
    }
}

#[derive(Clone, Copy, Debug)]
struct DateParts {
    year: i32,
    month: u32,
    day: u32,
}

impl DateParts {
    fn render(&self) -> String {
        if self.year < 0 {
            format!("-{:04}-{:02}-{:02}", -self.year, self.month, self.day)
        } else {
            format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
        }
    }

    fn from_parts(year: i32, month: u32, day: u32, lenient_day: bool) -> Result<Self, String> {
        if !(1..=12).contains(&month) {
            return Err(failure("month is out of range"));
        }
        if day == 0 || day > 31 {
            return Err(failure("day is out of range"));
        }
        if day <= days_in_month(year, month) {
            return Ok(DateParts { year, month, day });
        }
        if !lenient_day {
            return Err(failure("day is out of range"));
        }
        let value = DateParts {
            year,
            month,
            day: 1,
        };
        value.add_days(i64::from(day) - 1)
    }

    fn add_days(self, days: i64) -> Result<Self, String> {
        let mut year = self.year;
        let mut month = self.month;
        let mut day = i64::from(self.day) + days;
        let mut guard = 0;
        while day < 1 {
            guard += 1;
            if guard > 1_000_000 {
                return Err(failure("date arithmetic limit exceeded"));
            }
            if month == 1 {
                month = 12;
                year -= 1;
            } else {
                month -= 1;
            }
            day += i64::from(days_in_month(year, month));
        }
        while day > i64::from(days_in_month(year, month)) {
            guard += 1;
            if guard > 1_000_000 {
                return Err(failure("date arithmetic limit exceeded"));
            }
            day -= i64::from(days_in_month(year, month));
            month += 1;
            if month > 12 {
                month = 1;
                year += 1;
            }
        }
        Ok(DateParts {
            year,
            month,
            day: day as u32,
        })
    }
}

fn month_from_name(token: &str) -> Option<u32> {
    let letters: String = token
        .chars()
        .filter(|ch| ch.is_ascii_alphabetic())
        .collect::<String>()
        .to_ascii_lowercase();
    if letters.len() < 3 {
        return None;
    }
    match &letters[..3] {
        "jan" => Some(1),
        "feb" => Some(2),
        "mar" => Some(3),
        "apr" => Some(4),
        "may" => Some(5),
        "jun" => Some(6),
        "jul" => Some(7),
        "aug" => Some(8),
        "sep" => Some(9),
        "oct" => Some(10),
        "nov" => Some(11),
        "dec" => Some(12),
        _ => None,
    }
}

/// Ruby `Date.parse` subset: ISO extended/basic forms, slash dates and
/// English month names. Day validity is strict unless the caller asks for
/// Time's lenient normalization.
fn parse_date_parts(text: &str, lenient_day: bool) -> Result<DateParts, String> {
    let text = trim_ruby_space(text);
    if text.is_empty() {
        return Err(failure("expected a date"));
    }
    if text.bytes().all(ascii_digit) {
        if text.len() == 8 {
            let year = parse_year_digits(&text[..4])?;
            let month = parse_small_u32(&text[4..6], 2, 2)?;
            let day = parse_small_u32(&text[6..], 2, 2)?;
            return DateParts::from_parts(year, month, day, lenient_day);
        }
        return Err(failure("expected a date"));
    }
    if let Some(parts) = text.split_once('/') {
        let mut fields = text.split('/');
        let first = fields.next().unwrap_or("");
        let second = fields.next().unwrap_or("");
        let third = fields.next().unwrap_or("");
        if fields.next().is_some() || parts.1.is_empty() {
            return Err(failure("expected a date"));
        }
        let (year_text, month_text, day_text) = if first.len() >= 4 {
            (first, second, third)
        } else {
            (third, first, second)
        };
        let year = parse_year_digits(year_text)?;
        let month = parse_small_u32(month_text, 1, 2)?;
        let day = parse_small_u32(day_text, 1, 2)?;
        return DateParts::from_parts(year, month, day, lenient_day);
    }
    let dash_fields: Vec<&str> = text.split('-').collect();
    if dash_fields.len() == 3 {
        let year = parse_year_digits(dash_fields[0])?;
        let month = parse_small_u32(dash_fields[1], 1, 2)?;
        let day = parse_small_u32(dash_fields[2], 1, 2)?;
        return DateParts::from_parts(year, month, day, lenient_day);
    }
    let normalized = text.replace(',', " ");
    let tokens: Vec<&str> = normalized.split_whitespace().collect();
    if tokens.len() == 3 {
        if let Some(month) = month_from_name(tokens[0]) {
            let day = parse_small_u32(tokens[1], 1, 2)?;
            let year = parse_year_digits(tokens[2])?;
            return DateParts::from_parts(year, month, day, lenient_day);
        }
    }
    Err(failure("expected a date"))
}

#[derive(Clone, Debug)]
struct TimeParts {
    hour: u32,
    minute: u32,
    second: u32,
    fraction: String,
}

fn parse_time_core(text: &str) -> Result<TimeParts, String> {
    let (clock, fraction) = match text.find(|ch| ch == '.' || ch == ',') {
        Some(index) => {
            let fraction = &text[index + 1..];
            if !digits_only(fraction) {
                return Err(failure("fraction has no digits"));
            }
            (&text[..index], fraction.to_owned())
        }
        None => (text, String::new()),
    };
    let fields: Vec<&str> = clock.split(':').collect();
    if fields.len() != 2 && fields.len() != 3 {
        return Err(failure("expected an ISO time HH:MM:SS"));
    }
    if !digits_only(fields[0]) || !digits_only(fields[1]) || fields[0].len() > 3 {
        return Err(failure("expected an ISO time HH:MM:SS"));
    }
    let hour = parse_small_u32(fields[0], 1, 3)?;
    let minute = parse_small_u32(fields[1], 1, 2)?;
    let second = if fields.len() == 3 {
        parse_small_u32(fields[2], 1, 2)?
    } else {
        0
    };
    Ok(TimeParts {
        hour,
        minute,
        second,
        fraction,
    })
}

/// Splits a trailing signed offset: `+HH:MM`, `-HH:MM`, `+H:MM` or `-H:MM`.
fn split_signed_offset(text: &str) -> Option<(&str, bool, u32, u32)> {
    let bytes = text.as_bytes();
    let len = bytes.len();
    for total in [6usize, 5] {
        if len <= total {
            continue;
        }
        let start = len - total;
        let sign = bytes[start];
        if sign != b'+' && sign != b'-' {
            continue;
        }
        let hour_len = total - 4;
        let colon = start + 1 + hour_len;
        if bytes[colon] != b':' {
            continue;
        }
        let hours = &text[start + 1..colon];
        let minutes = &text[colon + 1..];
        if !digits_only(hours) || hours.len() > 2 || minutes.len() != 2 || !digits_only(minutes) {
            continue;
        }
        let Ok(hh) = hours.parse::<u32>() else {
            continue;
        };
        let Ok(mm) = minutes.parse::<u32>() else {
            continue;
        };
        return Some((&text[..start], sign == b'-', hh, mm));
    }
    None
}

/// Ruby `Date::TIMEZONE_RE` suffix: uppercase `Z` or exactly `[+-]\d{2}:\d{2}`.
fn split_date_timezone(text: &str) -> Option<(&str, i32)> {
    if let Some(body) = text.strip_suffix('Z') {
        return Some((body, 0));
    }
    let (body, negative, hours, minutes) = split_signed_offset(text)?;
    if text.len() - body.len() != 6 || hours > 99 || minutes > 99 {
        return None;
    }
    let total = (hours * 60 + minutes) as i32;
    Some((body, if negative { -total } else { total }))
}

fn format_offset_minutes(offset: i32) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let abs = offset.unsigned_abs();
    format!("{sign}{:02}:{:02}", abs / 60, abs % 60)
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

#[derive(Clone, Copy, Debug)]
enum Zone {
    Utc,
    Fixed(i32),
    Local,
}

#[derive(Clone, Debug)]
struct CalendarTime {
    date: DateParts,
    time: TimeParts,
    zone: Zone,
}

fn midnight() -> TimeParts {
    TimeParts {
        hour: 0,
        minute: 0,
        second: 0,
        fraction: String::new(),
    }
}

fn render_datetime_value(date: &DateParts, time: &TimeParts, offset_minutes: i32) -> String {
    let fraction = format_datetime_fraction(&time.fraction);
    let zone = format_offset_minutes(offset_minutes);
    format!(
        "{}T{:02}:{:02}:{:02}{fraction}{zone}",
        date.render(),
        time.hour,
        time.minute,
        time.second
    )
}

/// Ruby `DateTime.parse` semantics for the supported ISO/slash forms.
fn parse_datetime_value(text: &str) -> Result<(DateParts, TimeParts, i32), String> {
    let text = trim_ruby_space(text);
    if text.is_empty() {
        return Err(failure("expected a date and time"));
    }
    let separator = text
        .char_indices()
        .find(|(_, ch)| matches!(ch, 'T' | 't' | ' '));
    if let Some((index, _)) = separator {
        let date = parse_date_parts(&text[..index], false)?;
        let time_text = &text[index + 1..];
        let mut offset = 0i32;
        let mut body = time_text;
        if let Some(stripped) = time_text
            .strip_suffix('Z')
            .or_else(|| time_text.strip_suffix('z'))
        {
            body = stripped;
        } else if let Some((prefix, negative, hours, minutes)) = split_signed_offset(time_text) {
            body = prefix;
            if hours <= 23 && minutes <= 59 {
                let total = (hours * 60 + minutes) as i32;
                offset = if negative { -total } else { total };
            }
        }
        let mut time = parse_time_core(body)?;
        if time.minute > 59 || time.second > 59 {
            return Err(failure("time is out of range"));
        }
        let carry_days = i64::from(time.hour / 24);
        time.hour %= 24;
        let date = date.add_days(carry_days)?;
        return Ok((date, time, offset));
    }
    if let Some(body) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
        let date = parse_date_parts(body, false)?;
        return Ok((date, midnight(), 0));
    }
    if let Some((body, _negative, hours, minutes)) = split_signed_offset(text) {
        if let Ok(date) = parse_date_parts(body, false) {
            let mut time = TimeParts {
                hour: hours,
                minute: minutes,
                second: 0,
                fraction: String::new(),
            };
            let mut carry = i64::from(time.hour / 24);
            time.hour %= 24;
            carry += i64::from(time.minute / 60);
            time.minute %= 60;
            let date = date.add_days(carry)?;
            return Ok((date, time, 0));
        }
    }
    let date = parse_date_parts(text, false)?;
    Ok((date, midnight(), 0))
}

/// Ruby `Time.parse` semantics: lenient day normalization, local-time
/// fallback (recorded under UTC), and the Z / fixed-offset distinction.
fn parse_time_value(text: &str) -> Result<CalendarTime, String> {
    let text = trim_ruby_space(text);
    if text.is_empty() {
        return Err(failure("expected a time"));
    }
    let separator = text
        .char_indices()
        .find(|(_, ch)| matches!(ch, 'T' | 't' | ' '));
    if let Some((index, _)) = separator {
        let date = parse_date_parts(&text[..index], true)?;
        let time_text = &text[index + 1..];
        let mut body = time_text;
        let mut zone = Zone::Local;
        if let Some(stripped) = time_text
            .strip_suffix('Z')
            .or_else(|| time_text.strip_suffix('z'))
        {
            body = stripped;
            zone = Zone::Utc;
        } else if let Some((prefix, negative, hours, minutes)) = split_signed_offset(time_text) {
            body = prefix;
            let total = (hours * 60 + minutes) as i32;
            if total >= 1440 {
                return Err(failure("timezone offset is out of range"));
            }
            if total == 0 && negative {
                zone = Zone::Utc;
            } else if total == 0 {
                zone = Zone::Fixed(0);
            } else {
                zone = Zone::Fixed(if negative { -total } else { total });
            }
        }
        let mut time = parse_time_core(body)?;
        if time.hour > 24 || time.minute > 59 || time.second > 60 {
            return Err(failure("time is out of range"));
        }
        if time.hour == 24 && (time.minute != 0 || time.second != 0) {
            return Err(failure("time is out of range"));
        }
        let mut carry_days = i64::from(time.hour / 24);
        time.hour %= 24;
        if time.second == 60 {
            time.second = 0;
            time.minute += 1;
            if time.minute == 60 {
                time.minute = 0;
                time.hour += 1;
            }
        }
        if time.hour >= 24 {
            carry_days += i64::from(time.hour / 24);
            time.hour %= 24;
        }
        let date = date.add_days(carry_days)?;
        return Ok(CalendarTime { date, time, zone });
    }
    if let Some(body) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
        let date = parse_date_parts(body, true)?;
        return Ok(CalendarTime {
            date,
            time: midnight(),
            zone: Zone::Local,
        });
    }
    if let Some((body, _negative, hours, minutes)) = split_signed_offset(text) {
        if let Ok(date) = parse_date_parts(body, true) {
            let mut time = TimeParts {
                hour: hours,
                minute: minutes,
                second: 0,
                fraction: String::new(),
            };
            if time.minute > 59 {
                return Err(failure("time is out of range"));
            }
            let carry = i64::from(time.hour / 24);
            time.hour %= 24;
            let date = date.add_days(carry)?;
            return Ok(CalendarTime {
                date,
                time,
                zone: Zone::Local,
            });
        }
    }
    let date = parse_date_parts(text, true)?;
    Ok(CalendarTime {
        date,
        time: midnight(),
        zone: Zone::Local,
    })
}

fn render_time_value(value: &CalendarTime) -> String {
    let utc = matches!(value.zone, Zone::Utc);
    let fraction = format_time_fraction(&value.time.fraction, utc);
    let zone = match value.zone {
        Zone::Utc => "Z".to_owned(),
        Zone::Fixed(minutes) => format_offset_minutes(minutes),
        Zone::Local => format_offset_minutes(0),
    };
    format!(
        "{}T{:02}:{:02}:{:02}{fraction}{zone}",
        value.date.render(),
        value.time.hour,
        value.time.minute,
        value.time.second
    )
}

fn parse_date_only_for_date_type(text: &str) -> Result<DateParts, String> {
    if let Ok(date) = parse_date_parts(text, false) {
        return Ok(date);
    }
    if let Some((index, _)) = text.char_indices().find(|(_, ch)| matches!(ch, 'T' | 't')) {
        if let Ok(date) = parse_date_parts(&text[..index], false) {
            return Ok(date);
        }
    }
    if let Some((date_text, _)) = text.split_once(' ') {
        if let Ok(date) = parse_date_parts(date_text, false) {
            return Ok(date);
        }
    }
    Err(failure("expected a date"))
}

pub fn canonical_date(text: &str) -> Result<String, String> {
    let text = trim_ruby_space(text);
    if let Some((body, offset)) = split_date_timezone(text) {
        if body.contains(':') {
            let (date, time, offset) = parse_datetime_value(text)?;
            return Ok(render_datetime_value(&date, &time, offset));
        }
        let date = parse_date_parts(body, false)?;
        return Ok(render_datetime_value(&date, &midnight(), offset));
    }
    let date = parse_date_only_for_date_type(text)?;
    Ok(date.render())
}

pub fn canonical_date_with_timezone(text: &str) -> Result<String, String> {
    canonical_date(text)
}

pub fn canonical_datetime(text: &str, _require_zone: bool) -> Result<String, String> {
    let (date, time, offset) = parse_datetime_value(text)?;
    Ok(render_datetime_value(&date, &time, offset))
}

fn looks_like_time_only(text: &str) -> bool {
    let Some(colon) = text.find(':') else {
        return false;
    };
    let prefix = &text[..colon];
    !prefix.is_empty() && prefix.len() <= 2 && digits_only(prefix)
}

pub fn canonical_time(text: &str) -> Result<String, String> {
    let text = trim_ruby_space(text);
    if looks_like_time_only(text) {
        return Ok(text.to_owned());
    }
    Ok(render_time_value(&parse_time_value(text)?))
}

pub fn canonical_time_without_date(text: &str) -> Result<String, String> {
    let text = trim_ruby_space(text);
    let value = if looks_like_time_only(text) {
        let Some(colon) = text.find(':') else {
            return Err(failure("expected a time"));
        };
        let hour_text = &text[..colon];
        let hour: u32 = hour_text
            .parse()
            .map_err(|_| failure("time is out of range"))?;
        if hour >= 24 {
            return Err(failure("time is out of range"));
        }
        let mut body = text;
        let mut zone_valid = true;
        if let Some(stripped) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
            body = stripped;
        } else if let Some((prefix, negative, hours, minutes)) = split_signed_offset(text) {
            body = prefix;
            let total = (hours * 60 + minutes) as i32;
            zone_valid = total < 1440;
            let _ = negative;
        }
        if !zone_valid {
            return Err(failure("timezone offset is out of range"));
        }
        let time = parse_time_core(body)?;
        if time.minute > 59 || time.second > 60 || time.hour >= 24 {
            return Err(failure("time is out of range"));
        }
        CalendarTime {
            date: DateParts {
                year: 1,
                month: 1,
                day: 1,
            },
            time,
            zone: Zone::Local,
        }
    } else {
        parse_time_value(text)?
    };
    let mut hour = value.time.hour;
    let mut minute = value.time.minute;
    let mut second = value.time.second;
    if second == 60 {
        second = 0;
        minute += 1;
        if minute == 60 {
            minute = 0;
            hour += 1;
        }
    }
    if hour >= 24 {
        hour %= 24;
    }
    if hour > 23 || minute > 59 || second > 59 {
        return Err(failure("time is out of range"));
    }
    Ok(format!("{hour:02}:{minute:02}:{second:02}"))
}

fn take_digits(text: &str) -> (&str, &str) {
    let index = text
        .bytes()
        .position(|byte| !ascii_digit(byte))
        .unwrap_or(text.len());
    (&text[..index], &text[index..])
}

fn strip_component<'a>(text: &'a str, marker: char) -> Option<&'a str> {
    let (digits, after) = take_digits(text);
    if digits.is_empty() {
        return None;
    }
    after.strip_prefix(marker)
}

fn valid_opt_seconds(rest: &str) -> bool {
    if rest.is_empty() {
        return true;
    }
    let (digits, after) = take_digits(rest);
    if digits.is_empty() {
        return false;
    }
    let after = if let Some(fraction) = after.strip_prefix('.') {
        let (digits, after) = take_digits(fraction);
        if digits.is_empty() {
            return false;
        }
        after
    } else {
        after
    };
    after.strip_prefix('S').is_some_and(|tail| tail.is_empty())
}

fn valid_opt_minutes_then_seconds(rest: &str) -> bool {
    let (digits, after) = take_digits(rest);
    if !digits.is_empty() {
        if let Some(after_marker) = after.strip_prefix('M') {
            return valid_opt_seconds(after_marker);
        }
    }
    valid_opt_seconds(rest)
}

fn valid_elapsed_time(text: &str) -> bool {
    let (digits, after) = take_digits(text);
    if digits.is_empty() {
        return false;
    }
    if let Some(rest) = after.strip_prefix('H') {
        return valid_opt_minutes_then_seconds(rest);
    }
    if let Some(rest) = after.strip_prefix('M') {
        return valid_opt_seconds(rest);
    }
    if let Some(fraction) = after.strip_prefix('.') {
        let (digits, after) = take_digits(fraction);
        if digits.is_empty() {
            return false;
        }
        return after.strip_prefix('S').is_some_and(|tail| tail.is_empty());
    }
    after.strip_prefix('S').is_some_and(|tail| tail.is_empty())
}

/// Ruby `Duration.valid_duration?`: `P[nY][nM][nD][T[nH][nM][nS]]`.
pub fn valid_duration(text: &str) -> bool {
    let Some(rest) = text.strip_prefix('P') else {
        return false;
    };
    let (date_part, time_part) = match rest.split_once('T') {
        Some((date, time)) => (date, Some(time)),
        None => (rest, None),
    };
    let mut remaining = date_part;
    if let Some(rest) = strip_component(remaining, 'Y') {
        remaining = rest;
    }
    if let Some(rest) = strip_component(remaining, 'M') {
        remaining = rest;
    }
    if let Some(rest) = strip_component(remaining, 'D') {
        remaining = rest;
    }
    if !remaining.is_empty() {
        return false;
    }
    if let Some(time) = time_part {
        let mut remaining = time;
        if let Some(rest) = strip_component(remaining, 'H') {
            remaining = rest;
        }
        if let Some(rest) = strip_component(remaining, 'M') {
            remaining = rest;
        }
        if !remaining.is_empty() {
            let (digits, after) = take_digits(remaining);
            if digits.is_empty() {
                return false;
            }
            let after = if let Some(fraction) = after.strip_prefix('.') {
                let (digits, after) = take_digits(fraction);
                if digits.is_empty() {
                    return false;
                }
                after
            } else {
                after
            };
            let Some(tail) = after.strip_prefix('S') else {
                return false;
            };
            if !tail.is_empty() {
                return false;
            }
        }
    }
    true
}

/// Ruby `DayTimeDuration::PATTERN`.
pub fn valid_day_time_duration(text: &str) -> bool {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let Some(rest) = rest.strip_prefix('P') else {
        return false;
    };
    if let Some((date, time)) = rest.split_once('T') {
        if date.is_empty() {
            return valid_elapsed_time(time);
        }
        let Some(days) = date.strip_suffix('D') else {
            return false;
        };
        if !digits_only(days) {
            return false;
        }
        valid_elapsed_time(time)
    } else {
        let Some(days) = rest.strip_suffix('D') else {
            return false;
        };
        digits_only(days)
    }
}

/// Ruby `YearMonthDuration::PATTERN`.
pub fn valid_year_month_duration(text: &str) -> bool {
    let rest = text.strip_prefix('-').unwrap_or(text);
    let Some(rest) = rest.strip_prefix('P') else {
        return false;
    };
    let (digits, after) = take_digits(rest);
    if digits.is_empty() {
        return false;
    }
    if let Some(rest) = after.strip_prefix('Y') {
        if rest.is_empty() {
            return true;
        }
        let (digits, after) = take_digits(rest);
        if digits.is_empty() {
            return false;
        }
        return after.strip_prefix('M').is_some_and(|tail| tail.is_empty());
    }
    after.strip_prefix('M').is_some_and(|tail| tail.is_empty())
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

fn has_date_timezone_suffix(text: &str) -> bool {
    if text.ends_with('Z') {
        return true;
    }
    let bytes = text.as_bytes();
    if bytes.len() < 6 {
        return false;
    }
    let tail = &bytes[bytes.len() - 6..];
    (tail[0] == b'+' || tail[0] == b'-')
        && tail[3] == b':'
        && tail[1..3].iter().all(|b| ascii_digit(*b))
        && tail[4..6].iter().all(|b| ascii_digit(*b))
}

pub fn valid_date_with_timezone(text: &str) -> bool {
    has_date_timezone_suffix(text)
}

pub fn valid_date_time_with_timezone(text: &str) -> bool {
    has_date_timezone_suffix(text)
}

pub fn valid_uri_reference(text: &str) -> bool {
    valid_trimmed_text(text)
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

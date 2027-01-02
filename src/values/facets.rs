//! Runtime helpers for named value types and their restriction facets.
//!
//! The declarations carry the same facet vocabulary Ruby's
//! `ValueDeclarations` / `RestrictionValidation` accept.  Generated models and
//! the format codecs call these helpers so the runtime rules live in one place:
//!
//! * `white_space` normalization is applied at cast time (before validation).
//! * `pattern`, `length`/`min_length`/`max_length`, digit facets, ordered
//!   bounds and enumeration are checked lazily by model validation, matching
//!   Ruby's `validate` phase.
//! * Exact decimal values cross the portable boundary as strings; Ruby-native
//!   JSON uses `BigDecimal#to_s` spelling (`0.12345e3`) and YAML uses the
//!   fixed `to_s("F")` spelling.  Both conversions here are exact string
//!   transformations with no binary floating-point bridge.

use crate::contracts::BuiltinType;
use crate::values::lexical;
use crate::values::{is_exact_decimal, is_exact_integer, render_decimal};
use num_bigint::BigInt;
use num_rational::BigRational;
use num_traits::{FromPrimitive, One, Zero};
use regex::Regex;
use std::cmp::Ordering;
use std::str::FromStr;
use std::sync::OnceLock;

/// Ruby `String#strip` whitespace set after the `tr("\t\n\r", " ")` pass.
fn ruby_strip_char(c: char) -> bool {
    matches!(c, '\0' | '\t' | '\n' | '\u{000b}' | '\u{000c}' | '\r' | ' ')
}

/// Cast-time xs:whiteSpace normalization matching Ruby `Type::String.cast`:
/// `replace` maps tab/newline/carriage-return to a space; `collapse` also
/// squeezes runs of spaces and strips the edges.  `preserve` is the identity.
pub fn normalize_white_space(text: &str, mode: &str) -> String {
    let replaced: String = match mode {
        "preserve" => return text.to_owned(),
        _ => text
            .chars()
            .map(|c| match c {
                '\t' | '\n' | '\r' => ' ',
                other => other,
            })
            .collect(),
    };
    if mode == "collapse" {
        let mut squeezed = String::with_capacity(replaced.len());
        let mut previous_space = false;
        for c in replaced.chars() {
            if c == ' ' {
                if !previous_space {
                    squeezed.push(c);
                }
                previous_space = true;
            } else {
                previous_space = false;
                squeezed.push(c);
            }
        }
        squeezed.trim_matches(ruby_strip_char).to_owned()
    } else {
        replaced
    }
}

/// A pattern that Ruby's Onigmo engine accepts but the portable Rust regex
/// subset cannot express with identical matching semantics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatternRefusal {
    /// Stable name of the unsupported construct (for example `lookahead`).
    pub construct: &'static str,
    /// The offending source fragment or engine diagnostic.
    pub detail: String,
}

impl std::fmt::Display for PatternRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.construct, self.detail)
    }
}

fn refusal_error(construct: &'static str, detail: impl Into<String>) -> PatternRefusal {
    PatternRefusal {
        construct,
        detail: detail.into(),
    }
}

/// Ruby POSIX bracket classes and their matching Rust Unicode definitions.
/// Onigmo's POSIX classes are Unicode-aware (`[[:alpha:]]` matches `é`), while
/// Rust's `[[:alpha:]]` is ASCII-only, so bracket tokens are rewritten.
fn ruby_posix_content(name: &str) -> Option<&'static str> {
    Some(match name {
        "alnum" => r"\p{Alphabetic}\p{Nd}",
        "alpha" => r"\p{Alphabetic}",
        "ascii" => r"\x00-\x7F",
        "blank" => r"\p{Zs}\t",
        "cntrl" => r"\p{Cc}",
        "digit" => r"\p{Nd}",
        "graph" => r"[\P{Cc}&&\P{Cn}&&\P{White_Space}]",
        "lower" => r"\p{Lowercase}",
        "print" => r"[\P{Cc}&&\P{Cn}]",
        "punct" => r"\p{P}\x21-\x2F\x3A-\x40\x5B-\x60\x7B-\x7E",
        "space" => r"\p{White_Space}",
        "upper" => r"\p{Uppercase}",
        "word" => r"\w",
        "xdigit" => r"0-9A-Fa-f",
        _ => return None,
    })
}

fn translate_ruby_property(
    chars: &[char],
    kind: char,
    index: usize,
    in_class: bool,
) -> Result<(String, usize), PatternRefusal> {
    let len = chars.len();
    let mut i = index;
    let mut name = String::new();
    if i < len && chars[i] == '{' {
        i += 1;
        while i < len && chars[i] != '}' {
            name.push(chars[i]);
            i += 1;
        }
        if i >= len {
            return Err(refusal_error(
                "unterminated property escape",
                format!("\\{kind}{{"),
            ));
        }
        i += 1;
    } else if i < len {
        name.push(chars[i]);
        i += 1;
    } else {
        return Err(refusal_error("empty property escape", format!("\\{kind}")));
    }
    let (negated_name, base_name) = match name.strip_prefix('^') {
        Some(rest) => (true, rest),
        None => (false, name.as_str()),
    };
    let negated = (kind == 'P') ^ negated_name;
    if let Some(content) = ruby_posix_content(&base_name.to_ascii_lowercase()) {
        let text = if negated {
            format!("[^{content}]")
        } else if in_class {
            content.to_owned()
        } else {
            format!("[{content}]")
        };
        return Ok((text, i));
    }
    let prefix = if negated { 'P' } else { 'p' };
    Ok((format!("\\{prefix}{{{base_name}}}"), i))
}

fn translate_ruby_escape(
    chars: &[char],
    index: usize,
    in_class: bool,
) -> Result<(String, usize), PatternRefusal> {
    let len = chars.len();
    if index >= len {
        return Err(refusal_error("trailing backslash", "\\"));
    }
    let c = chars[index];
    let next = index + 1;
    let text =
        |value: &str| -> Result<(String, usize), PatternRefusal> { Ok((value.to_owned(), next)) };
    match c {
        'A' if !in_class => text(r"\A"),
        'z' if !in_class => text(r"\z"),
        'b' if in_class => text(r"\x08"),
        'b' | 'B' if !in_class => text(if c == 'b' { r"\b" } else { r"\B" }),
        'Z' if !in_class => {
            let closes = next >= len || matches!(chars[next], '|' | ')');
            if closes {
                Ok(("(?:\\n?\\z)".to_owned(), next))
            } else {
                Err(refusal_error("\\Z anchor followed by a token", "\\Z"))
            }
        }
        'd' => text(if in_class { "0-9" } else { "[0-9]" }),
        'D' => text("[^0-9]"),
        'w' => text(if in_class {
            "A-Za-z0-9_"
        } else {
            "[A-Za-z0-9_]"
        }),
        'W' => text("[^A-Za-z0-9_]"),
        's' => text(if in_class {
            r" \t\r\n\f\v"
        } else {
            r"[ \t\r\n\f\v]"
        }),
        'S' => text(r"[^ \t\r\n\f\v]"),
        'h' => text(if in_class { "0-9a-fA-F" } else { "[0-9a-fA-F]" }),
        'H' => text("[^0-9a-fA-F]"),
        'p' | 'P' => translate_ruby_property(chars, c, next, in_class),
        'e' => text(r"\x1B"),
        'a' | 'f' | 't' | 'n' | 'r' | 'v' => text(&format!("\\{c}")),
        'c' => {
            if next >= len {
                return Err(refusal_error("incomplete control escape", "\\c"));
            }
            let code = (chars[next] as u32) & 0x1F;
            Ok((format!("\\x{code:02X}"), next + 1))
        }
        '0'..='9' => Err(refusal_error("backreference", format!("\\{c}"))),
        'k' | 'g' => Err(refusal_error("backreference", format!("\\{c}"))),
        'K' => Err(refusal_error("\\K match reset", "\\K")),
        'G' => Err(refusal_error("\\G anchor", "\\G")),
        'R' => Err(refusal_error("\\R linebreak", "\\R")),
        'X' => Err(refusal_error("\\X grapheme cluster", "\\X")),
        'y' | 'Y' => Err(refusal_error("text segment anchor", format!("\\{c}"))),
        'Q' | 'E' => Err(refusal_error("quoted literal span", format!("\\{c}"))),
        'C' | 'M' => Err(refusal_error("meta/control escape", format!("\\{c}"))),
        'x' | 'u' | 'U' => {
            let mut end = next;
            if end < len && chars[end] == '{' {
                while end < len && chars[end] != '}' {
                    end += 1;
                }
                if end < len {
                    end += 1;
                }
            } else {
                let count = match c {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                for _ in 0..count {
                    if end < len && chars[end].is_ascii_hexdigit() {
                        end += 1;
                    } else {
                        break;
                    }
                }
            }
            Ok((chars[index - 1..end].iter().collect(), end))
        }
        other if other.is_ascii_alphanumeric() => {
            Err(refusal_error("escape sequence", format!("\\{other}")))
        }
        other if other == '<' || other == '>' => Ok((other.to_string(), next)),
        other => Ok((format!("\\{other}"), next)),
    }
}

fn translate_ruby_group(chars: &[char], start: usize) -> Result<(String, usize), PatternRefusal> {
    let len = chars.len();
    if start + 1 >= len || chars[start + 1] != '?' {
        return Ok(("(".to_owned(), start + 1));
    }
    if start + 2 >= len {
        return Err(refusal_error("incomplete group option", "(?"));
    }
    let kind = chars[start + 2];
    match kind {
        ':' => Ok(("(?:".to_owned(), start + 3)),
        '=' => Err(refusal_error("lookahead", "(?=")),
        '!' => Err(refusal_error("lookahead", "(?!")),
        '>' => Err(refusal_error("atomic group", "(?>")),
        '(' => Err(refusal_error("conditional group", "(?(")),
        '~' => Err(refusal_error("absent operator", "(?~")),
        '#' => {
            let mut i = start + 3;
            while i < len {
                if chars[i] == '\\' {
                    i += 2;
                    continue;
                }
                if chars[i] == ')' {
                    return Ok((String::new(), i + 1));
                }
                i += 1;
            }
            Err(refusal_error("unterminated comment group", "(?#"))
        }
        '<' => {
            if start + 3 < len && matches!(chars[start + 3], '=' | '!') {
                return Err(refusal_error(
                    "lookbehind",
                    format!("(?<{}", chars[start + 3]),
                ));
            }
            Ok(("(?<".to_owned(), start + 3))
        }
        '\'' => {
            let mut i = start + 3;
            let mut name = String::new();
            while i < len && chars[i] != '\'' {
                name.push(chars[i]);
                i += 1;
            }
            if i >= len || name.is_empty() {
                return Err(refusal_error("named group", "(?'"));
            }
            Ok((format!("(?P<{name}>"), i + 1))
        }
        'P' => Err(refusal_error("group option", "(?P")),
        _ => {
            // Ruby inline options: i (case-insensitive), x (extended), m
            // (dot matches newline; Rust spells this `s`).
            let mut i = start + 2;
            let mut flags = String::new();
            let mut negative = false;
            let terminator;
            loop {
                if i >= len {
                    return Err(refusal_error("unterminated group option", "(?"));
                }
                let ch = chars[i];
                match ch {
                    'i' | 'x' => flags.push(ch),
                    'm' => flags.push('s'),
                    '-' => {
                        if negative {
                            return Err(refusal_error("group option", "(?-"));
                        }
                        negative = true;
                        flags.push('-');
                    }
                    ':' | ')' => {
                        terminator = ch;
                        i += 1;
                        break;
                    }
                    'o' | 'u' | 'e' | 's' | 'n' | 'a' | 'd' => {
                        return Err(refusal_error("encoding/option flag", format!("(?{ch}")))
                    }
                    other => return Err(refusal_error("group option", format!("(?{other}"))),
                }
                i += 1;
            }
            if flags.is_empty() || flags == "-" {
                return Err(refusal_error(
                    "empty group option",
                    format!("(?{terminator}"),
                ));
            }
            Ok((format!("(?{flags}{terminator}"), i))
        }
    }
}

fn translate_ruby_brace(
    chars: &[char],
    start: usize,
) -> Option<Result<(String, usize), PatternRefusal>> {
    let len = chars.len();
    let mut i = start + 1;
    let first_start = i;
    while i < len && chars[i].is_ascii_digit() {
        i += 1;
    }
    if i == first_start {
        return None;
    }
    if i < len && chars[i] == ',' {
        i += 1;
        while i < len && chars[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i >= len || chars[i] != '}' {
        return None;
    }
    let mut out: String = chars[start..=i].iter().collect();
    i += 1;
    if i < len && chars[i] == '?' {
        out.push('?');
        i += 1;
    } else if i < len && chars[i] == '+' {
        return Some(Err(refusal_error(
            "possessive quantifier",
            format!("{out}+"),
        )));
    }
    Some(Ok((out, i)))
}

/// Translate a Ruby/Onigmo pattern into the Rust regex subset with identical
/// semantics: ASCII `\d`/`\w`/`\s` (Ruby's Perl classes are ASCII-only),
/// Unicode-aware POSIX brackets, line-boundary `^`/`$`, `\h`, `\Z`, Ruby
/// inline options (`m` means dot-all), and named groups. Constructs the Rust
/// engine cannot express are refused by name.
fn translate_ruby_pattern(pattern: &str) -> Result<String, PatternRefusal> {
    let chars: Vec<char> = pattern.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(pattern.len() + 12);
    // Ruby `^` and `$` always match line boundaries; Rust needs multi-line
    // mode for that, and `\A`/`\z` remain strict haystack anchors.
    out.push_str("(?m:");
    let mut i = 0usize;
    let mut in_class = false;
    let mut class_depth = 0usize;
    while i < len {
        let c = chars[i];
        if in_class {
            match c {
                '\\' => {
                    let (text, next) = translate_ruby_escape(&chars, i + 1, true)?;
                    out.push_str(&text);
                    i = next;
                }
                '[' => {
                    if i + 1 < len && chars[i + 1] == ':' {
                        let start = i + 2;
                        let mut end = start;
                        while end + 1 < len && !(chars[end] == ':' && chars[end + 1] == ']') {
                            end += 1;
                        }
                        if end + 1 >= len {
                            return Err(refusal_error("unterminated POSIX bracket class", "[:"));
                        }
                        let body: String = chars[start..end].iter().collect();
                        let (negated, name) = match body.strip_prefix('^') {
                            Some(rest) => (true, rest),
                            None => (false, body.as_str()),
                        };
                        let content =
                            ruby_posix_content(&name.to_ascii_lowercase()).ok_or_else(|| {
                                refusal_error("POSIX bracket class", format!("[:{body}:]"))
                            })?;
                        if negated {
                            out.push('[');
                            out.push('^');
                            out.push_str(content);
                            out.push(']');
                        } else {
                            out.push_str(content);
                        }
                        i = end + 2;
                    } else if i + 1 < len && matches!(chars[i + 1], '.' | '=') {
                        return Err(refusal_error(
                            "POSIX collating/equivalence class",
                            format!("[{}", chars[i + 1]),
                        ));
                    } else {
                        class_depth += 1;
                        out.push('[');
                        i += 1;
                    }
                }
                ']' => {
                    if class_depth > 1 {
                        class_depth -= 1;
                    } else {
                        in_class = false;
                    }
                    out.push(']');
                    i += 1;
                }
                '&' if i + 1 < len && chars[i + 1] == '&' => {
                    out.push_str("&&");
                    i += 2;
                }
                other => {
                    out.push(other);
                    i += 1;
                }
            }
            continue;
        }
        match c {
            '\\' => {
                let (text, next) = translate_ruby_escape(&chars, i + 1, false)?;
                out.push_str(&text);
                i = next;
            }
            '[' => {
                in_class = true;
                class_depth = 1;
                out.push('[');
                i += 1;
            }
            '(' => {
                let (text, next) = translate_ruby_group(&chars, i)?;
                out.push_str(&text);
                i = next;
            }
            '*' | '+' | '?' => {
                out.push(c);
                i += 1;
                if i < len && chars[i] == '?' {
                    out.push('?');
                    i += 1;
                } else if i < len && chars[i] == '+' {
                    return Err(refusal_error("possessive quantifier", format!("{c}+")));
                }
            }
            '{' => match translate_ruby_brace(&chars, i) {
                Some(Ok((text, next))) => {
                    out.push_str(&text);
                    i = next;
                }
                Some(Err(error)) => return Err(error),
                None => {
                    out.push('{');
                    i += 1;
                }
            },
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    if in_class {
        return Err(refusal_error(
            "unterminated character class",
            pattern.to_owned(),
        ));
    }
    out.push(')');
    Ok(out)
}

fn compiled_ruby_regex(pattern: &str, anchored: bool) -> Result<Regex, PatternRefusal> {
    let translated = translate_ruby_pattern(pattern)?;
    let source = if anchored {
        format!("\\A(?:{translated})\\z")
    } else {
        translated
    };
    Regex::new(&source).map_err(|error| refusal_error("pattern compilation", error.to_string()))
}

/// Why a Ruby pattern cannot be represented in the portable regex subset, or
/// `None` when it compiles to the same matching behavior as Ruby.
pub fn pattern_refusal(pattern: &str) -> Option<PatternRefusal> {
    compiled_ruby_regex(pattern, false).err()
}

/// Whether an anchored facet pattern compiles in the supported subset.
pub fn pattern_compiles(pattern: &str) -> bool {
    pattern_refusal(pattern).is_none()
}

/// Match a Ruby pattern the way Ruby's `Regexp#match?` does: unanchored.
/// Patterns that cannot be represented never match; declarations check
/// [`pattern_refusal`] first.
pub fn pattern_matches(pattern: &str, text: &str) -> bool {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, Option<Regex>>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let compiled = guard
        .entry(pattern.to_owned())
        .or_insert_with(|| compiled_ruby_regex(pattern, false).ok())
        .clone();
    compiled.is_some_and(|regex| regex.is_match(text))
}

/// Match a Ruby pattern as a full-string match (`\A(?:pattern)\z`), the
/// check Ruby's `ValueDeclarations` applies to declared defaults.
pub fn pattern_full_matches(pattern: &str, text: &str) -> bool {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, Option<Regex>>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()));
    let mut guard = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let compiled = guard
        .entry(pattern.to_owned())
        .or_insert_with(|| compiled_ruby_regex(pattern, true).ok())
        .clone();
    compiled.is_some_and(|regex| regex.is_match(text))
}

/// Parse a Ruby `BigDecimal(...)` lexical value: an optional sign, digits with
/// an optional fraction, and an optional exponent (`e`/`E`, optional sign).
/// This is the extended numeric grammar used for Ruby-native conversion and
/// float bound comparisons; the portable-exact boundary keeps the narrower
/// plain-decimal rule in [`crate::values::is_exact_decimal`].
pub fn parse_decimal_extended(text: &str) -> Option<BigRational> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    // Ruby BigDecimal accepts single `_` separators between digits, a
    // trailing `_` only at the end of an exponent-free integer mantissa
    // (`1_` -> 1.0, but `1_.5` and `1_e2` are invalid).
    fn digits(part: &str, allow_trailing: bool) -> Option<String> {
        let bytes = part.as_bytes();
        let mut out = String::with_capacity(part.len());
        for (index, byte) in bytes.iter().enumerate() {
            if *byte == b'_' {
                let previous = index > 0 && bytes[index - 1].is_ascii_digit();
                let next = if index + 1 == bytes.len() {
                    allow_trailing
                } else {
                    bytes[index + 1].is_ascii_digit()
                };
                if !previous || !next {
                    return None;
                }
            } else if byte.is_ascii_digit() {
                out.push(*byte as char);
            } else {
                return None;
            }
        }
        Some(out)
    }
    let (negative, rest) = match text.as_bytes()[0] {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let (mantissa, exponent) = match rest.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => {
            let (exp_negative, exp_digits) = match exponent.as_bytes().first() {
                Some(b'-') => (true, &exponent[1..]),
                Some(b'+') => (false, &exponent[1..]),
                _ => (false, exponent),
            };
            let exp_clean = digits(exp_digits, false)?;
            if exp_clean.is_empty() || exp_clean.len() > 6 {
                return None;
            }
            let value = exp_clean.parse::<i64>().ok()?;
            let signed = if exp_negative { -value } else { value };
            if signed.abs() > 100_000 {
                return None;
            }
            (mantissa, signed)
        }
        None => (rest, 0),
    };
    let (whole, fraction) = match mantissa.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (mantissa, ""),
    };
    let has_exponent = rest.contains(['e', 'E']);
    let whole = digits(whole, fraction.is_empty() && !has_exponent)?;
    let fraction = digits(fraction, false)?;
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    let digits = format!("{whole}{fraction}");
    let mut numerator = BigInt::from_str(&digits).ok()?;
    if negative {
        numerator = -numerator;
    }
    let scale = fraction.len() as i64 - exponent;
    let (numerator, denominator) = if scale >= 0 {
        (
            numerator,
            BigInt::from(10u8).pow(u32::try_from(scale).ok()?),
        )
    } else {
        (
            numerator * BigInt::from(10u8).pow(u32::try_from(-scale).ok()?),
            BigInt::one(),
        )
    };
    Some(BigRational::new(numerator, denominator))
}

/// Ruby `BigDecimal` special values accepted by `BigDecimal(text)`:
/// `NaN`, `Infinity` (also written `+Infinity`) and `-Infinity`.  Lowercase
/// spellings, `Inf` and explicit precision suffixes are rejected by Ruby.
fn ruby_decimal_special(text: &str) -> Option<&'static str> {
    match text.trim() {
        "NaN" => Some("NaN"),
        "Infinity" | "+Infinity" => Some("Infinity"),
        "-Infinity" => Some("-Infinity"),
        _ => None,
    }
}

/// Ruby `BigDecimal#to_s("F")` spelling: fixed notation with trailing fraction
/// zeros removed but always at least one fraction digit (`0` -> `"0.0"`,
/// `1.2300` -> `"1.23"`, `100.00` -> `"100.0"`, `-0.00` -> `"-0.0"`).
/// Ruby's non-finite `BigDecimal` values keep their `#to_s` spelling
/// (`NaN`, `Infinity`, `-Infinity`) in both `to_s` and `to_s("F")` forms.
pub fn decimal_f_spelling(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if let Some(special) = ruby_decimal_special(trimmed) {
        return Some(special.to_owned());
    }
    let negative = trimmed.starts_with('-');
    let value = parse_decimal_extended(trimmed)?;
    if value.is_zero() {
        return Some(if negative { "-0.0" } else { "0.0" }.to_owned());
    }
    let rendered = render_decimal(&value).ok()?;
    if rendered.contains('.') {
        Some(rendered)
    } else {
        Some(format!("{rendered}.0"))
    }
}

/// Ruby `BigDecimal#to_s` spelling used by Ruby-native JSON output:
/// `0.<significant digits>e<point>` where point is the number of digits before
/// the decimal point (`123.45` -> `"0.12345e3"`, `0.05` -> `"0.5e-1"`,
/// zero -> `"0.0"`/`"-0.0"`).
pub fn ruby_bigdecimal_to_s(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if let Some(special) = ruby_decimal_special(trimmed) {
        return Some(special.to_owned());
    }
    let negative = trimmed.starts_with('-');
    let value = parse_decimal_extended(trimmed)?;
    if value.is_zero() {
        return Some(if negative { "-0.0" } else { "0.0" }.to_owned());
    }
    let fixed = decimal_f_spelling(trimmed)?;
    let unsigned = fixed.trim_start_matches('-');
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let fraction = fraction.trim_end_matches('0');
    let stripped_whole = whole.trim_start_matches('0');
    let sign = if negative { "-" } else { "" };
    if !stripped_whole.is_empty() {
        let mut digits = format!("{stripped_whole}{fraction}");
        while digits.ends_with('0') {
            digits.pop();
        }
        let point = stripped_whole.len();
        Some(format!("{sign}0.{digits}e{point}"))
    } else {
        let leading_zeros = fraction.bytes().take_while(|b| *b == b'0').count();
        let digits = fraction[leading_zeros..].trim_end_matches('0');
        if digits.is_empty() {
            return Some(if negative { "-0.0" } else { "0.0" }.to_owned());
        }
        let point = -(leading_zeros as i64);
        Some(format!("{sign}0.{digits}e{point}"))
    }
}

/// Canonical Ruby `BigDecimal#to_s`/`#inspect` lexeme for a wire number in
/// BigDecimal shape (`0.15e1`, `0.1e-2`). `serde_json` rewrites a bare positive
/// exponent to an explicit `+` (`0.15e+1`), and a caller may pass equivalent
/// trailing fraction zeros; this returns the canonical spelling. The shape
/// never matches a Ruby JSON float spelling, whose exponential mantissa starts
/// with a nonzero digit (`1.0e+15`, `1e-10`), so TOML wire numbers can be
/// classified exactly.
pub fn ruby_bigdecimal_lexeme(text: &str) -> Option<String> {
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (mantissa, exponent) = unsigned.split_once('e')?;
    let fraction = mantissa.strip_prefix("0.")?;
    if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (exp_negative, exp_digits) = match exponent.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, exponent.strip_prefix('+').unwrap_or(exponent)),
    };
    if exp_digits.is_empty() || !exp_digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let fraction = fraction.trim_end_matches('0');
    if fraction.is_empty() {
        return Some(if negative { "-0.0" } else { "0.0" }.to_owned());
    }
    let exp_digits = exp_digits.trim_start_matches('0');
    let exponent = if exp_digits.is_empty() {
        "0".to_owned()
    } else if exp_negative {
        format!("-{exp_digits}")
    } else {
        exp_digits.to_owned()
    };
    let sign = if negative { "-" } else { "" };
    Some(format!("{sign}0.{fraction}e{exponent}"))
}

/// Finite Ruby `BigDecimal#inspect`/`#to_s` spelling for `toml_rb` TOML
/// emission (`1.5` -> `"0.15e1"`), or `None` for the non-finite specials
/// (`NaN`, `Infinity`, `-Infinity`) that `toml_rb` refuses with
/// `Cannot dump BigDecimal to TOML`.
pub fn ruby_bigdecimal_toml_lexeme(text: &str) -> Option<String> {
    let spelled = ruby_bigdecimal_to_s(text)?;
    (!matches!(spelled.as_str(), "NaN" | "Infinity" | "-Infinity")).then_some(spelled)
}

/// Ruby `Float#to_s` for a finite value: the shared shortest round-trip digits
/// with Ruby's signed, minimum two-digit exponent spelling (`1.0e+20`,
/// `1.0e-05`).
pub fn ruby_float_to_s(value: f64) -> String {
    if !value.is_finite() {
        return if value.is_nan() {
            "NaN".into()
        } else if value.is_sign_negative() {
            "-Infinity".into()
        } else {
            "Infinity".into()
        };
    }
    let wire = crate::values::float_wire(value);
    match wire.split_once('e') {
        Some((mantissa, exponent)) => {
            let parsed: i32 = exponent.parse().unwrap_or(0);
            format!("{mantissa}e{parsed:+03}")
        }
        None => wire,
    }
}

/// Ruby `JSON.generate` float spelling (json 3.3.2 `fpconv_dtoa`): shortest
/// round-trip digits laid out by the generator's `emit_digits` rules.
///
/// * Fixed integer form with `.0` when the decimal point sits past the digits
///   and the scientific exponent is below 15 (`1e14` -> `100000000000000.0`).
/// * Fixed fractional form when the decimal point is within six places left
///   of the digits or the scientific exponent is below 10 (`1e-5` -> `0.00001`,
///   `1e-8` -> `0.00000001`, `0.0001` -> `0.0001`).
/// * Scientific otherwise, with an explicit sign and no zero padding
///   (`1e+20`, `1.234567890123456e+15`, `1e-10`).
///
/// Non-finite values do not pass the JSON generator's finite check; this helper
/// reports Ruby's `Float#to_s` spelling for them so callers can build a refusal.
pub fn ruby_json_float(value: f64) -> String {
    if !value.is_finite() {
        return ruby_float_to_s(value);
    }
    let negative = value.is_sign_negative();
    if value == 0.0 {
        return if negative { "-0.0" } else { "0.0" }.into();
    }
    let abs = value.abs();
    let sci = format!("{:e}", abs);
    let (mantissa, exponent) = sci
        .split_once('e')
        .expect("LowerExp always emits an exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let ndigits = digits.len() as i32;
    let decpt: i32 = exponent.parse::<i32>().unwrap_or(0) + 1;
    let k = decpt - ndigits;
    let exp_abs = (k + ndigits - 1).abs();
    let sign = if negative { "-" } else { "" };
    let body = if k >= 0 && exp_abs < 15 {
        format!("{digits}{}.0", "0".repeat(k as usize))
    } else if k < 0 && (k > -7 || exp_abs < 10) {
        if decpt <= 0 {
            format!("0.{}{digits}", "0".repeat(decpt.unsigned_abs() as usize))
        } else {
            let split = decpt as usize;
            format!("{}.{}", &digits[..split], &digits[split..])
        }
    } else {
        let keep = (ndigits as usize).min(18 - usize::from(negative));
        let kept = &digits[..keep];
        let mut out = String::new();
        out.push_str(&kept[..1]);
        if keep > 1 {
            out.push('.');
            out.push_str(&kept[1..]);
        }
        out.push('e');
        let e = decpt - 1;
        out.push(if e < 0 { '-' } else { '+' });
        out.push_str(&e.abs().to_string());
        out
    };
    format!("{sign}{body}")
}

/// Ruby `String#to_f`: parse the leading numeric prefix of `text`
/// (`"abc".to_f == 0.0`, `" 1.5 ".to_f == 1.5`, `"1e400".to_f == Infinity`).
/// Ruby's `rb_cstr_to_dbl` skips leading ASCII whitespace, accepts `_`
/// separators between digits (never doubled or trailing), reads `.` fractions
/// and `e` exponents with the same separator rule, and stops at the first
/// character outside the grammar (`"1,5".to_f == 1.0`).  Overflow yields
/// `Infinity`, underflow `0.0`.
pub fn ruby_string_to_f(text: &str) -> f64 {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() && matches!(bytes[index], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
    {
        index += 1;
    }
    let mut out = String::new();
    let negative = index < bytes.len() && bytes[index] == b'-';
    if index < bytes.len() && matches!(bytes[index], b'+' | b'-') {
        if negative {
            out.push('-');
        }
        index += 1;
    }
    let mut digits = 0usize;
    loop {
        if index < bytes.len() && bytes[index].is_ascii_digit() {
            out.push(bytes[index] as char);
            digits += 1;
            index += 1;
        } else if index + 1 < bytes.len()
            && bytes[index] == b'_'
            && bytes[index + 1].is_ascii_digit()
            && digits > 0
        {
            index += 1;
        } else {
            break;
        }
    }
    if index < bytes.len() && bytes[index] == b'.' {
        let mut probe = index + 1;
        let mut fraction = String::new();
        let mut fraction_digits = 0usize;
        loop {
            if probe < bytes.len() && bytes[probe].is_ascii_digit() {
                fraction.push(bytes[probe] as char);
                fraction_digits += 1;
                probe += 1;
            } else if probe + 1 < bytes.len()
                && bytes[probe] == b'_'
                && bytes[probe + 1].is_ascii_digit()
                && fraction_digits > 0
            {
                probe += 1;
            } else {
                break;
            }
        }
        if fraction_digits > 0 {
            out.push('.');
            out.push_str(&fraction);
            digits += fraction_digits;
            index = probe;
        }
    }
    if digits == 0 {
        return 0.0;
    }
    if index < bytes.len() && matches!(bytes[index], b'e' | b'E') {
        let mut probe = index + 1;
        let mut exponent = String::new();
        if probe < bytes.len() && matches!(bytes[probe], b'+' | b'-') {
            exponent.push(bytes[probe] as char);
            probe += 1;
        }
        let mut exponent_digits = 0usize;
        loop {
            if probe < bytes.len() && bytes[probe].is_ascii_digit() {
                exponent.push(bytes[probe] as char);
                exponent_digits += 1;
                probe += 1;
            } else if probe + 1 < bytes.len()
                && bytes[probe] == b'_'
                && bytes[probe + 1].is_ascii_digit()
                && exponent_digits > 0
            {
                probe += 1;
            } else {
                break;
            }
        }
        if exponent_digits > 0 {
            out.push('e');
            out.push_str(&exponent);
        }
    }
    if out.starts_with('.') {
        out.insert(0, '0');
    } else if out.starts_with("-.") {
        out.insert(1, '0');
    }
    out.parse::<f64>().unwrap_or(0.0)
}

/// Ruby `Integer` encoding of a stored exact integer string for a Ruby-native
/// JSON number.  Plain decimal digits stay arbitrary precision (the JSON
/// parser's Integer has no float round trip); leading-zero octal and
/// float/exponent spellings follow Ruby's cast grammar.
pub fn ruby_integer_encode_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    if let Ok(value) = BigInt::from_str(trimmed) {
        return Some(value.to_string());
    }
    ruby_integer_cast(trimmed)
}

/// Ruby's JSON writer resolves the serialized text of a wrapped `Type::Value`
/// subclass as JSON data when it is valid JSON (lutaml#1394); non-JSON text
/// stays a string.
pub fn ruby_json_text_value(text: &str) -> Option<serde_json::Value> {
    serde_json::from_str::<serde_json::Value>(text).ok()
}

/// Ruby `Type::Hash.cast` text-node normalization (`normalize_hash` /
/// `normalize_value` in `type/hash.rb`): an object whose only key is `"text"`
/// with a string value collapses to that string, recursively through nested
/// hash values.  Arrays and every other shape pass through verbatim, and the
/// `"elements"` unwrap belongs to XML `MappingHash` values on the XML lane.
pub fn ruby_hash_normalize(value: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    fn normalize(value: &Value) -> Value {
        match value {
            Value::Object(map) => {
                if map.len() == 1 {
                    if let Some(Value::String(text)) = map.get("text") {
                        return Value::String(text.clone());
                    }
                }
                Value::Object(
                    map.iter()
                        .map(|(key, item)| (key.clone(), normalize(item)))
                        .collect(),
                )
            }
            other => other.clone(),
        }
    }
    normalize(value)
}

/// Ruby `Array#to_h` / object normalization for the builtin `hash` value.
/// Arrays convert through `Array#to_h` first; both shapes then run the Ruby
/// text-node normalization (so `{"a" => {"text" => "hi"}}` becomes
/// `{"a" => "hi"}` and a root `{"text" => "hi"}` becomes the String `"hi"`).
pub fn ruby_hash_value(value: &serde_json::Value) -> Option<serde_json::Value> {
    use serde_json::Value;
    let hash = match value {
        Value::Object(_) => value.clone(),
        Value::Array(items) => {
            let mut map = serde_json::Map::new();
            for item in items {
                let Value::Array(pair) = item else {
                    return None;
                };
                if pair.len() != 2 {
                    return None;
                }
                let key = match &pair[0] {
                    Value::String(text) => text.clone(),
                    other => ruby_to_s(other),
                };
                map.insert(key, pair[1].clone());
            }
            Value::Object(map)
        }
        _ => return None,
    };
    Some(ruby_hash_normalize(&hash))
}

/// Ruby `Boolean.cast` for a scalar JSON value.  Values outside the
/// truthy/falsey lexical sets stay their original type in Ruby and cannot be
/// represented by a typed Rust `bool`, so they are reported as an error
/// carrying the `type.boolean.host-value` boundary clause.
pub fn ruby_boolean_value(value: &serde_json::Value) -> Result<bool, String> {
    use serde_json::Value;
    let boundary = |detail: &str| {
        format!(
            "refused clause type.boolean.host-value: {detail}: Ruby Boolean.cast keeps the original value outside the truthy/falsey sets and a typed Rust bool cannot hold it"
        )
    };
    match value {
        Value::Bool(flag) => Ok(*flag),
        Value::String(text) => {
            let lowered = text.to_ascii_lowercase();
            match lowered.as_str() {
                "true" | "t" | "yes" | "y" | "1" => Ok(true),
                "false" | "f" | "no" | "n" | "0" => Ok(false),
                _ => Err(boundary("boolean lexical value is not truthy or falsey")),
            }
        }
        Value::Number(number) => {
            let spelling = number.to_string();
            if spelling.contains(['.', 'e', 'E']) {
                return Err(boundary("non-integer numeric value"));
            }
            match canonical_integer_text(&spelling).as_deref() {
                Some("1") => Ok(true),
                Some("0") => Ok(false),
                _ => Err(boundary("numeric value is not 0 or 1")),
            }
        }
        _ => Err(boundary("boolean cast requires a scalar value")),
    }
}

/// Unwrap a Ruby `:name:` symbol spelling to its bare name.  An empty symbol
/// string casts to nil, reported as `None`.
pub fn ruby_symbol_name(text: &str) -> Option<String> {
    let unwrapped = if text.len() >= 3 && text.starts_with(':') && text.ends_with(':') {
        &text[1..text.len() - 1]
    } else {
        text
    };
    if unwrapped.is_empty() {
        None
    } else {
        Some(unwrapped.to_owned())
    }
}

/// Ruby Symbol serialization spelling for JSON/TOML: `:name:`.
pub fn ruby_symbol_wire(name: &str) -> String {
    format!(":{name}:")
}

/// Ruby `Integer.cast` for a Ruby-native JSON value: booleans become 1/0,
/// JSON integer literals keep their exact arbitrary-precision value, JSON
/// float/exponent literals truncate through binary64 (`Integer(Float)`), and
/// strings follow Ruby's grammar (leading-zero octal, float/exponent spelling
/// through `Float(value).to_i`, whitespace and underscores).  Returns the
/// canonical decimal spelling or `None` when Ruby's cast returns nil.
///
/// A non-finite `Float(value).to_i` raises `FloatDomainError` in Ruby's
/// regex-matched string branch (it is outside the `rescue StandardError`
/// guard); that case returns `Err`.  A non-finite numeric JSON value is
/// rescued to nil by Ruby's `Integer(value)` branch and returns `Ok(None)`.
pub fn ruby_integer_native(value: &serde_json::Value) -> Result<Option<String>, String> {
    use serde_json::Value;
    match value {
        Value::Bool(flag) => Ok(Some(if *flag { "1" } else { "0" }.into())),
        Value::Number(number) => {
            let text = number.to_string();
            if text.contains(['.', 'e', 'E']) {
                let parsed: f64 = text
                    .parse()
                    .map_err(|_| format!("invalid integer number {text:?}"))?;
                if !parsed.is_finite() {
                    return Ok(None);
                }
                Ok(BigInt::from_f64(parsed).map(|value| value.to_string()))
            } else {
                Ok(canonical_integer_text(&text))
            }
        }
        Value::String(text) => ruby_integer_cast_result(text),
        _ => Ok(None),
    }
}

/// `Option` wrapper of [`ruby_integer_native`]: `None` on both a Ruby nil cast
/// and the `FloatDomainError` rejection.
pub fn ruby_integer_text(value: &serde_json::Value) -> Option<String> {
    ruby_integer_native(value).ok().flatten()
}

/// Ruby `Integer.cast` for a string, reporting the `FloatDomainError`
/// rejection separately from a nil cast.  `"1e400"` matches Ruby's
/// float/exponent regex, so `Float("1e400").to_i` raises instead of returning
/// nil; invalid grammar (including `"0x10"`, `"1/3"`, `""`) casts to nil.
pub fn ruby_integer_cast_result(text: &str) -> Result<Option<String>, String> {
    let is_octal = text.len() >= 2
        && text.starts_with('0')
        && text[1..].bytes().all(|b| (b'0'..=b'7').contains(&b));
    if is_octal {
        let mut value = BigInt::zero();
        for byte in text.bytes() {
            value = value * 8u8 + (byte - b'0');
        }
        return Ok(Some(value.to_string()));
    }
    if ruby_float_lexeme(text) {
        let parsed: f64 = text
            .parse()
            .map_err(|_| format!("invalid integer lexical value {text:?}"))?;
        if !parsed.is_finite() {
            return Err(format!(
                "Ruby Integer.cast({text:?}) raises FloatDomainError: Float({text:?}) is non-finite"
            ));
        }
        return Ok(BigInt::from_f64(parsed).map(|value| value.to_string()));
    }
    Ok(canonical_integer_text(text))
}

/// Ruby `Integer(value, 10)`-style cast for a string.  Returns the canonical
/// base-10 spelling or `None` when Ruby's cast returns nil or raises.
pub fn ruby_integer_cast(text: &str) -> Option<String> {
    ruby_integer_cast_result(text).ok().flatten()
}

/// Ruby `PositiveInteger.valid?` / `NonNegativeInteger.valid?`: cast the value
/// (native JSON/string semantics), require a Ruby `Integer` cast result and
/// check the domain bound.  `Err` mirrors the `FloatDomainError` raise.
pub fn ruby_valid_integer_domain(
    value: &serde_json::Value,
    positive: bool,
) -> Result<bool, String> {
    Ok(match ruby_integer_native(value)? {
        Some(text) => crate::values::integer_in_range(&text, positive),
        None => false,
    })
}

fn ruby_float_lexeme(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = usize::from(bytes.first() == Some(&b'-'));
    let whole = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == whole {
        return false;
    }
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let frac = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == frac {
            return false;
        }
    }
    if index < bytes.len() && (bytes[index] == b'e' || bytes[index] == b'E') {
        index += 1;
        if index < bytes.len() && bytes[index] == b'-' {
            index += 1;
        }
        let exp = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if index == exp {
            return false;
        }
    }
    index == bytes.len()
}

/// Canonical signed base-10 integer spelling: `Integer(text, 10)` accepts
/// surrounding whitespace and underscores between digits; an optional sign is
/// kept.
pub fn canonical_integer_text(text: &str) -> Option<String> {
    let trimmed = text.trim();
    let stripped = trimmed.strip_prefix('+').unwrap_or(trimmed);
    let (negative, digits) = match stripped.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, stripped),
    };
    if digits.is_empty() {
        return None;
    }
    let mut cleaned = String::with_capacity(digits.len());
    let mut previous_underscore = false;
    for (index, c) in digits.chars().enumerate() {
        if c == '_' {
            if index == 0 || previous_underscore || index + 1 == digits.len() {
                return None;
            }
            previous_underscore = true;
        } else if c.is_ascii_digit() {
            previous_underscore = false;
            cleaned.push(c);
        } else {
            return None;
        }
    }
    let mut value = BigInt::from_str(&cleaned).ok()?;
    if negative {
        value = -value;
    }
    Some(value.to_string())
}

/// Ruby `Float.cast`-compatible conversion of a Ruby-native JSON value to the
/// canonical wire spelling.  A JSON integer literal arrives as Ruby `Integer`
/// (`Integer#to_f`), so `-0` is Integer `0` and yields `0.0`, while the float
/// literal `-0.0` keeps its sign; decimal/exponent literals and strings follow
/// binary64 (`String#to_f`, including the `abc` -> `0.0` fallback).  Returns
/// `None` when Ruby's cast yields a non-finite value, which has no portable
/// float wire form.
pub fn ruby_float_wire_value(value: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    let finite = |parsed: f64| {
        if parsed.is_finite() {
            Some(crate::values::float_wire(parsed))
        } else {
            None
        }
    };
    match value {
        Value::Number(number) => {
            let spelling = number.to_string();
            if !spelling.contains(['.', 'e', 'E'])
                && spelling.starts_with('-')
                && spelling[1..].bytes().all(|b| b == b'0')
            {
                return Some("0.0".into());
            }
            finite(spelling.parse().ok()?)
        }
        Value::String(text) => finite(ruby_string_to_f(text)),
        _ => None,
    }
}

/// Ruby `to_s` for a JSON value, matching Ruby 4.0's Array#inspect and
/// Hash#inspect spellings (`["a", 1]`, `{"a" => 1}`, `nil` nested).
pub fn ruby_to_s(value: &serde_json::Value) -> String {
    use serde_json::Value;
    fn inspect(value: &Value) -> String {
        match value {
            Value::Null => "nil".into(),
            Value::Bool(flag) => flag.to_string(),
            Value::Number(number) => ruby_number_to_s(&number.to_string()),
            Value::String(text) => format!("{text:?}"),
            Value::Array(items) => format!(
                "[{}]",
                items.iter().map(inspect).collect::<Vec<_>>().join(", ")
            ),
            Value::Object(map) => format!(
                "{{{}}}",
                map.iter()
                    .map(|(key, item)| format!("{:?} => {}", key, inspect(item)))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
    match value {
        Value::Null => String::new(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => ruby_number_to_s(&number.to_string()),
        Value::String(text) => text.clone(),
        other => inspect(other),
    }
}

fn ruby_number_to_s(spelling: &str) -> String {
    if spelling.contains(['.', 'e', 'E']) {
        spelling
            .parse::<f64>()
            .map(ruby_float_to_s)
            .unwrap_or_else(|_| spelling.to_owned())
    } else {
        // Ruby's JSON parser reads an integer literal as Integer, so `-0`
        // becomes 0 and prints as "0".
        canonical_integer_text(spelling).unwrap_or_else(|| spelling.to_owned())
    }
}

/// Canonical text for a named value's declared base, before facet validation.
/// String-like bases keep their text (whitespace was normalized by the caller);
/// lexical builtins use the shared Ruby-compatible codec; exact numeric bases
/// check their lexical grammar and preserve the authored spelling; float uses
/// the canonical wire spelling.
pub fn canonical_value_text(base: &str, text: &str) -> Result<String, &'static str> {
    match base {
        "string" | "symbol" | "reference" => Ok(text.to_owned()),
        "integer" | "positive_integer" | "non_negative_integer" => {
            if is_exact_integer(text) {
                Ok(text.to_owned())
            } else {
                Err("invalid integer")
            }
        }
        "decimal" | "rational" => {
            if is_exact_decimal(text) {
                Ok(text.to_owned())
            } else {
                Err("invalid decimal")
            }
        }
        "float" => {
            crate::values::parse_float_wire(text).map_err(|_| "invalid float")?;
            Ok(text.to_owned())
        }
        other => {
            let builtin: BuiltinType =
                serde_json::from_value(serde_json::Value::String(other.to_owned()))
                    .map_err(|_| "unknown named-value base")?;
            lexical::canonical_builtin_text(&builtin, text)
                .map_err(|_| "invalid value for the declared base")
        }
    }
}

/// Domain check of the declared base, evaluated in validation (Ruby's
/// `PositiveInteger.valid?` / `NonNegativeInteger.valid?` are lazy).
pub fn base_domain_ok(base: &str, text: &str) -> bool {
    match base {
        "positive_integer" => crate::values::integer_in_range(text, true),
        "non_negative_integer" => crate::values::integer_in_range(text, false),
        _ => true,
    }
}

/// Facet set of a named value type (or an attribute's merged Layer-1
/// constraints), constructed by generated models.
#[derive(Clone, Debug, Default)]
pub struct FacetSpec<'a> {
    pub length: Option<u64>,
    pub min_length: Option<u64>,
    pub max_length: Option<u64>,
    pub pattern: Option<&'a str>,
    /// Additional patterns accumulated from another layer (all must match).
    pub patterns: &'a [&'a str],
    pub min_inclusive: Option<&'a str>,
    pub max_inclusive: Option<&'a str>,
    pub min_exclusive: Option<&'a str>,
    pub max_exclusive: Option<&'a str>,
    pub total_digits: Option<u64>,
    pub fraction_digits: Option<u64>,
    pub enumeration: Option<&'a [&'a str]>,
}

pub fn is_numeric_base(base: &str) -> bool {
    matches!(
        base,
        "integer" | "positive_integer" | "non_negative_integer" | "decimal" | "rational" | "float"
    )
}

pub fn is_integer_base(base: &str) -> bool {
    matches!(
        base,
        "integer" | "positive_integer" | "non_negative_integer"
    )
}

pub fn is_digit_base(base: &str) -> bool {
    matches!(
        base,
        "integer" | "positive_integer" | "non_negative_integer" | "decimal" | "rational"
    )
}

/// Ruby `Type::String` and its string-derived subclasses.
pub fn is_string_base(base: &str) -> bool {
    matches!(
        base,
        "string"
            | "token"
            | "uri"
            | "uri_reference"
            | "email"
            | "email_address"
            | "hostname"
            | "ip"
            | "ip_v4_address"
            | "ip_v6_address"
            | "uuid"
            | "base64_binary"
            | "hex_binary"
            | "idrefs"
            | "nmtokens"
            | "g_year"
            | "g_year_month"
            | "g_month"
            | "g_month_day"
            | "g_day"
    )
}

pub fn is_temporal_base(base: &str) -> bool {
    matches!(
        base,
        "date" | "date_with_timezone" | "date_time" | "date_time_with_timezone" | "time"
    )
}

/// Ruby `ordered_type?`: numeric types and temporal types whose cast value has
/// a reliable total order (`TimeWithoutDate` is excluded).
pub fn is_orderable_base(base: &str) -> bool {
    is_numeric_base(base) || is_temporal_base(base)
}

fn digit_counts_for(base: &str, text: &str) -> Option<(usize, usize)> {
    let fixed = if is_integer_base(base) {
        let canonical = canonical_integer_text(text)?;
        format!("{canonical}.0")
    } else {
        decimal_f_spelling(text)?
    };
    let unsigned = fixed.trim_start_matches('-');
    let (whole, fraction) = unsigned.split_once('.').unwrap_or((unsigned, ""));
    let significant_fraction = fraction.trim_end_matches('0');
    let significand = format!("{whole}{significant_fraction}");
    let significand = significand.trim_start_matches('0');
    Some((significand.len(), significant_fraction.len()))
}

/// XSD digit counts on a value's canonical fixed spelling; `zero` is `(0, 0)`.
pub fn digit_counts(base: &str, text: &str) -> Option<(usize, usize)> {
    digit_counts_for(base, text)
}

/// Parse the canonical date/time forms emitted by the shared lexical codec
/// into exact seconds since the Unix epoch (proleptic Gregorian calendar).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let yoe = year - era * 400;
    let mp = if month > 2 { month - 3 } else { month + 9 } as i64;
    let doy = (153 * mp + 2) / 5 + day as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_date_component(text: &str) -> Option<(i64, u32, u32)> {
    let (negative, rest) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let separator = rest.find('-')?;
    let year_digits = &rest[..separator];
    if year_digits.len() < 4 || !year_digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let year = year_digits.parse::<i64>().ok()?;
    let year = if negative { -year } else { year };
    let after = &rest[separator + 1..];
    if after.len() != 5 || after.as_bytes()[2] != b'-' {
        return None;
    }
    let month = after[..2].parse::<u32>().ok()?;
    let day = after[3..].parse::<u32>().ok()?;
    if !(1..=12).contains(&month) {
        return None;
    }
    let leap = (year.rem_euclid(4) == 0 && year.rem_euclid(100) != 0) || year.rem_euclid(400) == 0;
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if leap => 29,
        2 => 28,
        _ => return None,
    };
    if day == 0 || day > max_day {
        return None;
    }
    Some((year, month, day))
}

fn parse_time_component(text: &str) -> Option<(u32, u32, u32, BigRational)> {
    let (clock, fraction) = match text.split_once('.') {
        Some((clock, fraction)) => {
            if fraction.is_empty() || !fraction.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (clock, Some(fraction))
        }
        None => (text, None),
    };
    let fields: Vec<&str> = clock.split(':').collect();
    if fields.len() != 2 && fields.len() != 3 {
        return None;
    }
    let hour = fields[0].parse::<u32>().ok()?;
    let minute = fields[1].parse::<u32>().ok()?;
    let second = fields
        .get(2)
        .map_or(Some(0), |field| field.parse::<u32>().ok())?;
    if hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let fraction_value = match fraction {
        Some(fraction) => {
            let digits = BigInt::from_str(fraction).ok()?;
            BigRational::new(
                digits,
                BigInt::from(10u8).pow(u32::try_from(fraction.len()).ok()?),
            )
        }
        None => BigRational::zero(),
    };
    Some((hour, minute, second, fraction_value))
}

fn parse_offset(text: &str) -> Option<(&str, i64)> {
    if let Some(body) = text.strip_suffix('Z').or_else(|| text.strip_suffix('z')) {
        return Some((body, 0));
    }
    if text.len() >= 6 {
        let tail = &text[text.len() - 6..];
        let bytes = tail.as_bytes();
        if (bytes[0] == b'+' || bytes[0] == b'-')
            && bytes[3] == b':'
            && bytes[1..3].iter().all(|b| b.is_ascii_digit())
            && bytes[4..6].iter().all(|b| b.is_ascii_digit())
        {
            let hours = tail[1..3].parse::<i64>().ok()?;
            let minutes = tail[4..6].parse::<i64>().ok()?;
            if hours > 24 || minutes > 59 || (hours == 24 && minutes != 0) {
                return None;
            }
            let total = (hours * 60 + minutes) * 60;
            let signed = if bytes[0] == b'-' { -total } else { total };
            return Some((&text[..text.len() - 6], signed));
        }
    }
    Some((text, 0))
}

fn temporal_instant(text: &str) -> Option<BigRational> {
    let text = text.trim();
    let (body, offset) = parse_offset(text)?;
    let (date_part, time_part): (Option<&str>, Option<&str>) = match body.find(['T', 't', ' ']) {
        Some(index) => (Some(&body[..index]), Some(&body[index + 1..])),
        None => {
            if body.contains(':') {
                (None, Some(body))
            } else {
                (Some(body), None)
            }
        }
    };
    let (days, time) = match date_part {
        Some(date) => {
            let (year, month, day) = parse_date_component(date)?;
            (days_from_civil(year, month, day), time_part)
        }
        None => (0, time_part),
    };
    let (hour, minute, second, fraction) = match time {
        Some(time) => parse_time_component(time)?,
        None => (0, 0, 0, BigRational::zero()),
    };
    let whole_seconds: i64 =
        days * 86_400 + hour as i64 * 3_600 + minute as i64 * 60 + second as i64 - offset;
    Some(BigRational::new(BigInt::from(whole_seconds), BigInt::one()) + fraction)
}

fn temporal_order(a: &str, b: &str) -> Option<Ordering> {
    temporal_instant(a)?.partial_cmp(&temporal_instant(b)?)
}

/// Compare two date/time bound strings chronologically.
pub fn temporal_compare(a: &str, b: &str) -> Option<Ordering> {
    temporal_order(a, b)
}

/// Whether a date/time bound string parses as an instant.
pub fn temporal_parse_ok(text: &str) -> bool {
    temporal_instant(text).is_some()
}

fn value_matches_literal(base: &str, text: &str, literal: &str) -> bool {
    if is_numeric_base(base) {
        match (
            parse_decimal_extended(text),
            parse_decimal_extended(literal),
        ) {
            (Some(a), Some(b)) => a == b,
            _ => text == literal,
        }
    } else if is_temporal_base(base) {
        match (temporal_instant(text), temporal_instant(literal)) {
            (Some(a), Some(b)) => a == b,
            _ => text == literal,
        }
    } else {
        text == literal
    }
}

/// One facet violation with the Ruby error class and the limit metadata
/// needed to render Ruby's exact error message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FacetViolation {
    /// Canonical facet key or `base_domain`.
    pub facet: &'static str,
    /// Ruby error class, e.g. `Lutaml::Model::MinInclusiveError`.
    pub ruby_error: &'static str,
    /// Portable reason string returned by [`validate_value_facets`].
    pub reason: &'static str,
    /// Bound, count, or pattern that was violated.
    pub limit: Option<String>,
    /// Actual length or digit count where Ruby includes it.
    pub actual: Option<String>,
    /// Allowed values for an enumeration violation.
    pub allowed: Vec<String>,
}

impl FacetViolation {
    fn new(
        facet: &'static str,
        ruby_error: &'static str,
        reason: &'static str,
        limit: Option<String>,
    ) -> Self {
        Self {
            facet,
            ruby_error,
            reason,
            limit,
            actual: None,
            allowed: Vec::new(),
        }
    }

    /// Ruby error message for a failure on `attribute` with cast display
    /// `value` (Ruby `Error#to_s` for the corresponding restriction error).
    pub fn ruby_message(&self, attribute: &str, value: &str) -> String {
        let limit = self.limit.as_deref().unwrap_or("");
        match self.ruby_error {
            "Lutaml::Model::MinInclusiveError" => {
                format!("{attribute} is `{value}`, must be greater than or equal to {limit}")
            }
            "Lutaml::Model::MaxInclusiveError" => {
                format!("{attribute} is `{value}`, must be less than or equal to {limit}")
            }
            "Lutaml::Model::MinExclusiveError" => {
                format!("{attribute} is `{value}`, must be greater than {limit}")
            }
            "Lutaml::Model::MaxExclusiveError" => {
                format!("{attribute} is `{value}`, must be less than {limit}")
            }
            "Lutaml::Model::LengthError" => format!(
                "{attribute} length ({}) must be exactly {limit}",
                self.actual.as_deref().unwrap_or("")
            ),
            "Lutaml::Model::MinLengthError" => format!(
                "{attribute} length ({}) is less than the minimum required length {limit}",
                self.actual.as_deref().unwrap_or("")
            ),
            "Lutaml::Model::MaxLengthError" => format!(
                "{attribute} length ({}) is greater than the maximum allowed length {limit}",
                self.actual.as_deref().unwrap_or("")
            ),
            "Lutaml::Model::TotalDigitsError" => {
                format!("{attribute} ({value}) exceeds the maximum of {limit} total digits")
            }
            "Lutaml::Model::FractionDigitsError" => {
                format!("{attribute} ({value}) exceeds the maximum of {limit} fraction digits")
            }
            "Lutaml::Model::PatternNotMatchedError" => format!(
                "{attribute}: \"{value}\" does not match /{}/",
                limit.replace('/', "\\/")
            ),
            "Lutaml::Model::InvalidValueError" => format!(
                "{attribute} is `{value}`, must be one of the following [{}]",
                self.allowed.join(", ")
            ),
            _ => format!("{attribute}: {value} {limit}"),
        }
    }
}

/// The cast value as Ruby renders it in a model restriction error message
/// (`Date#to_s`, `DateTime#to_s`, `Time#to_s`, `BigDecimal#to_s`,
/// `Float#to_s`, string verbatim).
pub fn ruby_cast_display(base: &str, text: &str) -> String {
    if base == "float" {
        return ruby_float_to_s(ruby_string_to_f(text));
    }
    if is_integer_base(base) {
        return canonical_integer_text(text).unwrap_or_else(|| text.to_owned());
    }
    if matches!(base, "decimal" | "rational") {
        return ruby_bigdecimal_to_s(text).unwrap_or_else(|| text.to_owned());
    }
    if base == "time" {
        return ruby_time_display(text).unwrap_or_else(|| text.to_owned());
    }
    if base == "date_with_timezone"
        || base == "date_time_with_timezone"
        || (base == "date_time")
        || (base == "date" && text.contains(['T', 't', ' ']))
    {
        return temporal_instant_display(text).unwrap_or_else(|| text.to_owned());
    }
    text.to_owned()
}

/// Ruby `Time#to_s`: `YYYY-MM-DD HH:MM:SS UTC` for UTC and
/// `YYYY-MM-DD HH:MM:SS +HHMM` for a numeric offset.
fn ruby_time_display(text: &str) -> Option<String> {
    let text = text.trim();
    let (body, offset) = parse_offset(text)?;
    let (date_part, time_part) = match body.find(['T', 't', ' ']) {
        Some(index) if index > 0 => (&body[..index], &body[index + 1..]),
        _ if body.contains(':') => return None,
        _ => (body, ""),
    };
    let (year, month, day) = parse_date_component(date_part)?;
    let (hour, minute, second, _) = if time_part.is_empty() {
        (0, 0, 0, BigRational::zero())
    } else {
        parse_time_component(time_part)?
    };
    let zone = if offset == 0 {
        "UTC".to_owned()
    } else {
        let sign = if offset < 0 { '-' } else { '+' };
        let offset = offset.abs();
        format!("{sign}{:02}{:02}", offset / 3_600, (offset % 3_600) / 60)
    };
    Some(format!(
        "{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02} {zone}"
    ))
}

fn temporal_instant_display(text: &str) -> Option<String> {
    let text = text.trim();
    let (body, offset) = parse_offset(text)?;
    let (date, time) = match body.find(['T', 't', ' ']) {
        Some(index) => (&body[..index], Some(&body[index + 1..])),
        None => {
            if body.contains(':') {
                ("", Some(body))
            } else {
                (body, None)
            }
        }
    };
    if date.is_empty() {
        return None;
    }
    let (year, month, day) = parse_date_component(date)?;
    let (hour, minute, second, fraction) = match time {
        Some(time) => parse_time_component(time)?,
        None => (0, 0, 0, BigRational::zero()),
    };
    let sign = if offset < 0 { '-' } else { '+' };
    let offset = offset.abs();
    let offset_hours = offset / 3_600;
    let offset_minutes = (offset % 3_600) / 60;
    let fraction = if fraction.is_zero() {
        String::new()
    } else {
        let rendered = render_decimal(&fraction).ok()?;
        let digits = rendered
            .split_once('.')
            .map(|(_, d)| d.trim_end_matches('0'))
            .unwrap_or("");
        if digits.is_empty() {
            String::new()
        } else {
            format!(".{digits}")
        }
    };
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}{fraction}{sign}{offset_hours:02}:{offset_minutes:02}"
    ))
}

fn ordered_compare(
    base: &str,
    text: &str,
    bound: &str,
) -> Result<Ordering, (&'static str, &'static str, Option<String>)> {
    if base == "float" {
        // Ruby casts both sides through Float (`String#to_f` for bounds), so
        // the comparison is the binary f64 comparison.
        let value = ruby_string_to_f(text);
        let edge = ruby_string_to_f(bound);
        return Ok(value.partial_cmp(&edge).unwrap_or(Ordering::Equal));
    }
    if is_numeric_base(base) {
        let value = parse_decimal_extended(text).ok_or((
            "invalid numeric value",
            "value is not a number",
            None,
        ))?;
        let edge = parse_decimal_extended(bound).ok_or((
            "invalid facet bound",
            "facet bound is not a number",
            None,
        ))?;
        return Ok(value.cmp(&edge));
    }
    if is_temporal_base(base) {
        return temporal_order(text, bound).ok_or((
            "invalid temporal value",
            "value is not a date/time",
            None,
        ));
    }
    Err((
        "ordered facets require a numeric or temporal base",
        "ordered facets require a numeric or temporal base",
        None,
    ))
}

fn violation(err: (&'static str, &'static str, Option<String>)) -> FacetViolation {
    // The first element names the portable reason for malformed values and
    // malformed bounds; both map to a generic invalid_document contract.
    FacetViolation::new(
        "ordered_bound",
        "Lutaml::Model::RestrictionError",
        err.0,
        err.2,
    )
}

/// Validate a named value against its declared base domain and facets in the
/// same order Ruby's `RestrictionValidation#validate_element_facets!` applies
/// them: ordered bounds, length then patterns, digit facets, enumeration.
pub fn validate_value_facets_detailed(
    base: &str,
    text: &str,
    facets: &FacetSpec<'_>,
) -> Result<(), FacetViolation> {
    validate_value_facets_impl(base, text, facets, false)
}

fn validate_value_facets_impl(
    base: &str,
    text: &str,
    facets: &FacetSpec<'_>,
    full_match: bool,
) -> Result<(), FacetViolation> {
    if !base_domain_ok(base, text) {
        let limit = match base {
            "positive_integer" => "1",
            _ => "0",
        };
        return Err(FacetViolation::new(
            "base_domain",
            "Lutaml::Model::MinInclusiveError",
            "value is outside the declared base domain",
            Some(limit.to_owned()),
        ));
    }
    let ordered = facets.min_inclusive.is_some()
        || facets.max_inclusive.is_some()
        || facets.min_exclusive.is_some()
        || facets.max_exclusive.is_some();
    if ordered {
        if let Some(bound) = facets.min_inclusive {
            if ordered_compare(base, text, bound).map_err(violation)? == Ordering::Less {
                return Err(FacetViolation::new(
                    "min_inclusive",
                    "Lutaml::Model::MinInclusiveError",
                    "value is below min_inclusive",
                    Some(ruby_cast_display(base, bound)),
                ));
            }
        }
        if let Some(bound) = facets.max_inclusive {
            if ordered_compare(base, text, bound).map_err(violation)? == Ordering::Greater {
                return Err(FacetViolation::new(
                    "max_inclusive",
                    "Lutaml::Model::MaxInclusiveError",
                    "value is above max_inclusive",
                    Some(ruby_cast_display(base, bound)),
                ));
            }
        }
        if let Some(bound) = facets.min_exclusive {
            if ordered_compare(base, text, bound).map_err(violation)? != Ordering::Greater {
                return Err(FacetViolation::new(
                    "min_exclusive",
                    "Lutaml::Model::MinExclusiveError",
                    "value is not above min_exclusive",
                    Some(ruby_cast_display(base, bound)),
                ));
            }
        }
        if let Some(bound) = facets.max_exclusive {
            if ordered_compare(base, text, bound).map_err(violation)? != Ordering::Less {
                return Err(FacetViolation::new(
                    "max_exclusive",
                    "Lutaml::Model::MaxExclusiveError",
                    "value is not below max_exclusive",
                    Some(ruby_cast_display(base, bound)),
                ));
            }
        }
    }
    if facets.length.is_some() || facets.min_length.is_some() || facets.max_length.is_some() {
        let length = text.chars().count() as u64;
        if let Some(exact) = facets.length {
            if length != exact {
                let mut error = FacetViolation::new(
                    "length",
                    "Lutaml::Model::LengthError",
                    "value length does not equal the length facet",
                    Some(exact.to_string()),
                );
                error.actual = Some(length.to_string());
                return Err(error);
            }
        }
        if let Some(min) = facets.min_length {
            if length < min {
                let mut error = FacetViolation::new(
                    "min_length",
                    "Lutaml::Model::MinLengthError",
                    "value is below min_length",
                    Some(min.to_string()),
                );
                error.actual = Some(length.to_string());
                return Err(error);
            }
        }
        if let Some(max) = facets.max_length {
            if length > max {
                let mut error = FacetViolation::new(
                    "max_length",
                    "Lutaml::Model::MaxLengthError",
                    "value exceeds max_length",
                    Some(max.to_string()),
                );
                error.actual = Some(length.to_string());
                return Err(error);
            }
        }
    }
    for pattern in facets
        .pattern
        .into_iter()
        .chain(facets.patterns.iter().copied())
    {
        let matched = if full_match {
            pattern_full_matches(pattern, text)
        } else {
            pattern_matches(pattern, text)
        };
        if !matched {
            return Err(FacetViolation::new(
                "pattern",
                "Lutaml::Model::PatternNotMatchedError",
                "value does not match the pattern facet",
                Some(pattern.to_owned()),
            ));
        }
    }
    if facets.total_digits.is_some() || facets.fraction_digits.is_some() {
        let (total, fraction) = digit_counts_for(base, text).ok_or_else(|| {
            FacetViolation::new(
                "total_digits",
                "Lutaml::Model::TotalDigitsError",
                "digit facets require numeric text",
                None,
            )
        })?;
        if let Some(limit) = facets.total_digits {
            if total as u64 > limit {
                return Err(FacetViolation::new(
                    "total_digits",
                    "Lutaml::Model::TotalDigitsError",
                    "value exceeds total_digits",
                    Some(limit.to_string()),
                ));
            }
        }
        if let Some(limit) = facets.fraction_digits {
            if fraction as u64 > limit {
                return Err(FacetViolation::new(
                    "fraction_digits",
                    "Lutaml::Model::FractionDigitsError",
                    "value exceeds fraction_digits",
                    Some(limit.to_string()),
                ));
            }
        }
    }
    if let Some(allowed) = facets.enumeration {
        if !allowed
            .iter()
            .any(|literal| value_matches_literal(base, text, literal))
        {
            let mut error = FacetViolation::new(
                "enumeration",
                "Lutaml::Model::InvalidValueError",
                "value is not in the declared enumeration",
                None,
            );
            error.allowed = allowed.iter().map(|s| (*s).to_owned()).collect();
            return Err(error);
        }
    }
    Ok(())
}

/// Validate a named value against its declared base domain and facets in Ruby
/// order; the portable reason string is the error contract used by generated
/// validators.
pub fn validate_value_facets(
    base: &str,
    text: &str,
    facets: &FacetSpec<'_>,
) -> Result<(), &'static str> {
    validate_value_facets_detailed(base, text, facets).map_err(|error| error.reason)
}

/// Validate a declared default/enumeration literal against a named value's
/// facets, returning the Ruby-style violation description for declarations.
pub fn validate_literal_against_facets(
    base: &str,
    text: &str,
    facets: &FacetSpec<'_>,
) -> Option<String> {
    // Ruby's `ValueDeclarations` wraps each declared pattern in
    // `\A(?:pattern)\z` when checking a default or enum literal.
    if let Err(error) = validate_value_facets_impl(base, text, facets, true) {
        Some(error.reason.to_owned())
    } else {
        None
    }
}

/// Compare two exact decimal/rational spellings numerically.
pub fn decimal_compare(a: &str, b: &str) -> Option<Ordering> {
    parse_decimal_extended(a)?.partial_cmp(&parse_decimal_extended(b)?)
}

/// Exact numeric equality for Ruby-native comparison of serialized values.
pub fn decimal_equal(a: &str, b: &str) -> bool {
    matches!(
        (parse_decimal_extended(a), parse_decimal_extended(b)),
        (Some(a), Some(b)) if a == b
    )
}

/// Plain decimal value of a Ruby-native BigDecimal spelling, used by the
/// generated JSON/YAML decode paths.
pub fn ruby_decimal_plain(text: &str) -> Option<String> {
    decimal_f_spelling(text)
}

/// Exact rational for a plain/exponent decimal string (for bound comparisons
/// in tests).
pub fn decimal_rational(text: &str) -> Option<BigRational> {
    parse_decimal_extended(text)
}

/// Parse a Ruby `BigDecimal`-style value from a Ruby-native JSON value.
/// Strings go through `BigDecimal(text)` directly (including its `NaN`,
/// `Infinity` and `-Infinity` specials).  JSON numbers are already parsed as
/// Ruby `Integer` or `Float`: an integer literal keeps its exact digits, while
/// a fractional/exponent literal is a binary64 `Float`, so its `Float#to_s`
/// spelling is what `BigDecimal(value.to_s)` reads (and overflow becomes
/// `Infinity`/`-Infinity`).  Returns the `BigDecimal#to_s("F")` spelling or
/// `None` when the cast yields nil.
pub fn ruby_decimal_value(value: &serde_json::Value) -> Option<String> {
    use serde_json::Value;
    match value {
        Value::Number(number) => {
            let text = number.to_string();
            if text.contains(['.', 'e', 'E']) {
                let parsed: f64 = text.parse().ok()?;
                if parsed.is_nan() {
                    return Some("NaN".into());
                }
                if parsed.is_infinite() {
                    return Some(
                        if parsed.is_sign_negative() {
                            "-Infinity"
                        } else {
                            "Infinity"
                        }
                        .into(),
                    );
                }
                ruby_decimal_plain(&ruby_float_to_s(parsed))
            } else {
                let canonical = canonical_integer_text(&text)?;
                ruby_decimal_plain(&canonical)
            }
        }
        Value::String(text) => ruby_decimal_plain(text),
        _ => None,
    }
}

/// Parse a Ruby `String#to_f` value for the Ruby-native float path,
/// returning the canonical wire spelling.
pub fn ruby_float_string_wire(text: &str) -> String {
    crate::values::float_wire(ruby_string_to_f(text))
}

/// Split a space-separated list value into its members exactly as Ruby's
/// `IdRefs`/`NmTokens` patterns tokenize: internal ASCII whitespace separates
/// members, leading/trailing whitespace is rejected.
pub fn split_list(text: &str, token: impl Fn(&str) -> bool) -> Option<Vec<&str>> {
    let bytes = text.as_bytes();
    let is_space = |byte: u8| matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    if bytes.is_empty() || is_space(bytes[0]) || is_space(bytes[bytes.len() - 1]) {
        return None;
    }
    let mut members = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index <= bytes.len() {
        if index == bytes.len() || is_space(bytes[index]) {
            let member = &text[start..index];
            if !token(member) {
                return None;
            }
            members.push(member);
            while index < bytes.len() && is_space(bytes[index]) {
                index += 1;
            }
            start = index;
        }
        index += 1;
    }
    Some(members)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn white_space_matches_ruby_string_cast() {
        assert_eq!(
            normalize_white_space("  a\t b\n\n c  ", "collapse"),
            "a b c"
        );
        assert_eq!(normalize_white_space("a\tb\nc\rd", "replace"), "a b c d");
        assert_eq!(normalize_white_space("  a b  ", "replace"), "  a b  ");
        assert_eq!(normalize_white_space("  a\t b  ", "preserve"), "  a\t b  ");
        assert_eq!(
            normalize_white_space("  hello   world  ", "collapse"),
            "hello world"
        );
    }

    #[test]
    fn patterns_match_ruby_regexp_semantics() {
        assert!(pattern_matches("[a-z]+", "ab1"));
        assert!(!pattern_matches("[a-z]+", "ABC"));
        assert!(pattern_matches("^a$", "b\na\nc"));
        assert!(pattern_matches("a\\Z", "a\n"));
        assert!(!pattern_matches("\\w+", "é"));
        assert!(pattern_matches("[[:alpha:]]+", "é"));
        assert!(pattern_matches("\\h+", "ff"));
        assert!(pattern_matches("\\A[A-Z]{3}\\z", "ABC"));
        assert!(!pattern_matches("\\A[A-Z]{3}\\z", "ABC\n"));
        assert!(pattern_full_matches("[a-z]+", "abc"));
        assert!(!pattern_full_matches("[a-z]+", "ab1"));
        assert_eq!(pattern_refusal("a(?=b)").unwrap().construct, "lookahead");
        assert_eq!(
            pattern_refusal("(a)\\1").unwrap().construct,
            "backreference"
        );
        assert!(pattern_refusal("(").is_some());
    }

    #[test]
    fn decimal_spellings_match_ruby_bigdecimal() {
        for (input, fixed, scientific) in [
            ("123.45", "123.45", "0.12345e3"),
            ("0.15e1", "1.5", "0.15e1"),
            ("1.2300", "1.23", "0.123e1"),
            ("0", "0.0", "0.0"),
            ("-0.00", "-0.0", "-0.0"),
            ("100.00", "100.0", "0.1e3"),
            ("0.05", "0.05", "0.5e-1"),
            ("1e-5", "0.00001", "0.1e-4"),
            ("9.50", "9.5", "0.95e1"),
            ("100", "100.0", "0.1e3"),
        ] {
            assert_eq!(decimal_f_spelling(input).as_deref(), Some(fixed), "{input}");
            assert_eq!(
                ruby_bigdecimal_to_s(input).as_deref(),
                Some(scientific),
                "{input}"
            );
        }
    }

    #[test]
    fn ruby_integer_and_float_casts_match_ruby() {
        assert_eq!(ruby_integer_cast("0123").as_deref(), Some("83"));
        assert_eq!(ruby_integer_cast(" 123 ").as_deref(), Some("123"));
        assert_eq!(ruby_integer_cast("123.45").as_deref(), Some("123"));
        assert_eq!(ruby_integer_cast("1.23e2").as_deref(), Some("123"));
        assert_eq!(ruby_integer_cast("1_0").as_deref(), Some("10"));
        assert_eq!(ruby_integer_cast("not an integer"), None);
        assert_eq!(ruby_float_to_s(1e-5), "1.0e-05");
        assert_eq!(ruby_float_to_s(1e20), "1.0e+20");
        assert_eq!(ruby_float_to_s(1.5), "1.5");
        assert_eq!(ruby_string_to_f("abc"), 0.0);
        assert_eq!(ruby_string_to_f(" 1.5 "), 1.5);
    }

    #[test]
    fn digit_counts_match_ruby_semantics() {
        for (base, input, expected) in [
            ("decimal", "123.45", (5, 2)),
            ("decimal", "100", (3, 0)),
            ("decimal", "0.1", (1, 1)),
            ("decimal", "0.100", (1, 1)),
            ("decimal", "100.00", (3, 0)),
            ("decimal", "-123.45", (5, 2)),
            ("decimal", "12.340", (4, 2)),
            ("decimal", "0.05", (1, 2)),
            ("decimal", "0.001", (1, 3)),
            ("decimal", "0.5", (1, 1)),
            ("integer", "12345", (5, 0)),
            ("integer", "0", (0, 0)),
            ("decimal", "0", (0, 0)),
        ] {
            assert_eq!(digit_counts(base, input), Some(expected), "{base} {input}");
        }
    }

    #[test]
    fn ordered_and_digit_facets_match_ruby_error_results() {
        let value = "90071992547409931234567890.0001";
        for (facet, ok) in [
            (
                FacetSpec {
                    min_inclusive: Some(value),
                    ..Default::default()
                },
                true,
            ),
            (
                FacetSpec {
                    max_inclusive: Some(value),
                    ..Default::default()
                },
                true,
            ),
            (
                FacetSpec {
                    min_exclusive: Some(value),
                    ..Default::default()
                },
                false,
            ),
            (
                FacetSpec {
                    max_exclusive: Some(value),
                    ..Default::default()
                },
                false,
            ),
        ] {
            assert_eq!(validate_value_facets("decimal", value, &facet).is_ok(), ok);
        }
        let too_many = FacetSpec {
            total_digits: Some(5),
            ..Default::default()
        };
        assert!(validate_value_facets("decimal", "123.456", &too_many).is_err());
        let fraction_zero = FacetSpec {
            fraction_digits: Some(0),
            ..Default::default()
        };
        assert!(validate_value_facets("decimal", "0.0", &fraction_zero).is_ok());
    }

    #[test]
    fn temporal_bounds_compare_instants_across_offsets() {
        let facets = FacetSpec {
            min_inclusive: Some("2020-01-01T00:00:00+00:00"),
            ..Default::default()
        };
        assert!(validate_value_facets("date_time", "2020-01-01T01:00:00+01:00", &facets).is_ok());
        assert!(validate_value_facets("date_time", "2019-12-31T23:00:00+00:00", &facets).is_err());
    }

    #[test]
    fn list_tokenization_matches_ruby_whitespace_rules() {
        let idref = |t: &str| {
            let mut bytes = t.bytes();
            bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        };
        assert_eq!(
            split_list("a1  b2\tc3\nd4", idref),
            Some(vec!["a1", "b2", "c3", "d4"])
        );
        assert_eq!(split_list(" a1", idref), None);
        assert_eq!(split_list("a1 ", idref), None);
        assert_eq!(split_list("a1\u{00a0}b2", idref), None);
        assert_eq!(split_list("1a b2", idref), None);
    }

    #[test]
    fn ruby_to_s_matches_ruby_inspect() {
        use serde_json::json;
        assert_eq!(ruby_to_s(&json!(null)), "");
        assert_eq!(ruby_to_s(&json!(true)), "true");
        assert_eq!(ruby_to_s(&json!(123)), "123");
        assert_eq!(ruby_to_s(&json!(1e-5)), "1.0e-05");
        assert_eq!(ruby_to_s(&json!(["a", 1])), "[\"a\", 1]");
        assert_eq!(
            ruby_to_s(&json!({"a": 1, "b": [true, null]})),
            "{\"a\" => 1, \"b\" => [true, nil]}"
        );
    }
}

//! vFormat content-line codec helpers: escaping, RFC 6868 parameters and
//! 75-octet folding.

use crate::vobject::text_value;

/// RFC 6868 parameter value decoding (`^n`, `^^`, `^'`).
pub fn decode_parameter(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '^' {
            out.push(ch);
            continue;
        }
        match chars.clone().next() {
            Some('n') => {
                chars.next();
                out.push('\n');
            }
            Some('^') => {
                chars.next();
                out.push('^');
            }
            Some('\'') => {
                chars.next();
                out.push('"');
            }
            _ => out.push('^'),
        }
    }
    out
}

/// RFC 6868 parameter value encoding, quoting punctuation separators.
pub fn encode_parameter(value: &str) -> String {
    let mut encoded = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '^' => encoded.push_str("^^"),
            '"' => encoded.push_str("^'"),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                encoded.push_str("^n");
            }
            '\n' => encoded.push_str("^n"),
            other => encoded.push(other),
        }
    }
    if encoded.contains([',', ':', ';']) {
        format!("\"{encoded}\"")
    } else {
        encoded
    }
}

/// Splits structured text before decoding, retaining escaped delimiters.
pub fn split_text(value: &str, separator: char) -> Vec<String> {
    text_value::split_unescaped(value, separator)
}

/// Escapes text content (backslash, comma, semicolon and line breaks).
pub fn escape_text(value: &str) -> String {
    text_value::escape(value)
}

/// Decodes text content escapes.
pub fn unescape_text(value: &str) -> String {
    text_value::unescape(value)
}

/// Folds one content line at 75 octets, counting the continuation space.
pub fn fold(line: &str) -> Result<String, super::VFormatError> {
    if line.contains(['\r', '\n']) {
        return Err(super::VFormatError::LiteralLineBreak);
    }
    let mut lines = vec![String::new()];
    for ch in line.chars() {
        if lines.last().expect("fold always keeps one line").len() + ch.len_utf8() > 75 {
            lines.push(" ".to_owned());
        }
        lines
            .last_mut()
            .expect("fold always keeps one line")
            .push(ch);
    }
    Ok(lines.join("\r\n"))
}

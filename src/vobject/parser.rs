//! The vObject component tree and parser.

use super::text_value;
use std::fmt;

/// A decoded structured string keeps its original wire encoding while its
/// decoded text is unchanged. New or edited values use ordinary text.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct StructuredString {
    decoded: String,
    raw: String,
}

impl StructuredString {
    /// Decode one structured string from its raw wire spelling.
    pub fn new(raw: &str) -> Self {
        Self {
            decoded: text_value::unescape(raw),
            raw: raw.to_owned(),
        }
    }

    /// The decoded text.
    pub fn as_str(&self) -> &str {
        &self.decoded
    }

    /// The original wire spelling while the text is unchanged.
    pub fn original_encoding(&self) -> Option<&str> {
        (self.decoded == text_value::unescape(&self.raw)).then_some(self.raw.as_str())
    }
}

impl From<&str> for StructuredString {
    fn from(value: &str) -> Self {
        Self {
            decoded: value.to_owned(),
            raw: text_value::escape(value),
        }
    }
}

/// One content line with its parameters.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Property {
    /// Uppercased property name (without the group prefix).
    pub name: String,
    /// Optional group prefix, preserving its original case.
    pub group: Option<String>,
    /// Parameters in first-seen order. Names are uppercased; a repeated
    /// parameter name appends its values.
    pub params: Vec<(String, Vec<String>)>,
    /// The raw value text after the first colon.
    pub value: String,
}

impl Property {
    /// The values of one parameter, if present.
    pub fn param(&self, name: &str) -> Option<&[String]> {
        self.params
            .iter()
            .find(|(candidate, _)| candidate == name)
            .map(|(_, values)| values.as_slice())
    }
}

/// A component with its ordered entries (properties and child components).
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Component {
    /// Uppercased component name.
    pub name: String,
    pub entries: Vec<Entry>,
}

/// One entry inside a component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Entry {
    Property(Property),
    Component(Component),
}

/// Named vObject errors with the Ruby tokenizer messages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VObjectError {
    PropertyOutsideComponent,
    UnexpectedEnd(String),
    MissingEnd(String),
    InvalidProperty,
    InvalidParameter,
    InvalidParameterValue,
    LiteralLineBreak,
}

impl fmt::Display for VObjectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PropertyOutsideComponent => f.write_str("Property outside a component"),
            Self::UnexpectedEnd(name) => write!(f, "Unexpected END:{name}"),
            Self::MissingEnd(name) => write!(f, "Missing END:{name}"),
            Self::InvalidProperty => f.write_str("Invalid vObject property"),
            Self::InvalidParameter => f.write_str("Invalid vObject parameter"),
            Self::InvalidParameterValue => f.write_str("Invalid vObject parameter value"),
            Self::LiteralLineBreak => {
                f.write_str("vObject content lines cannot contain literal line breaks")
            }
        }
    }
}

impl std::error::Error for VObjectError {}

fn is_token_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '-'
}

fn token(chars: &[char], pos: usize) -> Option<(String, usize)> {
    let mut end = pos;
    while end < chars.len() && is_token_char(chars[end]) {
        end += 1;
    }
    (end > pos).then(|| (chars[pos..end].iter().collect(), end))
}

fn scan_param_value(chars: &[char], pos: usize) -> (String, usize) {
    if chars.get(pos) == Some(&'"') {
        let mut end = pos + 1;
        while end < chars.len() {
            match chars[end] {
                '"' => return (chars[pos + 1..end].iter().collect(), end + 1),
                '\r' | '\n' => break,
                _ => end += 1,
            }
        }
        // An unterminated quote matches the unquoted alternative's empty string.
        return (String::new(), pos);
    }
    let mut end = pos;
    while end < chars.len() && !matches!(chars[end], '"' | ',' | ';' | ':' | '\r' | '\n') {
        end += 1;
    }
    (chars[pos..end].iter().collect(), end)
}

fn parse_property(line: &str) -> Result<Property, VObjectError> {
    let chars: Vec<char> = line.chars().collect();
    let Some((first, mut pos)) = token(&chars, 0) else {
        return Err(VObjectError::InvalidProperty);
    };
    let (group, name) = if chars.get(pos) == Some(&'.') {
        match token(&chars, pos + 1) {
            Some((second, end)) => {
                pos = end;
                (Some(first), second)
            }
            None => (None, first),
        }
    } else {
        (None, first)
    };
    let mut params: Vec<(String, Vec<String>)> = Vec::new();
    while chars.get(pos) == Some(&';') {
        pos += 1;
        let Some((param, end)) = token(&chars, pos) else {
            return Err(VObjectError::InvalidParameter);
        };
        pos = end;
        if chars.get(pos) != Some(&'=') {
            return Err(VObjectError::InvalidParameter);
        }
        pos += 1;
        let (first_value, end) = scan_param_value(&chars, pos);
        pos = end;
        let mut values = vec![first_value];
        while chars.get(pos) == Some(&',') {
            pos += 1;
            let (value, end) = scan_param_value(&chars, pos);
            pos = end;
            values.push(value);
        }
        let key = param.to_uppercase();
        if let Some((_, existing)) = params.iter_mut().find(|(candidate, _)| *candidate == key) {
            existing.extend(values);
        } else {
            params.push((key, values));
        }
    }
    if chars.get(pos) != Some(&':') {
        return Err(VObjectError::InvalidProperty);
    }
    pos += 1;
    Ok(Property {
        name: name.to_uppercase(),
        group,
        params,
        value: chars[pos..].iter().collect(),
    })
}

/// Removes every line fold (`\r?\n[ \t]`) and splits into content lines.
fn unfolded_lines(data: &str) -> Vec<String> {
    let chars: Vec<char> = data.chars().collect();
    let mut out = String::with_capacity(data.len());
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\r'
            && chars.get(index + 1) == Some(&'\n')
            && matches!(chars.get(index + 2), Some(' ' | '\t'))
        {
            index += 3;
            continue;
        }
        if ch == '\n' && matches!(chars.get(index + 1), Some(' ' | '\t')) {
            index += 2;
            continue;
        }
        out.push(ch);
        index += 1;
    }
    let mut lines: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in out.chars() {
        if ch == '\n' {
            if current.ends_with('\r') {
                current.pop();
            }
            lines.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        if current.ends_with('\r') {
            current.pop();
        }
        lines.push(current);
    }
    lines
}

/// Parses a vObject document into its top-level components.
pub fn parse(data: &str) -> Result<Vec<Component>, VObjectError> {
    let mut document: Vec<Component> = Vec::new();
    let mut stack: Vec<Component> = Vec::new();
    for line in unfolded_lines(data) {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = strip_component_marker(&line, "BEGIN:") {
            stack.push(Component {
                name: rest.to_uppercase(),
                entries: Vec::new(),
            });
        } else if let Some(rest) = strip_component_marker(&line, "END:") {
            let Some(open) = stack.pop() else {
                return Err(VObjectError::UnexpectedEnd(rest.to_owned()));
            };
            if !open.name.eq_ignore_ascii_case(rest) {
                return Err(VObjectError::UnexpectedEnd(rest.to_owned()));
            }
            if let Some(parent) = stack.last_mut() {
                parent.entries.push(Entry::Component(open));
            } else {
                document.push(open);
            }
        } else {
            let property = parse_property(&line)?;
            let Some(parent) = stack.last_mut() else {
                return Err(VObjectError::PropertyOutsideComponent);
            };
            parent.entries.push(Entry::Property(property));
        }
    }
    if let Some(open) = stack.last() {
        return Err(VObjectError::MissingEnd(open.name.clone()));
    }
    Ok(document)
}

fn strip_component_marker<'a>(line: &'a str, marker: &str) -> Option<&'a str> {
    let head = line.get(..marker.len())?;
    if !head.eq_ignore_ascii_case(marker) {
        return None;
    }
    let rest = line.get(marker.len()..)?;
    (!rest.is_empty() && rest.chars().all(is_token_char)).then_some(rest)
}

/// The shared line parser used by the vFormat document parser (which also
/// accepts standalone properties).
pub(crate) fn parse_property_line(line: &str) -> Result<Property, VObjectError> {
    parse_property(line)
}

/// Splits raw input into unfolded content lines.
pub(crate) fn content_lines(data: &str) -> Vec<String> {
    unfolded_lines(data)
}

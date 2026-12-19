//! Built-in INI parser for the default document registry.
//!
//! The parser mirrors the bound map shape of the INI grammar lens fixture:
//! `sections` entries carry `{name}` and `settings` entries carry
//! `{key, value}`. Comments (`#` or `;`) and blank lines are ignored. Empty
//! section lists and setting lists are omitted, matching the grammar binding
//! output when no captures exist.

use crate::value::{ObjectMap, Value};

/// Parse INI text into the neutral bound-map shape.
pub fn parse(input: &str) -> Result<Value, String> {
    let input = input.strip_prefix('\u{feff}').unwrap_or(input);
    let mut sections: Vec<Value> = Vec::new();
    let mut settings: Vec<Value> = Vec::new();
    for (index, raw_line) in input.split('\n').enumerate() {
        let line_number = index + 1;
        let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
        let trimmed = line.trim_matches(|ch| ch == ' ' || ch == '\t');
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('[') {
            let Some(end) = rest.find(']') else {
                return Err(format!(
                    "line {line_number}: unterminated INI section header"
                ));
            };
            let name = rest[..end].trim_matches(|ch| ch == ' ' || ch == '\t');
            if name.is_empty() {
                return Err(format!("line {line_number}: empty INI section name"));
            }
            let trailing = rest[end + 1..].trim_matches(|ch| ch == ' ' || ch == '\t');
            if !trailing.is_empty() {
                return Err(format!(
                    "line {line_number}: trailing content after INI section header"
                ));
            }
            sections.push(Value::object([("name", Value::string(name.to_owned()))]));
            continue;
        }
        match trimmed.find(['=', ':']) {
            Some(index) => {
                let key = trimmed[..index].trim_matches(|ch| ch == ' ' || ch == '\t');
                if key.is_empty() {
                    return Err(format!("line {line_number}: empty INI key"));
                }
                let value = trimmed[index + 1..].trim_matches(|ch| ch == ' ' || ch == '\t');
                settings.push(Value::object([
                    ("key", Value::string(key.to_owned())),
                    ("value", Value::string(value.to_owned())),
                ]));
            }
            None => {
                settings.push(Value::object([("key", Value::string(trimmed.to_owned()))]));
            }
        }
    }
    let mut entries = Vec::new();
    if !sections.is_empty() {
        entries.push(("sections".to_owned(), Value::Array(sections)));
    }
    if !settings.is_empty() {
        entries.push(("settings".to_owned(), Value::Array(settings)));
    }
    Ok(Value::Object(ObjectMap::from_pairs(entries)))
}

//! The vObject content-line serializer.

use super::parser::{Component, Entry, Property, VObjectError};

const CRLF: &str = "\r\n";
const LINE_LIMIT: usize = 75;

fn quote_param(value: &str) -> Result<String, VObjectError> {
    if value.contains(['"', '\r', '\n']) {
        return Err(VObjectError::InvalidParameterValue);
    }
    let needs_quotes = value.contains([',', ';', ':'])
        || value.starts_with([' ', '\t'])
        || value.ends_with([' ', '\t']);
    Ok(if needs_quotes {
        format!("\"{value}\"")
    } else {
        value.to_owned()
    })
}

fn property_line(property: &Property) -> Result<String, VObjectError> {
    let name = match &property.group {
        Some(group) => format!("{group}.{}", property.name),
        None => property.name.clone(),
    };
    let mut line = name;
    for (key, values) in &property.params {
        let quoted = values
            .iter()
            .map(|value| quote_param(value))
            .collect::<Result<Vec<_>, _>>()?
            .join(",");
        line.push(';');
        line.push_str(key);
        line.push('=');
        line.push_str(&quoted);
    }
    line.push(':');
    line.push_str(&property.value);
    Ok(line)
}

fn write_line(output: &mut String, line: &str) -> Result<(), VObjectError> {
    if line.contains(['\r', '\n']) {
        return Err(VObjectError::LiteralLineBreak);
    }
    if line.len() <= LINE_LIMIT {
        output.push_str(line);
        output.push_str(CRLF);
        return Ok(());
    }
    let mut width = 0;
    for ch in line.chars() {
        if width + ch.len_utf8() > LINE_LIMIT {
            output.push_str(CRLF);
            output.push(' ');
            width = 1;
        }
        output.push(ch);
        width += ch.len_utf8();
    }
    output.push_str(CRLF);
    Ok(())
}

fn write_component(output: &mut String, component: &Component) -> Result<(), VObjectError> {
    write_line(output, &format!("BEGIN:{}", component.name))?;
    for entry in &component.entries {
        match entry {
            Entry::Component(child) => write_component(output, child)?,
            Entry::Property(property) => write_line(output, &property_line(property)?)?,
        }
    }
    write_line(output, &format!("END:{}", component.name))
}

/// Serializes top-level components as CRLF content lines.
pub fn serialize(document: &[Component]) -> Result<String, VObjectError> {
    let mut output = String::new();
    for component in document {
        write_component(&mut output, component)?;
    }
    Ok(output)
}

//! Minimal TOML reader/writer for LML model documents.
//!
//! The runtime codecs need TOML without requiring the optional `toml` feature
//! (and its native dependency). This module implements the TOML subset that
//! model documents use: tables, arrays of tables, dotted/quoted keys, basic
//! and literal strings, booleans, numbers, arrays and inline tables.

use crate::value::{ObjectMap, Value};

fn error(message: impl Into<String>) -> String {
    message.into()
}

/// Parse TOML text into a neutral ordered value tree.
pub fn parse(input: &str) -> Result<Value, String> {
    let mut root = ObjectMap::new();
    let lines = logical_lines(input);
    let mut current_path: Vec<String> = Vec::new();
    for line in lines {
        let line = strip_comment(&line);
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("[[") {
            let end = rest
                .find("]]")
                .ok_or_else(|| error("unterminated array-of-tables header"))?;
            let path = parse_key_path(rest[..end].trim())?;
            if path.is_empty() {
                return Err(error("empty array-of-tables path"));
            }
            ensure_table_array(&mut root, &path)?;
            current_path = path;
            continue;
        }
        if let Some(rest) = line.strip_prefix('[') {
            let end = rest
                .find(']')
                .ok_or_else(|| error("unterminated table header"))?;
            let path = parse_key_path(rest[..end].trim())?;
            if path.is_empty() {
                return Err(error("empty table path"));
            }
            ensure_table(&mut root, &path)?;
            current_path = path;
            continue;
        }
        let (key, value) = split_key_value(line)?;
        let key_path = parse_key_path(key.trim())?;
        if key_path.is_empty() {
            return Err(error("empty key"));
        }
        let table = table_for_path_mut(&mut root, &current_path)?;
        let target = nested_object_mut(table, &key_path[..key_path.len() - 1])?;
        target.insert(key_path[key_path.len() - 1].clone(), value);
    }
    Ok(Value::Object(root))
}

fn logical_lines(input: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in input.chars() {
        if let Some(q) = quote {
            current.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                current.push(ch);
            }
            '[' | '{' => {
                depth += 1;
                current.push(ch);
            }
            ']' | '}' => {
                depth = depth.saturating_sub(1);
                current.push(ch);
            }
            '\n' if depth == 0 => {
                lines.push(std::mem::take(&mut current));
            }
            '\r' if depth == 0 => {}
            _ => current.push(ch),
        }
    }
    if !current.trim().is_empty() {
        lines.push(current);
    }
    lines
}

fn strip_comment(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        if let Some(q) = quote {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                out.push(ch);
            }
            '#' => break,
            _ => out.push(ch),
        }
    }
    out
}

fn split_key_value(line: &str) -> Result<(&str, Value), String> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (index, ch) in line.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '=' => {
                let mut parser = ValueParser::new(&line[index + 1..]);
                let value = parser.parse_value()?;
                parser.skip_ws();
                if !parser.rest().trim().is_empty() {
                    return Err(error("trailing content after TOML value"));
                }
                return Ok((&line[..index], value));
            }
            _ => {}
        }
    }
    Err(error("expected '=' in TOML assignment"))
}

fn parse_key_path(text: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for ch in text.chars() {
        if let Some(q) = quote {
            if escaped {
                current.push(ch);
                escaped = false;
            } else if ch == '\\' && q == '"' {
                escaped = true;
            } else if ch == q {
                quote = None;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '.' => {
                parts.push(current.trim().to_owned());
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    if quote.is_some() {
        return Err(error("unterminated quoted key"));
    }
    parts.push(current.trim().to_owned());
    if parts.iter().any(String::is_empty) {
        return Err(error("empty key segment"));
    }
    Ok(parts)
}

fn ensure_table(root: &mut ObjectMap, path: &[String]) -> Result<(), String> {
    let mut table = root;
    for (index, component) in path.iter().enumerate() {
        let last = index + 1 == path.len();
        if !table.contains_key(component) {
            table.insert(component.clone(), Value::Object(ObjectMap::new()));
        }
        let entry = table.get_mut(component).expect("inserted component");
        match entry {
            Value::Object(child) => {
                if last {
                    return Ok(());
                }
                table = child;
            }
            Value::Array(items) => {
                let Value::Object(child) = items
                    .last_mut()
                    .ok_or_else(|| error("empty array-of-tables path"))?
                else {
                    return Err(error("array-of-tables entry is not a table"));
                };
                if last {
                    return Ok(());
                }
                table = child;
            }
            _ => return Err(error("table path crosses a scalar value")),
        }
    }
    Ok(())
}

fn ensure_table_array(root: &mut ObjectMap, path: &[String]) -> Result<(), String> {
    if path.is_empty() {
        return Err(error("empty array-of-tables path"));
    }
    let mut table = root;
    for component in &path[..path.len() - 1] {
        if !table.contains_key(component) {
            table.insert(component.clone(), Value::Object(ObjectMap::new()));
        }
        let entry = table.get_mut(component).expect("inserted component");
        table = match entry {
            Value::Object(child) => child,
            Value::Array(items) => {
                let Value::Object(child) = items
                    .last_mut()
                    .ok_or_else(|| error("empty array-of-tables path"))?
                else {
                    return Err(error("array-of-tables entry is not a table"));
                };
                child
            }
            _ => return Err(error("array-of-tables path crosses a scalar value")),
        };
    }
    let last = &path[path.len() - 1];
    if !table.contains_key(last) {
        table.insert(last.clone(), Value::Array(Vec::new()));
    }
    let entry = table.get_mut(last).expect("inserted array");
    let Value::Array(items) = entry else {
        return Err(error("array-of-tables path names a non-array value"));
    };
    items.push(Value::Object(ObjectMap::new()));
    Ok(())
}

fn table_for_path_mut<'a>(
    root: &'a mut ObjectMap,
    path: &[String],
) -> Result<&'a mut ObjectMap, String> {
    let mut table = root;
    for component in path {
        let entry = table
            .get_mut(component)
            .ok_or_else(|| error(format!("unknown table {component}")))?;
        table = match entry {
            Value::Object(child) => child,
            Value::Array(items) => {
                let Value::Object(child) = items
                    .last_mut()
                    .ok_or_else(|| error("empty array-of-tables path"))?
                else {
                    return Err(error("array-of-tables entry is not a table"));
                };
                child
            }
            _ => return Err(error("table path crosses a scalar value")),
        };
    }
    Ok(table)
}

fn nested_object_mut<'a>(
    table: &'a mut ObjectMap,
    path: &[String],
) -> Result<&'a mut ObjectMap, String> {
    let mut current = table;
    for component in path {
        if !current.contains_key(component) {
            current.insert(component.clone(), Value::Object(ObjectMap::new()));
        }
        let entry = current.get_mut(component).expect("inserted component");
        current = match entry {
            Value::Object(child) => child,
            _ => return Err(error("dotted key crosses a scalar value")),
        };
    }
    Ok(current)
}

struct ValueParser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> ValueParser<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while self
            .peek()
            .is_some_and(|ch| ch.is_whitespace() && ch != '\n')
        {
            self.bump();
        }
    }

    fn parse_value(&mut self) -> Result<Value, String> {
        self.skip_ws();
        match self.peek() {
            Some('"') => self.parse_basic_string().map(Value::String),
            Some('\'') => self.parse_literal_string().map(Value::String),
            Some('[') => self.parse_array(),
            Some('{') => self.parse_inline_table(),
            Some(_) => self.parse_bare(),
            None => Err(error("expected a TOML value")),
        }
    }

    fn parse_basic_string(&mut self) -> Result<String, String> {
        if self.rest().starts_with("\"\"\"") {
            self.pos += 3;
            let end = self
                .rest()
                .find("\"\"\"")
                .ok_or_else(|| error("unterminated multiline string"))?;
            let raw = &self.rest()[..end];
            self.pos += end + 3;
            return unescape(raw.trim_start_matches('\n'));
        }
        if self.bump() != Some('"') {
            return Err(error("expected string"));
        }
        let mut out = String::new();
        let mut escaped = false;
        while let Some(ch) = self.bump() {
            if escaped {
                match ch {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    'b' => out.push('\u{08}'),
                    'f' => out.push('\u{0c}'),
                    '"' => out.push('"'),
                    '\\' => out.push('\\'),
                    'u' => out.push(self.parse_unicode(4)?),
                    'U' => out.push(self.parse_unicode(8)?),
                    other => return Err(error(format!("unknown escape \\{other}"))),
                }
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                return Ok(out);
            } else if ch == '\n' {
                return Err(error("newline in basic string"));
            } else {
                out.push(ch);
            }
        }
        Err(error("unterminated string"))
    }

    fn parse_unicode(&mut self, digits: usize) -> Result<char, String> {
        if self.rest().len() < digits {
            return Err(error("incomplete unicode escape"));
        }
        let raw = &self.rest()[..digits];
        self.pos += digits;
        let code = u32::from_str_radix(raw, 16).map_err(|_| error("invalid unicode escape"))?;
        char::from_u32(code).ok_or_else(|| error("invalid unicode scalar"))
    }

    fn parse_literal_string(&mut self) -> Result<String, String> {
        if self.rest().starts_with("'''") {
            self.pos += 3;
            let end = self
                .rest()
                .find("'''")
                .ok_or_else(|| error("unterminated multiline literal string"))?;
            let raw = &self.rest()[..end];
            self.pos += end + 3;
            return Ok(raw.trim_start_matches('\n').to_owned());
        }
        if self.bump() != Some('\'') {
            return Err(error("expected literal string"));
        }
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch == '\'' {
                let raw = self.src[start..self.pos].to_owned();
                self.pos += 1;
                return Ok(raw);
            }
            if ch == '\n' {
                return Err(error("newline in literal string"));
            }
            self.bump();
        }
        Err(error("unterminated literal string"))
    }

    fn parse_array(&mut self) -> Result<Value, String> {
        self.bump(); // '['
        let mut items = Vec::new();
        loop {
            while self.peek().is_some_and(char::is_whitespace) {
                self.bump();
            }
            if self.peek() == Some(']') {
                self.bump();
                return Ok(Value::Array(items));
            }
            items.push(self.parse_value()?);
            while self.peek().is_some_and(char::is_whitespace) {
                self.bump();
            }
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some(']') => {
                    self.bump();
                    return Ok(Value::Array(items));
                }
                _ => return Err(error("expected ',' or ']' in TOML array")),
            }
        }
    }

    fn parse_inline_table(&mut self) -> Result<Value, String> {
        self.bump(); // '{'
        let mut map = ObjectMap::new();
        loop {
            while self.peek().is_some_and(char::is_whitespace) {
                self.bump();
            }
            if self.peek() == Some('}') {
                self.bump();
                return Ok(Value::Object(map));
            }
            let key_start = self.pos;
            let mut quote: Option<char> = None;
            let mut escaped = false;
            while let Some(ch) = self.peek() {
                if let Some(q) = quote {
                    self.bump();
                    if escaped {
                        escaped = false;
                    } else if ch == '\\' && q == '"' {
                        escaped = true;
                    } else if ch == q {
                        quote = None;
                    }
                    continue;
                }
                match ch {
                    '"' | '\'' => {
                        quote = Some(ch);
                        self.bump();
                    }
                    '=' => break,
                    _ => {
                        self.bump();
                    }
                }
            }
            let key = self.src[key_start..self.pos].trim();
            if self.bump() != Some('=') {
                return Err(error("expected '=' in inline table"));
            }
            let path = parse_key_path(key)?;
            if path.is_empty() {
                return Err(error("empty key in inline table"));
            }
            let value = self.parse_value()?;
            let target = nested_object_mut(&mut map, &path[..path.len() - 1])?;
            target.insert(path[path.len() - 1].clone(), value);
            while self.peek().is_some_and(char::is_whitespace) {
                self.bump();
            }
            match self.peek() {
                Some(',') => {
                    self.bump();
                }
                Some('}') => {
                    self.bump();
                    return Ok(Value::Object(map));
                }
                _ => return Err(error("expected ',' or '}' in inline table")),
            }
        }
    }

    fn parse_bare(&mut self) -> Result<Value, String> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() || matches!(ch, ',' | ']' | '}' | '#') {
                break;
            }
            self.bump();
        }
        let raw = &self.src[start..self.pos];
        match raw {
            "true" => return Ok(Value::Bool(true)),
            "false" => return Ok(Value::Bool(false)),
            _ => {}
        }
        if raw.contains(':') || (raw.contains('-') && !raw.starts_with('-')) {
            // TOML date/time local values travel as lexical strings.
            return Ok(Value::String(raw.to_owned()));
        }
        let cleaned: String = raw.chars().filter(|ch| *ch != '_').collect();
        let normalized = cleaned.strip_prefix('+').unwrap_or(&cleaned);
        if normalized.parse::<serde_json::Number>().is_ok() {
            return Ok(Value::Number(normalized.to_owned()));
        }
        Err(error(format!("invalid TOML value {raw:?}")))
    }
}

fn unescape(raw: &str) -> Result<String, String> {
    let mut parser = ValueParser::new(raw);
    let mut out = String::new();
    while let Some(ch) = parser.bump() {
        if ch == '\\' {
            let next = parser
                .bump()
                .ok_or_else(|| error("unterminated escape in multiline string"))?;
            match next {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'u' => out.push(parser.parse_unicode(4)?),
                'U' => out.push(parser.parse_unicode(8)?),
                other => out.push(other),
            }
        } else {
            out.push(ch);
        }
    }
    Ok(out)
}

/// Serialize a neutral value tree as deterministic TOML text.
pub fn emit(value: &Value) -> Result<String, String> {
    let Value::Object(root) = value else {
        return Err(error("TOML root must be a table"));
    };
    let mut out = String::new();
    emit_table(&mut out, &[], root)?;
    Ok(out)
}

fn emit_table(out: &mut String, prefix: &[String], table: &ObjectMap) -> Result<(), String> {
    // Scalars and scalar arrays first.
    for (key, value) in table.entries() {
        if is_scalar_like(value) {
            out.push_str(&format_key(key));
            out.push_str(" = ");
            emit_value(out, value)?;
            out.push('\n');
        }
    }
    // Then tables and arrays of tables.
    for (key, value) in table.entries() {
        match value {
            Value::Object(child) => {
                let mut path = prefix.to_vec();
                path.push(key.clone());
                ensure_separator(out);
                out.push_str(&format!("[{}]\n", format_path(&path)));
                emit_table(out, &path, child)?;
            }
            Value::Array(items)
                if !items.is_empty()
                    && items.iter().all(|item| matches!(item, Value::Object(_))) =>
            {
                let mut path = prefix.to_vec();
                path.push(key.clone());
                for item in items {
                    let Value::Object(child) = item else {
                        unreachable!()
                    };
                    ensure_separator(out);
                    out.push_str(&format!("[[{}]]\n", format_path(&path)));
                    emit_table(out, &path, child)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn ensure_separator(out: &mut String) {
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
}

fn is_scalar_like(value: &Value) -> bool {
    match value {
        Value::Object(_) => false,
        Value::Array(items) => {
            items.is_empty() || items.iter().any(|item| !matches!(item, Value::Object(_)))
        }
        _ => true,
    }
}

fn format_path(path: &[String]) -> String {
    path.iter()
        .map(|part| format_key(part))
        .collect::<Vec<_>>()
        .join(".")
}

fn format_key(key: &str) -> String {
    if !key.is_empty()
        && key
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        key.to_owned()
    } else {
        format_string(key)
    }
}

fn format_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn emit_value(out: &mut String, value: &Value) -> Result<(), String> {
    match value {
        Value::Null => return Err(error("TOML does not represent null")),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(number),
        Value::String(text) => out.push_str(&format_string(text)),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push_str(", ");
                }
                emit_value(out, item)?;
            }
            out.push(']');
        }
        Value::Object(_) => return Err(error("nested table inside an inline value")),
    }
    Ok(())
}

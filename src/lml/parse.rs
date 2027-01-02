//! Native `.lml` text parser.
//!
//! Parses the LML declarative surface used by the RS 3001 conformance corpus,
//! model declarations, mappings, grammar lens blocks, views, instances and
//! instance collections into the native document graph. The parser is a
//! hand-written recursive-descent scanner over the source text; it is
//! deliberately permissive about layout (whitespace and newlines are trivia)
//! and attaches 1-based source positions to positioned nodes.

use super::bounds::{BoundKind, LmlSecurityBounds};
use super::document::*;
use super::error::{LmlError, LmlResult};

type InstanceBodyParts = (
    Option<String>,
    Vec<LmlAttribute>,
    Vec<LmlAttribute>,
    Option<LmlInstance>,
);

/// Parse LML source text into the native document graph under the
/// documented default security bounds.
pub fn parse_lml(input: &str) -> LmlResult<LmlDocument> {
    parse_lml_with_bounds(input, &LmlSecurityBounds::default())
}

/// Parse LML source text with explicit grammar security bounds.
///
/// The input byte bound is enforced before lexing; recursive structure is
/// bounded while parsing; the resulting document tree is validated against
/// the remaining bounds before it is returned to callers (before runtime
/// compilation or materialization).
pub fn parse_lml_with_bounds(input: &str, bounds: &LmlSecurityBounds) -> LmlResult<LmlDocument> {
    bounds.check_input(input)?;
    let mut parser = Parser::new(input, bounds.clone());
    let mut document = LmlDocument {
        position: Some(parser.location(0)),
        ..Default::default()
    };
    let significant = input.trim_start();
    if significant.starts_with('\u{feff}') {
        let offset = input.len() - significant.len();
        let span = parser
            .location_with_length(offset, Some('\u{feff}'.len_utf8()))
            .span();
        return Err(
            LmlError::parse("LML source must not start with a byte-order mark")
                .with_code("parse/LML-001")
                .with_span(span),
        );
    }
    parser.parse_document_items(&mut document, false)?;
    bounds.validate_document(&document)?;
    Ok(document)
}

#[derive(Clone)]
struct Parser<'a> {
    src: &'a str,
    pos: usize,
    depth: usize,
    bounds: LmlSecurityBounds,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BodyKind {
    Class,
    Enum,
    DataType,
    Primitive,
}

#[derive(Default)]
struct Body {
    definition: Option<String>,
    comments: Vec<String>,
    attributes: Vec<LmlAttribute>,
    operations: Vec<LmlOperation>,
    constraints: Vec<LmlConstraint>,
    data_types: Vec<LmlDataType>,
    associations: Vec<LmlAssociation>,
    wire_mappings: Vec<LmlMapping>,
    serialization_mappings: Vec<LmlSerializationMapping>,
    string_formats: Vec<LmlStringFormat>,
    derived_fields: Vec<LmlDerivedField>,
    member_fields: Vec<LmlMemberField>,
    values: Vec<LmlValue>,
    is_abstract: bool,
    modifier: Option<String>,
    xml_namespace: Option<LmlNamespace>,
    nested_classifier: Vec<String>,
    from_table_name: Option<String>,
    from_table_artifact: Option<String>,
}

#[allow(clippy::large_enum_variant)]
enum ParsedMapping {
    Wire(Vec<LmlMapping>),
    Serialization(LmlSerializationMapping),
}

enum AssignmentValue {
    Literal(LmlLiteral),
    Instances(Vec<LmlInstance>),
}

impl<'a> Parser<'a> {
    fn new(src: &'a str, bounds: LmlSecurityBounds) -> Self {
        Self {
            src,
            pos: 0,
            depth: 0,
            bounds,
        }
    }

    fn enter_recursion(&mut self) -> LmlResult<()> {
        let next = self.depth.saturating_add(1);
        self.bounds.check_recursion_depth(next)?;
        self.depth = next;
        Ok(())
    }

    fn leave_recursion(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    fn check_collection_len(&self, current_len: usize) -> LmlResult<()> {
        let next = current_len.saturating_add(1);
        self.bounds.check_collection_length(next)?;
        Ok(())
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn eof(&self) -> bool {
        self.pos >= self.src.len()
    }

    fn peek_char(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn line_column_at(&self, offset: usize) -> (usize, usize) {
        let mut offset = offset.min(self.src.len());
        while offset > 0 && !self.src.is_char_boundary(offset) {
            offset -= 1;
        }
        let prefix = &self.src[..offset];
        let line = prefix.chars().filter(|c| *c == '\n').count() + 1;
        let column = prefix.rsplit('\n').next().unwrap_or("").chars().count() + 1;
        (line, column)
    }

    fn location(&self, offset: usize) -> SourcePosition {
        self.location_with_length(offset, None)
    }

    fn location_with_length(&self, offset: usize, length: Option<usize>) -> SourcePosition {
        let offset = offset.min(self.src.len());
        let (line, column) = self.line_column_at(offset);
        let (end_offset, end_line, end_column) = match length {
            Some(length) => {
                let mut end = (offset + length).min(self.src.len());
                while end > 0 && !self.src.is_char_boundary(end) {
                    end -= 1;
                }
                let (end_line, end_column) = self.line_column_at(end);
                (Some(end), Some(end_line), Some(end_column))
            }
            None => (Some(offset), Some(line), Some(column)),
        };
        SourcePosition {
            file: None,
            line: Some(line),
            column: Some(column),
            length,
            offset: Some(offset),
            end_offset,
            end_line,
            end_column,
        }
    }

    fn error(&self, message: impl Into<String>) -> LmlError {
        self.error_with_code("parse/LML-001", message)
    }

    fn error_with_code(&self, code: &str, message: impl Into<String>) -> LmlError {
        let length = self.src[self.pos.min(self.src.len())..]
            .chars()
            .next()
            .map(char::len_utf8);
        let position = self.location_with_length(self.pos, length);
        let span = position.span();
        let error = LmlError::parse(message).with_code(code).with_span(span);
        match (position.line, position.column) {
            (Some(line), Some(column)) => error.with_location(line, column),
            _ => error,
        }
    }

    // ---- trivia and lexical primitives ----

    fn skip_trivia(&mut self) -> LmlResult<()> {
        loop {
            while self.peek_char().is_some_and(char::is_whitespace) {
                self.bump();
            }
            if self.peek_char() == Some(';') {
                self.bump();
                continue;
            }
            if self.rest().starts_with("//") {
                while let Some(ch) = self.peek_char() {
                    if ch == '\n' {
                        break;
                    }
                    self.bump();
                }
                continue;
            }
            if self.rest().starts_with("/*") {
                let open = self.pos;
                self.pos += 2;
                match self.rest().find("*/") {
                    Some(end) => self.pos += end + 2,
                    None => {
                        // Anchor the diagnostic at the opening `/*`, matching
                        // the Ruby Preprocessor's parse/LML-002 location.
                        self.pos = open;
                        return Err(
                            self.error_with_code("parse/LML-002", "unterminated block comment")
                        );
                    }
                }
                continue;
            }
            return Ok(());
        }
    }

    fn skip_inline(&mut self) {
        while matches!(self.peek_char(), Some(' ' | '\t' | '\r')) {
            self.bump();
        }
    }

    fn consume_char(&mut self, ch: char) -> bool {
        if self.peek_char() == Some(ch) {
            self.bump();
            true
        } else {
            false
        }
    }

    fn expect_char(&mut self, ch: char) -> LmlResult<()> {
        self.skip_trivia()?;
        if self.consume_char(ch) {
            Ok(())
        } else {
            Err(self.error(format!("expected '{ch}'")))
        }
    }

    fn skip_trivia_keep_error(&mut self) {
        let _ = self.skip_trivia();
    }

    fn peek_keyword(&self, kw: &str) -> bool {
        if !self.rest().starts_with(kw) {
            return false;
        }
        let after = &self.rest()[kw.len()..];
        after
            .chars()
            .next()
            .is_none_or(|ch| !(ch.is_ascii_alphanumeric() || ch == '_'))
    }

    fn consume_keyword_now(&mut self, kw: &str) -> bool {
        if self.peek_keyword(kw) {
            self.pos += kw.len();
            true
        } else {
            false
        }
    }

    /// A declaration keyword in the grammar always carries a trailing
    /// space (`kw_class_sp` and friends), so `class:` or `value-` is an
    /// attribute/member name, not a declaration.
    fn peek_keyword_sp(&self, kw: &str) -> bool {
        if !self.peek_keyword(kw) {
            return false;
        }
        matches!(
            self.rest()[kw.len()..].chars().next(),
            Some(' ' | '\t' | '\n' | '\r')
        )
    }

    /// Whether the next token is a `definition` construct at body level
    /// (`definition { ... }` or `definition "..."`), not an attribute
    /// named `definition`.
    fn definition_keyword_ahead(&self) -> bool {
        if !self.peek_keyword("definition") {
            return false;
        }
        let mut probe = self.clone();
        probe.consume_keyword_now("definition");
        probe.skip_inline();
        matches!(probe.peek_char(), Some('{' | '"' | '\''))
    }

    /// Read a declaration name, allowing the grammar's `class_name`
    /// multi-run form (`data_type Banking Information {`) and optional
    /// parenthesized suffix. Quoted names keep their quoted content.
    fn read_class_name(&mut self) -> LmlResult<String> {
        self.skip_trivia()?;
        if matches!(self.peek_char(), Some('"' | '\'')) {
            return self.read_quoted_raw();
        }
        let mut name = self.read_word()?;
        loop {
            let save = self.pos;
            while matches!(self.peek_char(), Some(' ' | '\t')) {
                self.bump();
            }
            if self.pos == save {
                break;
            }
            let Some(next) = self.peek_char() else {
                self.pos = save;
                break;
            };
            let starts_run =
                next.is_ascii_alphanumeric() || matches!(next, '_' | '-' | ':' | '.');
            if !starts_run {
                self.pos = save;
                break;
            }
            let run_start = self.pos;
            while let Some(ch) = self.peek_char() {
                if ch.is_whitespace()
                    || matches!(
                        ch,
                        '{' | '}'
                            | '['
                            | ']'
                            | '('
                            | ')'
                            | ','
                            | ';'
                            | '='
                            | '"'
                            | '\''
                            | '#'
                            | '<'
                            | '>'
                    )
                {
                    break;
                }
                if ch == ':' && !self.rest().starts_with("::") {
                    break;
                }
                self.bump();
            }
            if self.pos == run_start {
                self.pos = save;
                break;
            }
            name.push(' ');
            name.push_str(&self.src[run_start..self.pos]);
        }
        if self.peek_char() == Some('(') {
            let paren_start = self.pos;
            let mut depth = 0usize;
            while let Some(ch) = self.bump() {
                if ch == '(' {
                    depth += 1;
                } else if ch == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            name.push_str(&self.src[paren_start..self.pos]);
        }
        Ok(name)
    }

    /// Read a bare word: name, type, model name, qualified name, numeric-ish
    /// cardinality token. Stops at whitespace, delimiters, single `:`, quotes.
    fn read_word(&mut self) -> LmlResult<String> {
        self.skip_trivia()?;
        let start = self.pos;
        let mut out = String::new();
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace()
                || matches!(
                    ch,
                    '{' | '}'
                        | '['
                        | ']'
                        | '('
                        | ')'
                        | ','
                        | ';'
                        | '='
                        | '"'
                        | '\''
                        | '#'
                        | '<'
                        | '>'
                )
            {
                break;
            }
            if ch == ':' {
                if self.rest().starts_with("::") {
                    out.push_str("::");
                    self.pos += 2;
                    continue;
                }
                break;
            }
            // Name and type runs include `+` and `-` (Ruby `namechar`
            // and `type_run`); only whitespace and delimiters end a word.
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        if self.pos == start || out.is_empty() {
            return Err(self.error("expected a name"));
        }
        Ok(out)
    }

    fn read_quoted_raw(&mut self) -> LmlResult<String> {
        let quote = self
            .bump()
            .ok_or_else(|| self.error("expected a quoted string"))?;
        if quote != '"' && quote != '\'' {
            return Err(self.error("expected a quoted string"));
        }
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err(self.error("unterminated string literal"));
            };
            if ch == quote {
                return Ok(out);
            }
            if ch == '\\' {
                let Some(next) = self.bump() else {
                    return Err(self.error("unterminated escape sequence"));
                };
                match next {
                    'n' => out.push('\n'),
                    't' => out.push('\t'),
                    'r' => out.push('\r'),
                    '\\' => out.push('\\'),
                    '"' => out.push('"'),
                    '\'' => out.push('\''),
                    other => {
                        out.push('\\');
                        out.push(other);
                    }
                }
            } else {
                out.push(ch);
            }
        }
    }

    fn read_scalar(&mut self) -> LmlResult<String> {
        self.skip_trivia()?;
        if matches!(self.peek_char(), Some('"' | '\'')) {
            self.read_quoted_raw()
        } else {
            self.read_word()
        }
    }

    fn read_line_rest(&mut self) -> String {
        self.skip_inline();
        let start = self.pos;
        while let Some(ch) = self.peek_char() {
            if ch == '\n' || ch == '\r' {
                break;
            }
            self.bump();
        }
        self.src[start..self.pos].trim_end().to_string()
    }

    fn consume_comment(&mut self, target: &mut Vec<String>) -> LmlResult<bool> {
        if self.rest().starts_with("**") {
            self.pos += 2;
            let start = self.pos;
            while let Some(ch) = self.peek_char() {
                if ch == '\n' || ch == '\r' {
                    break;
                }
                self.bump();
            }
            target.push(self.src[start..self.pos].trim().to_string());
            return Ok(true);
        }
        if self.rest().starts_with("*|") {
            self.pos += 2;
            let Some(end) = self.rest().find("|*") else {
                return Err(self.error("unterminated block comment"));
            };
            // Ruby `Transform#strip_block_layout` strips the capture, so
            // the block's leading/trailing layout is not comment text.
            target.push(self.rest()[..end].trim().to_string());
            self.pos += end + 2;
            return Ok(true);
        }
        Ok(false)
    }

    // ---- primitive syntax helpers ----

    fn read_type_token(&mut self) -> LmlResult<(String, bool)> {
        self.skip_trivia()?;
        if matches!(self.peek_char(), Some('"' | '\'')) {
            return Ok((self.read_quoted_raw()?, true));
        }
        let mut kind = self.read_word()?;
        while self.rest().starts_with("[]") {
            kind.push_str("[]");
            self.pos += 2;
        }
        if self.rest().starts_with(":(") {
            kind.push_str(":(");
            self.pos += 2;
            let mut depth = 1usize;
            while let Some(ch) = self.bump() {
                kind.push(ch);
                if ch == '(' {
                    depth += 1;
                } else if ch == ')' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
        }
        Ok((kind, false))
    }

    fn read_definition_text(&mut self) -> LmlResult<String> {
        self.skip_trivia()?;
        if self.consume_char('=') || self.consume_char(':') {
            self.skip_trivia()?;
        }
        if self.peek_char() == Some('{') {
            self.read_braced_definition()
        } else if matches!(self.peek_char(), Some('"' | '\'')) {
            self.read_quoted_raw()
        } else {
            Ok(self.read_line_rest().trim().to_string())
        }
    }

    fn read_braced_definition(&mut self) -> LmlResult<String> {
        self.expect_char('{')?;
        let mut depth = 1usize;
        let mut out = String::new();
        while let Some(ch) = self.peek_char() {
            if ch == '\\' {
                out.push(ch);
                self.bump();
                if let Some(next) = self.bump() {
                    out.push(next);
                }
                continue;
            }
            if ch == '{' {
                depth += 1;
                out.push(ch);
                self.bump();
                continue;
            }
            if ch == '}' {
                depth -= 1;
                self.bump();
                if depth == 0 {
                    return Ok(normalize_definition(&out));
                }
                out.push('}');
                continue;
            }
            out.push(ch);
            self.bump();
        }
        Err(self.error("unterminated definition block"))
    }

    fn read_pattern(&mut self) -> LmlResult<String> {
        self.skip_trivia()?;
        if self.peek_char() != Some('/') {
            return self.read_scalar();
        }
        self.bump();
        let mut out = String::new();
        loop {
            let Some(ch) = self.bump() else {
                return Err(self.error("unterminated pattern literal"));
            };
            if ch == '\\' {
                out.push(ch);
                if let Some(next) = self.bump() {
                    out.push(next);
                }
                continue;
            }
            if ch == '/' {
                return Ok(out);
            }
            out.push(ch);
        }
    }

    fn parse_cardinality_from_token(token: &str) -> LmlCardinality {
        let token = token.trim().trim_matches(|c| c == '[' || c == ']').trim();
        if let Some((min, max)) = token.split_once("..") {
            LmlCardinality {
                min: if min.is_empty() {
                    None
                } else {
                    Some(min.to_string())
                },
                max: if max.is_empty() {
                    None
                } else {
                    Some(max.to_string())
                },
            }
        } else if token.is_empty() {
            LmlCardinality::default()
        } else {
            LmlCardinality {
                min: Some(token.to_string()),
                max: None,
            }
        }
    }

    fn parse_cardinality_bracket(&mut self) -> LmlResult<LmlCardinality> {
        self.skip_inline();
        if !self.consume_char('[') {
            return Err(self.error("expected '['"));
        }
        let start = self.pos;
        while let Some(ch) = self.peek_char() {
            if ch == ']' {
                break;
            }
            self.bump();
        }
        let token = self.src[start..self.pos].to_string();
        if !self.consume_char(']') {
            return Err(self.error("expected ']'"));
        }
        Ok(Self::parse_cardinality_from_token(&token))
    }

    // ---- document level ----

    fn parse_document_items(
        &mut self,
        document: &mut LmlDocument,
        stop_on_brace: bool,
    ) -> LmlResult<()> {
        self.enter_recursion()?;
        let result = self.parse_document_items_inner(document, stop_on_brace);
        self.leave_recursion();
        result
    }

    fn parse_document_items_inner(
        &mut self,
        document: &mut LmlDocument,
        stop_on_brace: bool,
    ) -> LmlResult<()> {
        loop {
            self.skip_trivia()?;
            if self.eof() {
                if stop_on_brace {
                    return Err(self.error("unterminated block"));
                }
                return Ok(());
            }
            if self.peek_char() == Some('}') {
                if stop_on_brace {
                    return Ok(());
                }
                return Err(self.error("unexpected '}'"));
            }
            if self.consume_comment(&mut document.comments)? {
                continue;
            }
            if self.peek_char() == Some('#') {
                self.bump();
                let _ = self.read_line_rest();
                continue;
            }
            if self.peek_keyword("lml") {
                self.consume_keyword_now("lml");
                self.skip_trivia()?;
                if matches!(self.peek_char(), Some('"' | '\'')) {
                    let quote_pos = self.pos;
                    let version = self.read_quoted_raw()?;
                    let inner_start = quote_pos + 1;
                    let inner_end = self.pos.saturating_sub(1);
                    document.position = Some(self.location_with_length(
                        inner_start,
                        Some(inner_end.saturating_sub(inner_start)),
                    ));
                    document.lml_version = Some(version);
                } else {
                    let version_start = self.pos;
                    let version = self.read_scalar()?;
                    document.position = Some(self.location_with_length(
                        version_start,
                        Some(self.pos.saturating_sub(version_start)),
                    ));
                    document.lml_version = Some(version);
                }
                continue;
            }
            if self.peek_keyword("require") {
                self.consume_keyword_now("require");
                document.requires.push(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("include") {
                self.consume_keyword_now("include");
                document.include_paths.push(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("title") {
                self.consume_keyword_now("title");
                document.title = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("caption") {
                self.consume_keyword_now("caption");
                document.caption = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("fontname") {
                self.consume_keyword_now("fontname");
                document.fontname = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("import") {
                self.consume_keyword_now("import");
                let path = self.read_scalar()?;
                document
                    .view_imports
                    .push(LmlViewImport { path: Some(path) });
                continue;
            }
            if self.peek_keyword("show") {
                self.consume_keyword_now("show");
                let names = self.parse_view_name_list()?;
                document.show_filter = Some(LmlViewFilter {
                    entity_names: names,
                });
                continue;
            }
            if self.peek_keyword("hide") {
                self.consume_keyword_now("hide");
                let names = self.parse_view_name_list()?;
                document.hide_filter = Some(LmlViewFilter {
                    entity_names: names,
                });
                continue;
            }
            if self.peek_keyword("models") {
                self.consume_keyword_now("models");
                let name = self.read_scalar()?;
                self.skip_trivia()?;
                if self.peek_keyword("version") {
                    self.consume_keyword_now("version");
                    let version = self.read_scalar()?;
                    document.model_versions.push((name.clone(), version));
                }
                document.name = Some(name);
                self.expect_char('{')?;
                self.parse_document_items(document, true)?;
                self.expect_char('}')?;
                continue;
            }
            if self.peek_keyword("view") {
                self.consume_keyword_now("view");
                let name = self.read_scalar()?;
                document.name = Some(name);
                self.expect_char('{')?;
                self.parse_document_items(document, true)?;
                self.expect_char('}')?;
                continue;
            }
            if self.peek_keyword("diagram") {
                self.consume_keyword_now("diagram");
                if stop_on_brace {
                    // Inside a models block a diagram is a Diagram node.
                    let diagram = self.parse_diagram_node()?;
                    document.diagrams.push(diagram);
                } else {
                    // At the top level `diagram Name { ... }` opens the
                    // document scope (the legacy `.lutaml` view wrapper).
                    let name = self.read_scalar()?;
                    document.name = Some(name);
                    self.expect_char('{')?;
                    self.parse_document_items(document, true)?;
                    self.expect_char('}')?;
                }
                continue;
            }
            if self.peek_keyword("namespace") {
                self.consume_keyword_now("namespace");
                let namespace = self.parse_namespace_declaration()?;
                document.namespaces.push(namespace);
                continue;
            }
            if self.peek_keyword("fidelity") {
                self.consume_keyword_now("fidelity");
                document.fidelity = Some(self.parse_fidelity()?);
                continue;
            }
            if self.peek_keyword("mapping") {
                self.consume_keyword_now("mapping");
                match self.parse_mapping_block()? {
                    ParsedMapping::Serialization(mapping) => {
                        document.serialization_mappings.push(mapping)
                    }
                    ParsedMapping::Wire(_) => {}
                }
                continue;
            }
            if self.peek_keyword("grammar") {
                self.consume_keyword_now("grammar");
                document.grammars.push(self.parse_grammar_declaration()?);
                continue;
            }
            if self.peek_keyword("instances") {
                self.consume_keyword_now("instances");
                let collection = self.parse_instances_collection()?;
                document.instances = Some(collection);
                continue;
            }
            if self.peek_keyword("instance") {
                self.consume_keyword_now("instance");
                let instance = self.parse_instance_decl(true)?;
                document.instance = Some(Box::new(instance));
                continue;
            }
            if self.peek_keyword("association") {
                self.consume_keyword_now("association");
                document.associations.push(self.parse_association()?);
                continue;
            }

            // Declarations with optional visibility / abstract prefixes.
            let start = self.pos;
            let mut visibility = "public".to_string();
            if self.peek_keyword("public") {
                self.consume_keyword_now("public");
                visibility = "public".into();
            } else if self.peek_keyword("private") {
                self.consume_keyword_now("private");
                visibility = "private".into();
            } else if self.peek_keyword("protected") {
                self.consume_keyword_now("protected");
                visibility = "protected".into();
            }
            self.skip_trivia()?;
            let is_abstract = self.consume_keyword_now("abstract");
            self.skip_trivia()?;
            let _ = start;

            if self.peek_keyword("class") || self.peek_keyword("interface") {
                let class = self.parse_class(visibility, is_abstract)?;
                document.classes.push(class);
                continue;
            }
            if self.peek_keyword("package") {
                let package = self.parse_package(visibility)?;
                document.packages.push(package);
                continue;
            }
            if self.peek_keyword("enum") {
                let enumeration = self.parse_enum(visibility, is_abstract)?;
                document.enums.push(enumeration);
                continue;
            }
            if self.peek_keyword("data_type") {
                let data_type = self.parse_data_type(visibility, is_abstract)?;
                document.data_types.push(data_type);
                continue;
            }
            if self.peek_keyword("primitive") {
                let primitive = self.parse_primitive(visibility, is_abstract)?;
                document.primitives.push(primitive);
                continue;
            }
            if self.looks_like_instance_header() {
                let instance = self.parse_instance_decl(false)?;
                document.instance = Some(Box::new(instance));
                continue;
            }
            return Err(self.error("unexpected token in document"));
        }
    }

    fn parse_view_name_list(&mut self) -> LmlResult<Vec<String>> {
        let mut names = Vec::new();
        loop {
            self.skip_inline();
            if self.eof() || matches!(self.peek_char(), Some('\n' | '\r' | '}')) {
                break;
            }
            if self.peek_keyword("import")
                || self.peek_keyword("show")
                || self.peek_keyword("hide")
                || self.peek_keyword("title")
                || self.peek_keyword("caption")
                || self.peek_keyword("fontname")
                || self.peek_keyword("class")
                || self.peek_keyword("enum")
                || self.peek_keyword("package")
                || self.peek_keyword("data_type")
                || self.peek_keyword("primitive")
                || self.peek_keyword("**")
                || self.rest().starts_with("*|")
            {
                break;
            }
            let name = self.read_scalar()?;
            names.push(name);
            self.skip_inline();
            if self.consume_char(',') {
                continue;
            }
        }
        Ok(names)
    }

    fn parse_fidelity(&mut self) -> LmlResult<LmlFidelity> {
        let mut fidelity = LmlFidelity::default();
        self.skip_trivia()?;
        if self.peek_char() == Some('{') {
            self.expect_char('{')?;
            loop {
                self.skip_trivia()?;
                if self.consume_char('}') {
                    break;
                }
                let key = self.read_scalar()?;
                self.skip_trivia()?;
                let value = self.read_scalar()?;
                let flag = value.trim() == "true";
                match key.as_str() {
                    "hideMembers" => fidelity.hide_members = Some(flag),
                    "hideOtherClasses" => fidelity.hide_other_classes = Some(flag),
                    other => return Err(self.error(format!("unknown fidelity member '{other}'"))),
                }
            }
        } else {
            while let Some(key) = self.take_fidelity_key() {
                self.skip_trivia()?;
                let value = self.read_scalar()?;
                let flag = value.trim() == "true";
                match key.as_str() {
                    "hideMembers" => fidelity.hide_members = Some(flag),
                    "hideOtherClasses" => fidelity.hide_other_classes = Some(flag),
                    _ => {}
                }
            }
        }
        Ok(fidelity)
    }

    fn take_fidelity_key(&mut self) -> Option<String> {
        let save = self.pos;
        self.skip_trivia_keep_error();
        if self.peek_char() == Some('}') || self.eof() {
            self.pos = save;
            return None;
        }
        if self.peek_keyword("hideMembers") {
            self.consume_keyword_now("hideMembers");
            return Some("hideMembers".into());
        }
        if self.peek_keyword("hideOtherClasses") {
            self.consume_keyword_now("hideOtherClasses");
            return Some("hideOtherClasses".into());
        }
        self.pos = save;
        None
    }

    // ---- declarations ----

    fn parse_namespace_declaration(&mut self) -> LmlResult<LmlNamespace> {
        let start = self.pos;
        self.skip_trivia()?;
        if matches!(self.peek_char(), Some('"' | '\'')) {
            // In-class reference form: namespace "uri" [prefix "p"]
            let uri = self.read_quoted_raw()?;
            let mut namespace = LmlNamespace {
                uri: Some(uri),
                position: Some(self.location(start)),
                ..Default::default()
            };
            self.skip_inline();
            if self.peek_keyword("prefix") {
                self.consume_keyword_now("prefix");
                namespace.prefix = Some(self.read_scalar()?);
            }
            return Ok(namespace);
        }
        let name = self.read_scalar()?;
        let mut namespace = LmlNamespace {
            name: Some(name),
            position: Some(self.location(start)),
            ..Default::default()
        };
        self.skip_trivia()?;
        if self.peek_char() == Some('{') {
            self.expect_char('{')?;
            loop {
                self.skip_trivia()?;
                if self.consume_char('}') {
                    break;
                }
                if self.peek_keyword("uri") {
                    self.consume_keyword_now("uri");
                    namespace.uri = Some(self.read_scalar()?);
                } else if self.peek_keyword("prefix") {
                    self.consume_keyword_now("prefix");
                    namespace.prefix = Some(self.read_scalar()?);
                } else {
                    let key = self.read_scalar()?;
                    let value = self.read_scalar()?;
                    match key.as_str() {
                        "uri" => namespace.uri = Some(value),
                        "prefix" => namespace.prefix = Some(value),
                        _ => {}
                    }
                }
            }
        }
        Ok(namespace)
    }

    fn parse_class(&mut self, visibility: String, is_abstract: bool) -> LmlResult<LmlUmlClass> {
        if !self.consume_keyword_now("class") {
            self.consume_keyword_now("interface");
        }
        self.skip_trivia()?;
        let name_start = self.pos;
        let name = self.read_class_name()?;
        let name_length = Some(self.pos.saturating_sub(name_start));
        let mut parent_class = None;
        let mut stereotypes = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.rest().starts_with("<<") {
                self.pos += 2;
                let Some(end) = self.rest().find(">>") else {
                    return Err(self.error("unterminated stereotype"));
                };
                stereotypes.push(self.rest()[..end].trim().to_string());
                self.pos += end + 2;
                continue;
            }
            if self.peek_char() == Some('<') {
                self.bump();
                parent_class = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_char() == Some('{') {
                break;
            }
            if self.eof() {
                return Err(self.error("unexpected end of input in class header"));
            }
            break;
        }
        self.expect_char('{')?;
        let body = self.parse_body(BodyKind::Class)?;
        self.expect_char('}')?;
        Ok(LmlUmlClass {
            name: Some(name),
            definition: body.definition,
            stereotype: if stereotypes.is_empty() {
                Vec::new()
            } else {
                stereotypes
            },
            visibility,
            comments: body.comments,
            is_abstract: is_abstract || body.is_abstract,
            nested_classifier: body.nested_classifier,
            r#type: None,
            attributes: body.attributes,
            modifier: body
                .modifier
                .or_else(|| is_abstract.then(|| "abstract".to_string())),
            constraints: body.constraints,
            operations: body.operations,
            data_types: body.data_types,
            associations: body.associations,
            wire_mappings: body.wire_mappings,
            string_formats: body.string_formats,
            derived_fields: body.derived_fields,
            serialization_mappings: body.serialization_mappings,
            xml_namespace: body.xml_namespace,
            parent_class,
            position: Some(self.location_with_length(name_start, name_length)),
        })
    }

    fn parse_enum(&mut self, visibility: String, is_abstract: bool) -> LmlResult<LmlEnum> {
        self.consume_keyword_now("enum");
        self.skip_trivia()?;
        let name_start = self.pos;
        let name = self.read_class_name()?;
        let name_length = Some(self.pos.saturating_sub(name_start));
        let stereotypes = self.parse_stickers()?;
        self.expect_char('{')?;
        let body = self.parse_body(BodyKind::Enum)?;
        self.expect_char('}')?;
        Ok(LmlEnum {
            name: Some(name),
            definition: body.definition,
            keyword: "enumeration".into(),
            stereotype: stereotypes,
            visibility,
            is_abstract: is_abstract || body.is_abstract,
            attributes: body.attributes,
            modifier: body.modifier,
            member_fields: body.member_fields,
            from_table_name: body.from_table_name,
            from_table_artifact: body.from_table_artifact,
            operations: body.operations,
            values: body.values,
            position: Some(self.location_with_length(name_start, name_length)),
        })
    }

    fn parse_data_type(&mut self, visibility: String, is_abstract: bool) -> LmlResult<LmlDataType> {
        self.consume_keyword_now("data_type");
        self.skip_trivia()?;
        let name_start = self.pos;
        let name = self.read_class_name()?;
        let name_length = Some(self.pos.saturating_sub(name_start));
        let stereotypes = self.parse_stickers()?;
        self.expect_char('{')?;
        let body = self.parse_body(BodyKind::DataType)?;
        self.expect_char('}')?;
        Ok(LmlDataType {
            name: Some(name),
            wire_mappings: body.wire_mappings,
            derived_fields: body.derived_fields,
            serialization_mappings: body.serialization_mappings,
            definition: body.definition,
            keyword: "dataType".into(),
            stereotype: stereotypes,
            visibility,
            is_abstract: is_abstract || body.is_abstract,
            nested_classifier: body.nested_classifier,
            r#type: None,
            attributes: body.attributes,
            modifier: body
                .modifier
                .or_else(|| is_abstract.then(|| "abstract".to_string())),
            constraints: body.constraints,
            operations: body.operations,
            data_types: body.data_types,
            associations: body.associations,
            position: Some(self.location_with_length(name_start, name_length)),
        })
    }

    fn parse_primitive(
        &mut self,
        visibility: String,
        is_abstract: bool,
    ) -> LmlResult<LmlPrimitiveType> {
        self.consume_keyword_now("primitive");
        self.skip_trivia()?;
        let name_start = self.pos;
        let name = self.read_class_name()?;
        let name_length = Some(self.pos.saturating_sub(name_start));
        let stereotypes = self.parse_stickers()?;
        let mut primitive = LmlPrimitiveType {
            name: Some(name),
            keyword: "primitive".into(),
            definition: None,
            stereotype: stereotypes,
            visibility,
            is_abstract,
            attributes: Vec::new(),
            operations: Vec::new(),
            associations: Vec::new(),
            position: Some(self.location_with_length(name_start, name_length)),
        };
        self.skip_trivia()?;
        if self.peek_char() == Some('{') {
            self.expect_char('{')?;
            let body = self.parse_body(BodyKind::Primitive)?;
            self.expect_char('}')?;
            primitive.definition = body.definition;
            primitive.is_abstract = primitive.is_abstract || body.is_abstract;
            primitive.attributes = body.attributes;
            primitive.operations = body.operations;
            primitive.associations = body.associations;
            if !body.comments.is_empty() {
                // Primitive has no comments field; nothing to attach.
            }
        }
        Ok(primitive)
    }

    fn parse_stickers(&mut self) -> LmlResult<Vec<String>> {
        let mut stereotypes = Vec::new();
        loop {
            self.skip_inline();
            if !self.rest().starts_with("<<") {
                break;
            }
            self.pos += 2;
            let Some(end) = self.rest().find(">>") else {
                return Err(self.error("unterminated stereotype"));
            };
            stereotypes.push(self.rest()[..end].trim().to_string());
            self.pos += end + 2;
        }
        Ok(stereotypes)
    }

    fn parse_package(&mut self, visibility: String) -> LmlResult<LmlPackage> {
        self.enter_recursion()?;
        let result = self.parse_package_inner(visibility);
        self.leave_recursion();
        result
    }

    fn parse_package_inner(&mut self, visibility: String) -> LmlResult<LmlPackage> {
        self.consume_keyword_now("package");
        self.skip_trivia()?;
        let name_start = self.pos;
        let name = self.read_class_name()?;
        let name_length = Some(self.pos.saturating_sub(name_start));
        let stereotypes = self.parse_stickers()?;
        self.expect_char('{')?;
        let mut package = LmlPackage {
            name: Some(name),
            stereotype: stereotypes,
            visibility,
            position: Some(self.location_with_length(name_start, name_length)),
            ..Default::default()
        };
        loop {
            self.skip_trivia()?;
            if self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated package"));
            }
            let mut comments = Vec::new();
            if self.consume_comment(&mut comments)? {
                continue;
            }
            if self.peek_keyword("definition") {
                self.consume_keyword_now("definition");
                package.definition = Some(self.read_definition_text()?);
                continue;
            }
            if self.peek_keyword("string_format") {
                self.consume_keyword_now("string_format");
                package
                    .default_string_formats
                    .push(self.parse_string_format()?);
                continue;
            }
            if self.peek_keyword("diagram") {
                self.consume_keyword_now("diagram");
                package.diagrams.push(self.parse_diagram_node()?);
                continue;
            }
            let mut item_visibility = "public".to_string();
            if self.consume_keyword_now("public") {
                item_visibility = "public".into();
            } else if self.consume_keyword_now("private") {
                item_visibility = "private".into();
            } else if self.consume_keyword_now("protected") {
                item_visibility = "protected".into();
            }
            self.skip_trivia()?;
            let item_abstract = self.consume_keyword_now("abstract");
            self.skip_trivia()?;
            if self.peek_keyword("class") || self.peek_keyword("interface") {
                package
                    .classes
                    .push(self.parse_class(item_visibility, item_abstract)?);
            } else if self.peek_keyword("enum") {
                package
                    .enums
                    .push(self.parse_enum(item_visibility, item_abstract)?);
            } else if self.peek_keyword("data_type") {
                package
                    .data_types
                    .push(self.parse_data_type(item_visibility, item_abstract)?);
            } else if self.peek_keyword("package") {
                package.packages.push(self.parse_package(item_visibility)?);
            } else {
                return Err(self.error("unexpected token in package"));
            }
        }
        Ok(package)
    }

    fn parse_diagram_node(&mut self) -> LmlResult<LmlDiagram> {
        let start = self.pos;
        let name = self.read_class_name()?;
        let mut diagram = LmlDiagram {
            name: Some(name),
            position: Some(self.location(start)),
            visibility: "public".into(),
            ..Default::default()
        };
        self.skip_trivia()?;
        if self.peek_char() == Some('{') {
            self.expect_char('{')?;
            loop {
                self.skip_trivia()?;
                if self.consume_char('}') {
                    break;
                }
                if self.peek_keyword("definition") {
                    self.consume_keyword_now("definition");
                    diagram.definition = Some(self.read_definition_text()?);
                } else {
                    let key = self.read_scalar()?;
                    let value = self.read_scalar()?;
                    match key.as_str() {
                        "keyword" => diagram.keyword = Some(value),
                        "package_id" => diagram.package_id = Some(value),
                        "package_name" => diagram.package_name = Some(value),
                        "diagram_type" => diagram.diagram_type = Some(value),
                        _ => {}
                    }
                }
            }
        }
        diagram.position =
            Some(self.location_with_length(start, Some(self.pos.saturating_sub(start))));
        Ok(diagram)
    }

    fn parse_body(&mut self, kind: BodyKind) -> LmlResult<Body> {
        self.enter_recursion()?;
        let result = self.parse_body_inner(kind);
        self.leave_recursion();
        result
    }

    fn parse_body_inner(&mut self, kind: BodyKind) -> LmlResult<Body> {
        let mut body = Body::default();
        loop {
            self.skip_trivia()?;
            if self.eof() {
                return Err(self.error("unterminated body"));
            }
            if self.peek_char() == Some('}') {
                return Ok(body);
            }
            if self.consume_comment(&mut body.comments)? {
                continue;
            }
            if self.definition_keyword_ahead() {
                self.consume_keyword_now("definition");
                body.definition = Some(self.read_definition_text()?);
                continue;
            }
            if self.peek_keyword_sp("abstract") {
                self.consume_keyword_now("abstract");
                self.skip_inline();
                if matches!(self.peek_char(), Some('t' | 'f')) && self.rest().starts_with("true") {
                    self.consume_keyword_now("true");
                    body.is_abstract = true;
                } else {
                    body.is_abstract = true;
                }
                continue;
            }
            if self.peek_keyword_sp("modifier") {
                self.consume_keyword_now("modifier");
                body.modifier = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword_sp("visibility") {
                self.consume_keyword_now("visibility");
                let _ = self.read_scalar()?;
                continue;
            }
            if self.peek_keyword_sp("namespace") {
                self.consume_keyword_now("namespace");
                let namespace = self.parse_namespace_declaration()?;
                body.xml_namespace = Some(namespace);
                continue;
            }
            if self.peek_keyword_sp("attribute") {
                self.consume_keyword_now("attribute");
                body.attributes.push(self.parse_attribute_keyword()?);
                continue;
            }
            if self.peek_keyword_sp("mapping") {
                self.consume_keyword_now("mapping");
                match self.parse_mapping_block()? {
                    ParsedMapping::Wire(entries) => body.wire_mappings.extend(entries),
                    ParsedMapping::Serialization(mapping) => {
                        body.serialization_mappings.push(mapping)
                    }
                }
                continue;
            }
            if self.peek_keyword_sp("derive") {
                self.consume_keyword_now("derive");
                let name = self.read_scalar()?;
                self.skip_trivia()?;
                let _ = self.consume_char(':');
                let (kind, _) = self.read_type_token()?;
                body.derived_fields.push(LmlDerivedField {
                    name: Some(name),
                    r#type: Some(kind),
                });
                continue;
            }
            if self.peek_keyword_sp("string_format") {
                self.consume_keyword_now("string_format");
                body.string_formats.push(self.parse_string_format()?);
                continue;
            }
            if self.peek_keyword_sp("member_fields") && kind == BodyKind::Enum {
                self.consume_keyword_now("member_fields");
                self.expect_char('{')?;
                loop {
                    self.skip_trivia()?;
                    if self.consume_char('}') {
                        break;
                    }
                    let field_start = self.pos;
                    let field_name = self.read_scalar()?;
                    let name_end = self.pos;
                    let field_type = self.read_scalar()?;
                    body.member_fields.push(LmlMemberField {
                        name: Some(field_name),
                        r#type: Some(field_type),
                        position: Some(self.location_with_length(
                            field_start,
                            Some(name_end.saturating_sub(field_start)),
                        )),
                    });
                }
                continue;
            }
            if self.peek_keyword_sp("from_table") && kind == BodyKind::Enum {
                self.consume_keyword_now("from_table");
                body.from_table_name = Some(self.read_scalar()?);
                self.skip_trivia()?;
                if self.peek_char() == Some('{') {
                    self.expect_char('{')?;
                    loop {
                        self.skip_trivia()?;
                        if self.consume_char('}') {
                            break;
                        }
                        if self.peek_keyword("artifact") {
                            self.consume_keyword_now("artifact");
                            body.from_table_artifact = Some(self.read_scalar()?);
                        } else {
                            let _ = self.read_scalar()?;
                            let _ = self.read_scalar();
                        }
                    }
                }
                continue;
            }
            if self.peek_keyword_sp("value")
                && kind == BodyKind::Enum
                && {
                    let mut probe = self.clone();
                    probe.consume_keyword_now("value");
                    probe.skip_inline();
                    !matches!(probe.peek_char(), Some('{' | '}'))
                }
            {
                self.consume_keyword_now("value");
                let name = self.read_scalar()?;
                let member = self.parse_enum_value_member(name, false)?;
                body.attributes.push(member);
                continue;
            }
            if self.peek_keyword_sp("values") && kind == BodyKind::Enum {
                self.consume_keyword_now("values");
                self.expect_char('{')?;
                loop {
                    self.skip_trivia()?;
                    if self.consume_char('}') {
                        break;
                    }
                    let name = self.read_scalar()?;
                    body.attributes.push(LmlAttribute {
                        name: Some(name),
                        visibility: "public".into(),
                        ..Default::default()
                    });
                    self.skip_inline();
                    self.consume_char(',');
                }
                continue;
            }
            if self.peek_keyword_sp("constraint") {
                self.consume_keyword_now("constraint");
                body.constraints.push(self.parse_constraint()?);
                continue;
            }
            if self.peek_keyword_sp("association") {
                self.consume_keyword_now("association");
                body.associations.push(self.parse_association()?);
                continue;
            }
            if self.peek_keyword_sp("data_type") {
                let nested = self.parse_data_type("public".into(), false)?;
                body.data_types.push(nested);
                continue;
            }
            if self.peek_keyword_sp("class") || self.peek_keyword_sp("interface") {
                let nested = self.parse_class("public".into(), false)?;
                body.nested_classifier
                    .push(nested.name.clone().unwrap_or_default());
                continue;
            }
            if self.peek_keyword_sp("enum") {
                // Nested enum in a class: preserve as a data_type-like entity
                // is not in the schema; keep member names as nested classifiers.
                let nested = self.parse_enum("public".into(), false)?;
                body.nested_classifier
                    .push(nested.name.clone().unwrap_or_default());
                continue;
            }
            if self.peek_char() == Some('#') {
                if self.looks_like_protected_declaration() {
                    self.bump();
                    let start = self.pos;
                    let name = self.read_scalar()?;
                    self.skip_inline();
                    if self.peek_char() == Some('(') {
                        let operation =
                            self.parse_operation_after_name("protected", name, start)?;
                        body.operations.push(operation);
                    } else {
                        let attribute =
                            self.parse_bare_attribute_after_name("protected".into(), name, start)?;
                        body.attributes.push(attribute);
                    }
                    continue;
                }
                self.bump();
                let comment = self.read_line_rest();
                body.comments.push(comment.trim().to_string());
                continue;
            }
            let start = self.pos;
            let (visibility, symbol_used) = match self.peek_char() {
                Some('+') => {
                    self.bump();
                    ("public".to_string(), true)
                }
                Some('-') => {
                    self.bump();
                    ("private".to_string(), true)
                }
                Some('~') => {
                    self.bump();
                    ("package".to_string(), true)
                }
                _ => ("public".to_string(), false),
            };
            let name = self.read_scalar()?;
            self.skip_inline();
            if self.peek_char() == Some('(') && !symbol_used {
                let operation = self.parse_operation_after_name(&visibility, name, start)?;
                body.operations.push(operation);
                continue;
            }
            if self.peek_char() == Some('(') {
                let operation = self.parse_operation_after_name(&visibility, name, start)?;
                body.operations.push(operation);
                continue;
            }
            if kind == BodyKind::Enum && self.peek_char() == Some('{') {
                let member = self.parse_enum_value_member(name, true)?;
                body.attributes.push(member);
                continue;
            }
            let attribute = self.parse_bare_attribute_after_name(visibility, name, start)?;
            if kind == BodyKind::Enum && attribute.r#type.is_none() {
                // `enum Color { RED GREEN BLUE }` — treat the remainder of
                // the line as the member's declared type, as the Ruby parser
                // does.
                let rest = self.read_line_rest();
                let trimmed = rest.trim();
                if !trimmed.is_empty() {
                    let mut attribute = attribute;
                    attribute.r#type = Some(trimmed.to_string());
                    body.attributes.push(attribute);
                    continue;
                }
            } else if kind == BodyKind::Enum {
                // The bare-member remainder was already captured as type by
                // parse_bare_attribute_after_name when not followed by ':'.
                let mut attribute = attribute;
                if attribute.r#type.is_none() {
                    let rest = self.read_line_rest();
                    let trimmed = rest.trim();
                    if !trimmed.is_empty() {
                        attribute.r#type = Some(trimmed.to_string());
                    }
                }
                body.attributes.push(attribute);
                continue;
            }
            body.attributes.push(attribute);
        }
    }

    fn looks_like_protected_declaration(&self) -> bool {
        let mut probe = self.clone();
        if probe.bump() != Some('#') {
            return false;
        }
        probe.skip_inline();
        match probe.peek_char() {
            Some(ch) if ch.is_ascii_alphabetic() || ch == '_' || ch == '"' || ch == '\'' => {}
            _ => return false,
        }
        let line_end = probe.rest().find('\n').unwrap_or(probe.rest().len());
        let line = &probe.rest()[..line_end];
        line.contains('(') || line.contains(':') || line.contains('[') || line.contains('{')
    }

    fn parse_attribute_keyword(&mut self) -> LmlResult<LmlAttribute> {
        self.skip_trivia()?;
        let name_start = self.pos;
        let name = self.read_scalar()?;
        let name_length = Some(self.pos.saturating_sub(name_start));
        let mut attribute = LmlAttribute {
            name: Some(name),
            visibility: "public".into(),
            position: Some(self.location_with_length(name_start, name_length)),
            ..Default::default()
        };
        loop {
            self.skip_inline();
            match self.peek_char() {
                Some(',') => {
                    self.bump();
                    let (kind, literal) = self.read_type_token()?;
                    attribute.r#type = Some(kind);
                    attribute.literal = literal;
                }
                Some(':') => {
                    self.bump();
                    let (kind, literal) = self.read_type_token()?;
                    attribute.r#type = Some(kind);
                    attribute.literal = literal;
                }
                Some('{') => {
                    self.parse_attribute_options(&mut attribute)?;
                    break;
                }
                _ => {
                    if self.peek_keyword("as") {
                        self.consume_keyword_now("as");
                        self.skip_inline();
                        self.consume_char(':');
                        attribute.xml_role = Some(self.read_scalar()?);
                        continue;
                    }
                    break;
                }
            }
        }
        Ok(attribute)
    }

    fn parse_attribute_options(&mut self, attribute: &mut LmlAttribute) -> LmlResult<()> {
        self.expect_char('{')?;
        loop {
            self.skip_trivia()?;
            if self.eof() {
                return Err(self.error("unterminated attribute options"));
            }
            if self.consume_char('}') {
                return Ok(());
            }
            let mut ignored = Vec::new();
            if self.consume_comment(&mut ignored)? {
                continue;
            }
            if self.peek_keyword("type") {
                self.consume_keyword_now("type");
                let (kind, literal) = self.read_type_token()?;
                attribute.r#type = Some(kind);
                attribute.literal = literal;
                continue;
            }
            if self.peek_keyword("cardinality") {
                self.consume_keyword_now("cardinality");
                let token = self.read_scalar()?;
                attribute.cardinality = Some(Self::parse_cardinality_from_token(&token));
                continue;
            }
            if self.peek_keyword("values") {
                self.consume_keyword_now("values");
                self.skip_trivia()?;
                if self.peek_char() == Some('{') {
                    self.expect_char('{')?;
                    loop {
                        self.skip_trivia()?;
                        if self.consume_char('}') {
                            break;
                        }
                        attribute.value_set.push(self.read_scalar()?);
                        self.skip_inline();
                        self.consume_char(',');
                    }
                } else {
                    let reference = self.read_scalar()?;
                    if attribute.r#type.as_deref().unwrap_or("").is_empty() {
                        attribute.r#type = Some(reference);
                    }
                }
                continue;
            }
            if self.peek_keyword("pattern") {
                self.consume_keyword_now("pattern");
                attribute.pattern = Some(self.read_pattern()?);
                continue;
            }
            if self.peek_keyword("definition") {
                let mut probe = self.clone();
                probe.consume_keyword_now("definition");
                probe.skip_inline();
                if matches!(probe.peek_char(), Some('=') | Some(':')) {
                    self.consume_keyword_now("definition");
                    self.skip_inline();
                    self.bump();
                    let literal = self.parse_literal_value()?;
                    attribute
                        .properties
                        .push(property_from_literal("definition".into(), literal));
                } else {
                    self.consume_keyword_now("definition");
                    attribute.definition = Some(self.read_definition_text()?);
                }
                continue;
            }
            if self.peek_keyword("as") {
                self.consume_keyword_now("as");
                self.skip_inline();
                self.consume_char(':');
                attribute.xml_role = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("literal") {
                self.consume_keyword_now("literal");
                self.skip_inline();
                attribute.literal = !self.rest().starts_with("false");
                if self.rest().starts_with("true") || self.rest().starts_with("false") {
                    let _ = self.read_scalar();
                }
                continue;
            }
            let name = if self.peek_keyword("default") {
                self.consume_keyword_now("default");
                "default".to_string()
            } else {
                self.read_scalar()?
            };
            self.skip_inline();
            if matches!(self.peek_char(), Some('=') | Some(':')) {
                self.bump();
            }
            let literal = self.parse_literal_value()?;
            attribute
                .properties
                .push(property_from_literal(name, literal));
        }
    }

    fn parse_bare_attribute_after_name(
        &mut self,
        visibility: String,
        name: String,
        start: usize,
    ) -> LmlResult<LmlAttribute> {
        let mut attribute = LmlAttribute {
            name: Some(name),
            visibility,
            position: Some(self.location(start)),
            ..Default::default()
        };
        self.skip_inline();
        if self.peek_char() == Some(':') {
            self.bump();
            let stickers = self.parse_stickers()?;
            if !stickers.is_empty() {
                attribute.stereotype = stickers;
            }
            let (kind, literal) = self.read_type_token()?;
            attribute.r#type = Some(kind);
            attribute.literal = literal;
        } else if self.rest().starts_with("<<") {
            let stickers = self.parse_stickers()?;
            if !stickers.is_empty() {
                attribute.stereotype = stickers;
            }
            if self.consume_char(':') {
                let more = self.parse_stickers()?;
                if !more.is_empty() {
                    attribute.stereotype.extend(more);
                }
            }
            if !attribute.stereotype.is_empty()
                && !matches!(
                    self.peek_char(),
                    None | Some('\n' | '\r' | '{' | '}' | '[' | ';')
                )
            {
                let (kind, literal) = self.read_type_token()?;
                attribute.r#type = Some(kind);
                attribute.literal = literal;
            }
        } else if self.peek_char() == Some('[') {
            attribute.cardinality = Some(self.parse_cardinality_bracket()?);
        } else if self.peek_char() != Some('{')
            && self.peek_char() != Some('}')
            && self.peek_char().is_some()
            && self.peek_char() != Some('\n')
            && self.peek_char() != Some('\r')
            && self.peek_char() != Some(';')
        {
            // Remainder of the line is the type (qualified names, spaces).
            let start_type = self.pos;
            while let Some(ch) = self.peek_char() {
                if ch == '\n' || ch == '\r' || ch == '}' || ch == ';' {
                    break;
                }
                if ch == '{' {
                    break;
                }
                self.bump();
            }
            let text = self.src[start_type..self.pos].trim().to_string();
            if !text.is_empty() {
                attribute.r#type = Some(text);
            }
        }
        loop {
            self.skip_inline();
            if self.peek_char() == Some('[') {
                attribute.cardinality = Some(self.parse_cardinality_bracket()?);
                continue;
            }
            if self.peek_keyword("as") {
                self.consume_keyword_now("as");
                self.skip_inline();
                self.consume_char(':');
                attribute.xml_role = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_char() == Some('{') {
                self.parse_attribute_options(&mut attribute)?;
                break;
            }
            break;
        }
        Ok(attribute)
    }

    fn parse_operation_after_name(
        &mut self,
        visibility: &str,
        name: String,
        start: usize,
    ) -> LmlResult<LmlOperation> {
        self.expect_char('(')?;
        let mut parameters = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.consume_char(')') {
                break;
            }
            let mut direction = "in".to_string();
            if self.peek_keyword("inout") {
                self.consume_keyword_now("inout");
                direction = "inout".into();
            } else if self.peek_keyword("out") {
                self.consume_keyword_now("out");
                direction = "out".into();
            } else if self.peek_keyword("in") {
                self.consume_keyword_now("in");
                direction = "in".into();
            }
            let parameter_name = self.read_scalar()?;
            self.skip_trivia()?;
            let mut kind = None;
            if self.consume_char(':') {
                let (parameter_type, _) = self.read_type_token()?;
                kind = Some(parameter_type);
            }
            self.skip_trivia()?;
            let mut default = None;
            if self.consume_char('=') {
                let literal = self.parse_literal_value()?;
                default = Some(literal_to_plain_string(&literal));
            }
            parameters.push(LmlOperationParameter {
                name: Some(parameter_name),
                r#type: kind,
                direction,
                default,
            });
            self.skip_trivia()?;
            if self.consume_char(',') {
                continue;
            }
            if self.consume_char(')') {
                break;
            }
            return Err(self.error("expected ',' or ')' in operation parameters"));
        }
        self.skip_trivia()?;
        let mut return_type = None;
        let mut return_cardinality = None;
        if self.consume_char(':') {
            let (kind, _) = self.read_type_token()?;
            return_type = Some(kind);
            self.skip_trivia()?;
            if self.peek_char() == Some('[') {
                return_cardinality = Some(self.parse_cardinality_bracket()?);
            }
        }
        let mut stereotypes = Vec::new();
        self.skip_trivia()?;
        if self.peek_char() == Some('{') {
            self.expect_char('{')?;
            loop {
                self.skip_trivia()?;
                if self.consume_char('}') {
                    break;
                }
                stereotypes.push(self.read_scalar()?);
                self.skip_trivia()?;
                self.consume_char(',');
            }
        }
        Ok(LmlOperation {
            name: Some(name),
            definition: None,
            keyword: None,
            stereotype: stereotypes,
            visibility: visibility.to_string(),
            id: None,
            return_type,
            return_cardinality,
            parameter_type: None,
            is_static: false,
            is_abstract: false,
            owned_parameter: parameters,
            position: Some(self.location_with_length(start, Some(self.pos.saturating_sub(start)))),
        })
    }

    fn parse_enum_value_member(
        &mut self,
        name: String,
        direct_definition: bool,
    ) -> LmlResult<LmlAttribute> {
        let start = self.pos;
        let mut member = LmlAttribute {
            name: Some(name),
            visibility: "public".into(),
            position: Some(self.location(start)),
            ..Default::default()
        };
        self.skip_inline();
        if self.peek_char() != Some('{') {
            return Ok(member);
        }
        self.expect_char('{')?;
        loop {
            self.skip_trivia()?;
            if self.eof() {
                return Err(self.error("unterminated value member"));
            }
            if self.consume_char('}') {
                return Ok(member);
            }
            let mut ignored = Vec::new();
            if self.consume_comment(&mut ignored)? {
                continue;
            }
            if self.peek_keyword("definition") {
                self.consume_keyword_now("definition");
                let text = self.read_definition_text()?;
                if direct_definition {
                    // A bare member with a body is attribute-shaped in the
                    // Ruby grammar (`enum_member_with_payload`): its
                    // definition belongs to the member itself, so the
                    // canonical form renders it as a bare attribute.
                    member.definition = Some(text);
                } else {
                    // The `value` construct routes the block's definition to
                    // a `description` payload entry and keeps the `value`
                    // header.
                    member.attributes.push(LmlAttribute {
                        name: Some("description".into()),
                        visibility: "public".into(),
                        r#type: Some(text),
                        ..Default::default()
                    });
                }
                continue;
            }
            if self.peek_keyword("instance") {
                self.consume_keyword_now("instance");
                let instance = self.parse_instance_decl(true)?;
                member.instances.push(instance);
                continue;
            }
            let property_name = self.read_scalar()?;
            self.skip_inline();
            if matches!(self.peek_char(), Some('=') | Some(':')) {
                self.bump();
            }
            let literal = self.parse_literal_value()?;
            member
                .properties
                .push(property_from_literal(property_name, literal));
        }
    }

    fn parse_constraint(&mut self) -> LmlResult<LmlConstraint> {
        let start = self.pos - "constraint".len();
        self.skip_inline();
        let name = if matches!(self.peek_char(), Some('{')) {
            None
        } else {
            Some(self.read_scalar()?)
        };
        let mut constraint = LmlConstraint {
            name,
            visibility: "public".into(),
            position: Some(self.location(start)),
            ..Default::default()
        };
        self.skip_trivia()?;
        if self.peek_char() == Some('{') {
            self.expect_char('{')?;
            loop {
                self.skip_trivia()?;
                if self.consume_char('}') {
                    break;
                }
                if self.peek_keyword("definition") {
                    self.consume_keyword_now("definition");
                    constraint.definition = Some(self.read_definition_text()?);
                } else if self.peek_keyword("body") {
                    self.consume_keyword_now("body");
                    constraint.body = Some(self.read_definition_text()?);
                } else if self.peek_keyword("keyword") {
                    self.consume_keyword_now("keyword");
                    constraint.keyword = Some(self.read_scalar()?);
                } else if self.peek_keyword("visibility") {
                    self.consume_keyword_now("visibility");
                    let _ = self.read_scalar()?;
                } else {
                    let key = self.read_scalar()?;
                    if self.peek_keyword("stereotype") {
                        self.consume_keyword_now("stereotype");
                        constraint.stereotype.push(self.read_scalar()?);
                        continue;
                    }
                    let value = self.read_scalar()?;
                    match key.as_str() {
                        "type" => constraint.r#type = Some(value),
                        "weight" => constraint.weight = Some(value),
                        "status" => constraint.status = Some(value),
                        "keyword" => constraint.keyword = Some(value),
                        "body" => constraint.body = Some(value),
                        "definition" => constraint.definition = Some(value),
                        _ => {}
                    }
                }
            }
        }
        constraint.position =
            Some(self.location_with_length(start, Some(self.pos.saturating_sub(start))));
        Ok(constraint)
    }

    fn parse_association(&mut self) -> LmlResult<LmlAssociation> {
        let start = self.pos - "association".len();
        self.skip_inline();
        let name = if matches!(self.peek_char(), Some('{')) {
            None
        } else {
            Some(self.read_scalar()?)
        };
        let mut association = LmlAssociation {
            name,
            visibility: "public".into(),
            position: Some(self.location(start)),
            ..Default::default()
        };
        self.expect_char('{')?;
        loop {
            self.skip_trivia()?;
            if self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated association"));
            }
            if self.peek_keyword("definition") {
                self.consume_keyword_now("definition");
                association.definition = Some(self.read_definition_text()?);
                continue;
            }
            if self.peek_keyword("owner_type") {
                self.consume_keyword_now("owner_type");
                association.owner_end_type = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("member_type") {
                self.consume_keyword_now("member_type");
                association.member_end_type = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("owner") {
                self.consume_keyword_now("owner");
                association.owner_end = Some(self.read_scalar()?);
                self.parse_association_end_tail(
                    &mut association.owner_end_attribute_name,
                    &mut association.owner_end_cardinality,
                )?;
                continue;
            }
            if self.peek_keyword("member") {
                self.consume_keyword_now("member");
                association.member_end = Some(self.read_scalar()?);
                self.parse_association_end_tail(
                    &mut association.member_end_attribute_name,
                    &mut association.member_end_cardinality,
                )?;
                continue;
            }
            if self.peek_keyword("static") {
                self.consume_keyword_now("static");
                association.static_ = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("action") {
                self.consume_keyword_now("action");
                self.expect_char('{')?;
                let mut action = LmlAction::default();
                loop {
                    self.skip_trivia()?;
                    if self.consume_char('}') {
                        break;
                    }
                    let key = self.read_scalar()?;
                    let value = self.read_scalar()?;
                    match key.as_str() {
                        "verb" => action.verb = Some(value),
                        "direction" => action.direction = Some(value),
                        _ => {}
                    }
                }
                association.action = Some(action);
                continue;
            }
            let key = self.read_scalar()?;
            let value = self.read_scalar()?;
            match key.as_str() {
                "owner_end" => association.owner_end = Some(value),
                "member_end" => association.member_end = Some(value),
                "owner_end_attribute_name" => association.owner_end_attribute_name = Some(value),
                "member_end_attribute_name" => association.member_end_attribute_name = Some(value),
                "keyword" => association.keyword = Some(value),
                _ => {}
            }
        }
        association.position =
            Some(self.location_with_length(start, Some(self.pos.saturating_sub(start))));
        Ok(association)
    }

    fn parse_association_end_tail(
        &mut self,
        attribute_name: &mut Option<String>,
        cardinality: &mut Option<LmlCardinality>,
    ) -> LmlResult<()> {
        self.skip_inline();
        if self.consume_char('#') {
            let start = self.pos;
            while let Some(ch) = self.peek_char() {
                if ch.is_whitespace() || ch == '[' || ch == '}' {
                    break;
                }
                self.bump();
            }
            *attribute_name = Some(self.src[start..self.pos].to_string());
            self.skip_inline();
        }
        if self.peek_char() == Some('[') {
            *cardinality = Some(self.parse_cardinality_bracket()?);
        }
        Ok(())
    }

    fn parse_string_format(&mut self) -> LmlResult<LmlStringFormat> {
        self.skip_trivia()?;
        self.consume_char(':');
        let format = self.read_scalar()?;
        let mut string_format = LmlStringFormat {
            format: Some(format),
            ..Default::default()
        };
        self.skip_trivia()?;
        if self.peek_char() == Some('{') {
            self.expect_char('{')?;
            loop {
                self.skip_trivia()?;
                if self.consume_char('}') {
                    break;
                }
                let key = self.read_scalar()?;
                let value = self.read_scalar()?;
                match key.as_str() {
                    "artifact" => string_format.artifact = Some(value),
                    "root" => string_format.root = Some(value),
                    _ => {}
                }
            }
        }
        Ok(string_format)
    }

    fn parse_grammar_declaration(&mut self) -> LmlResult<LmlGrammarDeclaration> {
        let start = self.pos - "grammar".len();
        let name = self.read_scalar()?;
        let mut grammar = LmlGrammarDeclaration {
            name: Some(name),
            position: Some(self.location(start)),
            ..Default::default()
        };
        self.expect_char('{')?;
        loop {
            self.skip_trivia()?;
            if self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated grammar block"));
            }
            if self.peek_keyword("source") {
                self.consume_keyword_now("source");
                grammar.source = Some(self.read_scalar()?);
            } else if self.peek_keyword("root") {
                self.consume_keyword_now("root");
                grammar.root = Some(self.read_scalar()?);
            } else if self.peek_keyword("rule") {
                self.consume_keyword_now("rule");
                grammar.rule.push(self.read_line_rest());
            } else if self.peek_keyword("put") {
                self.consume_keyword_now("put");
                grammar.put.push(self.read_line_rest());
            } else if self.peek_keyword("bounds") {
                self.consume_keyword_now("bounds");
                self.expect_char('{')?;
                loop {
                    self.skip_trivia()?;
                    if self.consume_char('}') {
                        break;
                    }
                    if self.eof() {
                        return Err(self.error("unterminated bounds block"));
                    }
                    let key = self.read_scalar()?;
                    let value = self.read_scalar()?;
                    if BoundKind::from_key(&key).is_none() {
                        return Err(self.error(format!("unknown security bound {key:?}")));
                    }
                    self.set_grammar_bound(&mut grammar, &key, &value)?;
                }
            } else {
                let key = self.read_scalar()?;
                let value = self.read_line_rest();
                match key.as_str() {
                    "source" => grammar.source = Some(value.trim().to_string()),
                    "root" => grammar.root = Some(value.trim().to_string()),
                    _ if BoundKind::from_key(&key).is_some() => {
                        self.set_grammar_bound(&mut grammar, &key, value.trim())?;
                    }
                    _ => {}
                }
            }
        }
        grammar.position =
            Some(self.location_with_length(start, Some(self.pos.saturating_sub(start))));
        Ok(grammar)
    }

    fn set_grammar_bound(
        &mut self,
        grammar: &mut LmlGrammarDeclaration,
        key: &str,
        raw: &str,
    ) -> LmlResult<()> {
        let Some(kind) = BoundKind::from_key(key) else {
            return Err(self.error(format!("unknown security bound {key:?}")));
        };
        let value = raw.trim().parse::<usize>().map_err(|_| {
            self.error(format!(
                "invalid value {raw:?} for {key}: expected a non-negative integer"
            ))
        })?;
        grammar.bounds.set(kind, value);
        Ok(())
    }

    fn parse_mapping_block(&mut self) -> LmlResult<ParsedMapping> {
        let start = self.pos;
        let format = self.read_scalar()?;
        self.skip_trivia()?;
        let target = if self.peek_char() == Some('{') {
            None
        } else {
            Some(self.read_scalar()?)
        };
        let mut mapping = LmlSerializationMapping {
            format: Some(format.clone()),
            target,
            position: Some(self.location(start)),
            ..Default::default()
        };
        let mut wire_entries = Vec::new();
        self.expect_char('{')?;
        loop {
            self.skip_trivia()?;
            if self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated mapping block"));
            }
            if self.peek_keyword("element") {
                self.consume_keyword_now("element");
                mapping.element_name = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("namespace") {
                self.consume_keyword_now("namespace");
                mapping.namespace_ref = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("mixed_content") {
                self.consume_keyword_now("mixed_content");
                mapping.mixed_content = true;
                continue;
            }
            if self.peek_keyword("map_element") {
                self.consume_keyword_now("map_element");
                let wire = self.read_scalar()?;
                let field = self.read_scalar()?;
                mapping.rules.push(LmlMappingRule {
                    kind: Some("element".into()),
                    wire: Some(wire),
                    field: Some(field),
                    mode: None,
                    value_map: None,
                    discriminator: None,
                    polymorphic_map: std::collections::BTreeMap::new(),
                });
                continue;
            }
            if self.peek_keyword("map_attribute") {
                self.consume_keyword_now("map_attribute");
                let wire = self.read_scalar()?;
                let field = self.read_scalar()?;
                mapping.rules.push(LmlMappingRule {
                    kind: Some("attribute".into()),
                    wire: Some(wire),
                    field: Some(field),
                    mode: None,
                    value_map: None,
                    discriminator: None,
                    polymorphic_map: std::collections::BTreeMap::new(),
                });
                continue;
            }
            if self.peek_keyword("map_content") {
                self.consume_keyword_now("map_content");
                let field = self.read_scalar()?;
                let value_map = self.parse_rule_value_map_option()?;
                mapping.rules.push(LmlMappingRule {
                    kind: Some("content".into()),
                    wire: None,
                    field: Some(field),
                    mode: None,
                    value_map,
                    discriminator: None,
                    polymorphic_map: std::collections::BTreeMap::new(),
                });
                continue;
            }
            if self.peek_keyword("map_key") {
                self.consume_keyword_now("map_key");
                let first = self.read_scalar()?;
                let field = if first == "to_instance" || first == "as_attribute" {
                    self.read_scalar()?
                } else {
                    first
                };
                // The Ruby model does not carry a mode for `map_key`; the
                // canonical form always renders `map_key to_instance <field>`.
                mapping.rules.push(LmlMappingRule {
                    kind: Some("key".into()),
                    wire: None,
                    field: Some(field),
                    mode: None,
                    value_map: None,
                    discriminator: None,
                    polymorphic_map: std::collections::BTreeMap::new(),
                });
                continue;
            }
            if self.peek_keyword("map_value") {
                self.consume_keyword_now("map_value");
                let first = self.read_scalar()?;
                let (mode, field) = if first == "to_instance" || first == "as_attribute" {
                    (Some(first), self.read_scalar()?)
                } else {
                    (Some("to_instance".to_string()), first)
                };
                mapping.rules.push(LmlMappingRule {
                    kind: Some("value".into()),
                    wire: None,
                    field: Some(field),
                    mode,
                    value_map: None,
                    discriminator: None,
                    polymorphic_map: std::collections::BTreeMap::new(),
                });
                continue;
            }
            if self.peek_keyword("map") {
                self.consume_keyword_now("map");
                self.skip_inline();
                let quoted = matches!(self.peek_char(), Some('"' | '\''));
                let first = self.read_scalar()?;
                self.skip_inline();
                let mut has_to = false;
                if self.consume_char(',') {
                    self.skip_trivia()?;
                }
                if self.peek_keyword("to") {
                    self.consume_keyword_now("to");
                    self.skip_inline();
                    self.consume_char(':');
                    has_to = true;
                }
                if has_to {
                    let field = self.read_scalar()?;
                    wire_entries.push(LmlMapping {
                        format: Some(format.clone()),
                        wire: Some(first),
                        to: Some(field),
                    });
                } else {
                    self.skip_inline();
                    let second = if self
                        .peek_char()
                        .is_none_or(|c| c == '\n' || c == '\r' || c == '}' || c == ';')
                    {
                        None
                    } else {
                        Some(self.read_scalar()?)
                    };
                    // Match the grammar's `map_args`: a quoted token is the
                    // wire name (optionally followed by the field); a bare
                    // word is the field (`map mixed_content`).
                    let (wire, field) = if quoted {
                        (Some(first), second)
                    } else {
                        (None, Some(first))
                    };
                    mapping.rules.push(LmlMappingRule {
                        kind: Some("map".into()),
                        wire,
                        field,
                        mode: None,
                        value_map: None,
                        discriminator: None,
                        polymorphic_map: std::collections::BTreeMap::new(),
                    });
                }
                continue;
            }
            let key = self.read_scalar()?;
            let value = self.read_scalar()?;
            match key.as_str() {
                "format" => {}
                _ => {
                    let _ = value;
                }
            }
        }
        mapping.position =
            Some(self.location_with_length(start, Some(self.pos.saturating_sub(start))));
        if !wire_entries.is_empty()
            && mapping.rules.is_empty()
            && mapping.element_name.is_none()
            && mapping.namespace_ref.is_none()
            && !mapping.mixed_content
            && mapping.target.is_none()
        {
            Ok(ParsedMapping::Wire(wire_entries))
        } else {
            for entry in wire_entries {
                mapping.rules.push(LmlMappingRule {
                    kind: Some("map".into()),
                    wire: entry.wire,
                    field: entry.to,
                    mode: None,
                    value_map: None,
                    discriminator: None,
                    polymorphic_map: std::collections::BTreeMap::new(),
                });
            }
            Ok(ParsedMapping::Serialization(mapping))
        }
    }

    /// Parse the optional `value_map` suffix of a mapping rule:
    /// `map_content value value_map { to { nil empty } }` (a comma and colon
    /// separators are tolerated, as is an options block closing the rule).
    fn parse_rule_value_map_option(&mut self) -> LmlResult<Option<LmlValueMap>> {
        let saved = self.pos;
        self.skip_trivia()?;
        if self.peek_char() == Some(',') {
            self.bump();
            self.skip_trivia()?;
        }
        if self.peek_keyword("value_map") {
            self.consume_keyword_now("value_map");
            self.skip_inline();
            if matches!(self.peek_char(), Some(':') | Some('=')) {
                self.bump();
            }
            self.skip_trivia()?;
            return Ok(Some(self.parse_value_map_block()?));
        }
        if self.peek_char() == Some('{') {
            self.expect_char('{')?;
            let mut found = None;
            loop {
                self.skip_trivia()?;
                if self.consume_char('}') {
                    break;
                }
                if self.eof() {
                    return Err(self.error("unterminated mapping rule options"));
                }
                if self.peek_keyword("value_map") {
                    self.consume_keyword_now("value_map");
                    self.skip_inline();
                    if matches!(self.peek_char(), Some(':') | Some('=')) {
                        self.bump();
                    }
                    self.skip_trivia()?;
                    found = Some(self.parse_value_map_block()?);
                    continue;
                }
                let _ = self.read_scalar()?;
                self.skip_inline();
                if matches!(self.peek_char(), Some(':') | Some('=')) {
                    self.bump();
                }
                self.skip_trivia()?;
                if self.peek_char() == Some('{') {
                    self.skip_brace_group()?;
                } else if !matches!(self.peek_char(), Some('}') | None) {
                    let _ = self.read_scalar()?;
                }
            }
            return Ok(found);
        }
        self.pos = saved;
        Ok(None)
    }

    fn skip_brace_group(&mut self) -> LmlResult<()> {
        self.expect_char('{')?;
        let mut depth = 1usize;
        while depth > 0 {
            let Some(ch) = self.bump() else {
                return Err(self.error("unterminated brace group"));
            };
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                '"' | '\'' => {
                    while let Some(inner) = self.bump() {
                        if inner == ch {
                            break;
                        }
                        if inner == '\\' {
                            let _ = self.bump();
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn parse_value_map_block(&mut self) -> LmlResult<LmlValueMap> {
        self.expect_char('{')?;
        let mut map = LmlValueMap::default();
        loop {
            self.skip_trivia()?;
            if self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated value_map block"));
            }
            let direction = self.read_value_map_token()?;
            self.skip_inline();
            if matches!(self.peek_char(), Some(':') | Some('=')) {
                self.bump();
            }
            self.skip_trivia()?;
            self.expect_char('{')?;
            let mut entries = std::collections::BTreeMap::new();
            loop {
                self.skip_trivia()?;
                if self.consume_char('}') {
                    break;
                }
                if self.eof() {
                    return Err(self.error("unterminated value_map entry block"));
                }
                let key = self.read_value_map_token()?;
                self.skip_inline();
                if matches!(self.peek_char(), Some(':') | Some('=')) {
                    self.bump();
                }
                self.skip_trivia()?;
                let value = self.read_value_map_token()?;
                entries.insert(key, value);
                self.skip_inline();
                self.consume_char(',');
            }
            match direction.as_str() {
                "from" => map.from = entries,
                "to" => map.to = entries,
                other => return Err(self.error(format!("unknown value_map direction {other:?}"))),
            }
            self.skip_inline();
            self.consume_char(',');
        }
        Ok(map)
    }

    fn read_value_map_token(&mut self) -> LmlResult<String> {
        self.skip_inline();
        if self.peek_char() == Some(':') {
            self.bump();
        }
        self.skip_inline();
        let token = if matches!(self.peek_char(), Some('"' | '\'')) {
            self.read_quoted_raw()?
        } else {
            self.read_word()?
        };
        Ok(token.trim_start_matches(':').to_owned())
    }

    // ---- instances ----

    fn parse_instance_decl(&mut self, keyword_consumed: bool) -> LmlResult<LmlInstance> {
        self.enter_recursion()?;
        let result = self.parse_instance_decl_inner(keyword_consumed);
        self.leave_recursion();
        result
    }

    fn parse_instance_decl_inner(&mut self, keyword_consumed: bool) -> LmlResult<LmlInstance> {
        let start = if keyword_consumed {
            self.pos.saturating_sub("instance".len())
        } else {
            self.pos
        };
        // If the caller did not consume the `instance` keyword, consume it
        // when it is present; typed instance headers have no keyword.
        if !keyword_consumed {
            self.consume_keyword_now("instance");
        }
        let mut name = None;
        let mut instance_type = None;
        let mut parent = None;
        loop {
            self.skip_trivia()?;
            if self.peek_char() == Some('{') {
                break;
            }
            if self.eof() {
                return Err(self.error("unexpected end of input in instance header"));
            }
            if self.peek_keyword("extends") {
                self.consume_keyword_now("extends");
                parent = Some(self.read_scalar()?);
                continue;
            }
            if matches!(self.peek_char(), Some('"' | '\'')) {
                let token = self.read_quoted_raw()?;
                if name.is_none() {
                    name = Some(token);
                } else if instance_type.is_none() {
                    instance_type = Some(token);
                } else {
                    return Err(self.error("unexpected instance header token"));
                }
            } else {
                let token = self.read_word()?;
                if instance_type.is_none() {
                    instance_type = Some(token);
                } else if name.is_none() {
                    name = Some(token);
                } else {
                    return Err(self.error("unexpected instance header token"));
                }
            }
        }
        self.expect_char('{')?;
        let (isa, attributes, template, nested) = self.parse_instance_body()?;
        Ok(LmlInstance {
            name,
            r#type: instance_type,
            isa,
            attributes,
            instance: nested.map(Box::new),
            template,
            parent,
            position: Some(self.location_with_length(start, Some(self.pos.saturating_sub(start)))),
        })
    }

    fn parse_instance_body(&mut self) -> LmlResult<InstanceBodyParts> {
        let mut isa = None;
        let mut attributes = Vec::new();
        let mut template = Vec::new();
        let mut nested = None;
        loop {
            self.skip_trivia()?;
            if self.eof() {
                return Err(self.error("unterminated instance body"));
            }
            if self.consume_char('}') {
                break;
            }
            let mut comments = Vec::new();
            if self.consume_comment(&mut comments)? {
                continue;
            }
            if self.peek_char() == Some('#') {
                self.bump();
                let raw = self.read_line_rest();
                let text = raw.trim_start().to_string();
                attributes.push(LmlAttribute {
                    name: Some("Comment".into()),
                    visibility: "public".into(),
                    value: Some(LmlLiteral::string(text)),
                    ..Default::default()
                });
                continue;
            }
            if self.peek_keyword("definition") {
                let mut probe = self.clone();
                probe.consume_keyword_now("definition");
                probe.skip_inline();
                if matches!(probe.peek_char(), Some('=') | Some(':')) {
                    self.consume_keyword_now("definition");
                    self.skip_inline();
                    self.bump();
                    let literal = self.parse_literal_value()?;
                    let (value, type_name) = if literal.is_null() {
                        (None, "Null".to_string())
                    } else {
                        (Some(literal.clone()), literal.inferred_type())
                    };
                    attributes.push(LmlAttribute {
                        name: Some("definition".into()),
                        visibility: "public".into(),
                        r#type: Some(type_name),
                        value,
                        ..Default::default()
                    });
                    continue;
                }
                self.consume_keyword_now("definition");
                let text = self.read_definition_text()?;
                attributes.push(LmlAttribute {
                    visibility: "public".into(),
                    definition: Some(text),
                    ..Default::default()
                });
                continue;
            }
            if self.peek_keyword("isa") {
                self.consume_keyword_now("isa");
                isa = Some(self.read_scalar()?);
                continue;
            }
            if self.peek_keyword("template") {
                self.consume_keyword_now("template");
                self.expect_char('{')?;
                template = self.parse_instance_entries()?;
                continue;
            }
            if self.peek_keyword("instance") {
                self.consume_keyword_now("instance");
                let child = self.parse_instance_decl(true)?;
                nested = Some(child);
                continue;
            }
            if self.looks_like_instance_header() {
                let child = self.parse_instance_decl(false)?;
                nested = Some(child);
                continue;
            }
            attributes.push(self.parse_instance_assignment()?);
        }
        Ok((isa, attributes, template, nested))
    }

    fn parse_instance_entries(&mut self) -> LmlResult<Vec<LmlAttribute>> {
        let mut entries = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.eof() {
                return Err(self.error("unterminated template block"));
            }
            if self.consume_char('}') {
                return Ok(entries);
            }
            let mut comments = Vec::new();
            if self.consume_comment(&mut comments)? {
                continue;
            }
            if self.peek_char() == Some('#') {
                self.bump();
                let raw = self.read_line_rest();
                entries.push(LmlAttribute {
                    name: Some("Comment".into()),
                    visibility: "public".into(),
                    value: Some(LmlLiteral::string(raw.trim_start().to_string())),
                    ..Default::default()
                });
                continue;
            }
            if self.peek_keyword("definition") {
                let mut probe = self.clone();
                probe.consume_keyword_now("definition");
                probe.skip_inline();
                if matches!(probe.peek_char(), Some('=') | Some(':')) {
                    self.consume_keyword_now("definition");
                    self.skip_inline();
                    self.bump();
                    let literal = self.parse_literal_value()?;
                    let (value, type_name) = if literal.is_null() {
                        (None, "Null".to_string())
                    } else {
                        (Some(literal.clone()), literal.inferred_type())
                    };
                    entries.push(LmlAttribute {
                        name: Some("definition".into()),
                        visibility: "public".into(),
                        r#type: Some(type_name),
                        value,
                        ..Default::default()
                    });
                    continue;
                }
                self.consume_keyword_now("definition");
                entries.push(LmlAttribute {
                    visibility: "public".into(),
                    definition: Some(self.read_definition_text()?),
                    ..Default::default()
                });
                continue;
            }
            entries.push(self.parse_instance_assignment()?);
        }
    }

    fn parse_instance_assignment(&mut self) -> LmlResult<LmlAttribute> {
        let start = self.pos;
        let name = self.read_scalar()?;
        let name_end = self.pos;
        self.skip_inline();
        let mut extended = None;
        if self.peek_char() == Some('+') {
            self.bump();
            extended = Some(true);
            self.skip_inline();
        }
        if !self.consume_char('=') {
            self.skip_inline();
            if matches!(self.peek_char(), None | Some('\n' | '\r' | '}')) {
                return Err(self.error("expected '=' in instance assignment"));
            }
        }
        self.skip_trivia()?;
        let value_start = self.pos;
        let parsed = self.parse_assignment_value()?;
        let value_end = self.pos;
        let position = Some(self.location_with_length(start, Some(name_end.saturating_sub(start))));
        let value_position = Some(
            self.location_with_length(value_start, Some(value_end.saturating_sub(value_start))),
        );
        let statement_position =
            Some(self.location_with_length(start, Some(value_end.saturating_sub(start))));
        match parsed {
            AssignmentValue::Literal(literal) => {
                let (value, type_name) = if literal.is_null() {
                    (None, "Null".to_string())
                } else {
                    let inferred = literal.inferred_type();
                    (Some(literal), inferred)
                };
                Ok(LmlAttribute {
                    name: Some(name),
                    visibility: "public".into(),
                    r#type: Some(type_name),
                    value,
                    extended,
                    position,
                    value_position,
                    statement_position,
                    ..Default::default()
                })
            }
            AssignmentValue::Instances(instances) => Ok(LmlAttribute {
                name: Some(name),
                visibility: "public".into(),
                instances,
                extended,
                position,
                value_position,
                statement_position,
                ..Default::default()
            }),
        }
    }

    fn parse_assignment_value(&mut self) -> LmlResult<AssignmentValue> {
        self.skip_trivia()?;
        if self.peek_keyword("instance") {
            self.consume_keyword_now("instance");
            let instance = self.parse_instance_decl(true)?;
            return Ok(AssignmentValue::Instances(vec![instance]));
        }
        if self.peek_char() == Some('[') {
            self.expect_char('[')?;
            let mut literals = Vec::new();
            let mut instances = Vec::new();
            loop {
                self.skip_trivia()?;
                if self.consume_char(']') {
                    break;
                }
                if self.eof() {
                    return Err(self.error("unterminated list literal"));
                }
                let mut comments = Vec::new();
                if self.consume_comment(&mut comments)? {
                    continue;
                }
                if self.peek_keyword("instance") {
                    self.consume_keyword_now("instance");
                    instances.push(self.parse_instance_decl(true)?);
                } else if self.looks_like_instance_header() {
                    instances.push(self.parse_instance_decl(false)?);
                } else {
                    literals.push(self.parse_literal_value()?);
                }
                self.skip_trivia()?;
                self.consume_char(',');
            }
            if !instances.is_empty() {
                if !literals.is_empty() {
                    return Err(self.error(
                        "cannot mix instance values and scalar values in one assignment list",
                    ));
                }
                return Ok(AssignmentValue::Instances(instances));
            }
            return Ok(AssignmentValue::Literal(LmlLiteral::array(literals)));
        }
        if self.looks_like_instance_header() {
            let instance = self.parse_instance_decl(false)?;
            return Ok(AssignmentValue::Instances(vec![instance]));
        }
        Ok(AssignmentValue::Literal(self.parse_literal_value()?))
    }

    fn looks_like_instance_header(&self) -> bool {
        let probe = self.rest();
        let mut chars = probe.chars();
        let mut saw_nonspace = false;
        for ch in &mut chars {
            if ch == '\n' || ch == '\r' || ch == '}' {
                return false;
            }
            if ch == '=' {
                return false;
            }
            if ch == '{' {
                return saw_nonspace;
            }
            if !ch.is_whitespace() {
                saw_nonspace = true;
            }
            if ch == '#' || ch == ';' {
                return false;
            }
        }
        false
    }

    fn parse_instances_collection(&mut self) -> LmlResult<LmlInstanceCollection> {
        let start = self.pos - "instances".len();
        self.skip_trivia()?;
        let name = if self.peek_char() == Some('{') {
            None
        } else {
            Some(self.read_scalar()?)
        };
        let mut collection = LmlInstanceCollection {
            name,
            position: Some(self.location(start)),
            ..Default::default()
        };
        self.expect_char('{')?;
        loop {
            self.skip_trivia()?;
            if self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated instances block"));
            }
            let mut comments = Vec::new();
            if self.consume_comment(&mut comments)? {
                continue;
            }
            if self.peek_keyword("instance") {
                self.consume_keyword_now("instance");
                collection.instances.push(self.parse_instance_decl(true)?);
                continue;
            }
            if self.peek_keyword("import") {
                self.consume_keyword_now("import");
                self.parse_imports(&mut collection.imports)?;
                continue;
            }
            if self.peek_keyword("export") {
                self.consume_keyword_now("export");
                self.parse_exports(&mut collection.exports)?;
                continue;
            }
            if self.peek_keyword("collection") {
                self.consume_keyword_now("collection");
                collection.collections.push(self.parse_collection_decl()?);
                continue;
            }
            if self.peek_keyword("definition") || self.peek_keyword("isa") {
                // Instances collection has no such fields.
                let _ = self.read_scalar();
                continue;
            }
            collection.instances.push(self.parse_instance_decl(false)?);
        }
        collection.position =
            Some(self.location_with_length(start, Some(self.pos.saturating_sub(start))));
        Ok(collection)
    }

    fn parse_imports(&mut self, imports: &mut Vec<LmlInstancesImport>) -> LmlResult<()> {
        self.skip_trivia()?;
        let outer = self.consume_char('{');
        loop {
            self.skip_trivia()?;
            if outer && self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated import block"));
            }
            let format_type = self.read_scalar()?;
            self.skip_trivia()?;
            let file = if self.peek_char() == Some('{') {
                None
            } else {
                Some(self.read_scalar()?)
            };
            let mut attributes = Vec::new();
            self.skip_trivia()?;
            if self.peek_char() == Some('{') {
                attributes = self.parse_import_attribute_block()?;
            }
            imports.push(LmlInstancesImport {
                format_type: Some(format_type),
                file,
                attributes,
            });
            if !outer {
                break;
            }
        }
        Ok(())
    }

    fn parse_import_attribute_block(&mut self) -> LmlResult<Vec<LmlAttribute>> {
        self.enter_recursion()?;
        let result = self.parse_import_attribute_block_inner();
        self.leave_recursion();
        result
    }

    fn parse_import_attribute_block_inner(&mut self) -> LmlResult<Vec<LmlAttribute>> {
        self.expect_char('{')?;
        let mut attributes = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.eof() {
                return Err(self.error("unterminated attribute block"));
            }
            if self.consume_char('}') {
                return Ok(attributes);
            }
            let name = self.read_scalar()?;
            self.skip_inline();
            if self.peek_char() == Some('{') {
                // `columns { id = "component_id" ... }` is the grammar's
                // `key_value_map` value form: the block is the value, not a
                // nested attribute declaration.
                let literal = self.parse_map_literal()?;
                attributes.push(property_from_literal(name, literal));
                continue;
            }
            if matches!(self.peek_char(), Some('=') | Some(':')) {
                self.bump();
            }
            let literal = self.parse_literal_value()?;
            attributes.push(property_from_literal(name, literal));
        }
    }

    fn parse_exports(&mut self, exports: &mut Vec<LmlInstancesExport>) -> LmlResult<()> {
        self.skip_trivia()?;
        let outer = self.consume_char('{');
        loop {
            self.skip_trivia()?;
            if outer && self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated export block"));
            }
            if self.peek_keyword("format") {
                self.consume_keyword_now("format");
            }
            let format_type = self.read_scalar()?;
            let mut attributes = Vec::new();
            self.skip_trivia()?;
            if self.peek_char() == Some('{') {
                attributes = self.parse_import_attribute_block()?;
            }
            exports.push(LmlInstancesExport {
                format_type: Some(format_type),
                attributes,
            });
            if !outer {
                break;
            }
        }
        Ok(())
    }

    fn parse_collection_decl(&mut self) -> LmlResult<LmlCollection> {
        let name = self.read_scalar()?;
        let mut collection = LmlCollection {
            name: Some(name),
            ..Default::default()
        };
        self.expect_char('{')?;
        loop {
            self.skip_trivia()?;
            if self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated collection block"));
            }
            if self.peek_keyword("includes") {
                self.consume_keyword_now("includes");
                self.skip_trivia()?;
                if self.consume_char('[') {
                    loop {
                        self.skip_trivia()?;
                        if self.consume_char(']') {
                            break;
                        }
                        collection.includes.push(self.read_scalar()?);
                        self.skip_inline();
                        self.consume_char(',');
                    }
                } else {
                    collection.includes.push(self.read_scalar()?);
                }
                continue;
            }
            if self.peek_keyword("validation") {
                self.consume_keyword_now("validation");
                self.expect_char('{')?;
                loop {
                    self.skip_trivia()?;
                    if self.consume_char('}') {
                        break;
                    }
                    if self.peek_keyword("condition") {
                        self.consume_keyword_now("condition");
                        collection.validations.push(self.read_scalar()?);
                    } else {
                        collection.validations.push(self.read_scalar()?);
                    }
                }
                continue;
            }
            let mut comments = Vec::new();
            if self.consume_comment(&mut comments)? {
                continue;
            }
            return Err(self.error("unexpected token in collection"));
        }
        Ok(collection)
    }

    // ---- literal values ----

    fn parse_literal_value(&mut self) -> LmlResult<LmlLiteral> {
        self.enter_recursion()?;
        let result = self.parse_literal_value_inner();
        self.leave_recursion();
        result
    }

    fn parse_literal_value_inner(&mut self) -> LmlResult<LmlLiteral> {
        self.skip_trivia()?;
        if self.eof() {
            return Err(self.error("expected a value"));
        }
        if self.rest().starts_with("ref:") || self.rest().starts_with("reference:") {
            if self.rest().starts_with("reference:") {
                self.pos += "reference:".len();
            } else {
                self.pos += "ref:".len();
            }
            self.skip_trivia()?;
            if !self.consume_char('(') {
                return Err(self.error("expected '(' after reference"));
            }
            let start = self.pos;
            while let Some(ch) = self.peek_char() {
                if ch == ')' {
                    break;
                }
                self.bump();
            }
            let path = self.src[start..self.pos].trim().to_string();
            if !self.consume_char(')') {
                return Err(self.error("unterminated reference"));
            }
            return Ok(LmlLiteral::reference(path));
        }
        match self.peek_char() {
            Some('"') | Some('\'') => Ok(LmlLiteral::string(self.read_quoted_raw()?)),
            Some('[') => self.parse_array_literal(),
            Some('{') => self.parse_map_literal(),
            _ => {
                let token = self.read_literal_token()?;
                match token.as_str() {
                    "null" => Ok(LmlLiteral::null()),
                    "true" => Ok(LmlLiteral::bool(true)),
                    "false" => Ok(LmlLiteral::bool(false)),
                    _ => {
                        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&token) {
                            if value.is_number() {
                                return Ok(LmlLiteral(value));
                            }
                        }
                        Ok(LmlLiteral::string(token))
                    }
                }
            }
        }
    }

    fn read_literal_token(&mut self) -> LmlResult<String> {
        let start = self.pos;
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace() || matches!(ch, ',' | ']' | '}' | ')' | ';') {
                break;
            }
            self.bump();
        }
        if self.pos == start {
            return Err(self.error("expected a literal value"));
        }
        Ok(self.src[start..self.pos].to_string())
    }

    fn parse_array_literal(&mut self) -> LmlResult<LmlLiteral> {
        self.expect_char('[')?;
        let mut items = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.consume_char(']') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated list literal"));
            }
            self.check_collection_len(items.len())?;
            items.push(self.parse_literal_value()?);
            self.skip_trivia()?;
            self.consume_char(',');
        }
        Ok(LmlLiteral::array(items))
    }

    fn parse_map_literal(&mut self) -> LmlResult<LmlLiteral> {
        self.expect_char('{')?;
        let mut entries = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.consume_char('}') {
                break;
            }
            if self.eof() {
                return Err(self.error("unterminated map literal"));
            }
            let key = if matches!(self.peek_char(), Some('"' | '\'')) {
                self.read_quoted_raw()?
            } else {
                self.read_word()?
            };
            self.skip_trivia()?;
            if matches!(self.peek_char(), Some('=') | Some(':')) {
                self.bump();
            } else {
                return Err(self.error("expected '=' in map literal"));
            }
            self.check_collection_len(entries.len())?;
            let value = self.parse_literal_value()?;
            entries.push((key, value));
            self.skip_trivia()?;
            self.consume_char(',');
        }
        Ok(LmlLiteral::object(entries))
    }
}

fn normalize_definition(raw: &str) -> String {
    let unescaped = raw.replace("\\}", "}").replace("\\{", "{");
    let mut lines: Vec<&str> = unescaped.split('\n').map(str::trim).collect();
    while lines.first() == Some(&"") {
        lines.remove(0);
    }
    while lines.last() == Some(&"") {
        lines.pop();
    }
    lines.join("\n")
}

fn property_from_literal(name: String, literal: LmlLiteral) -> LmlAttribute {
    let type_name = literal.inferred_type();
    let (value, r#type) = if literal.is_null() {
        (None, "Null".to_string())
    } else {
        (Some(literal), type_name)
    };
    LmlAttribute {
        name: Some(name),
        visibility: "public".into(),
        r#type: Some(r#type),
        value,
        ..Default::default()
    }
}

fn literal_to_plain_string(literal: &LmlLiteral) -> String {
    match literal.as_value() {
        serde_json::Value::String(value) => value.clone(),
        serde_json::Value::Null => "null".into(),
        other => other.to_string(),
    }
}

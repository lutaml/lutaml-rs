//! Portable Turtle parser/writer and RDF graph serialization.
//!
//! The writer produces valid Turtle from a [`Graph`] (prefix declarations,
//! grouped subject blocks, native integer/boolean literals and compact
//! prefixed names where safe). The parser accepts the Turtle subset emitted by
//! Ruby's `rdf-turtle` writer and by this writer: `@prefix`/`@base`, prefixed
//! names with escaped local characters, IRI references, blank node labels and
//! property lists, strings with escapes and language/datatype tags, numbers
//! and booleans, `a`, `;` and `,` lists.

use crate::rdf::{
    self, NamespaceSet, PredicateKind, RdfError, RdfModel, RDF_TYPE, XSD_BOOLEAN, XSD_DOUBLE,
    XSD_INTEGER,
};
use serde_json::{Map, Number, Value};

/// The XML Schema decimal datatype IRI.
pub const XSD_DECIMAL: &str = "http://www.w3.org/2001/XMLSchema#decimal";

/// One RDF term.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Term {
    Iri(String),
    Blank(String),
    Literal {
        value: String,
        datatype: Option<String>,
        language: Option<String>,
    },
}

impl Term {
    pub fn literal(value: impl Into<String>) -> Self {
        Self::Literal {
            value: value.into(),
            datatype: None,
            language: None,
        }
    }
}

/// One RDF statement with a full predicate IRI.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Triple {
    pub subject: Term,
    pub predicate: String,
    pub object: Term,
}

/// A set of RDF statements with the prefix declarations used to read/write
/// them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    pub namespaces: Vec<(String, String)>,
    pub triples: Vec<Triple>,
}

impl Graph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.triples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.triples.is_empty()
    }

    pub fn add(&mut self, subject: Term, predicate: impl Into<String>, object: Term) {
        self.triples.push(Triple {
            subject,
            predicate: predicate.into(),
            object,
        });
    }

    pub fn statements(&self) -> &[Triple] {
        &self.triples
    }

    /// Parses Turtle strictly, returning an error for malformed input.
    pub fn parse(input: &str) -> Result<Self, RdfError> {
        parse_strict(input)
    }
}

fn escape_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            other => out.push(other),
        }
    }
    out
}

fn resolve_relative(base: Option<&str>, iri: &str) -> String {
    if iri.contains(':') || base.is_none() {
        return iri.to_owned();
    }
    let base = base.expect("checked");
    if let Some(fragment) = iri.strip_prefix('#') {
        let head = base.split('#').next().unwrap_or(base);
        return format!("{head}#{fragment}");
    }
    if let Some(rest) = iri.strip_prefix('/') {
        if let Some(scheme_end) = base.find("://") {
            let after = &base[scheme_end + 3..];
            let authority_len = after.find('/').unwrap_or(after.len());
            return format!("{}{rest}", &base[..scheme_end + 3 + authority_len]);
        }
    }
    let head = base
        .rsplit_once('/')
        .map(|(prefix, _)| prefix)
        .unwrap_or("");
    format!("{head}/{iri}")
}

fn is_name_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_' || ch == '-'
}

fn valid_prefixed_local(local: &str) -> bool {
    !local.is_empty()
        && !local.ends_with('.')
        && local
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

fn compact_iri(iri: &str, namespaces: &[(String, String)]) -> Option<String> {
    namespaces.iter().find_map(|(prefix, uri)| {
        if prefix.is_empty() {
            return None;
        }
        let local = iri.strip_prefix(uri)?;
        valid_prefixed_local(local).then(|| format!("{prefix}:{local}"))
    })
}

fn render_iri(iri: &str, namespaces: &[(String, String)]) -> String {
    match compact_iri(iri, namespaces) {
        Some(compact) => compact,
        None => format!("<{iri}>"),
    }
}

fn render_predicate(predicate: &str, namespaces: &[(String, String)]) -> String {
    if predicate == RDF_TYPE {
        "a".to_owned()
    } else {
        render_iri(predicate, namespaces)
    }
}

fn valid_integer(value: &str) -> bool {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit())
}

fn render_literal(
    value: &str,
    datatype: Option<&str>,
    language: Option<&str>,
    namespaces: &[(String, String)],
) -> String {
    if let Some(language) = language {
        return format!("\"{}\"@{language}", escape_string(value));
    }
    if let Some(datatype) = datatype {
        if datatype == XSD_INTEGER && valid_integer(value) {
            return value.to_owned();
        }
        if datatype == XSD_BOOLEAN && (value == "true" || value == "false") {
            return value.to_owned();
        }
        if datatype == XSD_DOUBLE || datatype == XSD_DECIMAL {
            let valid = value
                .chars()
                .all(|ch| ch.is_ascii_digit() || matches!(ch, '.' | 'e' | 'E' | '+' | '-'))
                && value.parse::<f64>().is_ok();
            // Turtle bare DOUBLE literals require an exponent; a bare
            // decimal with a dot is xsd:decimal, so an xsd:double without an
            // exponent keeps its typed literal spelling.
            if valid && datatype == XSD_DOUBLE && (value.contains('e') || value.contains('E')) {
                return value.to_owned();
            }
            if valid
                && datatype == XSD_DECIMAL
                && value.contains('.')
                && !value.contains(['e', 'E'])
            {
                return value.to_owned();
            }
        }
        return format!(
            "\"{}\"^^{}",
            escape_string(value),
            render_iri(datatype, namespaces)
        );
    }
    format!("\"{}\"", escape_string(value))
}

fn render_term(term: &Term, namespaces: &[(String, String)]) -> String {
    match term {
        Term::Iri(iri) => render_iri(iri, namespaces),
        Term::Blank(label) => format!("_:{label}"),
        Term::Literal {
            value,
            datatype,
            language,
        } => render_literal(value, datatype.as_deref(), language.as_deref(), namespaces),
    }
}

/// Serializes a graph deterministically: prefix declarations, then each
/// subject's predicate/object lists in first-appearance order.
pub fn to_turtle(graph: &Graph) -> String {
    if graph.triples.is_empty() {
        return String::new();
    }
    let mut output = String::new();
    for (prefix, uri) in &graph.namespaces {
        output.push_str(&format!("@prefix {prefix}: <{uri}> .\n"));
    }
    if !graph.namespaces.is_empty() {
        output.push('\n');
    }
    let mut subjects: Vec<Term> = Vec::new();
    for triple in &graph.triples {
        if !subjects.contains(&triple.subject) {
            subjects.push(triple.subject.clone());
        }
    }
    for subject in subjects {
        let mut predicates: Vec<String> = Vec::new();
        for triple in graph
            .triples
            .iter()
            .filter(|triple| triple.subject == subject)
        {
            if !predicates.contains(&triple.predicate) {
                predicates.push(triple.predicate.clone());
            }
        }
        let rendered_subject = render_term(&subject, &graph.namespaces);
        let mut first = true;
        for predicate in predicates {
            let objects: Vec<String> = graph
                .triples
                .iter()
                .filter(|triple| triple.subject == subject && triple.predicate == predicate)
                .map(|triple| render_term(&triple.object, &graph.namespaces))
                .collect();
            if first {
                output.push_str(&format!(
                    "{rendered_subject} {} {}",
                    render_predicate(&predicate, &graph.namespaces),
                    objects.join(", ")
                ));
                first = false;
            } else {
                output.push_str(&format!(
                    " ;\n  {} {}",
                    render_predicate(&predicate, &graph.namespaces),
                    objects.join(", ")
                ));
            }
        }
        output.push_str(" .\n");
    }
    output
}

struct Parser<'a> {
    input: &'a str,
    pos: usize,
    namespaces: Vec<(String, String)>,
    base: Option<String>,
    triples: Vec<Triple>,
    blank_counter: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            pos: 0,
            namespaces: Vec::new(),
            base: None,
            triples: Vec::new(),
            blank_counter: 0,
        }
    }

    fn rest(&self) -> &'a str {
        &self.input[self.pos..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn advance(&mut self, ch: char) {
        self.pos += ch.len_utf8();
    }

    fn error(&self, message: impl Into<String>) -> RdfError {
        RdfError::Parse(format!(
            "invalid Turtle at byte {}: {}",
            self.pos,
            message.into()
        ))
    }

    fn skip_ws(&mut self) {
        loop {
            while let Some(ch) = self.peek() {
                if ch.is_whitespace() {
                    self.advance(ch);
                } else {
                    break;
                }
            }
            if self.peek() == Some('#') {
                while let Some(ch) = self.peek() {
                    self.advance(ch);
                    if ch == '\n' {
                        break;
                    }
                }
            } else {
                break;
            }
        }
    }

    fn starts_keyword(&self, word: &str, case_insensitive: bool) -> bool {
        let rest = self.rest();
        let Some(head) = rest.get(..word.len()) else {
            return false;
        };
        let matches = if case_insensitive {
            head.eq_ignore_ascii_case(word)
        } else {
            head == word
        };
        if !matches {
            return false;
        }
        match rest[word.len()..].chars().next() {
            None => true,
            Some(ch) => !(is_name_char(ch) || ch == ':' || ch == '.'),
        }
    }

    fn consume_keyword(&mut self, word: &str) -> bool {
        if self.starts_keyword(word, false) {
            self.pos += word.len();
            true
        } else {
            false
        }
    }

    fn parse_iri(&mut self) -> Result<String, RdfError> {
        if self.peek() != Some('<') {
            return Err(self.error("expected IRI"));
        }
        self.advance('<');
        let mut iri = String::new();
        loop {
            let Some(ch) = self.peek() else {
                return Err(self.error("unterminated IRI"));
            };
            self.advance(ch);
            if ch == '>' {
                break;
            }
            if ch == '\\' {
                let decoded = self.parse_unicode_escape()?;
                iri.push(decoded);
            } else {
                iri.push(ch);
            }
        }
        Ok(resolve_relative(self.base.as_deref(), &iri))
    }

    fn parse_unicode_escape(&mut self) -> Result<char, RdfError> {
        let Some(kind) = self.peek() else {
            return Err(self.error("dangling escape"));
        };
        self.advance(kind);
        let digits = match kind {
            'u' => 4,
            'U' => 8,
            other => return Ok(other),
        };
        let mut code = 0u32;
        for _ in 0..digits {
            let Some(ch) = self.peek() else {
                return Err(self.error("short unicode escape"));
            };
            let Some(digit) = ch.to_digit(16) else {
                return Err(self.error("invalid unicode escape"));
            };
            self.advance(ch);
            code = code * 16 + digit;
        }
        char::from_u32(code).ok_or_else(|| self.error("invalid unicode code point"))
    }

    fn parse_string_escape(&mut self) -> Result<char, RdfError> {
        let Some(kind) = self.peek() else {
            return Err(self.error("dangling escape"));
        };
        match kind {
            't' => {
                self.advance(kind);
                Ok('\t')
            }
            'b' => {
                self.advance(kind);
                Ok('\u{08}')
            }
            'n' => {
                self.advance(kind);
                Ok('\n')
            }
            'r' => {
                self.advance(kind);
                Ok('\r')
            }
            'f' => {
                self.advance(kind);
                Ok('\u{0c}')
            }
            '"' | '\'' | '\\' => {
                self.advance(kind);
                Ok(kind)
            }
            _ => self.parse_unicode_escape(),
        }
    }

    fn parse_prefixed_name(&mut self) -> Result<String, RdfError> {
        let start = self.pos;
        while let Some(ch) = self.peek() {
            if is_name_char(ch) || ch == '.' {
                self.advance(ch);
            } else {
                break;
            }
        }
        let prefix = self.input[start..self.pos].trim_end_matches('.').to_owned();
        if self.peek() != Some(':') {
            return Err(self.error("expected prefixed name"));
        }
        self.advance(':');
        let mut local = String::new();
        while let Some(ch) = self.peek() {
            if ch == '\\' {
                self.advance(ch);
                let Some(escaped) = self.peek() else {
                    return Err(self.error("dangling prefixed-name escape"));
                };
                self.advance(escaped);
                local.push(escaped);
                continue;
            }
            if ch.is_whitespace() || matches!(ch, ';' | ',' | ']' | '#' | '(' | ')') {
                break;
            }
            if ch == '.' {
                let after = self.rest()[1..].chars().next();
                if after.is_none_or(|next| {
                    next.is_whitespace() || matches!(next, ';' | ',' | ']' | '.')
                }) {
                    break;
                }
            }
            local.push(ch);
            self.advance(ch);
        }
        let Some((_, uri)) = self
            .namespaces
            .iter()
            .find(|(candidate, _)| *candidate == prefix)
        else {
            return Err(self.error(format!("unknown prefix {prefix:?}")));
        };
        Ok(format!("{uri}{local}"))
    }

    fn parse_iri_or_prefixed(&mut self) -> Result<String, RdfError> {
        if self.peek() == Some('<') {
            self.parse_iri()
        } else {
            self.parse_prefixed_name()
        }
    }

    fn fresh_blank(&mut self) -> Term {
        let label = format!("b{}", self.blank_counter);
        self.blank_counter += 1;
        Term::Blank(label)
    }

    fn parse_string_literal(&mut self) -> Result<String, RdfError> {
        let quote = self.peek().ok_or_else(|| self.error("expected string"))?;
        self.advance(quote);
        let long = self.peek() == Some(quote) && self.rest()[quote.len_utf8()..].starts_with(quote);
        if long {
            self.advance(quote);
            self.advance(quote);
        }
        let mut value = String::new();
        loop {
            let Some(ch) = self.peek() else {
                return Err(self.error("unterminated string literal"));
            };
            if ch == quote {
                if long {
                    if self.rest().starts_with(&quote.to_string().repeat(3)) {
                        self.advance(quote);
                        self.advance(quote);
                        self.advance(quote);
                        break;
                    }
                    value.push(ch);
                    self.advance(ch);
                    continue;
                }
                self.advance(ch);
                break;
            }
            if ch == '\n' && !long {
                return Err(self.error("newline in short string literal"));
            }
            self.advance(ch);
            if ch == '\\' {
                let decoded = self.parse_string_escape()?;
                value.push(decoded);
            } else {
                value.push(ch);
            }
        }
        Ok(value)
    }

    fn parse_literal_object(&mut self) -> Result<Term, RdfError> {
        let value = self.parse_string_literal()?;
        if self.peek() == Some('@') {
            self.advance('@');
            let mut language = String::new();
            while let Some(ch) = self.peek() {
                if ch.is_ascii_alphanumeric() || ch == '-' {
                    language.push(ch);
                    self.advance(ch);
                } else {
                    break;
                }
            }
            return Ok(Term::Literal {
                value,
                datatype: None,
                language: Some(language),
            });
        }
        if self.rest().starts_with("^^") {
            self.pos += 2;
            let datatype = self.parse_iri_or_prefixed()?;
            return Ok(Term::Literal {
                value,
                datatype: Some(datatype),
                language: None,
            });
        }
        Ok(Term::literal(value))
    }

    fn parse_blank_property_list(&mut self) -> Result<Term, RdfError> {
        self.advance('[');
        let blank = self.fresh_blank();
        self.skip_ws();
        if self.peek() == Some(']') {
            self.advance(']');
            return Ok(blank);
        }
        self.parse_predicate_object_list(&blank, true)?;
        self.skip_ws();
        if self.peek() != Some(']') {
            return Err(self.error("expected ']'"));
        }
        self.advance(']');
        Ok(blank)
    }

    fn parse_object(&mut self) -> Result<Term, RdfError> {
        self.skip_ws();
        let Some(ch) = self.peek() else {
            return Err(self.error("expected object"));
        };
        match ch {
            '<' => Ok(Term::Iri(self.parse_iri()?)),
            '[' => self.parse_blank_property_list(),
            '"' | '\'' => self.parse_literal_object(),
            '_' if self.rest().starts_with("_:") => {
                self.pos += 2;
                let mut label = String::new();
                while let Some(next) = self.peek() {
                    if is_name_char(next) || next == '.' {
                        label.push(next);
                        self.advance(next);
                    } else {
                        break;
                    }
                }
                if label.is_empty() {
                    return Err(self.error("empty blank node label"));
                }
                Ok(Term::Blank(label))
            }
            't' if self.starts_keyword("true", false) => {
                self.pos += 4;
                Ok(Term::Literal {
                    value: "true".into(),
                    datatype: Some(XSD_BOOLEAN.into()),
                    language: None,
                })
            }
            'f' if self.starts_keyword("false", false) => {
                self.pos += 5;
                Ok(Term::Literal {
                    value: "false".into(),
                    datatype: Some(XSD_BOOLEAN.into()),
                    language: None,
                })
            }
            ch if ch.is_ascii_digit()
                || ((ch == '+' || ch == '-')
                    && self
                        .rest()
                        .chars()
                        .nth(1)
                        .is_some_and(|next| next.is_ascii_digit() || next == '.'))
                || (ch == '.'
                    && self
                        .rest()
                        .chars()
                        .nth(1)
                        .is_some_and(|next| next.is_ascii_digit())) =>
            {
                let start = self.pos;
                while let Some(next) = self.peek() {
                    if next.is_ascii_digit() || matches!(next, '.' | 'e' | 'E' | '+' | '-') {
                        self.advance(next);
                    } else {
                        break;
                    }
                }
                let token = &self.input[start..self.pos];
                let datatype = if token.contains(['e', 'E']) {
                    XSD_DOUBLE
                } else if token.contains('.') {
                    XSD_DECIMAL
                } else {
                    XSD_INTEGER
                };
                Ok(Term::Literal {
                    value: token.to_owned(),
                    datatype: Some(datatype.to_owned()),
                    language: None,
                })
            }
            _ => Ok(Term::Iri(self.parse_prefixed_name()?)),
        }
    }

    fn parse_predicate(&mut self) -> Result<String, RdfError> {
        self.skip_ws();
        if self.starts_keyword("a", false) {
            self.pos += 1;
            Ok(RDF_TYPE.to_owned())
        } else {
            self.parse_iri_or_prefixed()
        }
    }

    fn parse_predicate_object_list(
        &mut self,
        subject: &Term,
        inside_bracket: bool,
    ) -> Result<(), RdfError> {
        loop {
            let predicate = self.parse_predicate()?;
            loop {
                let object = self.parse_object()?;
                self.triples.push(Triple {
                    subject: subject.clone(),
                    predicate: predicate.clone(),
                    object,
                });
                self.skip_ws();
                if self.peek() == Some(',') {
                    self.advance(',');
                    continue;
                }
                break;
            }
            self.skip_ws();
            match self.peek() {
                Some(';') => {
                    while self.peek() == Some(';') {
                        self.advance(';');
                        self.skip_ws();
                    }
                    if self.peek() == Some('.') || self.peek() == Some(']') {
                        return Ok(());
                    }
                }
                Some(']') if inside_bracket => return Ok(()),
                _ => return Ok(()),
            }
        }
    }

    fn parse_prefix_directive(&mut self) -> Result<(), RdfError> {
        while let Some(ch) = self.peek() {
            if ch.is_whitespace() {
                self.advance(ch);
            } else {
                break;
            }
        }
        let mut prefix = String::new();
        while let Some(ch) = self.peek() {
            if is_name_char(ch) || ch == '.' {
                prefix.push(ch);
                self.advance(ch);
            } else {
                break;
            }
        }
        if self.peek() != Some(':') {
            return Err(self.error("expected ':' after prefix name"));
        }
        self.advance(':');
        self.skip_ws();
        let uri = self.parse_iri()?;
        self.skip_ws();
        if self.peek() == Some('.') {
            self.advance('.');
        }
        self.namespaces.push((prefix, uri));
        Ok(())
    }

    fn parse_base_directive(&mut self) -> Result<(), RdfError> {
        self.skip_ws();
        let iri = self.parse_iri()?;
        self.base = Some(iri);
        self.skip_ws();
        if self.peek() == Some('.') {
            self.advance('.');
        }
        Ok(())
    }

    fn parse(mut self) -> Result<Graph, RdfError> {
        loop {
            self.skip_ws();
            let Some(ch) = self.peek() else {
                break;
            };
            if ch == '@' && self.consume_keyword("@prefix") {
                self.parse_prefix_directive()?;
                continue;
            }
            if ch == '@' && self.consume_keyword("@base") {
                self.parse_base_directive()?;
                continue;
            }
            if self.starts_keyword("PREFIX", true) {
                self.pos += "PREFIX".len();
                self.parse_prefix_directive()?;
                continue;
            }
            if self.starts_keyword("BASE", true) {
                self.pos += "BASE".len();
                self.parse_base_directive()?;
                continue;
            }
            let subject = match ch {
                '[' => {
                    let blank = self.parse_blank_property_list()?;
                    self.skip_ws();
                    if self.peek() == Some('.') {
                        self.advance('.');
                        continue;
                    }
                    blank
                }
                '<' => Term::Iri(self.parse_iri()?),
                '_' if self.rest().starts_with("_:") => self.parse_object()?,
                _ => Term::Iri(self.parse_prefixed_name()?),
            };
            self.parse_predicate_object_list(&subject, false)?;
            self.skip_ws();
            if self.peek() != Some('.') {
                return Err(self.error("expected '.' after triples"));
            }
            self.advance('.');
        }
        Ok(Graph {
            namespaces: self.namespaces,
            triples: self.triples,
        })
    }
}

/// Parses Turtle strictly.
pub fn parse_strict(input: &str) -> Result<Graph, RdfError> {
    Parser::new(input).parse()
}

/// Parses Turtle leniently like `Lutaml::Turtle::Adapter.parse`: malformed
/// input yields an empty graph because Ruby's RDF reader logs errors instead
/// of raising.
pub fn parse(input: &str) -> Graph {
    parse_strict(input).unwrap_or_default()
}

/// The Turtle adapter shape, mirroring `Lutaml::Turtle::Adapter`.
pub struct Adapter;

impl Adapter {
    /// Parses Turtle text into a graph (empty on invalid input, as in Ruby).
    pub fn parse(input: &str) -> Graph {
        parse(input)
    }

    /// Keeps string input verbatim (Ruby adapter `to_turtle` on a String).
    pub fn to_turtle_string(input: &str) -> String {
        input.to_owned()
    }

    /// Serializes a graph as Turtle.
    pub fn to_turtle(graph: &Graph) -> String {
        to_turtle(graph)
    }
}

fn build_object(value: &Value, kind: PredicateKind, namespaces: &NamespaceSet) -> Option<Term> {
    if value.is_null() {
        return None;
    }
    match kind {
        PredicateKind::UriReference => {
            // Ruby `value.to_s`: compact IRI forms resolve through the
            // namespace set; full URIs stay as they are.
            let text = crate::values::facets::ruby_to_s(value);
            let resolved = if text.contains(':') {
                namespaces.resolve_compact_iri(&text)
            } else {
                text
            };
            Some(Term::Iri(resolved))
        }
        PredicateKind::LangTagged => {
            let language = value
                .as_object()
                .and_then(|map| map.get("@language"))
                .and_then(Value::as_str)
                .map(str::to_owned);
            let text = match value {
                Value::Object(map) if map.contains_key("@value") => map
                    .get("@value")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .unwrap_or_else(|| crate::values::facets::ruby_to_s(value)),
                other => crate::values::facets::ruby_to_s(other),
            };
            Some(Term::Literal {
                value: text,
                datatype: None,
                language,
            })
        }
        PredicateKind::Plain => Some(match value {
            Value::String(text) => Term::Literal {
                value: text.clone(),
                datatype: None,
                language: None,
            },
            Value::Bool(flag) => Term::Literal {
                value: flag.to_string(),
                datatype: Some(XSD_BOOLEAN.into()),
                language: None,
            },
            Value::Number(number) => {
                let raw = number.to_string();
                // Ruby `build_plain_literal`: Integer → xsd:integer, Float →
                // xsd:double, anything else → its string form.
                let datatype = if raw.contains(['.', 'e', 'E']) {
                    XSD_DOUBLE
                } else {
                    XSD_INTEGER
                };
                Term::Literal {
                    value: raw,
                    datatype: Some(datatype.to_owned()),
                    language: None,
                }
            }
            other => Term::literal(crate::values::facets::ruby_to_s(other)),
        }),
    }
}

fn collect_namespaces(model: &RdfModel, out: &mut Vec<(String, String)>) {
    for namespace in model.mapping.namespaces.iter() {
        if !namespace.prefix.is_empty()
            && !namespace.uri.is_empty()
            && !out.iter().any(|(prefix, _)| prefix == &namespace.prefix)
        {
            out.push((namespace.prefix.clone(), namespace.uri.clone()));
        }
    }
    for child in model.member_models.values() {
        collect_namespaces(child, out);
    }
}

fn member_values<'a>(instance: &'a Value, attr: &str) -> Vec<&'a Value> {
    match instance.get(attr) {
        Some(Value::Array(items)) => items.iter().collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(value) => vec![value],
    }
}

fn build_graph(
    instance: &Value,
    model: &RdfModel,
    bindings: &rdf::RdfHostBindings,
    counter: &mut usize,
    graph: &mut Graph,
) -> Result<(), RdfError> {
    let mapping = &model.mapping;
    let has_resource_data =
        mapping.has_types_or_predicates() || mapping.members.iter().any(|member| member.linked());
    if has_resource_data {
        let subject = match mapping.resolve_subject_with_bindings(instance, bindings)? {
            Some(uri) => Term::Iri(uri),
            None => {
                let label = format!("b{}", *counter);
                *counter += 1;
                Term::Blank(label)
            }
        };
        for type_value in &mapping.types {
            let type_uri = mapping.namespaces.resolve_compact_iri(type_value);
            graph.add(subject.clone(), RDF_TYPE, Term::Iri(type_uri));
        }
        for rule in &mapping.predicates {
            let Some(value) = instance.get(&rule.to) else {
                continue;
            };
            let values: Vec<&Value> = match value {
                Value::Array(items) => items.iter().collect(),
                Value::Null => Vec::new(),
                other => vec![other],
            };
            for item in values {
                if item.as_str() == Some("") {
                    continue;
                }
                if let Some(object) = build_object(item, rule.kind, &mapping.namespaces) {
                    graph.add(subject.clone(), rule.uri(), object);
                }
            }
        }
        for member in &mapping.members {
            if !member.linked() {
                continue;
            }
            let Some(child) = model.member_models.get(&member.attr_name) else {
                continue;
            };
            for value in member_values(instance, &member.attr_name) {
                // Ruby `next unless member_mapping&.rdf_subject`.
                if !child.mapping.has_subject() {
                    continue;
                }
                let Some(child_uri) = child
                    .mapping
                    .resolve_subject_with_bindings(value, bindings)?
                else {
                    continue;
                };
                if let Some(link_uri) =
                    member.resolve_link_uri(value, &mapping.namespaces, bindings)?
                {
                    graph.add(subject.clone(), link_uri, Term::Iri(child_uri));
                }
            }
        }
    }
    for member in &mapping.members {
        let Some(child) = model.member_models.get(&member.attr_name) else {
            continue;
        };
        for value in member_values(instance, &member.attr_name) {
            build_graph(value, child, bindings, counter, graph)?;
        }
    }
    Ok(())
}

/// Ruby `Turtle::Transform#model_to_data` with no host bindings installed.
pub fn model_to_turtle(instance: &Value, model: &RdfModel) -> Result<String, RdfError> {
    model_to_turtle_with_bindings(instance, model, &rdf::RdfHostBindings::default())
}

/// Ruby `Turtle::Transform#model_to_data` with trusted host bindings for
/// declarations that name Ruby Proc equivalents.
pub fn model_to_turtle_with_bindings(
    instance: &Value,
    model: &RdfModel,
    bindings: &rdf::RdfHostBindings,
) -> Result<String, RdfError> {
    let mapping = &model.mapping;
    if !mapping.has_subject() && mapping.has_types_or_predicates() && mapping.members.is_empty() {
        return Err(RdfError::Protocol(
            "Turtle mapping requires a subject block".into(),
        ));
    }
    let mut graph = Graph::new();
    let mut counter = 0usize;
    build_graph(instance, model, bindings, &mut counter, &mut graph)?;
    if graph.is_empty() {
        return Ok(String::new());
    }
    collect_namespaces(model, &mut graph.namespaces);
    Ok(to_turtle(&graph))
}

fn literal_to_ruby(term: &Term, rule: &rdf::PredicateRule, namespaces: &NamespaceSet) -> Value {
    match term {
        Term::Iri(iri) => {
            if rule.kind == PredicateKind::UriReference {
                Value::String(namespaces.compact(iri).unwrap_or_else(|| iri.clone()))
            } else {
                Value::String(iri.clone())
            }
        }
        Term::Literal {
            value,
            datatype,
            language,
        } => {
            if rule.kind == PredicateKind::LangTagged && language.is_some() {
                return Value::String(value.clone());
            }
            match datatype.as_deref() {
                Some(XSD_INTEGER) => value
                    .parse::<i64>()
                    .map(|number| Value::Number(Number::from(number)))
                    .unwrap_or_else(|_| {
                        value
                            .parse::<serde_json::Number>()
                            .map(Value::Number)
                            .unwrap_or_else(|_| Value::String(value.clone()))
                    }),
                Some(XSD_DOUBLE) | Some(XSD_DECIMAL) => value
                    .parse::<f64>()
                    .ok()
                    .and_then(Number::from_f64)
                    .map(Value::Number)
                    .unwrap_or_else(|| Value::String(value.clone())),
                Some(XSD_BOOLEAN) => Value::Bool(value == "true"),
                _ => Value::String(value.clone()),
            }
        }
        Term::Blank(label) => Value::String(format!("_:{label}")),
    }
}

/// Ruby `Turtle::Transform#data_to_model`.
pub fn data_to_model(graph: &Graph, model: &RdfModel) -> Result<Value, RdfError> {
    data_to_model_with_bindings(graph, model, &rdf::RdfHostBindings::default())
}

/// Ruby `Turtle::Transform#data_to_model`; `bindings` is accepted for
/// symmetry with the emitter (reading never resolves subjects or links).
pub fn data_to_model_with_bindings(
    graph: &Graph,
    model: &RdfModel,
    _bindings: &rdf::RdfHostBindings,
) -> Result<Value, RdfError> {
    let mapping = &model.mapping;
    if !mapping.has_subject() {
        return Err(RdfError::Protocol(
            "Turtle mapping requires a subject block".into(),
        ));
    }
    let namespace_set = mapping.namespaces.clone();
    let type_uris: Vec<String> = mapping
        .types
        .iter()
        .map(|value| namespace_set.resolve_compact_iri(value))
        .collect();
    let mut subjects: Vec<Term> = Vec::new();
    for type_uri in &type_uris {
        for triple in &graph.triples {
            if triple.predicate == RDF_TYPE
                && triple.object == Term::Iri(type_uri.clone())
                && !subjects.contains(&triple.subject)
            {
                subjects.push(triple.subject.clone());
            }
        }
    }
    let mut attrs = Map::new();
    for subject in subjects {
        if let Term::Iri(iri) = &subject {
            attrs.insert("id".into(), Value::String(iri.clone()));
        }
        for rule in &mapping.predicates {
            let predicate_uri = rule.uri();
            let values: Vec<Value> = graph
                .triples
                .iter()
                .filter(|triple| triple.subject == subject && triple.predicate == predicate_uri)
                .map(|triple| literal_to_ruby(&triple.object, rule, &namespace_set))
                .collect();
            if values.is_empty() {
                continue;
            }
            let converted = if values.len() == 1 {
                let single = values.into_iter().next().expect("one value");
                if model.collections.contains(&rule.to) {
                    Value::Array(vec![single])
                } else {
                    single
                }
            } else {
                Value::Array(values)
            };
            attrs.insert(rule.to.clone(), converted);
        }
    }
    Ok(Value::Object(attrs))
}

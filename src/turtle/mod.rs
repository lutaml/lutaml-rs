//! Portable Turtle parser/writer and RDF graph serialization.
//!
//! The writer reproduces Ruby `RDF::Turtle::Writer` bytes (used by the Ruby
//! `Turtle::Transform` `.strip` boundary): sorted used prefixes, ordered
//! subjects, sorted predicates, PN-escaped prefixed names with longest
//! namespace match, numeric/boolean shorthands, canonical xsd:double
//! literals, long-string quoting and blank-node property lists. The parser
//! accepts the Turtle subset emitted by Ruby's `rdf-turtle` writer and by
//! this writer: `@prefix`/`@base`, prefixed names with escaped local
//! characters, IRI references, blank node labels and property lists, strings
//! with escapes and language/datatype tags, numbers and booleans, `a`, `;`
//! and `,` lists.

use crate::rdf::{
    self, NamespaceSet, PredicateKind, RdfError, RdfModel, RDF_TYPE, XSD_BOOLEAN, XSD_DOUBLE,
    XSD_INTEGER,
};
use serde_json::{Map, Number, Value};
use std::collections::{BTreeMap, BTreeSet};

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

fn escape_short_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

fn escape_long_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            other => out.push(other),
        }
    }
    out
}

/// Ruby `RDF::Turtle::Writer#quoted`: tab/newline/CR select a long string
/// literal with literal whitespace; short strings use RDF escapes.
fn quoted_string(value: &str) -> String {
    if value.contains(['\t', '\n', '\r']) {
        format!("\"\"\"{}\"\"\"", escape_long_string(value))
    } else {
        format!("\"{}\"", escape_short_string(value))
    }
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

const RDFS_LABEL: &str = "http://www.w3.org/2000/01/rdf-schema#label";
const DCTERMS_TITLE: &str = "http://purl.org/dc/terms/title";
const RDFS_CLASS: &str = "http://www.w3.org/2000/01/rdf-schema#Class";

fn is_pn_chars_base(ch: char) -> bool {
    ch.is_ascii_alphabetic()
        || matches!(
            ch as u32,
            0x00C0..=0x00D6
                | 0x00D8..=0x00F6
                | 0x00F8..=0x02FF
                | 0x0370..=0x037D
                | 0x037F..=0x1FFF
                | 0x200C..=0x200D
                | 0x2070..=0x218F
                | 0x2C00..=0x2FEF
                | 0x3001..=0xD7FF
                | 0xF900..=0xFDCF
                | 0xFDF0..=0xFFFD
                | 0x10000..=0xEFFFF
        )
}

fn is_pn_chars_u(ch: char) -> bool {
    ch == '_' || is_pn_chars_base(ch)
}

fn is_pn_chars(ch: char) -> bool {
    ch == '-'
        || ch.is_ascii_digit()
        || is_pn_chars_u(ch)
        || matches!(ch as u32, 0x00B7 | 0x0300..=0x036F | 0x203F..=0x2040)
}

/// Ruby `RDF::URI::PN_ESCAPE_CHARS`: characters escaped in a prefixed-name local.
fn is_pn_escape_char(ch: char) -> bool {
    matches!(
        ch,
        '~' | '.'
            | '!'
            | '$'
            | '&'
            | '\''
            | '('
            | ')'
            | '*'
            | '+'
            | ','
            | ';'
            | '='
            | '/'
            | '?'
            | '#'
            | '@'
            | '%'
    )
}

fn is_pn_local_esc_char(ch: char) -> bool {
    is_pn_escape_char(ch) || matches!(ch, '_' | '-')
}

fn escape_pname_local(local: &str) -> String {
    let mut out = String::with_capacity(local.len());
    for ch in local.chars() {
        if is_pn_escape_char(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// Ruby `RDF::Turtle::Writer#get_pname` validates the prefixed name against
/// the Turtle `PNAME_LN` / `PNAME_NS` terminals after escaping.
fn valid_pname(prefix: &str, escaped_local: &str) -> bool {
    if !prefix.is_empty() {
        let mut chars = prefix.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        if !is_pn_chars_base(first) {
            return false;
        }
        let mut last = first;
        for ch in chars {
            if !(ch == '.' || is_pn_chars(ch)) {
                return false;
            }
            last = ch;
        }
        if last == '.' {
            return false;
        }
    }
    if escaped_local.is_empty() {
        return true;
    }
    let mut chars = escaped_local.chars();
    let mut first = true;
    let mut trailing_dot = false;
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            let Some(escaped) = chars.next() else {
                return false;
            };
            if !is_pn_local_esc_char(escaped) {
                return false;
            }
            first = false;
            trailing_dot = false;
            continue;
        }
        let allowed = if first {
            ch == ':' || ch.is_ascii_digit() || is_pn_chars_u(ch)
        } else {
            ch == '.' || ch == ':' || is_pn_chars(ch)
        };
        if !allowed {
            return false;
        }
        trailing_dot = ch == '.';
        first = false;
    }
    !trailing_dot
}

fn valid_integer_lexical(value: &str) -> bool {
    let digits = value.strip_prefix(['+', '-']).unwrap_or(value);
    !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit())
}

fn valid_boolean_lexical(value: &str) -> bool {
    matches!(value, "true" | "false" | "1" | "0")
}

fn ruby_boolean_canonical(value: &str) -> String {
    match value {
        "1" => "true".into(),
        "0" => "false".into(),
        other => other.into(),
    }
}

fn valid_decimal_shorthand(value: &str) -> bool {
    let rest = value.strip_prefix(['+', '-']).unwrap_or(value);
    let Some((whole, fraction)) = rest.split_once('.') else {
        return false;
    };
    !whole.is_empty()
        && !fraction.is_empty()
        && whole.chars().all(|ch| ch.is_ascii_digit())
        && fraction.chars().all(|ch| ch.is_ascii_digit())
}

fn valid_double_lexical(value: &str) -> bool {
    if matches!(value, "NaN" | "INF" | "+INF" | "-INF") {
        return true;
    }
    let rest = value.strip_prefix(['+', '-']).unwrap_or(value);
    if rest.is_empty() {
        return false;
    }
    let (mantissa, exponent) = match rest.find(['e', 'E']) {
        Some(index) => rest.split_at(index),
        None => (rest, ""),
    };
    if !exponent.is_empty() {
        let exp = &exponent[1..];
        let digits = exp.strip_prefix(['+', '-']).unwrap_or(exp);
        if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
            return false;
        }
    }
    if let Some((whole, fraction)) = mantissa.split_once('.') {
        let whole_ok = whole.chars().all(|ch| ch.is_ascii_digit());
        let fraction_ok = fraction.chars().all(|ch| ch.is_ascii_digit());
        whole_ok && fraction_ok && !(whole.is_empty() && fraction.is_empty())
    } else {
        !mantissa.is_empty() && mantissa.chars().all(|ch| ch.is_ascii_digit())
    }
}

fn double_in_form(value: &str) -> bool {
    let rest = value.strip_prefix(['+', '-']).unwrap_or(value);
    let Some(index) = rest.find(['e', 'E']) else {
        return false;
    };
    let (mantissa, exponent) = rest.split_at(index);
    let exp = &exponent[1..];
    let exp_digits = exp.strip_prefix(['+', '-']).unwrap_or(exp);
    if exp_digits.is_empty() || !exp_digits.chars().all(|ch| ch.is_ascii_digit()) {
        return false;
    }
    if let Some((whole, fraction)) = mantissa.split_once('.') {
        (whole.is_empty() || whole.chars().all(|ch| ch.is_ascii_digit()))
            && fraction.chars().all(|ch| ch.is_ascii_digit())
            && !(whole.is_empty() && fraction.is_empty())
    } else {
        !mantissa.is_empty() && mantissa.chars().all(|ch| ch.is_ascii_digit())
    }
}

/// Ruby `RDF::Literal::Double#canonicalize!` followed by the writer's
/// `sub('E', 'e')`: `%.15E` mantissa with trailing zeros removed and a
/// normalized exponent.
fn ruby_double_canonical(value: &str) -> String {
    let Ok(number) = value.parse::<f64>() else {
        return value.to_owned();
    };
    if number.is_nan() {
        return "NaN".into();
    }
    if number.is_infinite() {
        return if number.is_sign_negative() {
            "-INF".into()
        } else {
            "INF".into()
        };
    }
    if number == 0.0 {
        return "0.0e0".into();
    }
    let scientific = format!("{:.15e}", number);
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let (integer, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let fraction = fraction.trim_end_matches('0');
    let fraction = if fraction.is_empty() { "0" } else { fraction };
    format!("{integer}.{fraction}e{exponent}")
}

fn term_to_s(term: &Term) -> String {
    match term {
        Term::Iri(iri) => iri.clone(),
        Term::Blank(label) => format!("_:{label}"),
        Term::Literal { value, .. } => value.clone(),
    }
}

fn spaces(count: usize) -> String {
    " ".repeat(count)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Position {
    Subject,
    Object,
}

/// Ruby `RDF::Turtle::Writer` over a [`Graph`]: longest-prefix prefixed
/// names with PN escaping, sorted prefixes, subjects ordered by
/// `(node?, references, term)` with `rdfs:Class` subjects first, predicates
/// ordered `rdf:type`, `rdfs:label`, `dcterms:title`, then URI, and blank
/// node property lists for unreferenced blank nodes.
struct RubyTurtleWriter<'a> {
    graph: &'a Graph,
    uri_to_prefix: Vec<(String, String)>,
    pname_cache: BTreeMap<String, Option<String>>,
    used_prefixes: BTreeMap<String, String>,
    references: BTreeMap<Term, usize>,
    done: BTreeSet<Term>,
    output: String,
}

impl<'a> RubyTurtleWriter<'a> {
    fn new(graph: &'a Graph) -> Self {
        let mut uri_to_prefix: Vec<(String, String)> = Vec::new();
        for (prefix, uri) in &graph.namespaces {
            if let Some((_, existing)) = uri_to_prefix.iter_mut().find(|(u, _)| u == uri) {
                *existing = prefix.clone();
            } else {
                uri_to_prefix.push((uri.clone(), prefix.clone()));
            }
        }
        let mut references = BTreeMap::new();
        for triple in &graph.triples {
            *references.entry(triple.object.clone()).or_insert(0usize) += 1;
        }
        Self {
            graph,
            uri_to_prefix,
            pname_cache: BTreeMap::new(),
            used_prefixes: BTreeMap::new(),
            references,
            done: BTreeSet::new(),
            output: String::new(),
        }
    }

    fn get_pname(&mut self, iri: &str) -> Option<String> {
        if let Some(cached) = self.pname_cache.get(iri) {
            return cached.clone();
        }
        let mut candidates: Vec<(usize, String, String)> = self
            .uri_to_prefix
            .iter()
            .filter(|(uri, _)| !uri.is_empty() && iri.starts_with(uri.as_str()))
            .map(|(uri, prefix)| (uri.len(), uri.clone(), prefix.clone()))
            .collect();
        candidates.sort_by(|a, b| b.0.cmp(&a.0));
        let result = candidates.first().cloned().and_then(|(len, uri, prefix)| {
            let local = &iri[len..];
            let escaped = escape_pname_local(local);
            let pname = format!("{prefix}:{escaped}");
            // Ruby registers the matched namespace before validating the
            // prefixed name, so a prefix can be declared even when the local
            // falls back to a full IRI.
            self.used_prefixes.insert(prefix.clone(), uri);
            valid_pname(&prefix, &escaped).then_some(pname)
        });
        self.pname_cache.insert(iri.to_owned(), result.clone());
        result
    }

    fn format_uri(&mut self, iri: &str) -> String {
        self.get_pname(iri)
            .unwrap_or_else(|| format!("<{iri}>"))
    }

    fn format_literal(
        &mut self,
        value: &str,
        datatype: Option<&str>,
        language: Option<&str>,
    ) -> String {
        if let Some(datatype) = datatype {
            match datatype {
                XSD_BOOLEAN if value == "true" || value == "false" => return value.to_owned(),
                XSD_BOOLEAN if valid_boolean_lexical(value) => {
                    return ruby_boolean_canonical(value)
                }
                XSD_INTEGER if valid_integer_lexical(value) => return value.to_owned(),
                XSD_DECIMAL if valid_decimal_shorthand(value) => return value.to_owned(),
                XSD_DOUBLE if valid_double_lexical(value) => {
                    if double_in_form(value) {
                        return value.to_owned();
                    }
                    return ruby_double_canonical(value);
                }
                _ => {}
            }
        }
        let mut text = quoted_string(value);
        if let Some(language) = language {
            text.push('@');
            text.push_str(language);
        }
        if let Some(datatype) = datatype {
            text.push_str("^^");
            let uri = self.format_uri(datatype);
            text.push_str(&uri);
        }
        text
    }

    fn format_term(&mut self, term: &Term) -> String {
        match term {
            Term::Iri(iri) => self.format_uri(iri),
            Term::Blank(label) => format!("_:{label}"),
            Term::Literal {
                value,
                datatype,
                language,
            } => self.format_literal(value, datatype.as_deref(), language.as_deref()),
        }
    }

    fn blank_node_property_list(&self, term: &Term, position: Position) -> bool {
        matches!(term, Term::Blank(_))
            && (!self.done.contains(term) || position == Position::Subject)
            && self.references.get(term).copied().unwrap_or(0)
                == if position == Position::Object { 1 } else { 0 }
    }

    fn write_blank_node_property_list(
        &mut self,
        subject: &Term,
        position: Position,
        depth: usize,
    ) {
        self.done.insert(subject.clone());
        match position {
            Position::Subject => {
                self.output.push('\n');
                self.output.push_str(&spaces(depth * 2));
                self.output.push_str(" [");
            }
            Position::Object => self.output.push('['),
        }
        let count = self.predicate_object_list(subject, true, depth + 1);
        if count > 1 {
            self.output.push('\n');
            self.output.push_str(&spaces(depth * 2 + 2));
        }
        match position {
            Position::Subject => self.output.push_str("] ."),
            Position::Object => self.output.push(']'),
        }
    }

    fn path(&mut self, term: &Term, position: Position, depth: usize) {
        if self.blank_node_property_list(term, position) {
            self.write_blank_node_property_list(term, position, depth);
            return;
        }
        let rendered = self.format_term(term);
        self.output.push_str(&rendered);
    }

    fn object_list(
        &mut self,
        objects: &[Term],
        depth: usize,
    ) {
        for (index, object) in objects.iter().enumerate() {
            if index > 0 {
                if self.blank_node_property_list(object, Position::Object) {
                    self.output.push_str(", ");
                } else {
                    self.output.push_str(",\n");
                    self.output.push_str(&spaces(depth * 2 + 4));
                }
            }
            self.path(object, Position::Object, depth);
        }
    }

    fn predicate_object_list(&mut self, subject: &Term, from_bpl: bool, depth: usize) -> usize {
        let mut properties: Vec<(String, Vec<Term>)> = Vec::new();
        for triple in &self.graph.triples {
            if &triple.subject != subject {
                continue;
            }
            if let Some((_, objects)) = properties
                .iter_mut()
                .find(|(predicate, _)| predicate == &triple.predicate)
            {
                objects.push(triple.object.clone());
            } else {
                properties.push((triple.predicate.clone(), vec![triple.object.clone()]));
            }
        }
        let mut prop_list: Vec<String> = Vec::new();
        for fixed in [RDF_TYPE, RDFS_LABEL, DCTERMS_TITLE] {
            if properties.iter().any(|(predicate, _)| predicate == fixed) {
                prop_list.push(fixed.to_owned());
            }
        }
        let mut remaining: Vec<String> = properties
            .iter()
            .map(|(predicate, _)| predicate.clone())
            .filter(|predicate| !prop_list.contains(predicate))
            .collect();
        remaining.sort();
        prop_list.extend(remaining);
        if from_bpl && properties.len() > 1 {
            self.output.push('\n');
            self.output.push_str(&spaces(depth * 2 + 2));
        }
        for (index, predicate) in prop_list.iter().enumerate() {
            if index > 0 {
                self.output.push_str(";\n");
                self.output.push_str(&spaces(depth * 2 + 2));
            }
            if predicate == RDF_TYPE {
                self.output.push('a');
            } else {
                let rendered = self.format_uri(predicate);
                self.output.push_str(&rendered);
            }
            self.output.push(' ');
            let objects = properties
                .iter()
                .find(|(candidate, _)| candidate == predicate)
                .map(|(_, objects)| objects.clone())
                .unwrap_or_default();
            self.object_list(&objects, depth);
        }
        properties.len()
    }

    fn write(mut self) -> String {
        let triples = self.graph.triples.clone();
        // Ruby `preprocess_statement` pre-fetches prefixed names (and thereby
        // the used prefixes) for every subject, predicate, object and
        // datatype before the prologue is written.
        for triple in &triples {
            if let Term::Iri(iri) = &triple.subject {
                let _ = self.get_pname(iri);
            }
            let _ = self.get_pname(&triple.predicate);
            match &triple.object {
                Term::Iri(iri) => {
                    let _ = self.get_pname(iri);
                }
                Term::Literal {
                    datatype: Some(datatype),
                    ..
                } => {
                    let _ = self.get_pname(datatype);
                }
                _ => {}
            }
        }
        let used: Vec<(String, String)> = self
            .used_prefixes
            .iter()
            .map(|(prefix, uri)| (prefix.clone(), uri.clone()))
            .collect();
        for (prefix, uri) in used {
            self.output.push_str(&format!("@prefix {prefix}: <{uri}> .\n"));
        }

        let mut subject_keys: Vec<Term> = Vec::new();
        for triple in &triples {
            if !subject_keys.contains(&triple.subject) {
                subject_keys.push(triple.subject.clone());
            }
        }
        let mut ordered: Vec<Term> = Vec::new();
        let mut seen: BTreeSet<Term> = BTreeSet::new();
        let mut top: Vec<Term> = Vec::new();
        for triple in &triples {
            if triple.predicate == RDF_TYPE
                && triple.object == Term::Iri(RDFS_CLASS.to_owned())
                && !top.contains(&triple.subject)
            {
                top.push(triple.subject.clone());
            }
        }
        top.sort_by(|a, b| term_to_s(a).cmp(&term_to_s(b)));
        for subject in top {
            if seen.insert(subject.clone()) {
                ordered.push(subject);
            }
        }
        let references = &self.references;
        let mut recursable: Vec<Term> = subject_keys
            .into_iter()
            .filter(|subject| !seen.contains(subject))
            .collect();
        recursable.sort_by(|a, b| {
            let key = |term: &Term| {
                (
                    if matches!(term, Term::Blank(_)) { 2 } else { 0 },
                    references.get(term).copied().unwrap_or(0),
                    term_to_s(term),
                )
            };
            key(a).cmp(&key(b))
        });
        ordered.extend(recursable);

        for subject in &ordered {
            if self.done.contains(subject) {
                continue;
            }
            self.done.insert(subject.clone());
            if self.blank_node_property_list(subject, Position::Subject) {
                self.write_blank_node_property_list(subject, Position::Subject, 0);
            } else {
                self.output.push('\n');
                let rendered = self.format_term(subject);
                self.output.push_str(&rendered);
                self.output.push(' ');
                let count = self.predicate_object_list(subject, false, 0);
                if count > 0 {
                    self.output.push(' ');
                }
                self.output.push('.');
            }
            self.output.push('\n');
        }
        self.output
    }
}

/// Serializes a graph in Ruby `RDF::Turtle::Writer` byte form (the
/// `Turtle::Transform` `.strip` boundary): sorted used prefixes, ordered
/// subjects/predicates, PN-escaped prefixed names, canonical numeric
/// shorthands and blank-node property lists.
pub fn to_turtle(graph: &Graph) -> String {
    if graph.triples.is_empty() {
        return String::new();
    }
    let writer = RubyTurtleWriter::new(graph);
    writer.write().trim().to_owned()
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

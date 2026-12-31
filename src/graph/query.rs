//! Rust port of Ruby `Lutaml::Path`: the path expression grammar with
//! filter conditions, glob patterns and deep wildcards, the condition
//! evaluator, and resolution over neutral values and the instance graph.
//!
//! The concrete lens compiler ([`super::path::GraphPath`]) stays for
//! single-address mutation paths. This module implements the query half that
//! Ruby's `Lutaml::Path.parse` / `Lutaml::Path.resolve` provide:
//!
//! - `::` base segments and `.` attribute steps, with `\::` and `\.`
//!   escapes;
//! - glob segments (`*`, `?`, `[...]`, `{a,b}`), and the `**` deep wildcard;
//! - filter conditions on a step: comparisons (`=`, `!=`, `<`, `<=`, `>`,
//!   `>=`), membership (`in (...)`), existence (`exists`), negation (`!`),
//!   grouping and `&&` / `||` / `and` boolean operators, with single-quoted
//!   string literals (glob-aware on the right of comparisons) and numeric
//!   literals;
//! - resolution over neutral JSON-like [`Value`]s and over [`InstanceGraph`]
//!   nodes (whose attribute slots play the role of Ruby model attributes).
//!
//! Parse failures are deterministic [`GraphError`]s with
//! [`ErrorCode::InvalidPath`].

use super::error::{ErrorCode, GraphError};
use super::model::{AttributeKey, NodeId, QualifiedName};
use super::node::{Node, SlotValue};
use super::state::InstanceGraph;
use super::value::GraphValue;
use crate::value::Value;
use std::fmt;
use std::fmt::Write as _;

/// A parsed path expression. `base_steps` are the `::`-separated steps
/// before the first `.`; `attribute_steps` are the `.`-separated steps after
/// it. Every step carries an optional filter condition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathExpression {
    absolute: bool,
    base_steps: Vec<Step>,
    attribute_steps: Vec<Step>,
}

/// One segment of a path plus its optional filter condition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub segment: Segment,
    pub condition: Option<Condition>,
}

impl Step {
    pub fn condition(&self) -> Option<&Condition> {
        self.condition.as_ref()
    }
}

/// One path segment: raw source, unescaped name, and derived pattern /
/// deep-wildcard flags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Segment {
    source: String,
    name: String,
    pattern: bool,
}

impl Segment {
    pub fn new(source: impl Into<String>, name: impl Into<String>) -> Self {
        let name = name.into();
        let pattern = name.chars().any(|c| matches!(c, '*' | '?' | '[' | '{'));
        Self {
            source: source.into(),
            name,
            pattern,
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn pattern(&self) -> bool {
        self.pattern
    }

    pub fn deep_wildcard(&self) -> bool {
        self.name == "**"
    }

    /// Segment match against a concrete name. A pattern segment uses
    /// fnmatch with extended globs (`{a,b}` alternation).
    pub fn matches(&self, candidate: &str) -> bool {
        if self.pattern {
            fnmatch(&self.name, candidate, true)
        } else {
            self.name == candidate
        }
    }
}

impl fmt::Display for Segment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.source)
    }
}

/// A dotted left-hand side inside a condition (`role.type`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeRef {
    names: Vec<String>,
}

impl AttributeRef {
    pub fn new(names: Vec<String>) -> Self {
        Self { names }
    }

    pub fn names(&self) -> &[String] {
        &self.names
    }
}

impl fmt::Display for AttributeRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let escaped: Vec<String> = self
            .names
            .iter()
            .map(|name| {
                let mut out = String::new();
                for ch in name.chars() {
                    if ch == '\\' || ch == '.' {
                        out.push('\\');
                    }
                    out.push(ch);
                }
                out
            })
            .collect();
        f.write_str(&escaped.join("."))
    }
}

/// A condition literal: unescaped string source or numeric lexeme.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Literal {
    source: String,
    kind: LiteralKind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LiteralKind {
    String,
    Number,
}

impl Literal {
    pub fn new(source: impl Into<String>, kind: LiteralKind) -> Self {
        Self {
            source: source.into(),
            kind,
        }
    }

    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn kind(&self) -> LiteralKind {
        self.kind
    }

    /// String literals containing glob metacharacters match with fnmatch.
    pub fn pattern(&self) -> bool {
        self.kind == LiteralKind::String
            && self
                .source
                .chars()
                .any(|c| matches!(c, '*' | '?' | '[' | '{'))
    }
}

impl fmt::Display for Literal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            LiteralKind::Number => f.write_str(&self.source),
            LiteralKind::String => {
                f.write_char('\'')?;
                for ch in self.source.chars() {
                    if ch == '\'' || ch == '\\' {
                        f.write_char('\\')?;
                    }
                    f.write_char(ch)?;
                }
                f.write_char('\'')
            }
        }
    }
}

/// The filter-condition AST.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Condition {
    Comparison {
        lhs: AttributeRef,
        op: String,
        rhs: Literal,
    },
    Membership {
        lhs: AttributeRef,
        literals: Vec<Literal>,
    },
    Existence,
    Negation(Box<Condition>),
    Binary {
        operator: String,
        left: Box<Condition>,
        right: Box<Condition>,
    },
}

impl fmt::Display for Condition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Condition::Comparison { lhs, op, rhs } => write!(f, "{lhs}{op}{rhs}"),
            Condition::Membership { lhs, literals } => {
                let rendered: Vec<String> = literals.iter().map(ToString::to_string).collect();
                write!(f, "{lhs} in ({})", rendered.join(","))
            }
            Condition::Existence => f.write_str("exists"),
            Condition::Negation(operand) => write!(f, "!{operand}"),
            Condition::Binary {
                operator,
                left,
                right,
            } => write!(f, "({left} {operator} {right})"),
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.segment)?;
        if let Some(condition) = &self.condition {
            write!(f, "[{condition}]")?;
        }
        Ok(())
    }
}

impl PathExpression {
    pub fn parse(input: &str) -> Result<Self, GraphError> {
        Parser::new(input).parse()
    }

    /// Ruby `Lutaml::Path.parse_instance` shares the same grammar; the result
    /// keeps the `base_steps` / `attribute_steps` split.
    pub fn parse_instance(input: &str) -> Result<Self, GraphError> {
        Self::parse(input)
    }

    pub fn absolute(&self) -> bool {
        self.absolute
    }

    pub fn base_steps(&self) -> &[Step] {
        &self.base_steps
    }

    pub fn attribute_steps(&self) -> &[Step] {
        &self.attribute_steps
    }

    pub fn steps(&self) -> Vec<&Step> {
        self.base_steps
            .iter()
            .chain(self.attribute_steps.iter())
            .collect()
    }

    pub fn conditions(&self) -> Vec<&Condition> {
        self.steps()
            .into_iter()
            .filter_map(|step| step.condition.as_ref())
            .collect()
    }

    /// A plain element path has only base steps and no conditions.
    pub fn is_element_path(&self) -> bool {
        self.attribute_steps.is_empty()
            && self.base_steps.iter().all(|step| step.condition.is_none())
    }

    /// Ruby `ElementPath#match?`: match the pattern segments against a
    /// candidate segment path. A relative path matches a prefix; an absolute
    /// path must consume the whole candidate. `**` consumes zero or more
    /// segments.
    pub fn matches_segments(&self, candidate: &[&str]) -> bool {
        if !self.is_element_path() {
            return false;
        }
        let segments: Vec<&Segment> = self.base_steps.iter().map(|s| &s.segment).collect();
        let path_length = candidate.len();
        let mut reachable: Vec<bool> = (0..=path_length)
            .map(|index| {
                if self.absolute {
                    index == path_length
                } else {
                    true
                }
            })
            .collect();
        for segment in segments.iter().rev() {
            let mut row = vec![false; path_length + 1];
            if segment.deep_wildcard() {
                row[path_length] = reachable[path_length];
                for i in (0..path_length).rev() {
                    row[i] = reachable[i] || row[i + 1];
                }
            } else {
                for i in (0..path_length).rev() {
                    row[i] = segment.matches(candidate[i]) && reachable[i + 1];
                }
            }
            reachable = row;
        }
        reachable[0]
    }

    /// Resolve against a neutral JSON-like value using Ruby
    /// `Lutaml::Path.resolve` semantics. Plain single hits return that value;
    /// filtered, glob, deep-wildcard or collection hits return an array.
    pub fn resolve(&self, root: &Value) -> Value {
        let matched = resolve_values(root, self);
        let plain = self.steps().into_iter().all(|step| {
            step.condition.is_none() && !step.segment.pattern() && !step.segment.deep_wildcard()
        });
        if plain && matched.len() == 1 && !is_enumerable(matched[0]) {
            return (*matched[0]).clone();
        }
        Value::Array(matched.into_iter().cloned().collect())
    }

    /// Resolve and return every matched value (never unwrapped).
    pub fn resolve_all(&self, root: &Value) -> Vec<Value> {
        resolve_values(root, self).into_iter().cloned().collect()
    }

    /// Resolve edge/node targets against an instance graph rooted at
    /// [`InstanceGraph::root`].
    pub fn query(&self, graph: &InstanceGraph) -> Result<Vec<QueryTarget>, GraphError> {
        graph.query_path(self)
    }
}

impl fmt::Display for PathExpression {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.is_element_path() {
            if self.absolute {
                f.write_str("::")?;
            }
            let rendered: Vec<String> = self
                .base_steps
                .iter()
                .map(|step| step.segment.to_string())
                .collect();
            f.write_str(&rendered.join("::"))
        } else {
            if self.absolute {
                f.write_str("::")?;
            }
            let base: Vec<String> = self.base_steps.iter().map(ToString::to_string).collect();
            f.write_str(&base.join("::"))?;
            for step in &self.attribute_steps {
                write!(f, ".{step}")?;
            }
            Ok(())
        }
    }
}

impl std::str::FromStr for PathExpression {
    type Err = GraphError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        Self::parse(input)
    }
}

fn invalid(input: &str, detail: impl Into<String>) -> GraphError {
    GraphError::new(
        ErrorCode::InvalidPath,
        format!("invalid path {:?}: {}", input, detail.into()),
    )
    .with_path(input)
}

// ---------------------------------------------------------------------------
// Parser
// ---------------------------------------------------------------------------

struct Parser<'a> {
    input: &'a str,
    chars: Vec<char>,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input,
            chars: input.chars().collect(),
            pos: 0,
        }
    }

    fn error(&self, detail: impl Into<String>) -> GraphError {
        invalid(self.input, detail)
    }

    fn parse(&mut self) -> Result<PathExpression, GraphError> {
        if self.chars.is_empty() {
            return Err(self.error("empty path"));
        }
        // Neither leading separator may be escaped.
        if self.starts_with(&['\\', ':', ':']) || self.starts_with(&['\\', '.']) {
            return Err(self.error("a leading escaped separator is not allowed"));
        }
        let mut absolute = false;
        if self.starts_with(&[':', ':']) {
            absolute = true;
            self.pos += 2;
        }
        let first = self.parse_segment()?;
        let mut base_steps = vec![first];
        let mut attribute_steps = Vec::new();
        let mut in_attributes = false;
        loop {
            if self.pos >= self.chars.len() {
                break;
            }
            if self.starts_with(&[':', ':']) {
                if in_attributes {
                    return Err(self.error("`::` is not valid after an attribute step"));
                }
                self.pos += 2;
                if self.pos >= self.chars.len() {
                    return Err(self.error("empty path segment"));
                }
                base_steps.push(self.parse_segment()?);
            } else if self.chars[self.pos] == '.' {
                if !in_attributes {
                    // The dot that starts attribute navigation must follow a
                    // complete base segment; the segment parser consumed the
                    // segment content before returning.
                    in_attributes = true;
                }
                self.pos += 1;
                if self.pos >= self.chars.len() {
                    return Err(self.error("trailing separator"));
                }
                if self.chars[self.pos] == '.' || self.starts_with(&['.', '.']) {
                    return Err(self.error("empty path segment"));
                }
                attribute_steps.push(self.parse_segment()?);
            } else {
                return Err(self.error(format!(
                    "unexpected character {:?} at offset {}",
                    self.chars[self.pos], self.pos
                )));
            }
        }
        Ok(PathExpression {
            absolute,
            base_steps,
            attribute_steps,
        })
    }

    fn starts_with(&self, pattern: &[char]) -> bool {
        self.chars
            .get(self.pos..self.pos + pattern.len())
            .is_some_and(|slice| slice == pattern)
    }

    fn is_segment_delimiter(&self) -> bool {
        self.pos >= self.chars.len() || self.chars[self.pos] == '.' || self.starts_with(&[':', ':'])
    }

    fn parse_segment(&mut self) -> Result<Step, GraphError> {
        let mut source = String::new();
        let mut name = String::new();
        let mut consumed_atom = false;
        let mut condition = None;
        loop {
            if self.pos >= self.chars.len() {
                break;
            }
            if self.is_segment_delimiter() {
                break;
            }
            if self.chars[self.pos] == '[' {
                if consumed_atom && self.filter_ahead(self.pos) {
                    self.pos += 1;
                    self.skip_spaces();
                    let parsed = self.parse_condition()?;
                    self.skip_spaces();
                    if self.chars.get(self.pos) != Some(&']') {
                        return Err(self.error("unterminated filter condition"));
                    }
                    self.pos += 1;
                    if !self.is_segment_delimiter() {
                        return Err(self.error("unexpected character after filter"));
                    }
                    condition = Some(parsed);
                    break;
                }
                // A bracket group that is not a filter is a literal character
                // set (or an unbalanced `[` treated as an ordinary character).
                if let Some(close) = self.chars[self.pos + 1..].iter().position(|&c| c == ']') {
                    let end = self.pos + 1 + close;
                    let raw: String = self.chars[self.pos..=end].iter().collect();
                    source.push_str(&raw);
                    name.push_str(&raw);
                    self.pos = end + 1;
                    consumed_atom = true;
                    continue;
                }
                source.push('[');
                name.push('[');
                self.pos += 1;
                consumed_atom = true;
                continue;
            }
            if self.chars[self.pos] == '\\' {
                if self.starts_with(&['\\', ':', ':']) {
                    source.push_str("\\::");
                    name.push_str("::");
                    self.pos += 3;
                    consumed_atom = true;
                    continue;
                }
                if self.starts_with(&['\\', '.']) {
                    source.push_str("\\.");
                    name.push('.');
                    self.pos += 2;
                    consumed_atom = true;
                    continue;
                }
                return Err(self.error("invalid escape in path segment"));
            }
            let ch = self.chars[self.pos];
            source.push(ch);
            name.push(ch);
            self.pos += 1;
            consumed_atom = true;
        }
        if !consumed_atom || source.is_empty() {
            return Err(self.error("empty path segment"));
        }
        Ok(Step {
            segment: Segment::new(source, name),
            condition,
        })
    }

    /// Look ahead from a `[` at `open`: decide whether it opens a filter.
    ///
    /// Mirrors Ruby's token-aware sniff: the matching `]` (quote-aware) must
    /// terminate the segment, and the body must contain an operator token
    /// (`!=`, `>=`, `<=`, `=`, `<`, `>`, `&&`, `||`, or a whole-word `and`,
    /// `in`, `exists`). Otherwise the bracket group is a charset.
    fn filter_ahead(&self, open: usize) -> bool {
        let mut i = open + 1;
        let mut has_operator = false;
        let len = self.chars.len();
        while i < len {
            let ch = self.chars[i];
            if ch == '\'' {
                // Skip a single-quoted string atom.
                i += 1;
                while i < len {
                    if self.chars[i] == '\\'
                        && i + 1 < len
                        && matches!(self.chars[i + 1], '\'' | '\\')
                    {
                        i += 2;
                        continue;
                    }
                    if self.chars[i] == '\'' {
                        i += 1;
                        break;
                    }
                    i += 1;
                }
                continue;
            }
            if ch == ']' {
                // `]` must terminate the segment.
                let after = i + 1;
                if after < len
                    && !(self.chars[after] == '.'
                        || (self.chars[after] == ':'
                            && after + 1 < len
                            && self.chars[after + 1] == ':'))
                {
                    return false;
                }
                return has_operator;
            }
            if is_ident_char(ch) {
                let start = i;
                while i < len && is_ident_char(self.chars[i]) {
                    i += 1;
                }
                let word: String = self.chars[start..i].iter().collect();
                if matches!(word.as_str(), "and" | "in" | "exists") {
                    has_operator = true;
                }
                continue;
            }
            if self.chars.get(i..i + 2).is_some_and(|pair| {
                matches!(
                    pair,
                    ['!', '='] | ['>', '='] | ['<', '='] | ['&', '&'] | ['|', '|']
                )
            }) {
                has_operator = true;
                i += 2;
                continue;
            }
            if matches!(ch, '=' | '<' | '>') {
                has_operator = true;
                i += 1;
                continue;
            }
            i += 1;
        }
        false
    }

    fn skip_spaces(&mut self) {
        while self.pos < self.chars.len() && self.chars[self.pos].is_whitespace() {
            self.pos += 1;
        }
    }

    fn parse_condition(&mut self) -> Result<Condition, GraphError> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Condition, GraphError> {
        let left = self.parse_and()?;
        self.skip_spaces();
        if self.starts_with(&['|', '|']) {
            self.pos += 2;
            self.skip_spaces();
            let right = self.parse_or()?;
            return Ok(Condition::Binary {
                operator: "||".into(),
                left: Box::new(left),
                right: Box::new(right),
            });
        }
        Ok(left)
    }

    fn parse_and(&mut self) -> Result<Condition, GraphError> {
        let left = self.parse_not()?;
        self.skip_spaces();
        if self.starts_with(&['&', '&']) {
            self.pos += 2;
            self.skip_spaces();
            let right = self.parse_and()?;
            return Ok(Condition::Binary {
                operator: "&&".into(),
                left: Box::new(left),
                right: Box::new(right),
            });
        }
        if self.starts_with(&['a', 'n', 'd']) && !self.next_is_ident_char(self.pos + 3) {
            self.pos += 3;
            self.skip_spaces();
            let right = self.parse_and()?;
            return Ok(Condition::Binary {
                operator: "&&".into(),
                left: Box::new(left),
                right: Box::new(right),
            });
        }
        Ok(left)
    }

    fn next_is_ident_char(&self, index: usize) -> bool {
        self.chars.get(index).is_some_and(|&c| is_ident_char(c))
    }

    fn parse_not(&mut self) -> Result<Condition, GraphError> {
        self.skip_spaces();
        if self.chars.get(self.pos) == Some(&'!') && !self.starts_with(&['!', '=']) {
            self.pos += 1;
            self.skip_spaces();
            let operand = self.parse_not()?;
            return Ok(Condition::Negation(Box::new(operand)));
        }
        self.parse_primary()
    }

    fn parse_primary(&mut self) -> Result<Condition, GraphError> {
        self.skip_spaces();
        if self.chars.get(self.pos) == Some(&'(') {
            self.pos += 1;
            let inner = self.parse_or()?;
            self.skip_spaces();
            if self.chars.get(self.pos) != Some(&')') {
                return Err(self.error("expected `)` in condition"));
            }
            self.pos += 1;
            return Ok(inner);
        }
        self.parse_predicate()
    }

    fn parse_predicate(&mut self) -> Result<Condition, GraphError> {
        let start = self.pos;
        if let Some(lhs) = self.try_attribute_ref() {
            let after_ref = self.pos;
            self.skip_spaces();
            // Membership: `lhs in (literal, ...)`.
            if self.starts_with(&['i', 'n']) {
                self.pos += 2;
                self.skip_spaces();
                if self.chars.get(self.pos) == Some(&'(') {
                    self.pos += 1;
                    self.skip_spaces();
                    let mut literals = vec![self.parse_literal()?];
                    loop {
                        self.skip_spaces();
                        if self.chars.get(self.pos) == Some(&',') {
                            self.pos += 1;
                            self.skip_spaces();
                            literals.push(self.parse_literal()?);
                        } else {
                            break;
                        }
                    }
                    self.skip_spaces();
                    if self.chars.get(self.pos) != Some(&')') {
                        return Err(self.error("expected `)` in membership condition"));
                    }
                    self.pos += 1;
                    return Ok(Condition::Membership { lhs, literals });
                }
                self.pos = after_ref;
                self.skip_spaces();
            }
            // Comparison: `lhs OP literal`.
            if let Some(op) = self.try_cmp_op() {
                self.skip_spaces();
                let rhs = self.parse_literal()?;
                return Ok(Condition::Comparison { lhs, op, rhs });
            }
        }
        // Existence: the bare keyword with a token boundary.
        self.pos = start;
        if self.starts_with(&['e', 'x', 'i', 's', 't', 's'])
            && !self.next_is_ident_char(self.pos + 6)
        {
            self.pos += 6;
            return Ok(Condition::Existence);
        }
        self.pos = start;
        Err(self.error("expected condition"))
    }

    fn try_attribute_ref(&mut self) -> Option<AttributeRef> {
        let mut names = Vec::new();
        let mut current = String::new();
        let mut saw_char = false;
        loop {
            let Some(&ch) = self.chars.get(self.pos) else {
                break;
            };
            if ch == '.' {
                // An escaped trailing backslash stays intact; a dot splits.
                let dot = self.pos;
                names.push(current);
                current = String::new();
                saw_char = false;
                self.pos += 1;
                // A dot must be followed by an identifier character; otherwise
                // the reference is malformed and the predicate parser rejects it.
                if !self.chars.get(self.pos).is_some_and(|&c| is_ident_char(c)) {
                    self.pos = dot;
                    return None;
                }
                continue;
            }
            if !is_ident_char(ch) {
                break;
            }
            if ch == '\\' {
                // Backslash escapes the next character (including a dot).
                if let Some(&next) = self.chars.get(self.pos + 1) {
                    current.push(next);
                    self.pos += 2;
                    saw_char = true;
                    continue;
                }
                current.push('\\');
                self.pos += 1;
                saw_char = true;
                continue;
            }
            current.push(ch);
            self.pos += 1;
            saw_char = true;
        }
        if !saw_char && names.is_empty() {
            return None;
        }
        names.push(current);
        Some(AttributeRef::new(names))
    }

    fn try_cmp_op(&mut self) -> Option<String> {
        for op in ["!=", ">=", "<=", "=", "<", ">"] {
            let chars: Vec<char> = op.chars().collect();
            if self.starts_with(&chars) {
                self.pos += chars.len();
                return Some(op.to_string());
            }
        }
        None
    }

    fn parse_literal(&mut self) -> Result<Literal, GraphError> {
        let Some(&ch) = self.chars.get(self.pos) else {
            return Err(self.error("expected literal"));
        };
        if ch == '\'' {
            self.pos += 1;
            let mut source = String::new();
            while let Some(&current) = self.chars.get(self.pos) {
                if current == '\\' {
                    if let Some(&next) = self.chars.get(self.pos + 1) {
                        if next == '\'' || next == '\\' {
                            source.push(next);
                            self.pos += 2;
                            continue;
                        }
                    }
                    source.push('\\');
                    self.pos += 1;
                    continue;
                }
                if current == '\'' {
                    self.pos += 1;
                    return Ok(Literal::new(source, LiteralKind::String));
                }
                source.push(current);
                self.pos += 1;
            }
            return Err(self.error("unterminated string literal"));
        }
        if ch.is_ascii_digit() {
            let start = self.pos;
            while self.chars.get(self.pos).is_some_and(|c| c.is_ascii_digit()) {
                self.pos += 1;
            }
            let source: String = self.chars[start..self.pos].iter().collect();
            return Ok(Literal::new(source, LiteralKind::Number));
        }
        Err(self.error("expected literal"))
    }
}

fn is_ident_char(ch: char) -> bool {
    !ch.is_whitespace() && !"[]().,=!<>&|'".contains(ch)
}

// ---------------------------------------------------------------------------
// fnmatch (Ruby File.fnmatch with File::FNM_EXTGLOB)
// ---------------------------------------------------------------------------

/// Match `pattern` against `text` with `*`, `?`, `[...]` character classes and
/// (when `extglob`) `{a,b}` alternation. A backslash escapes the next
/// character. Matching is anchored at both ends.
pub fn fnmatch(pattern: &str, text: &str, extglob: bool) -> bool {
    let pattern: Vec<char> = pattern.chars().collect();
    let text: Vec<char> = text.chars().collect();
    if extglob {
        let expanded = expand_braces(&pattern);
        if expanded.len() > 1 {
            return expanded
                .iter()
                .any(|alternative| fnmatch_chars(alternative, &text));
        }
    }
    fnmatch_chars(&pattern, &text)
}

/// Expand top-level `{a,b}` alternation groups (Ruby `File::FNM_EXTGLOB`),
/// including embedded and nested groups. Backslash-escaped braces are
/// literals.
fn expand_braces(pattern: &[char]) -> Vec<Vec<char>> {
    let mut open = None;
    let mut depth = 0usize;
    let mut close = None;
    let mut escaped = false;
    let mut commas = Vec::new();
    for (index, &ch) in pattern.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '{' => {
                if depth == 0 {
                    open = Some(index);
                }
                depth += 1;
            }
            ',' if depth == 1 => commas.push(index),
            '}' => {
                if depth == 0 {
                    continue;
                }
                depth -= 1;
                if depth == 0 {
                    close = Some(index);
                    break;
                }
            }
            _ => {}
        }
    }
    let (Some(open), Some(close)) = (open, close) else {
        return vec![pattern.to_vec()];
    };
    if commas.is_empty() {
        return vec![pattern.to_vec()];
    }
    let mut bounds = vec![open];
    bounds.extend(commas.iter().copied());
    bounds.push(close);
    let prefix = &pattern[..open];
    let suffix = &pattern[close + 1..];
    let mut expanded = Vec::new();
    for window in bounds.windows(2) {
        let alternative = &pattern[window[0] + 1..window[1]];
        let mut combined = prefix.to_vec();
        combined.extend_from_slice(alternative);
        combined.extend_from_slice(suffix);
        expanded.extend(expand_braces(&combined));
    }
    expanded
}

fn fnmatch_chars(pattern: &[char], text: &[char]) -> bool {
    fn matches_from(pattern: &[char], text: &[char]) -> bool {
        if pattern.is_empty() {
            return text.is_empty();
        }
        match pattern[0] {
            '*' => {
                // Collapse consecutive `*`.
                let mut rest = 1;
                while rest < pattern.len() && pattern[rest] == '*' {
                    rest += 1;
                }
                for skip in 0..=text.len() {
                    if matches_from(&pattern[rest..], &text[skip..]) {
                        return true;
                    }
                }
                false
            }
            '?' => !text.is_empty() && matches_from(&pattern[1..], &text[1..]),
            '[' => {
                let Some((matched, consumed)) = match_class(pattern, text.first().copied()) else {
                    // Unclosed class: treat `[` literally.
                    return !text.is_empty()
                        && text[0] == '['
                        && matches_from(&pattern[1..], &text[1..]);
                };
                matched && matches_from(&pattern[consumed..], &text[1..])
            }
            '\\' if pattern.len() > 1 => {
                !text.is_empty() && pattern[1] == text[0] && matches_from(&pattern[2..], &text[1..])
            }
            literal => {
                !text.is_empty() && literal == text[0] && matches_from(&pattern[1..], &text[1..])
            }
        }
    }
    matches_from(pattern, text)
}

fn match_class(pattern: &[char], candidate: Option<char>) -> Option<(bool, usize)> {
    let mut i = 1;
    let mut negate = false;
    if matches!(pattern.get(i), Some('!') | Some('^')) {
        negate = true;
        i += 1;
    }
    let start = i;
    let mut first = true;
    while i < pattern.len() {
        if pattern[i] == ']' && !first {
            let matched = class_matches(pattern, start, i, candidate.unwrap_or('\0'));
            return candidate.map(|_| (if negate { !matched } else { matched }, i + 1));
        }
        first = false;
        i += 1;
    }
    None
}

fn class_matches(pattern: &[char], start: usize, end: usize, c: char) -> bool {
    let mut i = start;
    while i < end {
        if i + 2 < end && pattern[i + 1] == '-' {
            if pattern[i] <= c && c <= pattern[i + 2] {
                return true;
            }
            i += 3;
            continue;
        }
        if pattern[i] == c {
            return true;
        }
        i += 1;
    }
    false
}

// ---------------------------------------------------------------------------
// Condition evaluation over neutral values
// ---------------------------------------------------------------------------

/// Evaluate a condition against a neutral value using Ruby
/// `ConditionEvaluator.evaluate` semantics.
pub fn evaluate_condition(condition: &Condition, value: &Value) -> bool {
    match condition {
        Condition::Comparison { lhs, op, rhs } => {
            let actual = read_condition_path(value, lhs);
            compare(actual.as_ref(), op, rhs)
        }
        Condition::Membership { lhs, literals } => {
            let actual = read_condition_path(value, lhs);
            literals
                .iter()
                .any(|literal| values_equal(actual.as_ref(), literal))
        }
        Condition::Existence => true,
        Condition::Negation(operand) => !evaluate_condition(operand, value),
        Condition::Binary {
            operator,
            left,
            right,
        } => {
            let left = evaluate_condition(left, value);
            let right = evaluate_condition(right, value);
            if operator == "&&" {
                left && right
            } else {
                left || right
            }
        }
    }
}

fn compare(actual: Option<&Value>, op: &str, expected: &Literal) -> bool {
    let Some(actual) = actual else {
        return false;
    };
    match op {
        "=" => values_equal(Some(actual), expected),
        "!=" => !values_equal(Some(actual), expected),
        _ => {
            if let (Some(left), Some(right)) = (numeric_value(actual), numeric_literal(expected)) {
                return match op {
                    ">=" => left >= right,
                    "<=" => left <= right,
                    ">" => left > right,
                    "<" => left < right,
                    _ => false,
                };
            }
            let left = value_to_string(actual);
            let right = expected.source();
            match op {
                ">=" => left.as_str() >= right,
                "<=" => left.as_str() <= right,
                ">" => left.as_str() > right,
                "<" => left.as_str() < right,
                _ => false,
            }
        }
    }
}

fn values_equal(actual: Option<&Value>, expected: &Literal) -> bool {
    let Some(actual) = actual else {
        return false;
    };
    if expected.pattern() {
        return fnmatch(expected.source(), &value_to_string(actual), true);
    }
    if let (Some(left), Some(right)) = (numeric_value(actual), numeric_literal(expected)) {
        return left == right;
    }
    value_to_string(actual) == expected.source()
}

fn numeric_value(value: &Value) -> Option<f64> {
    match value {
        Value::Number(text) => text.parse::<f64>().ok(),
        Value::String(text) => text.parse::<f64>().ok(),
        _ => None,
    }
}

fn numeric_literal(literal: &Literal) -> Option<f64> {
    literal.source().parse::<f64>().ok()
}

fn value_to_string(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(text) => text.clone(),
        Value::String(text) => text.clone(),
        Value::Array(_) | Value::Object(_) => value.to_json_string(),
    }
}

fn read_condition_path(root: &Value, attribute_ref: &AttributeRef) -> Option<Value> {
    let mut context: Vec<&Value> = vec![root];
    for name in attribute_ref.names() {
        let mut next = Vec::new();
        for node in context {
            next.extend(exact_children(node, name));
        }
        context = next;
        if context.is_empty() {
            return None;
        }
    }
    context.first().map(|value| (*value).clone())
}

fn exact_children<'a>(node: &'a Value, name: &str) -> Vec<&'a Value> {
    let mut out = Vec::new();
    for (child_name, value) in entries(node) {
        if value.is_null() {
            continue;
        }
        if child_name == name {
            match value {
                Value::Array(items) => out.extend(items.iter()),
                other => out.push(other),
            }
        }
    }
    out
}

/// Addressable `(name, value)` entries of a neutral value.
fn entries(node: &Value) -> Vec<(String, &Value)> {
    match node {
        Value::Object(map) => map
            .iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect(),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .map(|(index, value)| (index.to_string(), value))
            .collect(),
        _ => Vec::new(),
    }
}

fn is_enumerable(value: &Value) -> bool {
    matches!(value, Value::Array(_) | Value::Object(_))
}

/// Resolve path steps over neutral values, returning references to every
/// matched value in traversal order.
fn resolve_values<'a>(root: &'a Value, path: &PathExpression) -> Vec<&'a Value> {
    let mut context: Vec<&'a Value> = vec![root];
    for step in path.steps() {
        context = if step.segment.deep_wildcard() {
            let mut seen: Vec<*const Value> = Vec::new();
            let mut collected: Vec<&'a Value> = Vec::new();
            for node in &context {
                walk_descendants(node, &mut seen, &mut collected);
            }
            collected
        } else {
            let mut next = Vec::new();
            for node in &context {
                next.extend(named_targets(node, &step.segment));
            }
            next
        };
        if let Some(condition) = &step.condition {
            context.retain(|node| evaluate_condition(condition, node));
        }
    }
    context
}

fn named_targets<'a>(node: &'a Value, segment: &Segment) -> Vec<&'a Value> {
    let mut out = Vec::new();
    for (child_name, value) in entries(node) {
        if value.is_null() || !segment.matches(&child_name) {
            continue;
        }
        match value {
            Value::Array(items) => out.extend(items.iter()),
            other => out.push(other),
        }
    }
    out
}

fn walk_descendants<'a>(node: &'a Value, seen: &mut Vec<*const Value>, out: &mut Vec<&'a Value>) {
    for (_, value) in entries(node) {
        if value.is_null() {
            continue;
        }
        let pointer = value as *const Value;
        if !seen.contains(&pointer) {
            seen.push(pointer);
            out.push(value);
        }
        walk_descendants(value, seen, out);
    }
}

// ---------------------------------------------------------------------------
// Instance graph resolution
// ---------------------------------------------------------------------------

/// One target matched by a graph path query.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QueryTarget {
    /// A whole node.
    Node { node: NodeId },
    /// One attribute slot on a node.
    Attribute {
        node: NodeId,
        key: AttributeKey,
        name: QualifiedName,
    },
    /// One collection entry of an attribute slot.
    Entry {
        node: NodeId,
        key: AttributeKey,
        name: QualifiedName,
        index: usize,
    },
    /// A scalar or raw value matched through a neutral path (no writable slot).
    Value { value: Value },
}

impl QueryTarget {
    /// A neutral map describing the target (`node`, `attribute`, `entry`, or
    /// `value`), suitable for host bindings.
    pub fn to_neutral(&self) -> Value {
        match self {
            QueryTarget::Node { node } => Value::object([
                ("kind", Value::string("node")),
                ("node", Value::number(node.raw().to_string())),
            ]),
            QueryTarget::Attribute { node, key, name } => Value::object([
                ("kind", Value::string("attribute")),
                ("node", Value::number(node.raw().to_string())),
                ("model_id", Value::string(key.model_id.clone())),
                ("attribute_id", Value::string(key.attribute_id.clone())),
                ("local_name", Value::string(name.local_name.clone())),
                (
                    "namespace_uri",
                    name.namespace_uri
                        .clone()
                        .map(Value::string)
                        .unwrap_or(Value::Null),
                ),
            ]),
            QueryTarget::Entry {
                node,
                key,
                name,
                index,
            } => Value::object([
                ("kind", Value::string("entry")),
                ("node", Value::number(node.raw().to_string())),
                ("model_id", Value::string(key.model_id.clone())),
                ("attribute_id", Value::string(key.attribute_id.clone())),
                ("local_name", Value::string(name.local_name.clone())),
                (
                    "namespace_uri",
                    name.namespace_uri
                        .clone()
                        .map(Value::string)
                        .unwrap_or(Value::Null),
                ),
                ("index", Value::number(index.to_string())),
            ]),
            QueryTarget::Value { value } => {
                Value::object([("kind", Value::string("value")), ("value", value.clone())])
            }
        }
    }
}

#[derive(Clone, Debug)]
enum Candidate {
    Node(NodeId),
    Value(Value),
}

#[derive(Clone, Debug)]
struct Matched {
    target: QueryTarget,
    candidate: Candidate,
}

impl InstanceGraph {
    /// Resolve a path expression against the graph. The graph root is the
    /// anchor (absolute paths also start there; the graph has one root).
    ///
    /// Attribute slots play the role of Ruby model attributes; collection
    /// slots flatten into per-entry matches; nested child nodes are then
    /// traversed through their own slots. A `**` deep wildcard yields every
    /// non-null descendant value reachable from the current context.
    pub fn query_path(&self, path: &PathExpression) -> Result<Vec<QueryTarget>, GraphError> {
        let root = self.root().ok_or_else(|| {
            GraphError::new(ErrorCode::UnknownNode, "graph has no root node")
                .with_path(path.to_string())
        })?;
        let mut context = vec![Matched {
            target: QueryTarget::Node { node: root },
            candidate: Candidate::Node(root),
        }];
        for step in path.steps() {
            context = if step.segment.deep_wildcard() {
                let mut seen_nodes = Vec::new();
                let mut seen_values: Vec<*const Value> = Vec::new();
                let mut out = Vec::new();
                for matched in &context {
                    self.collect_descendants(matched, &mut seen_nodes, &mut seen_values, &mut out);
                }
                out
            } else {
                let mut out = Vec::new();
                for matched in &context {
                    out.extend(self.named_children(matched, &step.segment));
                }
                out
            };
            if let Some(condition) = &step.condition {
                context.retain(|matched| self.condition_matches(condition, &matched.candidate));
            }
        }
        Ok(context.into_iter().map(|matched| matched.target).collect())
    }

    /// Convenience wrapper parsing the path first.
    pub fn query_path_str(&self, path: &str) -> Result<Vec<QueryTarget>, GraphError> {
        self.query_path(&PathExpression::parse(path)?)
    }

    fn named_children(&self, matched: &Matched, segment: &Segment) -> Vec<Matched> {
        let mut out = Vec::new();
        match &matched.candidate {
            Candidate::Node(node_id) => {
                let Ok(node) = self.require_node(*node_id) else {
                    return out;
                };
                for slot in &node.slots {
                    if !(segment.matches(&slot.name.local_name)
                        || segment.matches(&slot.key.attribute_id))
                    {
                        continue;
                    }
                    match &slot.value {
                        SlotValue::Absent => {}
                        SlotValue::Single { value } => {
                            if let Some(child) = graph_value_candidate(value) {
                                out.push(Matched {
                                    target: QueryTarget::Attribute {
                                        node: *node_id,
                                        key: slot.key.clone(),
                                        name: slot.name.clone(),
                                    },
                                    candidate: child,
                                });
                            }
                        }
                        SlotValue::Collection { items } => {
                            for (index, value) in items.iter().enumerate() {
                                if let Some(child) = graph_value_candidate(value) {
                                    out.push(Matched {
                                        target: QueryTarget::Entry {
                                            node: *node_id,
                                            key: slot.key.clone(),
                                            name: slot.name.clone(),
                                            index,
                                        },
                                        candidate: child,
                                    });
                                }
                            }
                        }
                    }
                }
            }
            Candidate::Value(value) => {
                for target in named_value_children(value, segment) {
                    out.push(Matched {
                        target: QueryTarget::Value {
                            value: target.clone(),
                        },
                        candidate: Candidate::Value(target),
                    });
                }
            }
        }
        out
    }

    fn collect_descendants(
        &self,
        matched: &Matched,
        seen_nodes: &mut Vec<NodeId>,
        seen_values: &mut Vec<*const Value>,
        out: &mut Vec<Matched>,
    ) {
        match &matched.candidate {
            Candidate::Node(node_id) => {
                if seen_nodes.contains(node_id) {
                    return;
                }
                seen_nodes.push(*node_id);
                let Ok(node) = self.require_node(*node_id) else {
                    return;
                };
                for slot in &node.slots {
                    let values: Vec<(Option<usize>, &GraphValue)> = match &slot.value {
                        SlotValue::Absent => Vec::new(),
                        SlotValue::Single { value } => vec![(None, value)],
                        SlotValue::Collection { items } => items
                            .iter()
                            .enumerate()
                            .map(|(i, v)| (Some(i), v))
                            .collect(),
                    };
                    for (index, value) in values {
                        let Some(candidate) = graph_value_candidate(value) else {
                            continue;
                        };
                        let target = match index {
                            Some(index) => QueryTarget::Entry {
                                node: *node_id,
                                key: slot.key.clone(),
                                name: slot.name.clone(),
                                index,
                            },
                            None => QueryTarget::Attribute {
                                node: *node_id,
                                key: slot.key.clone(),
                                name: slot.name.clone(),
                            },
                        };
                        let child = Matched { target, candidate };
                        self.collect_descendants(&child, seen_nodes, seen_values, out);
                        out.push(child);
                    }
                }
                // Structural children are descendants too.
                for child in &node.children {
                    let child_match = Matched {
                        target: QueryTarget::Node { node: *child },
                        candidate: Candidate::Node(*child),
                    };
                    self.collect_descendants(&child_match, seen_nodes, seen_values, out);
                    out.push(child_match);
                }
            }
            Candidate::Value(value) => {
                for (_, child) in entries(value) {
                    if child.is_null() {
                        continue;
                    }
                    let pointer = child as *const Value;
                    if seen_values.contains(&pointer) {
                        continue;
                    }
                    seen_values.push(pointer);
                    let clone = child.clone();
                    let matched = Matched {
                        target: QueryTarget::Value {
                            value: clone.clone(),
                        },
                        candidate: Candidate::Value(clone),
                    };
                    self.collect_descendants(&matched, seen_nodes, seen_values, out);
                    out.push(matched);
                }
            }
        }
    }

    fn condition_matches(&self, condition: &Condition, candidate: &Candidate) -> bool {
        match candidate {
            Candidate::Value(value) => evaluate_condition(condition, value),
            Candidate::Node(node_id) => {
                let Some(value) = self.node_as_neutral(*node_id, 0) else {
                    return false;
                };
                evaluate_condition(condition, &value)
            }
        }
    }

    fn node_as_neutral(&self, node_id: NodeId, depth: usize) -> Option<Value> {
        // A bounded neutral projection of the node's attribute slots, enough
        // for condition paths such as `role.type` / `name`.
        if depth > 64 {
            return None;
        }
        let node: &Node = self.require_node(node_id).ok()?;
        let mut map = crate::value::ObjectMap::new();
        for slot in &node.slots {
            let value = match &slot.value {
                SlotValue::Absent => Value::Null,
                SlotValue::Single { value } => self
                    .graph_value_neutral(value, depth + 1)
                    .unwrap_or(Value::Null),
                SlotValue::Collection { items } => Value::Array(
                    items
                        .iter()
                        .filter_map(|value| self.graph_value_neutral(value, depth + 1))
                        .collect(),
                ),
            };
            map.insert(slot.name.local_name.clone(), value.clone());
            if slot.key.attribute_id != slot.name.local_name {
                map.insert(slot.key.attribute_id.clone(), value);
            }
        }
        Some(Value::Object(map))
    }

    fn graph_value_neutral(&self, value: &GraphValue, depth: usize) -> Option<Value> {
        match value {
            GraphValue::Node(node) => self.node_as_neutral(*node, depth),
            other => other.to_neutral(),
        }
    }
}

fn graph_value_candidate(value: &GraphValue) -> Option<Candidate> {
    match value {
        GraphValue::Node(node) => Some(Candidate::Node(*node)),
        GraphValue::Null => None,
        other => other.to_neutral().map(Candidate::Value),
    }
}

fn named_value_children(value: &Value, segment: &Segment) -> Vec<Value> {
    let mut out = Vec::new();
    for (child_name, child) in entries(value) {
        if child.is_null() || !segment.matches(&child_name) {
            continue;
        }
        match child {
            Value::Array(items) => out.extend(items.iter().cloned()),
            other => out.push(other.clone()),
        }
    }
    out
}

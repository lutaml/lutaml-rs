//! Errors for the native LML document graph, transfers, parser, and runtime.

use crate::graph::SourceSpan;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LmlErrorKind {
    Parse,
    Transfer,
    Io,
    Invalid,
    Validation,
    Cast,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LmlError {
    pub kind: LmlErrorKind,
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
    /// Byte/line/column span when the parser knows the failure location.
    pub span: Option<SourceSpan>,
}

impl LmlError {
    pub fn new(kind: LmlErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            line: None,
            column: None,
            span: None,
        }
    }

    pub fn parse(message: impl Into<String>) -> Self {
        Self::new(LmlErrorKind::Parse, message)
    }

    pub fn transfer(message: impl Into<String>) -> Self {
        Self::new(LmlErrorKind::Transfer, message)
    }

    pub fn io(message: impl Into<String>) -> Self {
        Self::new(LmlErrorKind::Io, message)
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(LmlErrorKind::Invalid, message)
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(LmlErrorKind::Validation, message)
    }

    pub fn cast(message: impl Into<String>) -> Self {
        Self::new(LmlErrorKind::Cast, message)
    }

    pub fn with_location(mut self, line: usize, column: usize) -> Self {
        self.line = Some(line);
        self.column = Some(column);
        self
    }

    /// Attach a full byte/line/column span.
    pub fn with_span(mut self, span: Option<SourceSpan>) -> Self {
        if let Some(span) = span {
            self.line = Some(span.start_line);
            self.column = Some(span.start_column);
            self.span = Some(span);
        }
        self
    }
}

impl fmt::Display for LmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.line, self.column) {
            (Some(line), Some(column)) => {
                write!(f, "{} at line {}, column {}", self.message, line, column)
            }
            _ => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for LmlError {}

pub type LmlResult<T> = Result<T, LmlError>;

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
    /// A grammar-declared security bound was exceeded before materialization.
    Security,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LmlError {
    pub kind: LmlErrorKind,
    pub message: String,
    /// Structured diagnostic code (for example `security/LML-S01`).
    pub code: Option<String>,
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
            code: None,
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

    pub fn security(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self::new(LmlErrorKind::Security, message).with_code(code)
    }

    pub fn with_code(mut self, code: impl Into<String>) -> Self {
        self.code = Some(code.into());
        self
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
        let body = match &self.code {
            Some(code) => format!("[{code}] {}", self.message),
            None => self.message.clone(),
        };
        match (self.line, self.column) {
            (Some(line), Some(column)) => {
                write!(f, "{body} at line {line}, column {column}")
            }
            _ => write!(f, "{body}"),
        }
    }
}

impl std::error::Error for LmlError {}

pub type LmlResult<T> = Result<T, LmlError>;

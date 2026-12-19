//! Source spans carried on graph node metadata.
//!
//! A [`SourceSpan`] anchors a graph node to a byte range in the document it
//! was loaded from. Offsets are byte offsets into the source text (`start`
//! inclusive, `end` exclusive); lines and columns are one-based, with columns
//! counted in characters from the start of the line.

use serde::{Deserialize, Serialize};

/// A byte range with its one-based line/column endpoints.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceSpan {
    /// Byte offset of the first byte of the span.
    #[serde(default)]
    pub start_offset: usize,
    /// Byte offset one past the last byte of the span.
    #[serde(default)]
    pub end_offset: usize,
    /// One-based line of the first byte.
    #[serde(default)]
    pub start_line: usize,
    /// One-based character column of the first byte.
    #[serde(default)]
    pub start_column: usize,
    /// One-based line of the end offset.
    #[serde(default)]
    pub end_line: usize,
    /// One-based character column of the end offset.
    #[serde(default)]
    pub end_column: usize,
}

impl SourceSpan {
    /// Build a span from byte offsets and one-based line/column endpoints.
    pub fn new(
        start_offset: usize,
        end_offset: usize,
        start_line: usize,
        start_column: usize,
        end_line: usize,
        end_column: usize,
    ) -> Self {
        Self {
            start_offset,
            end_offset,
            start_line,
            start_column,
            end_line,
            end_column,
        }
    }

    /// Byte length of the span.
    pub fn len(&self) -> usize {
        self.end_offset.saturating_sub(self.start_offset)
    }

    /// Whether the span covers no bytes.
    pub fn is_empty(&self) -> bool {
        self.start_offset >= self.end_offset
    }

    /// Whether `offset` lies inside the half-open byte range.
    pub fn contains_offset(&self, offset: usize) -> bool {
        offset >= self.start_offset && offset < self.end_offset
    }
}

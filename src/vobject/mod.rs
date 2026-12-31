//! vObject component parser/serializer and text escaping.

pub mod parser;
pub mod serializer;
pub mod text_value;

pub use parser::{parse, Component, Entry, Property, StructuredString, VObjectError};
pub use serializer::serialize;
pub use text_value::{escape, split_unescaped, unescape};

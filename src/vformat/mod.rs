//! vFormat content-line codec and document parser.

pub mod codec;
pub mod document;

pub use document::{
    parse_objects, serialize_objects, VFormatDocument, VFormatError, VformatObject, VformatProperty,
};

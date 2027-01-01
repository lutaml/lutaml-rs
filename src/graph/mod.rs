//! Language-independent live instance graph and operation protocol (issue #49).
//!
//! The kernel owns a typed instance graph keyed by stable [`NodeId`] handles.
//! Host bindings (Ruby/magnus, Python/pyo3, WASM/TS) expose node handles as
//! views over this graph rather than copies, and exchange mutations through
//! the JSON request/response protocol in [`protocol`].
//!
//! # Model metadata
//!
//! - A [`GraphSchema`] registers [`ModelSpec`]s by model/class id. Each
//!   [`AttributeSpec`] carries the attribute id, its qualified wire name
//!   `(namespace URI, local name)`, its value type
//!   ([`AttributeType`]: builtin scalar, child model, or `Any`), and whether
//!   it is an ordered collection.
//! - Every [`Node`] carries its model/class id and its own qualified name.
//! - Attribute slots are looked up either by `(model id, attribute id)`
//!   ([`AttributeKey`]) or by `(namespace URI, local name)`
//!   ([`QualifiedName`]), through [`AttributeSelector`].
//!
//! # Graph state
//!
//! A [`Node`] owns attribute slots ([`Slot`]), an ordered child list, ordered
//! outgoing links, and an ordered complement-residue token list. Nodes are
//! shared by handle: several parents, collections, or links may refer to the
//! same [`NodeId`], and mutations through any view are visible through every
//! other view. Links and containment attachments are cycle-checked across the
//! combined directed graph.
//!
//! # Operations
//!
//! [`Operation`] covers `create`, `get`, `set`, `insert`, `remove`, `move`,
//! `link`, `unlink`, `clear`, and path-addressed forms compiled into
//! [`Lens`]es from dotted attribute/index paths with backslash-escaped
//! segments (`items[0].name`, `items.0.name`, `a\.b`). Every mutation updates
//! the graph, a per-instance dirty node set, per-node dirty attribute/aspect
//! sets, and an ordered mutation log.
//!
//! Casting and validation run once in the kernel using the shared neutral
//! [`crate::value::Value`] types and [`crate::executor::cast_builtin`]
//! builtin contracts. Failures are deterministic [`GraphError`]s carrying an
//! [`ErrorCode`].
//!
//! # Host views
//!
//! [`host`] defines the [`HostView`] trait and [`NodeView`] handle wrapper so
//! a host language can project node handles as objects while delegating every
//! read and mutation to the same kernel rules.

pub mod error;
pub mod host;
pub mod lens;
pub mod model;
pub mod node;
pub mod path;
pub mod protocol;
pub mod query;
pub mod source;
pub mod state;
pub mod value;
#[cfg(feature = "wasm")]
pub mod wasm;

pub use error::{ErrorCode, GraphError};
pub use host::{HostView, NodeView};
pub use lens::{Lens as PathLens, LensError, LensErrorKind, View as PathView};
pub use model::{
    AttributeKey, AttributeSelector, AttributeSpec, AttributeType, GraphSchema, ModelSpec, NodeId,
    QualifiedName,
};
pub use node::{
    DirtyAspect, DirtyState, Link, LinkEdge, MutationRecord, Node, ResidueToken, Slot, SlotValue,
};
pub use path::{GraphPath, Lens, LensKind, PathStep};
pub use protocol::{
    Address, GetResult, GraphRequest, GraphResponse, OpResult, Operation, GRAPH_WIRE_VERSION,
};
pub use query::{fnmatch, PathExpression, QueryTarget, Step};
pub use source::SourceSpan;
pub use state::{GraphSnapshot, InstanceGraph};
pub use value::{GraphValue, InputValue};

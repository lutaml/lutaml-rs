//! Host-side view abstractions over stable graph node handles.
//!
//! Bindings (Ruby/magnus, Python/pyo3, WASM/TS) do not copy graph state. They
//! wrap a [`NodeId`] in a thin host view and delegate every read or mutation
//! to the same kernel methods, so shared nodes, casting, validation, error
//! codes, and dirty tracking are identical on every platform.
//!
//! Metadata keying:
//!
//! - attribute slots are keyed by `(model id, attribute id)`;
//! - the same slots are addressable by `(namespace URI, local name)`;
//! - [`AttributeSelector`] carries either form, and path segments resolve
//!   against the owning node's model schema by attribute id or local name.

use super::error::GraphError;
use super::model::{AttributeSelector, NodeId};
use super::node::{Link, Node, ResidueToken, Slot};
use super::path::{GraphPath, Lens};
use super::state::InstanceGraph;
use super::value::InputValue;

/// A cheap, copyable handle view over one graph node. Two `NodeView`s with
/// the same handle are two views of the same shared node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NodeView {
    handle: NodeId,
}

impl NodeView {
    pub fn new(handle: NodeId) -> Self {
        Self { handle }
    }

    pub fn handle(self) -> NodeId {
        self.handle
    }

    pub fn node(self, graph: &InstanceGraph) -> Result<&Node, GraphError> {
        graph.require_node(self.handle)
    }

    pub fn attribute(
        self,
        graph: &InstanceGraph,
        selector: &AttributeSelector,
    ) -> Result<Slot, GraphError> {
        graph.get_attribute(self.handle, selector)
    }

    pub fn set_attribute(
        self,
        graph: &mut InstanceGraph,
        selector: &AttributeSelector,
        input: InputValue,
    ) -> Result<Slot, GraphError> {
        graph.set_attribute(self.handle, selector, input)
    }

    pub fn children(self, graph: &InstanceGraph) -> Result<&[NodeId], GraphError> {
        graph.children_of(self.handle)
    }

    pub fn child_views(self, graph: &InstanceGraph) -> Result<Vec<NodeView>, GraphError> {
        Ok(graph
            .children_of(self.handle)?
            .iter()
            .map(|&id| NodeView::new(id))
            .collect())
    }

    pub fn links(self, graph: &InstanceGraph) -> Result<Vec<Link>, GraphError> {
        graph.links_of(self.handle)
    }

    pub fn residue(self, graph: &InstanceGraph) -> Result<&[ResidueToken], GraphError> {
        graph.residue_of(self.handle)
    }

    pub fn compile_path(self, graph: &InstanceGraph, path: &GraphPath) -> Result<Lens, GraphError> {
        graph.compile_path_from(self.handle, path)
    }

    pub fn compile_path_str(self, graph: &InstanceGraph, path: &str) -> Result<Lens, GraphError> {
        let parsed = GraphPath::parse(path)?;
        graph.compile_path_from(self.handle, &parsed)
    }
}

/// The host-view contract. Implementors add only language-specific wrapping;
/// every semantic rule delegates to [`InstanceGraph`].
pub trait HostView: Sized {
    /// The stable graph handle this host object projects.
    fn node_id(&self) -> NodeId;

    /// Wrap a graph handle as this host's view type. Shared nodes therefore
    /// project to views of the same handle in every language.
    fn from_node_id(handle: NodeId) -> Self;

    /// Handle identity: two views are the same object when they project the
    /// same node handle.
    fn shares_node(&self, other: &Self) -> bool {
        self.node_id() == other.node_id()
    }

    fn node<'g>(&self, graph: &'g InstanceGraph) -> Result<&'g Node, GraphError> {
        graph.require_node(self.node_id())
    }

    fn get_attribute(
        &self,
        graph: &InstanceGraph,
        selector: &AttributeSelector,
    ) -> Result<Slot, GraphError> {
        graph.get_attribute(self.node_id(), selector)
    }

    fn set_attribute(
        &self,
        graph: &mut InstanceGraph,
        selector: &AttributeSelector,
        input: InputValue,
    ) -> Result<Slot, GraphError> {
        graph.set_attribute(self.node_id(), selector, input)
    }

    fn child_views(&self, graph: &InstanceGraph) -> Result<Vec<Self>, GraphError> {
        Ok(graph
            .children_of(self.node_id())?
            .iter()
            .map(|&handle| Self::from_node_id(handle))
            .collect())
    }

    fn links(&self, graph: &InstanceGraph) -> Result<Vec<Link>, GraphError> {
        graph.links_of(self.node_id())
    }

    fn residue<'g>(&self, graph: &'g InstanceGraph) -> Result<&'g [ResidueToken], GraphError> {
        graph.residue_of(self.node_id())
    }

    /// Compile a path relative to this view's node into a lens.
    fn compile_path(&self, graph: &InstanceGraph, path: &str) -> Result<Lens, GraphError> {
        let parsed = GraphPath::parse(path)?;
        graph.compile_path_from(self.node_id(), &parsed)
    }
}

impl HostView for NodeView {
    fn node_id(&self) -> NodeId {
        self.handle
    }

    fn from_node_id(handle: NodeId) -> Self {
        Self::new(handle)
    }
}

impl InstanceGraph {
    /// Wrap a node handle as a [`NodeView`] after checking that it exists.
    pub fn view(&self, node: NodeId) -> Result<NodeView, GraphError> {
        self.require_node(node)?;
        Ok(NodeView::new(node))
    }
}

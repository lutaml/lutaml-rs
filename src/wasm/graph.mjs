// JS host handle views over the live instance graph wasm exports.
//
// The Rust side (src/graph/wasm.rs) owns the graph registry and every kernel
// rule; this module only wraps handles as Graph/NodeView objects and passes
// operation JSON or JSON-encoded selector/value arguments through unchanged.

function isTaggedInput(value) {
  return value !== null && typeof value === 'object' && !Array.isArray(value) &&
    typeof value.kind === 'string' && ['null', 'value', 'node', 'collection'].includes(value.kind);
}

function normalizeValue(value) {
  if (value instanceof NodeView) return { kind: 'node', node: value.id };
  if (Array.isArray(value)) return value.map(normalizeValue);
  if (value instanceof Map) return Object.fromEntries([...value.entries()].map(([k, v]) => [k, normalizeValue(v)]));
  if (value !== null && typeof value === 'object') {
    if (isTaggedInput(value)) return value;
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, normalizeValue(item)]));
  }
  return value;
}

function normalizeSelector(selector) {
  if (selector instanceof NodeView) throw new TypeError('selector cannot be a NodeView');
  return JSON.stringify(selector);
}

function normalizeLabel(label) {
  if (label === undefined || label === null) return undefined;
  return JSON.stringify(label);
}

function selectorObject(selector) {
  return typeof selector === 'string'
    ? { by: 'id', attribute_id: selector }
    : selector;
}

function qualifiedNameObject(name) {
  return typeof name === 'string' ? { local_name: name } : name;
}

function nodeId(node) {
  if (node instanceof NodeView) return node.id;
  if (typeof node === 'number') return node;
  if (node && typeof node === 'object' && typeof node.handle === 'number') return node.handle;
  throw new TypeError('node must be a NodeView or numeric handle');
}

function parseJson(text) {
  return JSON.parse(text);
}

export class Graph {
  constructor(wasm, handle) {
    this.wasm = wasm;
    this.handle = handle;
  }

  static create(wasm, schema) {
    const text = typeof schema === 'string' ? schema : JSON.stringify(schema);
    return new Graph(wasm, wasm.graph_create(text));
  }

  static fromSchema(wasm, schema) {
    return Graph.create(wasm, schema);
  }

  static fromSnapshot(wasm, snapshot) {
    const text = typeof snapshot === 'string' ? snapshot : JSON.stringify(snapshot);
    return new Graph(wasm, wasm.graph_from_snapshot(text));
  }

  destroy() {
    return this.wasm.graph_destroy(this.handle);
  }

  executeJson(request) {
    const text = typeof request === 'string' ? request : JSON.stringify(request);
    return this.wasm.graph_execute_json(this.handle, text);
  }

  execute(request) {
    return parseJson(this.executeJson(request));
  }

  apply(operation) {
    const text = typeof operation === 'string' ? operation : JSON.stringify(operation);
    return parseJson(this.wasm.graph_apply_json(this.handle, text));
  }

  snapshotJson() {
    return this.wasm.graph_snapshot_json(this.handle);
  }

  schemaJson() {
    return this.wasm.graph_schema_json(this.handle);
  }

  schema() {
    return parseJson(this.schemaJson());
  }

  summary() {
    return parseJson(this.wasm.graph_summary_json(this.handle));
  }

  revision() {
    return this.wasm.graph_revision(this.handle);
  }

  root() {
    const id = this.wasm.graph_root(this.handle);
    return id === undefined || id === null ? null : new NodeView(this, id);
  }

  node(id) {
    const handle = nodeId(id);
    this.wasm.graph_node_json(this.handle, handle);
    return new NodeView(this, handle);
  }

  nodes() {
    return parseJson(this.wasm.graph_nodes_json(this.handle)).map(id => new NodeView(this, id));
  }

  create(modelId, options = {}) {
    if (Object.keys(options).length === 0) {
      return new NodeView(this, this.wasm.graph_create_node(this.handle, modelId));
    }
    const operation = { op: 'create', model_id: modelId };
    if (options.name !== undefined && options.name !== null) operation.name = qualifiedNameObject(options.name);
    if (options.namespace_prefix !== undefined) operation.namespace_prefix = options.namespace_prefix;
    if (options.parent !== undefined && options.parent !== null) operation.parent = nodeId(options.parent);
    if (options.attribute !== undefined && options.attribute !== null) {
      operation.attribute = selectorObject(options.attribute);
    }
    if (options.index !== undefined && options.index !== null) operation.index = options.index;
    const result = this.apply(operation);
    return new NodeView(this, result.node);
  }

  getAttribute(node, selector) {
    return parseJson(this.wasm.graph_attribute_json(this.handle, nodeId(node), normalizeSelector(selector)));
  }

  setAttribute(node, selector, value) {
    this.wasm.graph_set_attribute_json(
      this.handle, nodeId(node), normalizeSelector(selector), JSON.stringify(normalizeValue(value)));
  }

  removeAttribute(node, selector) {
    this.wasm.graph_remove_attribute_json(this.handle, nodeId(node), normalizeSelector(selector));
  }

  clearAttribute(node, selector) {
    this.wasm.graph_clear_attribute_json(this.handle, nodeId(node), normalizeSelector(selector));
  }

  getEntry(node, selector, index) {
    return parseJson(this.wasm.graph_entry_json(
      this.handle, nodeId(node), normalizeSelector(selector), index));
  }

  insert(node, selector, value, index) {
    this.wasm.graph_insert_json(
      this.handle, nodeId(node), normalizeSelector(selector),
      JSON.stringify(normalizeValue(value)), index === null ? undefined : index);
  }

  setEntry(node, selector, index, value) {
    this.wasm.graph_set_entry_json(
      this.handle, nodeId(node), normalizeSelector(selector), index,
      JSON.stringify(normalizeValue(value)));
  }

  removeEntry(node, selector, index) {
    this.wasm.graph_remove_entry_json(this.handle, nodeId(node), normalizeSelector(selector), index);
  }

  moveEntry(node, selector, from, to) {
    this.wasm.graph_move_json(this.handle, nodeId(node), normalizeSelector(selector), from, to);
  }

  attachChild(parent, child, index) {
    this.wasm.graph_attach_child(
      this.handle, nodeId(parent), nodeId(child), index === null ? undefined : index);
  }

  removeChild(parent, index) {
    this.wasm.graph_remove_child(this.handle, nodeId(parent), index);
  }

  moveChild(parent, from, to) {
    this.wasm.graph_move_child(this.handle, nodeId(parent), from, to);
  }

  clearChildren(node) {
    this.wasm.graph_clear_children(this.handle, nodeId(node));
  }

  children(node) {
    return parseJson(this.wasm.graph_children_json(this.handle, nodeId(node)))
      .map(id => new NodeView(this, id));
  }

  link(from, to, label = null) {
    this.wasm.graph_link(this.handle, nodeId(from), nodeId(to), normalizeLabel(label));
  }

  unlink(from, to, label = null) {
    this.wasm.graph_unlink(this.handle, nodeId(from), nodeId(to), normalizeLabel(label));
  }

  links(node) {
    return parseJson(this.wasm.graph_links_json(this.handle, nodeId(node)));
  }

  clearLinks(node) {
    this.wasm.graph_clear_links(this.handle, nodeId(node));
  }

  addResidue(node, token) {
    this.wasm.graph_add_residue_json(this.handle, nodeId(node), JSON.stringify(token));
  }

  residue(node) {
    return parseJson(this.wasm.graph_residue_json(this.handle, nodeId(node)));
  }

  clearResidue(node) {
    this.wasm.graph_clear_residue(this.handle, nodeId(node));
  }

  clearNode(node) {
    this.wasm.graph_clear_node(this.handle, nodeId(node));
  }

  removeNode(node) {
    this.wasm.graph_remove_node(this.handle, nodeId(node));
  }

  setRoot(node) {
    this.wasm.graph_set_root(this.handle, nodeId(node));
  }

  compilePath(path, base = null) {
    return parseJson(this.wasm.graph_compile_path_json(
      this.handle, base === null ? undefined : nodeId(base), path));
  }

  getPath(path) {
    return parseJson(this.wasm.graph_get_path_json(this.handle, path));
  }

  setPath(path, value) {
    this.wasm.graph_set_path_json(this.handle, path, JSON.stringify(normalizeValue(value)));
  }

  insertPath(path, value, index) {
    this.wasm.graph_insert_path_json(
      this.handle, path, JSON.stringify(normalizeValue(value)), index === null ? undefined : index);
  }

  removePath(path) {
    this.wasm.graph_remove_path_json(this.handle, path);
  }

  movePath(path, from, to) {
    this.wasm.graph_move_path_json(this.handle, path, from, to);
  }

  clearPath(path) {
    this.wasm.graph_clear_path_json(this.handle, path);
  }

  dirty() {
    return parseJson(this.wasm.graph_dirty_json(this.handle));
  }

  clearDirty() {
    this.wasm.graph_clear_dirty(this.handle);
  }

  mutationLog() {
    return parseJson(this.wasm.graph_mutation_log_json(this.handle));
  }
}

export class NodeView {
  constructor(graph, id) {
    this.graph = graph;
    this.id = id;
  }

  get handle() {
    return this.id;
  }

  node() {
    return parseJson(this.graph.wasm.graph_node_json(this.graph.handle, this.id));
  }

  get modelId() {
    return this.node().model_id;
  }

  get name() {
    return this.node().name;
  }

  attribute(selector) {
    return this.graph.getAttribute(this, selector);
  }

  setAttribute(selector, value) {
    this.graph.setAttribute(this, selector, value);
  }

  removeAttribute(selector) {
    this.graph.removeAttribute(this, selector);
  }

  clearAttribute(selector) {
    this.graph.clearAttribute(this, selector);
  }

  insert(selector, value, index = null) {
    this.graph.insert(this, selector, value, index);
  }

  getEntry(selector, index) {
    return this.graph.getEntry(this, selector, index);
  }

  setEntry(selector, index, value) {
    this.graph.setEntry(this, selector, index, value);
  }

  removeEntry(selector, index) {
    this.graph.removeEntry(this, selector, index);
  }

  moveEntry(selector, from, to) {
    this.graph.moveEntry(this, selector, from, to);
  }

  children() {
    return this.graph.children(this);
  }

  links() {
    return this.graph.links(this);
  }

  residue() {
    return this.graph.residue(this);
  }

  compilePath(path) {
    return this.graph.compilePath(path, this);
  }

  link(to, label = null) {
    this.graph.link(this, to, label);
  }

  unlink(to, label = null) {
    this.graph.unlink(this, to, label);
  }

  addResidue(token) {
    this.graph.addResidue(this, token);
  }
}

// Node wasm-bindgen cross-runtime suite for the live instance graph bindings.
//
// Build the pinned wasm artifact first:
//   RUSTUP_TOOLCHAIN=1.94.0 cargo build --locked --release \
//     --target wasm32-unknown-unknown --no-default-features --features runtime,wasm
//   wasm-bindgen target/wasm32-unknown-unknown/release/lutaml_rs.wasm \
//     --target nodejs --out-dir target/wasm-graph --out-name lutaml_rs
//   node tests/wasm_graph/run.mjs
//
// `WASM_GRAPH_OUT` (or argv[2]) selects the glue directory.

import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';
import { Graph, NodeView } from '../../src/wasm/graph.mjs';

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, '../..');
const glueDir = resolve(process.argv[2] ?? process.env.WASM_GRAPH_OUT ?? resolve(repo, 'target/wasm-graph'));
const require = createRequire(import.meta.url);
const wasm = require(resolve(glueDir, 'lutaml_rs.js'));
const fixture = JSON.parse(readFileSync(resolve(repo, 'tests/fixtures/graph/binding_sequence.json'), 'utf8'));

let checks = 0;
function assert(condition, message) {
  if (!condition) throw new Error(`assertion failed: ${message}`);
  checks += 1;
}
function assertEqual(actual, expected, message) {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) {
    throw new Error(`assertion failed: ${message}\n  expected: ${e}\n  actual:   ${a}`);
  }
  checks += 1;
}
function expectGraphError(code, fn) {
  try {
    fn();
  } catch (error) {
    assertEqual(error.code, code, `error code (${code})`);
    return error;
  }
  throw new Error(`expected graph error ${code}`);
}

// ---- protocol sequence: identical responses and snapshot --------------------
{
  const graph = Graph.create(wasm, fixture.schema);
  const responses = fixture.requests.map(request => graph.executeJson(request));
  assertEqual(responses, fixture.responses, 'protocol responses');
  assertEqual(graph.snapshotJson(), fixture.snapshot, 'protocol snapshot');
  const codes = responses.map(JSON.parse).filter(r => !r.ok).map(r => r.error.code);
  assertEqual(codes, [
    'cast_failed', 'unknown_attribute', 'index_out_of_bounds', 'cyclic_reference',
    'link_not_found', 'index_out_of_bounds', 'required_attribute', 'required_attribute',
    'invalid_path',
  ], 'error codes');
  graph.destroy();
}

// ---- direct handle views: same snapshot as the kernel ----------------------
{
  const graph = Graph.create(wasm, JSON.stringify(fixture.schema));
  const root = graph.create('Person@default');
  assert(root instanceof NodeView, 'root is a NodeView');
  assertEqual(root.id, 1, 'root id');
  assertEqual(root.handle, 1, 'root handle');
  assertEqual(root.modelId, 'Person@default', 'root model id');
  assertEqual(root.name, { namespace_uri: 'urn:test:person', local_name: 'person' }, 'root name');

  root.setAttribute('name', 'Alice');
  root.setAttribute('age', 30);
  expectGraphError('cast_failed', () => root.setAttribute('age', 'not-an-int'));
  expectGraphError('unknown_attribute', () => root.setAttribute('missing', 'x'));

  const address = graph.create('Address@default');
  assertEqual(address.id, 2, 'address id');
  root.setAttribute('address', address);
  graph.setPath('address.city', 'Paris');

  const friend = graph.create('Person@default', { parent: root, attribute: 'friends' });
  assertEqual(friend.id, 3, 'friend id');
  graph.setPath('friends[0].name', 'Bob');
  expectGraphError('index_out_of_bounds', () => graph.setPath('tags[9]', 'A'));

  root.setAttribute('tags', ['a', 'b']);
  root.insert('tags', 'x', 1);
  graph.movePath('tags', 0, 2);
  graph.removePath('tags[1]');
  graph.setPath('tags[0]', 'A');

  const other = graph.create('Person@default');
  assertEqual(other.id, 4, 'other id');
  graph.link(root, other, 'knows');
  graph.link(root, other, 'knows');
  expectGraphError('cyclic_reference', () => graph.link(other, root));
  expectGraphError('link_not_found', () => graph.unlink(root, other, 'other'));
  const tag = graph.getPath('tags[0]');
  assertEqual(tag.result.value.value, 'A', 'path get value');

  const child = graph.create('Person@default', { parent: root });
  assertEqual(child.id, 5, 'child id');
  const extra = graph.create('Person@default');
  assertEqual(extra.id, 6, 'extra id');
  graph.attachChild(root, extra);
  graph.moveChild(root, 0, 1);
  graph.removeChild(root, 1);
  expectGraphError('index_out_of_bounds', () => graph.movePath('tags', 0, 99));

  graph.addResidue(root, { kind: 'comment', payload: 'hello', position: 0 });
  root.setAttribute('meta', { k: 'v', n: 2 });
  root.setAttribute({ by: 'name', namespace_uri: 'urn:test:labels', local_name: 'display-name' }, 'Dr');
  graph.clearPath('meta');
  graph.removePath('address.city');
  root.setAttribute('title', 'Ms');
  expectGraphError('required_attribute', () => root.removeAttribute('title'));
  expectGraphError('required_attribute', () => graph.removePath('title'));
  expectGraphError('invalid_path', () => graph.getPath('tags..name'));

  const mentor = graph.create('Person@default', { parent: root, attribute: 'mentor' });
  assertEqual(mentor.id, 7, 'mentor id');
  assertEqual(root.attribute('mentor').value, { kind: 'single', value: { kind: 'node', node: 7 } }, 'mentor slot');
  const absent = graph.getPath('address.city');
  assertEqual(absent.result.slot.value.kind, 'absent', 'absent slot');

  graph.removePath('tags');
  assertEqual(root.attribute('name').value, {
    kind: 'single', value: { kind: 'text', builtin: 'string', value: 'Alice' },
  }, 'name slot');

  const removable = graph.create('Person@default');
  assertEqual(removable.id, 8, 'removable id');
  graph.removeNode(removable);
  root.setAttribute('name', 'Alicia');
  assertEqual(graph.snapshotJson(), fixture.direct_snapshot, 'direct snapshot');
  assertEqual(graph.snapshotJson(), fixture.snapshot, 'direct equals protocol snapshot');

  const lens = graph.compilePath('friends[0].name');
  assertEqual(lens, {
    path: 'friends[0].name',
    kind: 'attribute',
    node: 3,
    model_id: 'Person@default',
    attribute_id: 'name',
    name: { local_name: 'name' },
  }, 'compiled path lens');
  assertEqual(friend.compilePath('name').attribute_id, 'name', 'view compiled lens');
  assertEqual(graph.children(root).map(view => view.id), [6], 'graph children');
  assertEqual(root.children().map(view => view.id), [6], 'view children');
  assertEqual(child.children(), [], 'child children');
  assertEqual(root.residue(), [{ kind: 'comment', payload: 'hello', position: 0 }], 'residue');
  assertEqual(root.links(), [{ from: 1, to: 4, label: { local_name: 'knows' } }], 'links');
  assertEqual(graph.nodes().map(view => view.id)[0], 1, 'nodes order');
  assertEqual(graph.root().id, 1, 'root view');

  const dirty = graph.dirty();
  assert(dirty.nodes.includes(1), 'dirty node');
  assert(dirty.attributes.some(entry =>
    entry.node === 1 && entry.attributes.some(key => key.attribute_id === 'name')), 'dirty attribute');
  assertEqual(graph.mutationLog().length, JSON.parse(graph.snapshotJson()).revision, 'mutation log length');
  graph.clearDirty();
  assertEqual(graph.dirty(), { nodes: [] }, 'cleared dirty');

  const restored = Graph.fromSnapshot(wasm, fixture.snapshot);
  assertEqual(restored.snapshotJson(), fixture.snapshot, 'restored snapshot');
  assertEqual(restored.revision(), JSON.parse(fixture.snapshot).revision, 'restored revision');
  assertEqual(restored.node(1).attribute('name').value.value.value, 'Alicia', 'restored attribute');
  assertEqual(restored.schemaJson(), graph.schemaJson(), 'schema json');
  expectGraphError('invalid_wire', () => Graph.fromSnapshot(wasm, '{}'));

  const error = expectGraphError('cast_failed', () => {
    const fresh = Graph.create(wasm, fixture.schema);
    const node = fresh.create('Person@default');
    node.setAttribute('age', 'x');
  });
  assertEqual(Number(error.node), 1, 'error node');
  assertEqual(error.attribute, 'age', 'error attribute');
  assert(error.path === undefined || error.path === null, 'error path absent');
  const pathError = expectGraphError('unknown_attribute', () => {
    const fresh = Graph.create(wasm, fixture.schema);
    const node = fresh.create('Person@default');
    node.setAttribute('missing', 'x');
  });
  assertEqual(pathError.attribute, 'missing', 'error attribute name');
  assertEqual(root.id, graph.node(1).id, 'node identity');
}

// ---- neutral value conversion via apply/execute JSON -----------------------
{
  const graph = Graph.create(wasm, fixture.schema);
  const root = graph.create('Person@default');
  const value = { k: 'v', n: 2 };
  root.setAttribute({ by: 'id', attribute_id: 'meta' }, value);
  const slot = root.attribute('meta');
  assertEqual(slot.value, { kind: 'single', value: { kind: 'raw', value } }, 'raw neutral value');
  const result = graph.apply({
    op: 'get',
    address: { kind: 'attribute', node: 1, selector: { by: 'id', attribute_id: 'meta' } },
  });
  assertEqual(result.kind, 'got', 'apply result kind');
  assertEqual(result.result.slot.value.kind, 'single', 'apply slot kind');
  graph.destroy();
}

console.log(`WASM graph PASS (${checks} checks)`);

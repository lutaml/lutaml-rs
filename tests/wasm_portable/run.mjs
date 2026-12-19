// Node wasm-bindgen canonical-identity suite for the card 07 portable target.
//
// Build once with the pinned wasm-bindgen 0.2.100 CLI (add `canon` to the
// feature list to exercise the canonical-equivalence exports):
//   RUSTUP_TOOLCHAIN=1.98.0 RUSTC=$HOME/.cargo/bin/rustc \
//     cargo build --offline --release --target wasm32-unknown-unknown \
//       --no-default-features --features runtime,wasm,canon
//   wasm-bindgen target/wasm32-unknown-unknown/release/lutaml_rs.wasm \
//     --target nodejs --out-dir target/wasm-portable --out-name lutaml_rs
//   node tests/wasm_portable/run.mjs
//
// `WASM_PORTABLE_OUT` (or argv[2]) selects the glue directory.

import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, '../..');
const glueDir = resolve(process.argv[2] ?? process.env.WASM_PORTABLE_OUT ?? resolve(repo, 'target/wasm-portable'));
const require = createRequire(import.meta.url);
const wasm = require(resolve(glueDir, 'lutaml_rs.js'));

let checks = 0;
function assert(condition, message) {
  if (!condition) throw new Error(`assertion failed: ${message}`);
  checks += 1;
}
function assertEqual(actual, expected, message) {
  if (actual !== expected) {
    throw new Error(`assertion failed: ${message}\n  expected: ${JSON.stringify(expected)}\n  actual:   ${JSON.stringify(actual)}`);
  }
  checks += 1;
}
function failure(fn, reason, message) {
  try {
    fn();
  } catch (error) {
    const err = error && typeof error === 'object' && typeof error.reason === 'string'
      ? error
      : { reason: undefined, detail: String(error) };
    assertEqual(err.reason, reason, message ?? 'failure reason');
    return err;
  }
  throw new Error(`expected refusal ${reason}`);
}
const fixture = name => readFileSync(resolve(repo, 'tests/fixtures', name), 'utf8');

// ---- initialization gate ---------------------------------------------------
const version = wasm.portable_generator_version();
const pin = wasm.portable_checksum_pin();
assertEqual(version, 'lutaml-rs-portable-wasm-v1', 'generator version');
failure(() => wasm.portable_load_declaration('{}'), 'capability_missing', 'uninitialized gate');
failure(() => wasm.portable_initialize('wrong', pin), 'unsupported_version');
failure(() => wasm.portable_initialize(version, 'wrong'), 'checksum_mismatch');
failure(() => wasm.portable_load_declaration('{}'), 'capability_missing', 'failed init closes the gate');
wasm.portable_initialize(version, pin);

// ---- portable declaration: Ruby golden interop bundle ----------------------
const interop = JSON.parse(fixture('ruby_portable_interop.json'));
const interopSummary = JSON.parse(wasm.portable_load_declaration(JSON.stringify(interop.bundle)));
assertEqual(interopSummary.checksum, 'sha256:cca9fd7d46fb033b11b761bd930acf1186572d58bab3d3bdc91311c9cb13ea32', 'interop checksum');
assertEqual(wasm.portable_checksum(interopSummary.handle), interopSummary.checksum, 'handle checksum');
assertEqual(wasm.portable_verify_materialization(interopSummary.handle), interopSummary.checksum, 'verify_materialization');
for (const output of interop.outputs) {
  const hydrated = wasm.portable_hydrate_json(interopSummary.handle, 'Interop::Rec@default', output);
  const doc = JSON.parse(hydrated);
  assert(doc.nodes[doc.root].model === 'Interop::Rec', 'hydrated model name');
  assertEqual(wasm.portable_emit_json(interopSummary.handle, 'Interop::Rec@default', hydrated), output, 'emit byte identity');
  assertEqual(wasm.portable_round_trip_json(interopSummary.handle, 'Interop::Rec@default', output), output, 'round trip byte identity');
}

// ---- polymorphic binding from the Ruby-exported kennel bundle --------------
const kennelBundle = fixture('ruby-polymorphic-kennel.bundle.json');
const kennelSummary = JSON.parse(wasm.portable_load_declaration(kennelBundle));
assertEqual(kennelSummary.checksum, 'sha256:10b0e4eebf032c96334cb50ea31388be8e0dac5b7880dd747ef9bb6bf92f0ea1', 'kennel checksum');
const samples = JSON.parse(fixture('portable/runtime_samples.json'));
assertEqual(
  wasm.portable_round_trip_json(kennelSummary.handle, 'LmlImportFixtures::Kennel@default', samples.kennel.input),
  samples.kennel.expected,
  'polymorphic kennel round trip',
);

// ---- hook slots and refusal by name ---------------------------------------
const hooksBundle = fixture('portable/serialization_hooks_bundle.json');
const hooksSummary = JSON.parse(wasm.portable_load_declaration(hooksBundle));
assertEqual(hooksSummary.checksum, 'sha256:ed490a340ba07d1d586e4f46099215994517e400a534d32579afc621205c0c0e', 'hooks checksum');
const hooks = JSON.parse(wasm.portable_serialization_hooks(hooksSummary.handle, 'LmlSerializationHookFixtures::Measure@default'));
assertEqual(hooks.map(h => `${h.direction}:${h.name}`).sort().join(','),
  'read:category_from_kv,read:note_from_kv,write:category_to_kv,write:note_to_kv', 'named hook slots');
const hookError = failure(
  () => wasm.portable_custom_serialization(hooksSummary.handle, 'LmlSerializationHookFixtures::Measure@default', 'category_to_kv'),
  'custom_serialization', 'unimplemented hook slot',
);
assert(hookError.detail.includes('not implemented'), 'hook detail names the missing implementation');
const runtimeHookError = failure(
  () => wasm.portable_round_trip_json(hooksSummary.handle, 'LmlSerializationHookFixtures::Measure@default', '{"amount":1}'),
  'custom_serialization', 'hooked model cannot round-trip without hooks',
);
assert(runtimeHookError.detail.includes('not implemented'), 'runtime hook detail');
assertEqual(
  wasm.portable_round_trip_json(hooksSummary.handle, 'LmlSerializationHookFixtures::Plain@default', '{"name":"x"}'),
  '{"name":"x"}', 'plain model round trip',
);

// ---- malformed declaration refusal ----------------------------------------
failure(() => wasm.portable_load_declaration('{"lml_bundle":1}'), 'invalid_document', 'malformed bundle');

// ---- canonical JSON / sha256 ---------------------------------------------
const jcsInput = '{"settings":[{"value":"x","key":"name"},{"key":"debug","value":"true"}],"sections":[{"name":"core"},{"name":"extra"}]}';
assertEqual(
  wasm.portable_canonical_json(jcsInput),
  '{"sections":[{"name":"core"},{"name":"extra"}],"settings":[{"key":"name","value":"x"},{"key":"debug","value":"true"}]}',
  'canonical JSON',
);
assertEqual(
  wasm.portable_canonical_sha256(jcsInput),
  '1ae756ad64921bd8b26a7dbaa237bae4c8a6329b02bb6f86334830f90006b307',
  'canonical sha256',
);

// ---- LML file path --------------------------------------------------------
const shop = fixture('lml/shop/shop.lml');
const shopJson = fixture('lml/shop/expected.json');
const shopCanonical = fixture('lml/shop/expected.lml');
assertEqual(wasm.portable_lml_to_json(shop), shopJson, 'LML -> JSON transfer bytes');
assertEqual(wasm.portable_lml_canonical(shop), shopCanonical, 'LML canonical bytes');
assertEqual(
  wasm.portable_lml_canonical_sha256(shop),
  '6cf77a9e3527f5cf212db25c76a15d7c0b6b5fe394c6713a23011e5be85a0a30',
  'LML canonical sha256',
);
assertEqual(
  wasm.portable_canonical_sha256(shopJson),
  '6cf77a9e3527f5cf212db25c76a15d7c0b6b5fe394c6713a23011e5be85a0a30',
  'LML JSON JCS identity',
);
const instanceLml = fixture('grammar/rs3001/12_instance_named.lml');
const hydrated = JSON.parse(wasm.portable_lml_hydrate(instanceLml, 'paris'));
assertEqual(hydrated.name, 'paris', 'LML instance hydration name');
assertEqual(hydrated.attributes.location.value, 'Paris', 'LML instance hydration value');

// ---- grammar lens (optional `grammar` feature) -----------------------------
if (typeof wasm.portable_grammar_values === 'function') {
  const artifact = fixture('grammar/ini.artifact.json');
  const iniInput = '[core]\nname = x\n[extra]\ndebug = true\n';
  const values = JSON.parse(wasm.portable_grammar_values(artifact, 'ini', 'main', iniInput));
  assertEqual(JSON.stringify(values),
    '{"sections":[{"name":"core"},{"name":"extra"}],"settings":[{"key":"name","value":"x"},{"key":"debug","value":"true"}]}',
    'grammar lens bound values');
  assertEqual(wasm.portable_grammar_canonical_sha256(artifact, 'ini', 'main', iniInput),
    '1ae756ad64921bd8b26a7dbaa237bae4c8a6329b02bb6f86334830f90006b307',
    'grammar lens canonical sha256');
  if (typeof wasm.portable_grammar_constrained_state === 'function') {
    const sortedJson = value => {
      if (Array.isArray(value)) return `[${value.map(sortedJson).join(',')}]`;
      if (value && typeof value === 'object') {
        return `{${Object.keys(value).sort()
          .map(key => `${JSON.stringify(key)}:${sortedJson(value[key])}`)
          .join(',')}}`;
      }
      return JSON.stringify(value);
    };
    const golden = JSON.parse(fixture('grammar/constrained_states.json'));
    const artifacts = {
      ini: fixture('grammar/ini.artifact.json'),
      ports: fixture('grammar/ports.artifact.json'),
      pubid: fixture('grammar/pubid_gb.artifact.json'),
    };
    for (const [name, pin] of Object.entries(golden.descriptors)) {
      const descriptor = JSON.parse(
        wasm.portable_grammar_constrained_descriptor(artifacts[name], pin.entry, ''),
      );
      assertEqual(descriptor.format, pin.format, `constrained descriptor format ${name}`);
      assertEqual(descriptor.root, pin.root, `constrained descriptor root ${name}`);
      assertEqual(descriptor.source_hash, pin.source_hash, `constrained descriptor source ${name}`);
      assertEqual(descriptor.semantics_hash, pin.semantics_hash, `constrained descriptor semantics ${name}`);
      assertEqual(descriptor.checksum, pin.checksum, `constrained descriptor checksum ${name}`);
      assertEqual(descriptor.terminals.length, pin.terminal_count, `constrained descriptor terminals ${name}`);
      assertEqual(descriptor.bindings.length, pin.binding_count, `constrained descriptor bindings ${name}`);
      assertEqual(descriptor.descriptor_sha256, pin.descriptor_sha256, `constrained descriptor digest ${name}`);
    }
    for (const item of golden.cases) {
      const state = JSON.parse(
        wasm.portable_grammar_constrained_state(artifacts[item.grammar], item.entry, item.prefix),
      );
      assertEqual(sortedJson(state), sortedJson(item.state),
        `constrained state ${item.grammar} at ${JSON.stringify(item.prefix)}`);
      const allowed = JSON.parse(
        wasm.portable_grammar_constrained_allowed_tokens(
          artifacts[item.grammar], item.entry, item.prefix, JSON.stringify(item.vocabulary),
        ),
      );
      assertEqual(JSON.stringify(allowed), JSON.stringify(item.allowed_tokens),
        `constrained allowed tokens ${item.grammar} at ${JSON.stringify(item.prefix)}`);
    }
    const pubidGenerated = JSON.parse(
      wasm.portable_grammar_constrained_generate(
        artifacts.pubid, 'main', '', JSON.stringify(['GB/T', ' ', '1.1', '-2020']), 8,
      ),
    );
    assertEqual(pubidGenerated.text, 'GB/T 1.1', 'constrained generated pubid text');
    assertEqual(pubidGenerated.complete, true, 'constrained generated pubid complete');
    const iniDescriptor = JSON.parse(
      wasm.portable_grammar_constrained_descriptor(artifacts.ini, 'main', ''),
    );
    const stale = JSON.stringify({
      source_hash: iniDescriptor.source_hash,
      semantics_hash: iniDescriptor.semantics_hash,
      checksum: iniDescriptor.checksum,
    });
    const staleError = failure(
      () => wasm.portable_grammar_constrained_descriptor(artifacts.ports, 'main', stale),
      'invalid_document',
      'stale constrained identity refused',
    );
    assert(String(staleError.detail).includes('identity mismatch'),
      'stale constrained identity detail');
  }
} else {
  console.log('grammar lens exports absent: build with `--features runtime,wasm,grammar` to exercise them');
}

// ---- canon-rs canonical equivalence (optional `canon` feature) -------------
if (typeof wasm.portable_canonical_digest === 'function') {
  assertEqual(
    wasm.portable_canonical_form('xml', '<r b="2" a="1"/>'),
    '<r a="1" b="2"></r>',
    'canon XML canonical form',
  );
  assertEqual(
    wasm.portable_canonical_digest('xml', '<r b="2" a="1"/>'),
    'c26e858d13007de4510422bd23a80bd7fd6bababd661a242586896ab2fae7023',
    'canon XML canonical digest',
  );
  assertEqual(
    wasm.portable_canonical_digest('json', '{"b":2,"a":1}'),
    '43258cff783fe7036d8a43033f830adfc60ec037382473548ac742b888292777',
    'canon JSON JCS digest',
  );
  assertEqual(
    wasm.portable_canonical_form('yaml', 'z: 3\na: 1\n'),
    '---\na: 1\nz: 3\n',
    'canon YAML canonical form',
  );
  assertEqual(
    new TextDecoder().decode(wasm.portable_canonical_bytes('json', '{"b":2,"a":1}')),
    '{"a":1,"b":2}',
    'canon JSON canonical bytes',
  );
  assertEqual(
    wasm.portable_equivalent('xml', '<r><a/></r>', '<r><a></a></r>'),
    true,
    'canon XML equivalence',
  );
  assertEqual(
    wasm.portable_equivalent('json', '{"a":1}', '{"a":2}'),
    false,
    'canon JSON non-equivalence',
  );
  const canonDiff = JSON.parse(
    wasm.portable_diff_json('json', '{"a":1}', '{"a":2}', ''),
  );
  assertEqual(canonDiff.equivalent, false, 'canon diff equivalence flag');
  assertEqual(canonDiff.differences[0].path, 'a', 'canon diff path');
  failure(
    () => wasm.portable_canonical_form('toml', 'a = 1'),
    'unsupported_format',
    'canon refuses unsupported formats',
  );
  failure(
    () => wasm.portable_canonical_form('json', '{'),
    'invalid_document',
    'canon refuses malformed input',
  );
} else {
  console.log('canon exports absent: build with `--features runtime,wasm,canon` to exercise them');
}

console.log(`wasm-portable PASS ${checks} checks`);

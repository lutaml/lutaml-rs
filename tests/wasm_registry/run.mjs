// Node wasm-bindgen cross-runtime suite for the document registry wire
// protocol.
//
// Build the pinned wasm artifact first:
//   cargo build --locked --release --target wasm32-unknown-unknown \
//     --no-default-features --features runtime,wasm
//   wasm-bindgen target/wasm32-unknown-unknown/release/lutaml_rs.wasm \
//     --target nodejs --out-dir target/wasm-registry --out-name lutaml_rs
//   node tests/wasm_registry/run.mjs
//
// `WASM_REGISTRY_OUT` (or argv[2]) selects the glue directory.

import { readFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import { dirname, resolve } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const repo = resolve(here, '../..');
const glueDir = resolve(process.argv[2] ?? process.env.WASM_REGISTRY_OUT ?? resolve(repo, 'target/wasm-registry'));
const require = createRequire(import.meta.url);
const wasm = require(resolve(glueDir, 'lutaml_rs.js'));
const fixture = JSON.parse(readFileSync(resolve(repo, 'tests/fixtures/registry/decisions.json'), 'utf8'));

let checks = 0;
function assertEqual(actual, expected, message) {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) {
    throw new Error(`assertion failed: ${message}\n  expected: ${e}\n  actual:   ${a}`);
  }
  checks += 1;
}

for (const testCase of fixture.cases) {
  const request = JSON.stringify(testCase.request);
  const response = JSON.parse(wasm.registry_detect_json(request));
  assertEqual(response, testCase.response, testCase.name);
}

const malformed = JSON.parse(wasm.registry_detect_json('{not json'));
assertEqual(malformed.ok, false, 'malformed ok');
assertEqual(malformed.error.kind, 'invalid_request', 'malformed kind');

console.log(`wasm registry conformance: ${checks} checks passed`);

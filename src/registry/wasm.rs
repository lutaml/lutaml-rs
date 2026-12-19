//! Thin wasm-bindgen exposure of the shared registry JSON protocol.

use wasm_bindgen::prelude::*;

/// Run a declarative document-registry request (`registry::wire::detect_json`)
/// and return the JSON response envelope.
#[wasm_bindgen]
pub fn registry_detect_json(request: &str) -> String {
    crate::registry::wire::detect_json(request)
}

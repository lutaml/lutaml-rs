//! Language-neutral JSON request/response protocol for registry detection.
//!
//! Host bindings expose [`detect_json`] directly; the cross-runtime fixture
//! `tests/fixtures/registry/decisions.json` replays the same requests through
//! Rust, Python, Ruby, and WASM and asserts identical responses.
//!
//! Request shape:
//!
//! ```json
//! {
//!   "base": "builtin",
//!   "declarations": [],
//!   "query": {
//!     "format": "xml",
//!     "path": "dir/doc.xml",
//!     "extension": "xml",
//!     "media_type": "application/xml; charset=utf-8",
//!     "model_root": "catalog",
//!     "content": "<catalog/>"
//!   }
//! }
//! ```
//!
//! `base` is `"builtin"` (default) or `"empty"`. Declarations in
//! `declarations` are normalized and replace any existing declaration with
//! the same identifier. `content_bytes` may be used instead of `content` for
//! arbitrary bytes. The response is `{"ok":true,"decision":{...}}` or
//! `{"ok":false,"error":{...}}`.

use super::{
    Detection, DocumentDeclaration, DocumentQuery, Registry, RegistryBuilder, RegistryError,
};
use serde::{Deserialize, Serialize};

/// The wire query object. Converted into a [`DocumentQuery`].
#[derive(Clone, Debug, Default, Deserialize)]
pub struct WireQuery {
    #[serde(default)]
    pub format: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub extension: Option<String>,
    #[serde(default)]
    pub media_type: Option<String>,
    #[serde(default)]
    pub model_root: Option<String>,
    /// UTF-8 content convenience form.
    #[serde(default)]
    pub content: Option<String>,
    /// Raw content bytes.
    #[serde(default)]
    pub content_bytes: Option<Vec<u8>>,
}

impl WireQuery {
    fn into_document_query(self) -> Result<DocumentQuery, RegistryError> {
        let content = match (self.content, self.content_bytes) {
            (Some(_), Some(_)) => {
                return Err(RegistryError::InvalidRequest {
                    detail: "query must use either content or content_bytes, not both".to_owned(),
                })
            }
            (Some(text), None) => Some(text.into_bytes()),
            (None, Some(bytes)) => Some(bytes),
            (None, None) => None,
        };
        Ok(DocumentQuery {
            format: self.format,
            path: self.path,
            extension: self.extension,
            media_type: self.media_type,
            model_root: self.model_root,
            content,
        })
    }
}

/// The wire request envelope.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct WireRequest {
    /// `"builtin"` (default) starts from the built-in declarations;
    /// `"empty"` starts from no declarations.
    #[serde(default)]
    pub base: Option<String>,
    /// Declarations applied with replace semantics before detection.
    #[serde(default)]
    pub declarations: Vec<DocumentDeclaration>,
    #[serde(default)]
    pub query: WireQuery,
}

#[derive(Serialize)]
struct WireResponse<'a> {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    decision: Option<&'a Detection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<&'a RegistryError>,
}

/// Run one wire request against a registry assembled from `base` and
/// `declarations`.
pub fn detect_request(request: &WireRequest) -> Result<Detection, RegistryError> {
    let base = request.base.as_deref().unwrap_or("builtin");
    let mut builder = match base {
        "builtin" => RegistryBuilder::builtin(),
        "empty" => RegistryBuilder::new(),
        other => {
            return Err(RegistryError::InvalidRequest {
                detail: format!("base must be \"builtin\" or \"empty\", got {other:?}"),
            })
        }
    };
    for declaration in &request.declarations {
        builder = builder.replace(declaration.clone())?;
    }
    let registry = builder.build();
    let query = request.query.clone().into_document_query()?;
    registry.detect(&query)
}

/// Run a JSON request and return the JSON response envelope. Malformed JSON
/// and invalid requests are returned as structured `invalid_request` errors,
/// never panics.
pub fn detect_json(request_json: &str) -> String {
    let result = match serde_json::from_str::<WireRequest>(request_json) {
        Ok(request) => detect_request(&request),
        Err(error) => Err(RegistryError::InvalidRequest {
            detail: format!("invalid request JSON: {error}"),
        }),
    };
    response_json(result)
}

fn response_json(result: Result<Detection, RegistryError>) -> String {
    let response = match &result {
        Ok(decision) => WireResponse {
            ok: true,
            decision: Some(decision),
            error: None,
        },
        Err(error) => WireResponse {
            ok: false,
            decision: None,
            error: Some(error),
        },
    };
    serde_json::to_string(&response).unwrap_or_else(|_| {
        "{\"ok\":false,\"error\":{\"kind\":\"invalid_request\",\"detail\":\"response serialization failed\"}}"
            .to_owned()
    })
}

/// Parse declarations from JSON into a registry (used by host tools that
/// exchange declarative registry configuration).
pub fn registry_from_json(base: &str, declarations_json: &str) -> Result<Registry, RegistryError> {
    let declarations: Vec<DocumentDeclaration> =
        serde_json::from_str(declarations_json).map_err(|error| RegistryError::InvalidRequest {
            detail: format!("invalid declarations JSON: {error}"),
        })?;
    let mut builder = match base {
        "builtin" => RegistryBuilder::builtin(),
        "empty" => RegistryBuilder::new(),
        other => {
            return Err(RegistryError::InvalidRequest {
                detail: format!("base must be \"builtin\" or \"empty\", got {other:?}"),
            })
        }
    };
    for declaration in declarations {
        builder = builder.replace(declaration)?;
    }
    Ok(builder.build())
}

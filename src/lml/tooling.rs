//! Binding-neutral JSON tooling surface over the LML runtime.
//!
//! Ruby (`lutaml/lutaml`) and Python (`lutaml/lutaml-py`) bindings live in
//! their own repositories and pin `lutaml-rs`; this module provides the exact
//! JSON-in/JSON-out operations those bindings wrap without duplicating Rust
//! logic:
//!
//! ```json
//! {"command": "include_manifest", "source": "path/to/model.lml", "path": true}
//! {"command": "json_schema", "source": "class A { attribute name, String }"}
//! {"command": "yaml_schema", "source": "...", "root": "A",
//!  "options": {"id": "urn:a", "description": "..."}}
//! {"command": "generate_ruby", "source": "...", "namespace": "MyGem::Models"}
//! ```
//!
//! Responses are JSON strings/objects; failures carry the structured LML
//! error message and code.

use super::error::{LmlError, LmlResult};
use super::runtime::LmlRuntime;
use super::schema::SchemaOptions;
use crate::value::{ObjectMap, Value};

/// Load a runtime from inline LML text or, when `path` is true, from a `.lml`
/// file or directory.
pub fn load_runtime(source: &str, path: bool) -> LmlResult<LmlRuntime> {
    if !path {
        return LmlRuntime::from_lml(source);
    }
    let candidate = std::path::Path::new(source);
    if candidate.is_dir() {
        LmlRuntime::from_directory(candidate)
    } else {
        LmlRuntime::from_file(candidate)
    }
}

/// The include manifest as a JSON-ready array of `{path, sha256}` objects.
pub fn include_manifest_value(runtime: &LmlRuntime) -> Value {
    Value::Array(
        runtime
            .include_manifest()
            .iter()
            .map(|entry| {
                Value::object([
                    ("path", Value::string(entry.path.clone())),
                    ("sha256", Value::string(entry.sha256.clone())),
                ])
            })
            .collect(),
    )
}

fn parse_options(value: Option<&Value>) -> LmlResult<SchemaOptions> {
    let Some(value) = value else {
        return Ok(SchemaOptions::default());
    };
    if value.is_null() {
        return Ok(SchemaOptions::default());
    }
    let object = value
        .as_object()
        .ok_or_else(|| LmlError::invalid("schema options must be an object"))?;
    let mut options = SchemaOptions::default();
    for (key, item) in object.iter() {
        match key {
            "id" => options.id = item.as_str().map(str::to_string),
            "title" => options.title = item.as_str().map(str::to_string),
            "description" => options.description = item.as_str().map(str::to_string),
            "pretty" => options.pretty = item.as_bool().unwrap_or(false),
            other => {
                return Err(LmlError::validation(format!(
                    "refused clause schema/unsupported_option: schema option {other:?} is not supported"
                )))
            }
        }
    }
    Ok(options)
}

fn field_string(object: &ObjectMap, key: &str) -> Option<String> {
    object.get(key).and_then(Value::as_str).map(str::to_string)
}

/// Dispatch one tooling request object.
pub fn tooling_command(request: &Value) -> LmlResult<Value> {
    let object = request
        .as_object()
        .ok_or_else(|| LmlError::invalid("tooling request must be a JSON object"))?;
    let command = field_string(object, "command")
        .ok_or_else(|| LmlError::invalid("tooling request requires a command"))?;
    match command.as_str() {
        "include_manifest" => {
            let source = field_string(object, "source")
                .ok_or_else(|| LmlError::invalid("include_manifest requires source"))?;
            let path = object.get("path").and_then(Value::as_bool).unwrap_or(false);
            let runtime = load_runtime(&source, path)?;
            Ok(Value::object([(
                "manifest",
                include_manifest_value(&runtime),
            )]))
        }
        "json_schema" | "yaml_schema" => {
            let source = field_string(object, "source")
                .ok_or_else(|| LmlError::invalid("schema request requires source"))?;
            let path = object.get("path").and_then(Value::as_bool).unwrap_or(false);
            let runtime = load_runtime(&source, path)?;
            let root = field_string(object, "root");
            let options = parse_options(object.get("options"))?;
            let schema = if command == "json_schema" {
                runtime.to_json_schema_with(root.as_deref(), &options)?
            } else {
                runtime.to_yaml_schema_with(root.as_deref(), &options)?
            };
            Ok(Value::object([("schema", Value::string(schema))]))
        }
        "generate_ruby" => {
            let source = field_string(object, "source")
                .ok_or_else(|| LmlError::invalid("generate_ruby requires source"))?;
            let namespace = field_string(object, "namespace")
                .ok_or_else(|| LmlError::invalid("generate_ruby requires namespace"))?;
            let sources = super::ruby_source::generate_ruby(&source, &namespace)?;
            let mut files = ObjectMap::new();
            for (path, text) in sources {
                files.insert(path, Value::string(text));
            }
            Ok(Value::object([("files", Value::Object(files))]))
        }
        other => Err(LmlError::invalid(format!(
            "unknown tooling command {other:?}"
        ))),
    }
}

/// JSON-in/JSON-out tooling entry point for host bindings.
pub fn tooling_json(request_json: &str) -> LmlResult<String> {
    let request = Value::parse_json(request_json)
        .map_err(|error| LmlError::invalid(format!("invalid tooling JSON: {error}")))?;
    Ok(tooling_command(&request)?.to_json_string())
}

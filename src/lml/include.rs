//! `include` / `require` resolution for native LML documents.
//!
//! This is the Rust counterpart of `Lutaml::Lml::IncludeResolver`
//! (lutaml/lutaml#1482): each resolved reference is parsed through the same
//! document pipeline and its declarations are spliced into the including
//! document before canonical identity is computed.
//!
//! Semantics mirrored from Ruby:
//!
//! - Paths resolve relative to the including document's directory (or the
//!   current working directory for inline text).
//! - An unreadable included file is refused with the `parse/LML-003`
//!   diagnostic and a `cannot read include <path>: <reason>` message.
//! - Circular include chains are refused with `circular include detected:
//!   <path>`.
//! - Includes resolve into a flat namespace: a class, data type or enum name
//!   that already exists in the including document is refused with
//!   `duplicate declaration "<name>" (included from <path>); includes resolve
//!   into a flat namespace` (`validation/LML-V01`).
//! - The spliced collections are the Ruby `DECLARATIONS` list: classes, data
//!   types, enums, packages, namespaces, primitives, associations, diagrams,
//!   groups, serialization mappings, requires and instances.
//!
//! Rust additionally resolves `require` references through the same path as
//! `include` (the existing runtime contract; Ruby keeps `require` as data).
//! File/directory loads treat a missing `require` as an error; inline
//! `from_lml` text keeps the historical tolerance so graphs carrying a
//! dangling `require` still round-trip. A missing `include` is always an
//! error.
//!
//! Every successfully read file is recorded in a deterministic per-file
//! SHA-256 manifest ([`IncludeFile`]) in read (depth-first) order.

#![allow(clippy::result_large_err)] // LmlError is the public structured error record.

use super::bounds::LmlSecurityBounds;
use super::document::*;
use super::error::{LmlError, LmlResult};
use super::parse::parse_lml_with_bounds;
use super::profile::ProfileRequirement;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::{Component, Path, PathBuf};

/// One resolved source file in the include manifest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IncludeFile {
    /// Lexically normalized absolute path of the resolved file.
    pub path: String,
    /// `sha256:<hex>` digest of the exact bytes read from the file.
    pub sha256: String,
}

impl IncludeFile {
    /// Digest bytes as `sha256:<hex>`.
    pub fn digest(bytes: &[u8]) -> String {
        format!("sha256:{:x}", Sha256::digest(bytes))
    }

    /// Verify that `bytes` still match this manifest entry.
    pub fn verify(&self, bytes: &[u8]) -> LmlResult<()> {
        let actual = Self::digest(bytes);
        if actual == self.sha256 {
            Ok(())
        } else {
            Err(LmlError::validation(format!(
                "include manifest checksum mismatch for {}: expected {}, got {actual}",
                self.path, self.sha256
            )))
        }
    }
}

/// The resolved document together with the files read while resolving it.
#[derive(Clone, Debug)]
pub struct ResolvedIncludes {
    pub document: LmlDocument,
    pub manifest: Vec<IncludeFile>,
}

/// Resolve `include`/`require` references on a parsed document.
///
/// `source_path` is the document's own file path when it came from disk;
/// `None` resolves relative to the current working directory. `strict_requires`
/// selects whether an unresolvable `require` is an error (file loads) or is
/// skipped (inline text). Missing includes are always errors.
pub fn resolve_includes(
    document: LmlDocument,
    source_path: Option<&Path>,
    bounds: &LmlSecurityBounds,
    strict_requires: bool,
) -> LmlResult<ResolvedIncludes> {
    let mut resolver = Resolver {
        bounds,
        strict_requires,
        manifest: Vec::new(),
    };
    let document = resolver.resolve_document(document, source_path, &[])?;
    Ok(ResolvedIncludes {
        document,
        manifest: resolver.manifest,
    })
}

struct Resolver<'a> {
    bounds: &'a LmlSecurityBounds,
    strict_requires: bool,
    manifest: Vec<IncludeFile>,
}

impl Resolver<'_> {
    fn resolve_document(
        &mut self,
        mut document: LmlDocument,
        source_path: Option<&Path>,
        chain: &[String],
    ) -> LmlResult<LmlDocument> {
        let base = base_dir(source_path);
        let includes = std::mem::take(&mut document.include_paths);
        let requires = std::mem::take(&mut document.requires);
        // Profile requirements (`require "<profile>/<version>"`) are
        // interchange data, never file references: preserve them verbatim.
        let mut preserved_requires = Vec::new();
        let mut file_requires = Vec::new();
        for path in requires {
            if ProfileRequirement::parse(&path).is_some() {
                preserved_requires.push(path);
            } else {
                file_requires.push(path);
            }
        }
        let references = includes
            .into_iter()
            .map(|path| (path, true))
            .chain(file_requires.into_iter().map(|path| (path, false)));
        for (reference, is_include) in references {
            if reference.trim().is_empty() {
                continue;
            }
            let resolved = expand_path(&reference, &base);
            let key = resolved.to_string_lossy().into_owned();
            if chain.iter().any(|part| part == &key) {
                return Err(include_error(format!("circular include detected: {key}")));
            }
            let text = match std::fs::read_to_string(&resolved) {
                Ok(text) => text,
                Err(error) => {
                    if !is_include && !self.strict_requires {
                        preserved_requires.push(reference);
                        continue;
                    }
                    return Err(include_error(format!(
                        "cannot read include {}: {error}",
                        resolved.display()
                    )));
                }
            };
            self.bounds.check_input(&text)?;
            self.record_manifest(&key, &IncludeFile::digest(text.as_bytes()));
            let parsed = parse_lml_with_bounds(&text, self.bounds)?;
            let mut child_chain = chain.to_vec();
            child_chain.push(key);
            let included = self.resolve_document(parsed, Some(&resolved), &child_chain)?;
            check_collisions(&document, &included, &resolved)?;
            splice(&mut document, included);
        }
        document.requires = preserved_requires;
        Ok(document)
    }

    fn record_manifest(&mut self, path: &str, sha256: &str) {
        if !self.manifest.iter().any(|entry| entry.path == path) {
            self.manifest.push(IncludeFile {
                path: path.to_string(),
                sha256: sha256.to_string(),
            });
        }
    }
}

fn include_error(message: String) -> LmlError {
    LmlError::validation(message).with_code("parse/LML-003")
}

fn collision_error(name: &str, path: &Path) -> LmlError {
    LmlError::validation(format!(
        "duplicate declaration {name:?} (included from {}); includes resolve into a flat namespace",
        path.display()
    ))
    .with_code("validation/LML-V01")
}

fn check_collisions(document: &LmlDocument, included: &LmlDocument, path: &Path) -> LmlResult<()> {
    let existing_classes: Vec<&str> = document
        .classes
        .iter()
        .filter_map(|class| class.name.as_deref())
        .collect();
    let incoming_classes: Vec<&str> = included
        .classes
        .iter()
        .filter_map(|class| class.name.as_deref())
        .collect();
    check_names(&existing_classes, &incoming_classes, path)?;

    let existing_types: Vec<&str> = document
        .data_types
        .iter()
        .filter_map(|data_type| data_type.name.as_deref())
        .collect();
    let incoming_types: Vec<&str> = included
        .data_types
        .iter()
        .filter_map(|data_type| data_type.name.as_deref())
        .collect();
    check_names(&existing_types, &incoming_types, path)?;

    let existing_enums: Vec<&str> = document
        .enums
        .iter()
        .filter_map(|enumeration| enumeration.name.as_deref())
        .collect();
    let incoming_enums: Vec<&str> = included
        .enums
        .iter()
        .filter_map(|enumeration| enumeration.name.as_deref())
        .collect();
    check_names(&existing_enums, &incoming_enums, path)?;
    Ok(())
}

fn check_names(existing: &[&str], incoming: &[&str], path: &Path) -> LmlResult<()> {
    for name in existing {
        if incoming.contains(name) {
            return Err(collision_error(name, path));
        }
    }
    Ok(())
}

/// Splice the included document's declaration collections into the target.
/// Field order follows Ruby's `IncludeResolver::DECLARATIONS`.
fn splice(target: &mut LmlDocument, mut source: LmlDocument) {
    target.classes.append(&mut source.classes);
    target.data_types.append(&mut source.data_types);
    target.enums.append(&mut source.enums);
    target.packages.append(&mut source.packages);
    target.namespaces.append(&mut source.namespaces);
    target.primitives.append(&mut source.primitives);
    target.associations.append(&mut source.associations);
    target.diagrams.append(&mut source.diagrams);
    target.groups.append(&mut source.groups);
    target
        .serialization_mappings
        .append(&mut source.serialization_mappings);
    target.requires.append(&mut source.requires);
    if let Some(instances) = source.instances {
        match &mut target.instances {
            Some(existing) => {
                existing.instances.extend(instances.instances);
                existing.imports.extend(instances.imports);
                existing.exports.extend(instances.exports);
                existing.collections.extend(instances.collections);
            }
            None => target.instances = Some(instances),
        }
    }
}

fn base_dir(source_path: Option<&Path>) -> PathBuf {
    match source_path {
        Some(path) => normalize_absolute(path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from(".")),
        None => current_dir(),
    }
}

fn current_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

/// Expand `declared` against `base` and normalize `.`/`..` lexically, the
/// counterpart of Ruby `File.expand_path(declared, base)`.
pub(crate) fn expand_path(declared: &str, base: &Path) -> PathBuf {
    let path = Path::new(declared);
    if path.is_absolute() {
        lexical_normalize(path)
    } else {
        lexical_normalize(&base.join(path))
    }
}

/// Lexically normalize a path into an absolute path without requiring it to
/// exist (symlinks are not resolved, matching `File.expand_path`).
pub(crate) fn normalize_absolute(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        current_dir().join(path)
    };
    lexical_normalize(&absolute)
}

fn lexical_normalize(path: &Path) -> PathBuf {
    let mut output = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !output.pop() {
                    output.push(component.as_os_str());
                }
            }
            other => output.push(other.as_os_str()),
        }
    }
    output
}

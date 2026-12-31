//! Pure-LML runtime: load a `.lml` document, compile a native model plan,
//! hydrate instances, and write the document back in any transfer syntax.
//!
//! # Remaining compiler/runtime gap
//!
//! The compiled model (`CompiledModel`) is the structural plan view of the
//! document graph: classes (including package members), enums, data types,
//! primitives, namespaces, grammars, attribute type resolution and required
//! flags, plus instance hydration into typed literal/reference views. It does
//! not yet emit executable model classes with `from_xml`/`to_xml`,
//! `from_json`/`to_json`, `from_yaml`/`to_yaml`, or `from_toml`/`to_toml`
//! codecs, nor does it flatten inherited attributes or compile `mapping`
//! declarations into XML/key-value wire plans. Those remain the compiler
//! layer that this runtime view feeds; the document graph, transfers,
//! canonical formatter and instance hydration are complete and stable.

use super::bounds::LmlSecurityBounds;
use super::document::*;
use super::error::{LmlError, LmlResult};
use super::formatter::format_canonical;
use super::include::{self, IncludeFile};
use super::parse::{parse_lml, parse_lml_with_bounds};
use super::profile::{
    resolve_profile_requirements, LmlProfile, ProfileCapability, ProfileDiagnostic,
    ProfileDocumentResolution, ProfileRegistry, ProfileRequirement,
};
use super::transfer;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A compiled view of the models declared by a document.
#[derive(Clone, Debug, Default)]
pub struct CompiledModel {
    pub name: Option<String>,
    pub versions: BTreeMap<String, String>,
    pub classes: BTreeMap<String, CompiledClass>,
    pub enums: BTreeMap<String, CompiledEnum>,
    pub data_types: BTreeMap<String, CompiledDataType>,
    pub primitives: BTreeMap<String, CompiledPrimitive>,
    pub namespaces: BTreeMap<String, LmlNamespace>,
    pub grammars: Vec<LmlGrammarDeclaration>,
}

#[derive(Clone, Debug)]
pub struct CompiledClass {
    pub name: String,
    pub parent: Option<String>,
    pub is_abstract: bool,
    pub visibility: String,
    pub definition: Option<String>,
    pub comments: Vec<String>,
    pub attributes: Vec<CompiledAttribute>,
    pub operations: Vec<LmlOperation>,
    pub xml_namespace: Option<LmlNamespace>,
    pub xml_mappings: Vec<LmlSerializationMapping>,
    pub key_value_mappings: Vec<LmlMapping>,
}

#[derive(Clone, Debug)]
pub struct CompiledEnum {
    pub name: String,
    pub definition: Option<String>,
    pub values: Vec<String>,
    pub members: Vec<CompiledAttribute>,
    pub member_fields: Vec<LmlMemberField>,
    pub from_table_name: Option<String>,
    pub from_table_artifact: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CompiledDataType {
    pub name: String,
    pub definition: Option<String>,
    pub attributes: Vec<CompiledAttribute>,
    pub xml_mappings: Vec<LmlSerializationMapping>,
    pub key_value_mappings: Vec<LmlMapping>,
    pub xml_namespace: Option<LmlNamespace>,
}

#[derive(Clone, Debug)]
pub struct CompiledPrimitive {
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CompiledTypeRef {
    Builtin(String),
    Model(String),
    Collection(Box<CompiledTypeRef>),
    Unknown(String),
}

impl CompiledTypeRef {
    pub fn type_name(&self) -> String {
        match self {
            Self::Builtin(name) | Self::Model(name) | Self::Unknown(name) => name.clone(),
            Self::Collection(inner) => format!("{}[]", inner.type_name()),
        }
    }
}

#[derive(Clone, Debug)]
pub struct CompiledAttribute {
    pub name: String,
    pub type_name: Option<String>,
    pub resolved_type: CompiledTypeRef,
    pub literal_type: bool,
    pub cardinality: Option<LmlCardinality>,
    pub required: bool,
    pub collection: bool,
    pub default: Option<LmlLiteral>,
    pub values: Vec<String>,
    pub pattern: Option<String>,
    pub xml_role: Option<String>,
    pub render_nil: bool,
    pub definition: Option<String>,
}

#[derive(Clone, Debug)]
pub struct HydratedAttribute {
    pub value: Option<LmlLiteral>,
    pub reference: Option<String>,
    pub type_name: Option<String>,
    pub extended: bool,
    pub instances: Vec<HydratedInstance>,
}

#[derive(Clone, Debug, Default)]
pub struct HydratedInstance {
    pub name: Option<String>,
    pub type_name: Option<String>,
    pub isa: Option<String>,
    pub attributes: BTreeMap<String, HydratedAttribute>,
    pub definition: Option<String>,
    pub nested: Option<Box<HydratedInstance>>,
}

/// The pure-LML runtime: a loaded document plus its compiled model view.
#[derive(Clone, Debug)]
pub struct LmlRuntime {
    document: LmlDocument,
    model: CompiledModel,
    source_path: Option<String>,
    manifest: Vec<IncludeFile>,
}

impl LmlRuntime {
    /// Load inline LML text, or a `.lml` file path if it names an existing
    /// file.
    pub fn load(input: &str) -> LmlResult<Self> {
        load(input)
    }

    /// Parse LML text into a runtime.
    pub fn from_lml(source: &str) -> LmlResult<Self> {
        Self::from_lml_with_bounds(source, &LmlSecurityBounds::default())
    }

    /// Parse LML text into a runtime under explicit grammar security bounds.
    pub fn from_lml_with_bounds(source: &str, bounds: &LmlSecurityBounds) -> LmlResult<Self> {
        let document = parse_lml_with_bounds(source, bounds)?;
        let resolved = include::resolve_includes(document, None, bounds, false)?;
        let document = resolved.document;
        bounds.validate_document(&document)?;
        let mut runtime = Self::from_document(document);
        runtime.manifest = resolved.manifest;
        Ok(runtime)
    }

    /// Parse LML from a file path.
    pub fn from_file(path: impl AsRef<Path>) -> LmlResult<Self> {
        let path = path.as_ref();
        let text = std::fs::read_to_string(path)
            .map_err(|error| LmlError::io(format!("cannot read {}: {error}", path.display())))?;
        let bounds = LmlSecurityBounds::default();
        let document = parse_lml(&text)?;
        let resolved = include::resolve_includes(document, Some(path), &bounds, true)?;
        let document = resolved.document;
        bounds.validate_document(&document)?;
        let mut runtime = Self::from_document(document);
        runtime.source_path = Some(path.to_string_lossy().into_owned());
        let root_path = include::normalize_absolute(path)
            .to_string_lossy()
            .into_owned();
        let mut manifest = vec![IncludeFile {
            path: root_path,
            sha256: IncludeFile::digest(text.as_bytes()),
        }];
        for entry in resolved.manifest {
            if !manifest.iter().any(|known| known.path == entry.path) {
                manifest.push(entry);
            }
        }
        runtime.manifest = manifest;
        Ok(runtime)
    }

    /// Alias for [`LmlRuntime::from_file`].
    pub fn from_path(path: impl AsRef<Path>) -> LmlResult<Self> {
        Self::from_file(path)
    }

    /// Parse LML from a directory of `.lml`/`.lutaml` files, merging the
    /// documents in lexical path order.
    pub fn from_dir(path: impl AsRef<Path>) -> LmlResult<Self> {
        load_directory(path)
    }

    /// Alias for [`LmlRuntime::from_dir`].
    pub fn from_directory(path: impl AsRef<Path>) -> LmlResult<Self> {
        load_directory(path)
    }

    /// Load a runtime from JSON transfer text.
    pub fn from_json(input: &str) -> LmlResult<Self> {
        Ok(Self::from_document(transfer::from_json(input)?))
    }

    /// Load a runtime from JSON transfer text with explicit security bounds.
    pub fn from_json_with_bounds(input: &str, bounds: &LmlSecurityBounds) -> LmlResult<Self> {
        Ok(Self::from_document(transfer::from_json_with_bounds(
            input, bounds,
        )?))
    }

    /// Load a runtime from YAML transfer text.
    pub fn from_yaml(input: &str) -> LmlResult<Self> {
        Ok(Self::from_document(transfer::from_yaml(input)?))
    }

    /// Load a runtime from YAML transfer text with explicit security bounds.
    pub fn from_yaml_with_bounds(input: &str, bounds: &LmlSecurityBounds) -> LmlResult<Self> {
        Ok(Self::from_document(transfer::from_yaml_with_bounds(
            input, bounds,
        )?))
    }

    /// Load a runtime from XML transfer text.
    pub fn from_xml(input: &str) -> LmlResult<Self> {
        Ok(Self::from_document(transfer::from_xml(input)?))
    }

    /// Load a runtime from XML transfer text with explicit security bounds.
    pub fn from_xml_with_bounds(input: &str, bounds: &LmlSecurityBounds) -> LmlResult<Self> {
        Ok(Self::from_document(transfer::from_xml_with_bounds(
            input, bounds,
        )?))
    }

    /// Wrap an existing document graph after validating it against explicit
    /// security bounds before model compilation.
    pub fn from_document_with_bounds(
        document: LmlDocument,
        bounds: &LmlSecurityBounds,
    ) -> LmlResult<Self> {
        bounds.validate_document(&document)?;
        Ok(Self::from_document(document))
    }

    /// Wrap an existing document graph.
    pub fn from_document(document: LmlDocument) -> Self {
        let model = compile_model(&document);
        Self {
            document,
            model,
            source_path: None,
            manifest: Vec::new(),
        }
    }

    pub fn document(&self) -> &LmlDocument {
        &self.document
    }

    pub fn into_document(self) -> LmlDocument {
        self.document
    }

    pub fn model(&self) -> &CompiledModel {
        &self.model
    }

    pub fn source_path(&self) -> Option<&str> {
        self.source_path.as_deref()
    }

    /// The per-file SHA-256 manifest of every file read while resolving this
    /// runtime's `include`/`require` references.
    ///
    /// For file loads the root file is listed first, followed by each
    /// included or required file in depth-first resolution order. Inline
    /// text has no root file entry. Paths are lexically normalized absolute
    /// paths and digests use the `sha256:<hex>` form.
    pub fn include_manifest(&self) -> &[IncludeFile] {
        &self.manifest
    }

    pub fn class(&self, name: &str) -> Option<&CompiledClass> {
        self.model.classes.get(name)
    }

    pub fn enum_definition(&self, name: &str) -> Option<&CompiledEnum> {
        self.model.enums.get(name)
    }

    pub fn data_type(&self, name: &str) -> Option<&CompiledDataType> {
        self.model.data_types.get(name)
    }

    pub fn primitive(&self, name: &str) -> Option<&CompiledPrimitive> {
        self.model.primitives.get(name)
    }

    pub fn namespace(&self, name: &str) -> Option<&LmlNamespace> {
        self.model.namespaces.get(name)
    }

    pub fn grammar(&self, name: &str) -> Option<&LmlGrammarDeclaration> {
        self.model
            .grammars
            .iter()
            .find(|grammar| grammar.name.as_deref() == Some(name))
    }

    /// The effective security bounds declared by a named grammar, including
    /// documented defaults for unspecified fields.
    pub fn grammar_bounds(&self, name: &str) -> Option<&LmlSecurityBounds> {
        self.grammar(name)
            .map(LmlGrammarDeclaration::security_bounds)
    }

    /// Validate this runtime's document graph against explicit bounds before
    /// further materialization.
    pub fn validate_bounds(&self, bounds: &LmlSecurityBounds) -> LmlResult<()> {
        bounds.validate_document(&self.document)
    }

    // ---- profiles ----

    /// Inline profile manifests declared by the runtime document, leniently.
    pub fn profiles(&self) -> Vec<LmlProfile> {
        self.document.profiles()
    }

    /// The first inline profile manifest named `name`.
    pub fn profile(&self, name: &str) -> Option<LmlProfile> {
        self.profiles()
            .into_iter()
            .find(|profile| profile.name == name)
    }

    /// The document's parsed profile requirements (`require "<profile>/<version>"`).
    pub fn profile_requirements(&self) -> Vec<ProfileRequirement> {
        self.document.profile_requirements()
    }

    /// Resolve and validate the document's profile requirements against a
    /// registry. Never executes profile semantics.
    pub fn resolve_profiles(&self, registry: &ProfileRegistry) -> ProfileDocumentResolution {
        resolve_profile_requirements(&self.document, registry)
    }

    /// Structured profile diagnostics with spans; empty when valid.
    pub fn profile_diagnostics(&self, registry: &ProfileRegistry) -> Vec<ProfileDiagnostic> {
        self.resolve_profiles(registry).diagnostics
    }

    /// The capability declaration for the document's profile requirements
    /// (and any inline manifest it declares).
    pub fn profile_capabilities(&self, registry: &ProfileRegistry) -> Vec<ProfileCapability> {
        self.resolve_profiles(registry).capabilities
    }

    /// Validate the profile contract; returns the first error-severity
    /// diagnostic as a structured `LmlError` when the document violates it.
    pub fn validate_profiles(&self, registry: &ProfileRegistry) -> LmlResult<()> {
        let resolution = self.resolve_profiles(registry);
        if let Some(first) = resolution
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.is_error())
        {
            return Err(first.to_lml_error());
        }
        Ok(())
    }

    /// Validate the runtime document as a profile manifest and return it.
    pub fn validate_profile_manifest(&self) -> LmlResult<LmlProfile> {
        LmlProfile::from_document(&self.document)
    }

    // ---- writeback ----

    /// Render the canonical LML text form.
    pub fn to_lml(&self) -> String {
        format_canonical(&self.document)
    }

    pub fn to_json(&self) -> LmlResult<String> {
        transfer::to_json(&self.document)
    }

    pub fn to_yaml(&self) -> LmlResult<String> {
        transfer::to_yaml(&self.document)
    }

    pub fn to_xml(&self) -> LmlResult<String> {
        transfer::to_xml(&self.document)
    }

    pub fn to_xml_with_prefix(&self, prefix: Option<&str>) -> LmlResult<String> {
        transfer::to_xml_with_prefix(&self.document, prefix)
    }

    pub fn write_lml(&self, path: impl AsRef<Path>) -> LmlResult<()> {
        write_file(path, self.to_lml().as_bytes())
    }

    pub fn write_json(&self, path: impl AsRef<Path>) -> LmlResult<()> {
        write_file(path, self.to_json()?.as_bytes())
    }

    pub fn write_yaml(&self, path: impl AsRef<Path>) -> LmlResult<()> {
        write_file(path, self.to_yaml()?.as_bytes())
    }

    pub fn write_xml(&self, path: impl AsRef<Path>) -> LmlResult<()> {
        write_file(path, self.to_xml()?.as_bytes())
    }

    // ---- instances ----

    /// Hydrate (materialize) a named instance from the document, including
    /// instances in collections and nested instances.
    pub fn hydrate(&self, name: &str) -> Option<HydratedInstance> {
        for instance in self.all_instances() {
            if instance.name.as_deref() == Some(name) {
                return Some(hydrate_instance(instance));
            }
            if let Some(found) = find_nested(instance, name) {
                return Some(hydrate_instance(found));
            }
        }
        None
    }

    /// All instances declared on the document (top-level and collection).
    pub fn all_instances(&self) -> Vec<&LmlInstance> {
        let mut instances = Vec::new();
        if let Some(instance) = &self.document.instance {
            instances.push(instance.as_ref());
        }
        if let Some(collection) = &self.document.instances {
            for instance in &collection.instances {
                instances.push(instance);
            }
        }
        instances
    }

    pub fn hydrate_all(&self) -> Vec<HydratedInstance> {
        self.all_instances()
            .into_iter()
            .map(hydrate_instance)
            .collect()
    }

    /// Hydrate a named instance under the documented default security bounds.
    pub fn try_hydrate(&self, name: &str) -> LmlResult<Option<HydratedInstance>> {
        self.try_hydrate_with_bounds(name, &LmlSecurityBounds::default())
    }

    /// Hydrate a named instance, refusing when the recursive walker exceeds
    /// `max_recursion_depth` (or the document does not satisfy `bounds`).
    pub fn try_hydrate_with_bounds(
        &self,
        name: &str,
        bounds: &LmlSecurityBounds,
    ) -> LmlResult<Option<HydratedInstance>> {
        for instance in self.all_instances() {
            if instance.name.as_deref() == Some(name) {
                return hydrate_instance_with_bounds(instance, bounds).map(Some);
            }
            if let Some(found) = find_nested_with_bounds(instance, name, bounds, 0)? {
                return hydrate_instance_with_bounds(found, bounds).map(Some);
            }
        }
        Ok(None)
    }

    /// Hydrate every top-level instance under explicit security bounds.
    pub fn try_hydrate_all_with_bounds(
        &self,
        bounds: &LmlSecurityBounds,
    ) -> LmlResult<Vec<HydratedInstance>> {
        self.all_instances()
            .into_iter()
            .map(|instance| hydrate_instance_with_bounds(instance, bounds))
            .collect()
    }
}

fn find_nested_with_bounds<'a>(
    instance: &'a LmlInstance,
    name: &str,
    bounds: &LmlSecurityBounds,
    depth: usize,
) -> LmlResult<Option<&'a LmlInstance>> {
    let next = depth.saturating_add(1);
    bounds.check_recursion_depth(next)?;
    if let Some(nested) = &instance.instance {
        if nested.name.as_deref() == Some(name) {
            return Ok(Some(nested));
        }
        if let Some(found) = find_nested_with_bounds(nested, name, bounds, next)? {
            return Ok(Some(found));
        }
    }
    for attribute in &instance.attributes {
        for nested in &attribute.instances {
            if nested.name.as_deref() == Some(name) {
                return Ok(Some(nested));
            }
            if let Some(found) = find_nested_with_bounds(nested, name, bounds, next)? {
                return Ok(Some(found));
            }
        }
    }
    Ok(None)
}

fn find_nested<'a>(instance: &'a LmlInstance, name: &str) -> Option<&'a LmlInstance> {
    if let Some(nested) = &instance.instance {
        if nested.name.as_deref() == Some(name) {
            return Some(nested);
        }
        if let Some(found) = find_nested(nested, name) {
            return Some(found);
        }
    }
    for attribute in &instance.attributes {
        for nested in &attribute.instances {
            if nested.name.as_deref() == Some(name) {
                return Some(nested);
            }
            if let Some(found) = find_nested(nested, name) {
                return Some(found);
            }
        }
    }
    None
}

/// Hydrate an instance with a recursion-depth guard. Refuses with the
/// `security/LML-S04` bound error before materializing past the limit.
pub fn hydrate_instance_with_bounds(
    instance: &LmlInstance,
    bounds: &LmlSecurityBounds,
) -> LmlResult<HydratedInstance> {
    hydrate_instance_at_depth(instance, bounds, 0)
}

fn hydrate_instance_at_depth(
    instance: &LmlInstance,
    bounds: &LmlSecurityBounds,
    depth: usize,
) -> LmlResult<HydratedInstance> {
    let next = depth.saturating_add(1);
    bounds.check_recursion_depth(next)?;
    let nested = instance
        .instance
        .as_ref()
        .map(|nested| hydrate_instance_at_depth(nested, bounds, next))
        .transpose()?
        .map(Box::new);
    let mut attributes = BTreeMap::new();
    let mut definition = None;
    for attribute in &instance.attributes {
        let name = attribute.name_str().to_string();
        if name.is_empty() {
            if attribute.definition.is_some() {
                definition = attribute.definition.clone();
            }
            continue;
        }
        let mut instances = Vec::with_capacity(attribute.instances.len());
        for nested_instance in &attribute.instances {
            instances.push(hydrate_instance_at_depth(nested_instance, bounds, next)?);
        }
        attributes.insert(
            name,
            HydratedAttribute {
                value: attribute.value.clone(),
                reference: attribute.reference().map(str::to_string),
                type_name: attribute.r#type.clone(),
                extended: attribute.extended == Some(true),
                instances,
            },
        );
    }
    Ok(HydratedInstance {
        name: instance.name.clone(),
        type_name: instance.r#type.clone(),
        isa: instance.isa.clone(),
        attributes,
        definition,
        nested,
    })
}

pub fn hydrate_instance(instance: &LmlInstance) -> HydratedInstance {
    let mut hydrated = HydratedInstance {
        name: instance.name.clone(),
        type_name: instance.r#type.clone(),
        isa: instance.isa.clone(),
        attributes: BTreeMap::new(),
        definition: None,
        nested: instance
            .instance
            .as_ref()
            .map(|nested| Box::new(hydrate_instance(nested))),
    };
    for attribute in &instance.attributes {
        let name = attribute.name_str().to_string();
        if name.is_empty() {
            if attribute.definition.is_some() {
                hydrated.definition = attribute.definition.clone();
            }
            continue;
        }
        hydrated.attributes.insert(
            name,
            HydratedAttribute {
                value: attribute.value.clone(),
                reference: attribute.reference().map(str::to_string),
                type_name: attribute.r#type.clone(),
                extended: attribute.extended == Some(true),
                instances: attribute.instances.iter().map(hydrate_instance).collect(),
            },
        );
    }
    hydrated
}

fn write_file(path: impl AsRef<Path>, bytes: &[u8]) -> LmlResult<()> {
    let path = path.as_ref();
    std::fs::write(path, bytes)
        .map_err(|error| LmlError::io(format!("cannot write {}: {error}", path.display())))
}

/// Load inline LML text, or a `.lml`/`.lutaml` file or directory path if it
/// names an existing file or directory.
pub fn load(input: &str) -> LmlResult<LmlRuntime> {
    let path = Path::new(input);
    if !input.contains(['\n', '\r', '{']) && path.exists() {
        if path.is_dir() {
            load_directory(path)
        } else {
            LmlRuntime::from_file(path)
        }
    } else {
        LmlRuntime::from_lml(input)
    }
}

/// Load every `.lml`/`.lutaml` file under `path` (recursively), merging the
/// resulting documents in lexical path order. Each file resolves its own
/// `require`/`include` references relative to its own directory.
pub fn load_directory(path: impl AsRef<Path>) -> LmlResult<LmlRuntime> {
    let path = path.as_ref();
    let mut files = Vec::new();
    collect_lml_files(path, &mut files)?;
    files.sort();
    let mut document = LmlDocument::default();
    let mut manifest: Vec<IncludeFile> = Vec::new();
    for file in &files {
        let runtime = LmlRuntime::from_file(file)?;
        for entry in runtime.include_manifest() {
            if !manifest.iter().any(|known| known.path == entry.path) {
                manifest.push(entry.clone());
            }
        }
        merge_documents(&mut document, runtime.into_document());
    }
    let mut runtime = LmlRuntime::from_document(document);
    runtime.source_path = Some(path.to_string_lossy().into_owned());
    runtime.manifest = manifest;
    Ok(runtime)
}

fn collect_lml_files(directory: &Path, files: &mut Vec<std::path::PathBuf>) -> LmlResult<()> {
    let entries = std::fs::read_dir(directory).map_err(|error| {
        LmlError::io(format!(
            "cannot read directory {}: {error}",
            directory.display()
        ))
    })?;
    for entry in entries {
        let entry = entry.map_err(|error| {
            LmlError::io(format!(
                "cannot read directory {}: {error}",
                directory.display()
            ))
        })?;
        let path = entry.path();
        if path.is_dir() {
            collect_lml_files(&path, files)?;
        } else if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
            if extension.eq_ignore_ascii_case("lml") || extension.eq_ignore_ascii_case("lutaml") {
                files.push(path);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Compilation of the document graph into a native model plan
// ---------------------------------------------------------------------------

pub fn compile_model(document: &LmlDocument) -> CompiledModel {
    let mut model = CompiledModel {
        name: document.name.clone(),
        versions: document
            .model_versions
            .iter()
            .cloned()
            .collect::<BTreeMap<_, _>>(),
        namespaces: document
            .namespaces
            .iter()
            .filter_map(|namespace| {
                namespace
                    .name
                    .as_ref()
                    .map(|name| (name.clone(), namespace.clone()))
            })
            .collect(),
        grammars: document.grammars.clone(),
        ..Default::default()
    };
    let mut raw_classes = Vec::new();
    let mut raw_enums = Vec::new();
    let mut raw_data_types = Vec::new();
    let mut raw_primitives = Vec::new();
    collect_package_members(
        &document.packages,
        &mut raw_classes,
        &mut raw_enums,
        &mut raw_data_types,
    );
    raw_classes.extend(document.classes.iter().cloned());
    raw_enums.extend(document.enums.iter().cloned());
    raw_data_types.extend(document.data_types.iter().cloned());
    raw_primitives.extend(document.primitives.iter().cloned());

    let mut known = BTreeSet::new();
    for class in &raw_classes {
        if let Some(name) = &class.name {
            known.insert(name.clone());
        }
    }
    for enumeration in &raw_enums {
        if let Some(name) = &enumeration.name {
            known.insert(name.clone());
        }
    }
    for data_type in &raw_data_types {
        if let Some(name) = &data_type.name {
            known.insert(name.clone());
        }
    }
    for primitive in &raw_primitives {
        if let Some(name) = &primitive.name {
            known.insert(name.clone());
        }
    }

    let document_mappings = document.serialization_mappings.clone();
    let class_defs: BTreeMap<String, &LmlUmlClass> = raw_classes
        .iter()
        .filter_map(|class| class.name.as_ref().map(|name| (name.clone(), class)))
        .collect();
    let flattened: BTreeMap<String, Vec<LmlAttribute>> = class_defs
        .keys()
        .map(|name| {
            (
                name.clone(),
                flatten_class_attributes(name, &class_defs, &mut BTreeSet::new()),
            )
        })
        .collect();
    for class in &raw_classes {
        let name = class.name.clone().unwrap_or_default();
        let xml_mappings = class
            .serialization_mappings
            .iter()
            .cloned()
            .chain(
                document_mappings
                    .iter()
                    .filter(|mapping| mapping.target.as_deref() == Some(name.as_str()))
                    .cloned(),
            )
            .collect();
        let attributes: Vec<LmlAttribute> = flattened
            .get(&name)
            .cloned()
            .unwrap_or_else(|| class.attributes.clone());
        let compiled = CompiledClass {
            name: name.clone(),
            parent: class.parent().map(str::to_string),
            is_abstract: class.is_abstract,
            visibility: class.visibility.clone(),
            definition: class.definition.clone(),
            comments: class.comments.clone(),
            attributes: attributes
                .iter()
                .map(|attribute| compile_attribute(attribute, &known))
                .collect(),
            operations: class.operations.clone(),
            xml_namespace: class.xml_namespace.clone(),
            xml_mappings,
            key_value_mappings: class.wire_mappings.clone(),
        };
        if !name.is_empty() {
            model.classes.insert(name, compiled);
        }
    }
    for enumeration in &raw_enums {
        let name = enumeration.name.clone().unwrap_or_default();
        let mut values = enumeration
            .attributes
            .iter()
            .map(|attribute| attribute.name_str().to_string())
            .filter(|name| !name.is_empty())
            .collect::<Vec<_>>();
        for value in &enumeration.values {
            if let Some(name) = &value.name {
                if !values.contains(name) {
                    values.push(name.clone());
                }
            }
        }
        let compiled = CompiledEnum {
            name: name.clone(),
            definition: enumeration.definition.clone(),
            values,
            members: enumeration
                .attributes
                .iter()
                .map(|attribute| compile_attribute(attribute, &known))
                .collect(),
            member_fields: enumeration.member_fields.clone(),
            from_table_name: enumeration.from_table_name.clone(),
            from_table_artifact: enumeration.from_table_artifact.clone(),
        };
        if !name.is_empty() {
            model.enums.insert(name, compiled);
        }
    }
    for data_type in &raw_data_types {
        let name = data_type.name.clone().unwrap_or_default();
        let xml_mappings = data_type
            .serialization_mappings
            .iter()
            .cloned()
            .chain(
                document_mappings
                    .iter()
                    .filter(|mapping| mapping.target.as_deref() == Some(name.as_str()))
                    .cloned(),
            )
            .collect();
        let compiled = CompiledDataType {
            name: name.clone(),
            definition: data_type.definition.clone(),
            attributes: data_type
                .attributes
                .iter()
                .map(|attribute| compile_attribute(attribute, &known))
                .collect(),
            xml_mappings,
            key_value_mappings: data_type.wire_mappings.clone(),
            xml_namespace: None,
        };
        if !name.is_empty() {
            model.data_types.insert(name, compiled);
        }
    }
    for primitive in &raw_primitives {
        if let Some(name) = &primitive.name {
            model
                .primitives
                .insert(name.clone(), CompiledPrimitive { name: name.clone() });
        }
    }
    model
}

fn collect_package_members(
    packages: &[LmlPackage],
    classes: &mut Vec<LmlUmlClass>,
    enums: &mut Vec<LmlEnum>,
    data_types: &mut Vec<LmlDataType>,
) {
    for package in packages {
        classes.extend(package.classes.iter().cloned());
        enums.extend(package.enums.iter().cloned());
        data_types.extend(package.data_types.iter().cloned());
        collect_package_members(&package.packages, classes, enums, data_types);
    }
}

fn compile_attribute(attribute: &LmlAttribute, known: &BTreeSet<String>) -> CompiledAttribute {
    let type_name = attribute.r#type.clone();
    let raw_type = type_name.as_deref().unwrap_or("");
    let collection =
        raw_type.ends_with("[]") || cardinality_is_collection(attribute.cardinality.as_ref());
    let base = raw_type.strip_suffix("[]").unwrap_or(raw_type);
    let resolved_base = if base.is_empty() {
        CompiledTypeRef::Unknown(String::new())
    } else if let Some(builtin) = builtin_type(base) {
        CompiledTypeRef::Builtin(builtin)
    } else if known.contains(base) {
        CompiledTypeRef::Model(base.to_string())
    } else {
        CompiledTypeRef::Unknown(base.to_string())
    };
    let resolved_type = if collection && !base.is_empty() {
        CompiledTypeRef::Collection(Box::new(resolved_base))
    } else {
        resolved_base
    };
    let default = attribute
        .properties
        .iter()
        .find(|property| property.name_str() == "default")
        .map(|property| property.value.clone().unwrap_or_else(LmlLiteral::null))
        .or_else(|| {
            attribute
                .default
                .as_ref()
                .map(|value| LmlLiteral::string(value.clone()))
        });
    let required = attribute
        .cardinality
        .as_ref()
        .and_then(|cardinality| cardinality.min.as_deref())
        .is_some_and(|min| min != "0" && !min.is_empty());
    CompiledAttribute {
        name: attribute.name_str().to_string(),
        type_name,
        resolved_type,
        literal_type: attribute.literal,
        cardinality: attribute.cardinality.clone(),
        required,
        collection,
        default,
        values: attribute.value_set.clone(),
        pattern: attribute.pattern.clone(),
        xml_role: attribute.xml_role.clone(),
        render_nil: attribute
            .properties
            .iter()
            .find(|property| property.name_str() == "render_nil")
            .is_some_and(|property| {
                property
                    .value
                    .as_ref()
                    .is_some_and(|value| match value.as_value() {
                        serde_json::Value::Bool(flag) => *flag,
                        serde_json::Value::String(text) => text.trim() == "true",
                        _ => false,
                    })
            }),
        definition: attribute.definition.clone(),
    }
}

fn builtin_type(name: &str) -> Option<String> {
    let normalized = name.to_ascii_lowercase();
    match normalized.as_str() {
        "string" | "str" => Some("string".into()),
        "integer" | "int" => Some("integer".into()),
        "float" | "double" => Some("float".into()),
        "decimal" | "number" => Some("decimal".into()),
        "boolean" | "bool" => Some("boolean".into()),
        "date" => Some("date".into()),
        "uri" => Some("string".into()),
        "date_time" | "datetime" => Some("date_time".into()),
        "time" => Some("time".into()),
        "time_without_date" => Some("time_without_date".into()),
        "duration" => Some("duration".into()),
        "symbol" => Some("symbol".into()),
        "token" => Some("token".into()),
        "any" | "value" => Some("any".into()),
        name if crate::lml::validate::BUILTINS.contains(&name) => Some(name.to_owned()),
        _ => None,
    }
}

fn cardinality_is_collection(cardinality: Option<&LmlCardinality>) -> bool {
    let Some(cardinality) = cardinality else {
        return false;
    };
    let is_unbounded = |token: &str| {
        matches!(
            token.trim().to_ascii_lowercase().as_str(),
            "n" | "*" | "unbounded"
        )
    };
    let parse = |token: &str| -> Option<u64> { token.trim().parse::<u64>().ok() };
    if let Some(max) = cardinality.max.as_deref() {
        if is_unbounded(max) {
            return true;
        }
        if parse(max).is_some_and(|value| value > 1) {
            return true;
        }
    }
    if cardinality.max.is_none() {
        if let Some(min) = cardinality.min.as_deref() {
            if parse(min).is_some_and(|value| value > 1) {
                return true;
            }
        }
    }
    false
}

fn flatten_class_attributes(
    name: &str,
    class_defs: &BTreeMap<String, &LmlUmlClass>,
    visiting: &mut BTreeSet<String>,
) -> Vec<LmlAttribute> {
    let Some(class) = class_defs.get(name) else {
        return Vec::new();
    };
    if !visiting.insert(name.to_owned()) {
        return Vec::new();
    }
    let mut attributes = Vec::new();
    if let Some(parent) = class.parent() {
        attributes = flatten_class_attributes(parent, class_defs, visiting);
    }
    visiting.remove(name);
    for attribute in &class.attributes {
        let attribute_name = attribute.name_str();
        if let Some(existing) = attributes
            .iter_mut()
            .find(|candidate| candidate.name_str() == attribute_name)
        {
            *existing = attribute.clone();
        } else {
            attributes.push(attribute.clone());
        }
    }
    attributes
}

fn merge_documents(target: &mut LmlDocument, source: LmlDocument) {
    let mut class_names: BTreeSet<String> = target
        .classes
        .iter()
        .filter_map(|class| class.name.clone())
        .collect();
    for class in source.classes {
        if let Some(name) = &class.name {
            if !class_names.insert(name.clone()) {
                continue;
            }
        }
        target.classes.push(class);
    }
    let mut enum_names: BTreeSet<String> = target
        .enums
        .iter()
        .filter_map(|item| item.name.clone())
        .collect();
    for item in source.enums {
        if let Some(name) = &item.name {
            if !enum_names.insert(name.clone()) {
                continue;
            }
        }
        target.enums.push(item);
    }
    let mut data_type_names: BTreeSet<String> = target
        .data_types
        .iter()
        .filter_map(|item| item.name.clone())
        .collect();
    for item in source.data_types {
        if let Some(name) = &item.name {
            if !data_type_names.insert(name.clone()) {
                continue;
            }
        }
        target.data_types.push(item);
    }
    let mut namespace_names: BTreeSet<String> = target
        .namespaces
        .iter()
        .filter_map(|item| item.name.clone())
        .collect();
    for item in source.namespaces {
        if let Some(name) = &item.name {
            if !namespace_names.insert(name.clone()) {
                continue;
            }
        }
        target.namespaces.push(item);
    }
    let mut primitive_names: BTreeSet<String> = target
        .primitives
        .iter()
        .filter_map(|item| item.name.clone())
        .collect();
    for item in source.primitives {
        if let Some(name) = &item.name {
            if !primitive_names.insert(name.clone()) {
                continue;
            }
        }
        target.primitives.push(item);
    }
    target.packages.extend(source.packages);
    target
        .serialization_mappings
        .extend(source.serialization_mappings);
    target.associations.extend(source.associations);
    target.diagrams.extend(source.diagrams);
    target.groups.extend(source.groups);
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

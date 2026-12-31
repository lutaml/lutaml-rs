//! Rust port of Ruby `Lutaml::Lml::RubySourceGenerator`: emit standalone Ruby
//! model source files from parsed LML documents.
//!
//! Layout (namespace `MyGem::Models`, `out_dir = "lib"`):
//!
//! ```text
//! lib/my_gem/models.rb                     entry point (requires everything)
//! lib/my_gem/models/_lutaml_base.rb        shells + namespace classes
//! lib/my_gem/models/_lutaml_grammars.rb    grammar lens bindings (when declared)
//! lib/my_gem/models/<model_name>.rb        one file per model
//! ```
//!
//! Supported declaration surface matches the generator's planning rules:
//! classes, data types, enums (including inline `values { ... }` anonymous
//! enumerations), package members, primitives/model/reference attribute
//! types, cardinality (`collection` / `default` options), `render_nil`,
//! declared defaults, wire (`key_value`/format) mappings, XML mappings with
//! namespaces and `mixed_content`, derived fields, and grammar declarations.
//! Enum `from_table` expansion (artifact IO) is a host boundary and refuses
//! by name.

use super::document::{
    LmlAttribute, LmlDataType, LmlDocument, LmlEnum, LmlGrammarDeclaration, LmlLiteral,
    LmlNamespace, LmlPackage, LmlSerializationMapping, LmlUmlClass,
};
use super::error::{LmlError, LmlResult};
use super::parse::parse_lml;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

/// The generated source map: relative path → Ruby source text.
pub type SourceMap = BTreeMap<String, String>;

/// Generate Ruby source files for `documents` under `namespace`.
pub fn generate_ruby_sources(documents: &[LmlDocument], namespace: &str) -> LmlResult<SourceMap> {
    let generator = Generator::new(documents, namespace)?;
    generator.build_sources()
}

/// Parse LML input (inline text, file, or directory) and generate the source
/// map for `namespace`.
pub fn generate_ruby(input: &str, namespace: &str) -> LmlResult<SourceMap> {
    let documents = parse_documents(input)?;
    generate_ruby_sources(&documents, namespace)
}

/// Write the generated source map into `out_dir`, returning the written
/// absolute paths in sorted relative-path order.
pub fn write_ruby_sources(
    sources: &SourceMap,
    out_dir: impl AsRef<Path>,
) -> LmlResult<Vec<PathBuf>> {
    let out_dir = out_dir.as_ref();
    std::fs::create_dir_all(out_dir)
        .map_err(|error| LmlError::io(format!("cannot create {}: {error}", out_dir.display())))?;
    let mut written = Vec::new();
    for (relative, source) in sources {
        let path = out_dir.join(relative);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                LmlError::io(format!("cannot create {}: {error}", parent.display()))
            })?;
        }
        std::fs::write(&path, source)
            .map_err(|error| LmlError::io(format!("cannot write {}: {error}", path.display())))?;
        written.push(path.canonicalize().unwrap_or(path));
    }
    Ok(written)
}

/// Parse the generator input: a directory of `.lml`/`.lutaml` files, a single
/// file, or inline LML text.
pub fn parse_documents(input: &str) -> LmlResult<Vec<LmlDocument>> {
    let single_line = !input.contains(['\r', '\n']);
    if single_line {
        let path = Path::new(input);
        if path.is_dir() {
            let mut files = Vec::new();
            collect_lml_files(path, &mut files)?;
            files.sort();
            let mut documents = Vec::with_capacity(files.len());
            for file in files {
                documents.push(parse_file(&file)?);
            }
            return Ok(documents);
        }
        if path.is_file() {
            return Ok(vec![parse_file(path)?]);
        }
    }
    Ok(vec![parse_lml(input)?])
}

fn parse_file(path: &Path) -> LmlResult<LmlDocument> {
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !matches!(extension, "lml" | "lutaml") {
        return Err(LmlError::invalid(format!(
            "Expected an .lml or .lutaml file: {}",
            path.display()
        )));
    }
    let text = std::fs::read_to_string(path)
        .map_err(|error| LmlError::io(format!("cannot read {}: {error}", path.display())))?;
    parse_lml(&text)
}

fn collect_lml_files(directory: &Path, files: &mut Vec<PathBuf>) -> LmlResult<()> {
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
        } else if let Some(extension) = path.extension().and_then(|ext| ext.to_str()) {
            if matches!(extension, "lml" | "lutaml") {
                files.push(path);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum AttrType {
    Primitive(String),
    Model(String),
    Reference,
}

#[derive(Clone, Debug)]
struct AttributeSpec {
    name: String,
    raw_type: String,
    ty: AttrType,
    options: Vec<(String, Option<String>)>,
    immediate: bool,
}

#[derive(Clone, Debug, Default)]
struct ClassSpec {
    name: String,
    definition: Option<String>,
    attributes: Vec<AttributeSpec>,
    derived_fields: Vec<String>,
    render_nil_map: BTreeMap<String, bool>,
    xml_roles: BTreeMap<String, String>,
    wire_mappings: Vec<super::document::LmlMapping>,
    xml_namespace: Option<LmlNamespace>,
    deferred: Vec<AttributeSpec>,
}

#[derive(Clone, Debug)]
struct EnumValueSpec {
    name: String,
    description: Option<String>,
    payload: Vec<(String, Option<String>)>,
}

#[derive(Clone, Debug)]
struct EnumSpec {
    values: Vec<EnumValueSpec>,
    payload_fields: Vec<String>,
}

#[derive(Clone, Debug)]
struct NamespaceSpec {
    constant: String,
    uri: String,
    prefix: String,
}

#[derive(Clone, Debug)]
struct SerializationEntry {
    mapping: LmlSerializationMapping,
    target: String,
}

struct Generator<'a> {
    documents: &'a [LmlDocument],
    namespace_path: Vec<String>,
    classes: BTreeMap<String, ClassSpec>,
    class_order: Vec<String>,
    enums: BTreeMap<String, EnumSpec>,
    enum_order: Vec<String>,
    available: BTreeSet<String>,
    serialization_entries: Vec<SerializationEntry>,
    declared_namespaces: Vec<LmlNamespace>,
    namespace_constants: BTreeMap<String, String>,
    namespace_specs: BTreeMap<String, NamespaceSpec>,
    inline_namespace_constants: BTreeMap<String, String>,
    used_constants: BTreeSet<String>,
    grammars: Vec<LmlGrammarDeclaration>,
}

impl<'a> Generator<'a> {
    fn new(documents: &'a [LmlDocument], namespace: &str) -> LmlResult<Self> {
        let namespace_path = normalize_namespace(namespace)?;
        let mut generator = Self {
            documents,
            namespace_path,
            classes: BTreeMap::new(),
            class_order: Vec::new(),
            enums: BTreeMap::new(),
            enum_order: Vec::new(),
            available: BTreeSet::new(),
            serialization_entries: Vec::new(),
            declared_namespaces: Vec::new(),
            namespace_constants: BTreeMap::new(),
            namespace_specs: BTreeMap::new(),
            inline_namespace_constants: BTreeMap::new(),
            used_constants: BTreeSet::new(),
            grammars: Vec::new(),
        };
        generator.plan()?;
        Ok(generator)
    }

    fn plan(&mut self) -> LmlResult<()> {
        for document in self.documents {
            self.declared_namespaces
                .extend(document.namespaces.iter().cloned());
        }
        for document in self.documents {
            for mapping in &document.serialization_mappings {
                if let Some(target) = &mapping.target {
                    self.serialization_entries.push(SerializationEntry {
                        mapping: mapping.clone(),
                        target: target.clone(),
                    });
                }
            }
        }
        for document in self.documents {
            let mut classes = Vec::new();
            let mut data_types = Vec::new();
            let mut enums = Vec::new();
            collect_document_declarations(document, &mut classes, &mut data_types, &mut enums);
            for class in classes {
                self.compile_class(&class)?;
            }
            for enumeration in enums {
                self.compile_enum(&enumeration)?;
            }
            for data_type in data_types {
                self.compile_data_type(&data_type)?;
            }
        }
        self.resolve_forward_references();
        self.assign_namespace_constants();
        self.plan_grammars()?;
        Ok(())
    }

    fn compile_enum(&mut self, enumeration: &LmlEnum) -> LmlResult<()> {
        let name = enumeration.name.clone().unwrap_or_default();
        if name.is_empty() {
            return Ok(());
        }
        if enumeration.from_table_name.is_some() {
            return Err(LmlError::invalid(format!(
                "enum {name}: from_table expansion requires the host artifact loader"
            )));
        }
        let payload_fields: Vec<String> = enumeration
            .member_fields
            .iter()
            .filter_map(|field| field.name.clone())
            .collect();
        let mut values = Vec::new();
        for attribute in &enumeration.attributes {
            let value_name = attribute.name_str().to_string();
            if value_name.is_empty() {
                continue;
            }
            let description = attribute
                .attributes
                .iter()
                .find(|nested| matches!(nested.name_str(), "description" | "definition"))
                .and_then(|nested| {
                    nested
                        .r#type
                        .clone()
                        .or_else(|| nested.definition.clone())
                        .or_else(|| nested.value.as_ref().and_then(literal_text))
                });
            let mut payload = Vec::new();
            for property in &attribute.properties {
                let property_name = property.name_str().to_string();
                if !payload_fields.contains(&property_name) {
                    return Err(LmlError::invalid(format!(
                        "enum {name}: member {value_name} has undeclared payload fields [{:?}] (declared: {:?})",
                        property_name, payload_fields
                    )));
                }
                payload.push((
                    property_name,
                    property.value.as_ref().and_then(literal_text),
                ));
            }
            values.push(EnumValueSpec {
                name: value_name,
                description,
                payload,
            });
        }
        if !self.enums.contains_key(&name) {
            self.enum_order.push(name.clone());
        }
        self.enums.insert(
            name.clone(),
            EnumSpec {
                values,
                payload_fields,
            },
        );
        self.available.insert(name);
        Ok(())
    }

    fn compile_class(&mut self, class: &LmlUmlClass) -> LmlResult<()> {
        let name = class.name_str().to_string();
        if name.is_empty() {
            return Ok(());
        }
        let mut attributes = Vec::new();
        let mut deferred = Vec::new();
        let mut render_nil_map = BTreeMap::new();
        let mut xml_roles = BTreeMap::new();
        for attribute in &class.attributes {
            let attribute_name = attribute.name_str().to_string();
            let spec = self.build_attribute_spec(&name, attribute)?;
            if spec.immediate {
                attributes.push(spec);
            } else {
                deferred.push(spec);
            }
            if let Some(render_nil) = declared_render_nil(attribute) {
                render_nil_map.insert(attribute_name.clone(), render_nil);
            }
            if let Some(role) = &attribute.xml_role {
                xml_roles.insert(attribute_name, role.clone());
            }
        }
        for field in &class.derived_fields {
            let field_name = field.name.clone().unwrap_or_default();
            if field_name.is_empty() {
                continue;
            }
            let raw_type = field.r#type.clone().unwrap_or_default();
            let ty = resolve_type_meta(&raw_type, &self.available)
                .unwrap_or_else(|| AttrType::Primitive("string".into()));
            attributes.push(AttributeSpec {
                name: field_name,
                raw_type,
                ty,
                options: Vec::new(),
                immediate: true,
            });
        }
        if !self.classes.contains_key(&name) {
            self.class_order.push(name.clone());
        }
        self.classes.insert(
            name.clone(),
            ClassSpec {
                name: name.clone(),
                definition: class.definition.clone(),
                attributes,
                derived_fields: class
                    .derived_fields
                    .iter()
                    .filter_map(|field| field.name.clone())
                    .collect(),
                render_nil_map,
                xml_roles,
                wire_mappings: class.wire_mappings.clone(),
                xml_namespace: class.xml_namespace.clone(),
                deferred,
            },
        );
        self.available.insert(name.clone());
        for mapping in &class.serialization_mappings {
            self.serialization_entries.push(SerializationEntry {
                mapping: mapping.clone(),
                target: class.name_str().to_string(),
            });
        }
        Ok(())
    }

    fn compile_data_type(&mut self, data_type: &LmlDataType) -> LmlResult<()> {
        let name = data_type.name.clone().unwrap_or_default();
        if name.is_empty() {
            return Ok(());
        }
        let pseudo = LmlUmlClass {
            name: Some(name.clone()),
            definition: data_type.definition.clone(),
            attributes: data_type.attributes.clone(),
            wire_mappings: data_type.wire_mappings.clone(),
            serialization_mappings: data_type.serialization_mappings.clone(),
            derived_fields: data_type.derived_fields.clone(),
            ..Default::default()
        };
        self.compile_class(&pseudo)
    }

    fn build_attribute_spec(
        &mut self,
        class_name: &str,
        attribute: &LmlAttribute,
    ) -> LmlResult<AttributeSpec> {
        let mut raw_type = attribute.r#type.clone().unwrap_or_default();
        if !attribute.value_set.is_empty() {
            let base = class_name.split("::").last().unwrap_or(class_name);
            let attr_part: String = attribute
                .name_str()
                .split('_')
                .map(|part| {
                    let mut chars = part.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                        None => String::new(),
                    }
                })
                .collect();
            let enum_name = format!("{base}{attr_part}Values");
            let members: Vec<LmlAttribute> = attribute
                .value_set
                .iter()
                .map(|value| LmlAttribute {
                    name: Some(value.clone()),
                    visibility: "public".into(),
                    ..Default::default()
                })
                .collect();
            let enumeration = LmlEnum {
                name: Some(enum_name.clone()),
                visibility: "public".into(),
                attributes: members,
                ..Default::default()
            };
            self.compile_enum(&enumeration)?;
            raw_type = enum_name;
        }
        let ty = resolve_type_meta(&raw_type, &self.available);
        let immediate = is_primitive_type(&raw_type)
            || raw_type.starts_with("reference:(")
            || self.available.contains(&raw_type);
        Ok(AttributeSpec {
            name: attribute.name_str().to_string(),
            raw_type,
            ty: ty.unwrap_or(AttrType::Primitive("string".into())),
            options: build_options(attribute)?,
            immediate,
        })
    }

    fn resolve_forward_references(&mut self) {
        let names: Vec<String> = self.class_order.clone();
        for name in names {
            let Some(spec) = self.classes.get(&name) else {
                continue;
            };
            let mut resolved = Vec::new();
            for mut attribute in spec.deferred.clone() {
                let ty = resolve_type_meta(&attribute.raw_type, &self.available)
                    .unwrap_or_else(|| AttrType::Primitive("string".into()));
                attribute.ty = ty;
                resolved.push(attribute);
            }
            if let Some(spec) = self.classes.get_mut(&name) {
                spec.attributes.extend(resolved);
            }
        }
        // Forward references outside classes (an inline enum created after a
        // class) were already added to `available`.
    }

    fn assign_namespace_constants(&mut self) {
        let model_names: Vec<String> = self
            .class_order
            .iter()
            .chain(self.enum_order.iter())
            .cloned()
            .collect();
        for name in &model_names {
            if let Some(first) = name.split("::").next() {
                self.used_constants.insert(first.to_string());
            }
        }
        for (index, declared) in self.declared_namespaces.clone().iter().enumerate() {
            let name = declared.name.clone().unwrap_or_default();
            let constant = if is_constant_name(&name) && !self.used_constants.contains(&name) {
                self.used_constants.insert(name.clone());
                name.clone()
            } else {
                self.unique_constant(&format!("DeclaredNamespace{index}"))
            };
            self.namespace_constants.insert(name, constant.clone());
            self.namespace_specs.insert(
                constant.clone(),
                NamespaceSpec {
                    constant,
                    uri: declared.uri.clone().unwrap_or_default(),
                    prefix: declared.prefix.clone().unwrap_or_default(),
                },
            );
        }
        let class_names = self.class_order.clone();
        for name in class_names {
            let namespace = self
                .classes
                .get(&name)
                .and_then(|spec| spec.xml_namespace.clone());
            if let Some(namespace) = namespace {
                if namespace.uri.as_deref().unwrap_or("").is_empty() {
                    continue;
                }
                let key = format!(
                    "{}|{}",
                    namespace.uri.as_deref().unwrap_or(""),
                    namespace.prefix.as_deref().unwrap_or("")
                );
                match self.inline_namespace_constants.entry(key) {
                    std::collections::btree_map::Entry::Occupied(_) => continue,
                    std::collections::btree_map::Entry::Vacant(entry) => {
                        let leaf = name.split("::").last().unwrap_or(&name);
                        let constant = Self::unique_constant_in(
                            &mut self.used_constants,
                            &format!("{leaf}XmlNamespace"),
                        );
                        self.namespace_specs.insert(
                            constant.clone(),
                            NamespaceSpec {
                                constant: constant.clone(),
                                uri: namespace.uri.clone().unwrap_or_default(),
                                prefix: namespace.prefix.clone().unwrap_or_default(),
                            },
                        );
                        entry.insert(constant);
                    }
                }
            }
        }
    }

    fn unique_constant(&mut self, base: &str) -> String {
        Self::unique_constant_in(&mut self.used_constants, base)
    }

    fn unique_constant_in(used: &mut std::collections::BTreeSet<String>, base: &str) -> String {
        let mut candidate = base.to_string();
        let mut index = 1;
        while used.contains(&candidate) {
            index += 1;
            candidate = format!("{base}{index}");
        }
        used.insert(candidate.clone());
        candidate
    }

    fn plan_grammars(&mut self) -> LmlResult<()> {
        for document in self.documents {
            for grammar in &document.grammars {
                let source = grammar.source.clone().unwrap_or_default();
                if source.is_empty() {
                    return Err(LmlError::invalid(format!(
                        "grammar '{}' declares no source (inline rules arrive with lutaml/lutaml#1440)",
                        grammar.name.as_deref().unwrap_or("")
                    )));
                }
                let base = document
                    .position
                    .as_ref()
                    .and_then(|position| position.file.as_deref())
                    .and_then(|file| Path::new(file).parent())
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                let candidate = base.join(&source);
                let resolved = if candidate.exists() {
                    candidate.to_string_lossy().into_owned()
                } else {
                    source
                };
                let mut grammar = grammar.clone();
                grammar.source = Some(resolved);
                self.grammars.push(grammar);
            }
        }
        Ok(())
    }

    // ---- source rendering -------------------------------------------

    fn snake_path(&self, segments: &[String]) -> Vec<String> {
        segments.iter().map(|segment| snake_case(segment)).collect()
    }

    fn support_dir(&self) -> Vec<String> {
        self.snake_path(&self.namespace_path)
    }

    fn entry_rel(&self) -> String {
        let support = self.support_dir();
        if support.is_empty() {
            "models.rb".into()
        } else {
            format!("{}.rb", support.join("/"))
        }
    }

    fn base_rel(&self) -> String {
        let mut parts = self.support_dir();
        parts.push("_lutaml_base.rb".into());
        parts.join("/")
    }

    fn grammars_rel(&self) -> String {
        let mut parts = self.support_dir();
        parts.push("_lutaml_grammars.rb".into());
        parts.join("/")
    }

    fn model_rel(&self, name: &str) -> String {
        let mut parts = self.support_dir();
        let name_parts: Vec<String> = name.split("::").map(str::to_string).collect();
        parts.extend(self.snake_path(&name_parts));
        format!("{}.rb", parts.join("/"))
    }

    fn all_model_names(&self) -> Vec<String> {
        let mut names: BTreeSet<String> = BTreeSet::new();
        names.extend(self.class_order.iter().cloned());
        names.extend(self.enum_order.iter().cloned());
        names.into_iter().collect()
    }

    fn build_sources(&self) -> LmlResult<SourceMap> {
        let mut files = SourceMap::new();
        files.insert(self.entry_rel(), self.render_entry());
        files.insert(self.base_rel(), self.render_base());
        for name in self.all_model_names() {
            if self.enums.contains_key(&name) {
                files.insert(self.model_rel(&name), self.render_enum_body(&name));
            } else {
                files.insert(self.model_rel(&name), self.render_class_body(&name)?);
            }
        }
        if !self.grammars.is_empty() {
            files.insert(self.grammars_rel(), self.render_grammars());
        }
        Ok(files)
    }

    fn relative_require(from_rel: &str, target_rel: &str) -> String {
        let from_dir = Path::new(from_rel)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let target = Path::new(target_rel);
        let relative = relative_path(&from_dir, target);
        relative
            .to_string_lossy()
            .trim_end_matches(".rb")
            .to_string()
    }

    fn render_entry(&self) -> String {
        let entry_rel = self.entry_rel();
        let mut required = vec![self.base_rel()];
        required.extend(
            self.all_model_names()
                .iter()
                .map(|name| self.model_rel(name)),
        );
        if !self.grammars.is_empty() {
            required.push(self.grammars_rel());
        }
        let mut lines = vec!["# frozen_string_literal: true".to_string(), String::new()];
        for target in required {
            lines.push(format!(
                "require_relative \"{}\"",
                Self::relative_require(&entry_rel, &target)
            ));
        }
        format!("{}\n", lines.join("\n"))
    }

    fn render_base(&self) -> String {
        let mut lines = vec!["# frozen_string_literal: true".to_string(), String::new()];
        lines.push("require \"lutaml/model\"".into());
        lines.push("require \"lutaml/xml\"".into());
        if self.uses_reference_types() {
            lines.push("require \"lutaml/lml\"".into());
        }
        lines.push(String::new());
        let mut body = Vec::new();
        let mut namespaces: Vec<&NamespaceSpec> = self.namespace_specs.values().collect();
        namespaces.sort_by(|a, b| a.constant.cmp(&b.constant));
        for namespace in namespaces {
            body.push(format!(
                "class {} < Lutaml::Xml::Namespace",
                namespace.constant
            ));
            body.push(format!("  uri {}", ruby_string(&namespace.uri)));
            body.push(format!(
                "  prefix_default {}",
                ruby_string(&namespace.prefix)
            ));
            body.push("end".into());
        }
        if !body.is_empty() {
            body.push(String::new());
        }
        for name in self.all_model_names() {
            body.extend(render_shell(&name));
        }
        lines.extend(self.wrap_namespace(&body));
        format!("{}\n", lines.join("\n"))
    }

    fn render_class_body(&self, name: &str) -> LmlResult<String> {
        let spec = self
            .classes
            .get(name)
            .ok_or_else(|| LmlError::invalid(format!("unknown model class {name}")))?;
        let mut lines = vec!["# frozen_string_literal: true".to_string(), String::new()];
        lines.push(format!(
            "require_relative \"{}\"",
            Self::relative_require(&self.model_rel(name), &self.base_rel())
        ));
        lines.push(String::new());
        let mut body = Vec::new();
        if let Some(definition) = &spec.definition {
            body.push(format!("desc {}", ruby_string(definition)));
        }
        for attribute in &spec.attributes {
            body.push(render_attribute(attribute));
        }
        if !spec.derived_fields.is_empty() {
            body.push(String::new());
            body.push("def self.derived_fields".into());
            let symbols: Vec<String> = spec
                .derived_fields
                .iter()
                .map(|field| ruby_symbol(field))
                .collect();
            body.push(format!("  [{}]", symbols.join(", ")));
            body.push("end".into());
        }
        let mut formats: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
        for mapping in &spec.wire_mappings {
            if let (Some(format), Some(wire), Some(to)) =
                (&mapping.format, &mapping.wire, &mapping.to)
            {
                formats
                    .entry(format.clone())
                    .or_default()
                    .push((wire.clone(), to.clone()));
            }
        }
        for (format, entries) in formats {
            body.push(String::new());
            let method = if format == "key_value" {
                "key_value"
            } else {
                &format
            };
            body.push(format!("{method} do |m|"));
            for (wire, to) in entries {
                body.push(format!(
                    "  m.map {}, to: {}",
                    ruby_string(&wire),
                    ruby_symbol(&to)
                ));
            }
            body.push("end".into());
        }
        body.push(String::new());
        body.extend(self.render_xml_block(spec)?);
        for (format, ops) in self.build_kv_blocks(spec) {
            body.push(String::new());
            body.push(format!("{format} do |m|"));
            for op in ops {
                body.push(format!("  {op}"));
            }
            body.push("end".into());
        }
        lines.extend(self.wrap_model(name, &body));
        Ok(format!("{}\n", lines.join("\n")))
    }

    fn render_enum_body(&self, name: &str) -> String {
        let spec = &self.enums[name];
        let mut lines = vec!["# frozen_string_literal: true".to_string(), String::new()];
        lines.push(format!(
            "require_relative \"{}\"",
            Self::relative_require(&self.model_rel(name), &self.base_rel())
        ));
        lines.push(String::new());
        let mut body = Vec::new();
        body.push("EnumMember = Struct.new(:name, :description, :payload)".into());
        let mut value_options = vec!["attribute :value, :string".to_string()];
        let rendered_names = ruby_literal_array_strings(
            &spec
                .values
                .iter()
                .map(|value| value.name.clone())
                .collect::<Vec<_>>(),
        );
        value_options.push(format!("values: {rendered_names}"));
        if let Some(first) = spec.values.first() {
            value_options.push(format!("default: {}", ruby_string(&first.name)));
        }
        body.push(value_options.join(", "));
        body.push("attribute :description, :string".into());
        for field in &spec.payload_fields {
            body.push(format!("attribute {}, :string", ruby_symbol(field)));
        }
        body.push(String::new());
        body.push("def to_s".into());
        body.push("  value".into());
        body.push("end".into());
        body.push(String::new());
        body.push("def self.values".into());
        body.push("  @values ||= [".into());
        for value in &spec.values {
            let lines_payload = value
                .payload
                .iter()
                .map(|(key, item)| {
                    format!(
                        "{} => {}",
                        ruby_string(key),
                        ruby_literal_string(item.as_deref())
                    )
                })
                .collect::<Vec<_>>()
                .join(", ");
            body.push(format!(
                "    EnumMember.new({}, {}, {{{}}}),",
                ruby_string(&value.name),
                value
                    .description
                    .as_deref()
                    .map(ruby_string)
                    .unwrap_or_else(|| "nil".into()),
                lines_payload
            ));
        }
        body.push("  ]".into());
        body.push("end".into());
        for value in &spec.values {
            let accessor: String = value
                .name
                .chars()
                .map(|ch| {
                    if ch.is_ascii_alphanumeric() || ch == '_' {
                        ch
                    } else {
                        '_'
                    }
                })
                .collect();
            let mut pairs = vec![
                ("value".to_string(), ruby_string(&value.name)),
                (
                    "description".to_string(),
                    value
                        .description
                        .as_deref()
                        .map(ruby_string)
                        .unwrap_or_else(|| "nil".into()),
                ),
            ];
            for (key, item) in &value.payload {
                pairs.push((key.clone(), ruby_literal_string(item.as_deref())));
            }
            let args: Vec<String> = pairs
                .iter()
                .map(|(key, val)| format!("{} => {val}", ruby_string(key)))
                .collect();
            body.push(String::new());
            body.push("Lutaml::Context.define_shareable_singleton_method(".into());
            body.push(format!("  self, {}", ruby_symbol(&accessor)));
            body.push(") do".into());
            body.push(format!("  new({{{}}})", args.join(", ")));
            body.push("end".into());
        }
        lines.extend(self.wrap_model(name, &body));
        format!("{}\n", lines.join("\n"))
    }

    fn xml_mapping_for(&self, name: &str) -> Option<&LmlSerializationMapping> {
        self.serialization_entries
            .iter()
            .find(|entry| {
                entry.target == name
                    && serialization_format(entry.mapping.format.as_deref()) == "xml"
            })
            .map(|entry| &entry.mapping)
    }

    fn namespace_constant_for(&self, reference: &str) -> LmlResult<String> {
        let declared = self
            .declared_namespaces
            .iter()
            .find(|namespace| namespace.name.as_deref() == Some(reference))
            .ok_or_else(|| LmlError::invalid(format!("unknown namespace '{reference}'")))?;
        self.namespace_constants
            .get(declared.name.as_deref().unwrap_or(""))
            .cloned()
            .ok_or_else(|| LmlError::invalid(format!("unknown namespace '{reference}'")))
    }

    fn render_xml_block(&self, spec: &ClassSpec) -> LmlResult<Vec<String>> {
        let mut lines = Vec::new();
        if let Some(mapping) = self.xml_mapping_for(&spec.name) {
            if mapping.namespace_ref.is_none() && self.declared_namespaces.len() >= 2 {
                return Err(LmlError::invalid(format!(
                    "mapping xml {}: ambiguous default namespace — {} namespaces in scope ({}); declare one with 'namespace <name>'",
                    spec.name,
                    self.declared_namespaces.len(),
                    self.declared_namespaces
                        .iter()
                        .filter_map(|namespace| namespace.name.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                )));
            }
            lines.push("xml do |m|".into());
            if let Some(element) = &mapping.element_name {
                lines.push(format!("  m.element {}", ruby_string(element)));
            }
            if let Some(reference) = &mapping.namespace_ref {
                lines.push(format!(
                    "  m.namespace {}",
                    self.namespace_constant_for(reference)?
                ));
            }
            if mapping.mixed_content {
                lines.push("  m.mixed_content".into());
            }
            for rule in &mapping.rules {
                match rule.kind.as_deref().unwrap_or("") {
                    "element" | "map" => {
                        let wire = rule.wire.as_deref().unwrap_or_default();
                        let field = rule.field.as_deref().unwrap_or_default();
                        let render_nil = spec.render_nil_map.get(field).copied().unwrap_or(false);
                        if render_nil {
                            lines.push(format!(
                                "  m.map_element {}, to: {}, render_nil: true",
                                ruby_string(wire),
                                ruby_symbol(field)
                            ));
                        } else {
                            lines.push(format!(
                                "  m.map_element {}, to: {}",
                                ruby_string(wire),
                                ruby_symbol(field)
                            ));
                        }
                    }
                    "attribute" => {
                        let wire = rule.wire.as_deref().unwrap_or_default();
                        let field = rule.field.as_deref().unwrap_or_default();
                        lines.push(format!(
                            "  m.map_attribute {}, to: {}",
                            ruby_string(wire),
                            ruby_symbol(field)
                        ));
                    }
                    "content" => {
                        let field = rule.field.as_deref().unwrap_or_default();
                        let render_nil = spec.render_nil_map.get(field).copied().unwrap_or(false);
                        if render_nil {
                            lines.push(format!(
                                "  m.map_content to: {}, render_nil: true",
                                ruby_symbol(field)
                            ));
                        } else {
                            lines.push(format!("  m.map_content to: {}", ruby_symbol(field)));
                        }
                    }
                    "namespace" => {
                        let reference = rule.field.as_deref().unwrap_or_default();
                        lines.push(format!(
                            "  m.namespace {}",
                            self.namespace_constant_for(reference)?
                        ));
                    }
                    _ => {}
                }
            }
            lines.push("end".into());
        } else {
            lines.push("xml do |m|".into());
            lines.push(format!("  m.element {}", ruby_string(&spec.name)));
            if let Some(namespace) = &spec.xml_namespace {
                if let Some(uri) = &namespace.uri {
                    let key = format!("{uri}|{}", namespace.prefix.as_deref().unwrap_or(""));
                    if let Some(constant) = self.inline_namespace_constants.get(&key) {
                        lines.push(format!("  m.namespace {constant}"));
                    }
                }
            }
            for attribute in &spec.attributes {
                let wire = &attribute.name;
                if spec.xml_roles.get(&attribute.name).map(String::as_str) == Some("attribute") {
                    lines.push(format!(
                        "  m.map_attribute {}, to: {}",
                        ruby_string(wire),
                        ruby_symbol(&attribute.name)
                    ));
                } else if spec
                    .render_nil_map
                    .get(&attribute.name)
                    .copied()
                    .unwrap_or(false)
                {
                    lines.push(format!(
                        "  m.map_element {}, to: {}, render_nil: true",
                        ruby_string(wire),
                        ruby_symbol(&attribute.name)
                    ));
                } else {
                    lines.push(format!(
                        "  m.map_element {}, to: {}",
                        ruby_string(wire),
                        ruby_symbol(&attribute.name)
                    ));
                }
            }
            lines.push("end".into());
        }
        Ok(lines)
    }

    fn build_kv_blocks(&self, spec: &ClassSpec) -> Vec<(String, Vec<String>)> {
        if let Some(mapping) = self
            .serialization_entries
            .iter()
            .find(|entry| {
                entry.target == spec.name
                    && serialization_format(entry.mapping.format.as_deref()) == "key_value"
            })
            .map(|entry| &entry.mapping)
        {
            let mut ops = Vec::new();
            for rule in &mapping.rules {
                match rule.kind.as_deref().unwrap_or("map") {
                    "map" => {
                        let wire = rule.wire.as_deref().unwrap_or_default();
                        let field = rule.field.as_deref().unwrap_or_default();
                        ops.push(format!(
                            "m.map {}, to: {}",
                            ruby_string(wire),
                            ruby_symbol(field)
                        ));
                    }
                    "key" => {
                        let field = rule.field.as_deref().unwrap_or_default();
                        ops.push(format!("m.map_key(to_instance: {})", ruby_symbol(field)));
                    }
                    "value" => {
                        let field = rule.field.as_deref().unwrap_or_default();
                        let mode = match rule.mode.as_deref() {
                            Some("as_attribute") => "as_attribute",
                            _ => "to_instance",
                        };
                        ops.push(format!("m.map_value({mode}: {})", ruby_symbol(field)));
                    }
                    _ => {}
                }
            }
            let format = mapping.format.as_deref().unwrap_or("key_value");
            let method = if format == "key_value" {
                "key_value"
            } else {
                format
            };
            return vec![(method.to_string(), ops)];
        }
        if spec.render_nil_map.is_empty() {
            return Vec::new();
        }
        let mut blocks = Vec::new();
        for format in ["yaml", "json"] {
            let mut ops = Vec::new();
            for attribute in &spec.attributes {
                let render_nil = spec.render_nil_map.get(&attribute.name);
                match render_nil {
                    Some(flag) => ops.push(format!(
                        "m.map {}, to: {}, render_nil: {}",
                        ruby_string(&attribute.name),
                        ruby_symbol(&attribute.name),
                        flag
                    )),
                    None => ops.push(format!(
                        "m.map {}, to: {}",
                        ruby_string(&attribute.name),
                        ruby_symbol(&attribute.name)
                    )),
                }
            }
            blocks.push((format.to_string(), ops));
        }
        blocks
    }

    fn render_grammars(&self) -> String {
        let mut lines = vec![
            "# frozen_string_literal: true".to_string(),
            String::new(),
            "require \"lutaml/lml\"".into(),
            String::new(),
        ];
        for grammar in &self.grammars {
            lines.push("Lutaml::Lml::GrammarLens.bind(".into());
            lines.push(format!(
                "  {},",
                ruby_symbol(grammar.name.as_deref().unwrap_or(""))
            ));
            lines.push(format!(
                "  grammar: {},",
                ruby_string(grammar.source.as_deref().unwrap_or(""))
            ));
            lines.push(format!(
                "  entry: {},",
                ruby_string(grammar.root.as_deref().unwrap_or(""))
            ));
            let put = grammar.put_templates();
            lines.push(format!("  put: {},", ruby_literal_put(&put)));
            lines.push(")".into());
        }
        format!("{}\n", lines.join("\n"))
    }

    fn uses_reference_types(&self) -> bool {
        self.classes.values().any(|spec| {
            spec.attributes
                .iter()
                .any(|attr| attr.ty == AttrType::Reference)
        })
    }

    fn wrap_namespace(&self, body: &[String]) -> Vec<String> {
        let mut lines = body.to_vec();
        for segment in self.namespace_path.iter().rev() {
            lines = wrap_module(segment, lines);
        }
        lines
    }

    fn wrap_model(&self, name: &str, body: &[String]) -> Vec<String> {
        let mut parts: Vec<&str> = name.split("::").collect();
        let leaf = parts.pop().unwrap_or(name);
        let mut lines = vec![format!("class {leaf} < Lutaml::Model::Serializable")];
        lines.extend(indent(body));
        lines.push("end".into());
        for part in parts.iter().rev() {
            lines = wrap_module(part, lines);
        }
        self.wrap_namespace(&lines)
    }
}

fn wrap_module(name: &str, lines: Vec<String>) -> Vec<String> {
    let mut out = vec![format!("module {name}")];
    out.extend(indent(&lines));
    out.push("end".into());
    out
}

fn indent(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            if line.is_empty() {
                String::new()
            } else {
                format!("  {line}")
            }
        })
        .collect()
}

fn collect_document_declarations(
    document: &LmlDocument,
    classes: &mut Vec<LmlUmlClass>,
    data_types: &mut Vec<LmlDataType>,
    enums: &mut Vec<LmlEnum>,
) {
    classes.extend(document.classes.iter().cloned());
    data_types.extend(document.data_types.iter().cloned());
    enums.extend(document.enums.iter().cloned());
    fn collect_package(
        packages: &[LmlPackage],
        classes: &mut Vec<LmlUmlClass>,
        data_types: &mut Vec<LmlDataType>,
        enums: &mut Vec<LmlEnum>,
    ) {
        for package in packages {
            classes.extend(package.classes.iter().cloned());
            data_types.extend(package.data_types.iter().cloned());
            enums.extend(package.enums.iter().cloned());
            collect_package(&package.packages, classes, data_types, enums);
        }
    }
    collect_package(&document.packages, classes, data_types, enums);
}

fn render_shell(name: &str) -> Vec<String> {
    let mut parts: Vec<&str> = name.split("::").collect();
    let leaf = parts.pop().unwrap_or(name);
    let mut lines = vec![
        format!("class {leaf} < Lutaml::Model::Serializable"),
        "end".into(),
    ];
    for part in parts.iter().rev() {
        lines = wrap_module(part, lines);
    }
    lines.push(String::new());
    lines
}

fn render_attribute(attribute: &AttributeSpec) -> String {
    let mut parts = vec![
        format!("attribute {}", ruby_symbol(&attribute.name)),
        render_type(&attribute.ty),
    ];
    for (key, value) in &attribute.options {
        let rendered = match (key.as_str(), value) {
            ("collection", Some(value)) => value.clone(),
            (_, Some(value)) => ruby_string(value),
            (_, None) => "nil".into(),
        };
        parts.push(format!("{key}: {rendered}"));
    }
    parts.join(", ")
}

fn render_type(ty: &AttrType) -> String {
    match ty {
        AttrType::Primitive(name) => ruby_symbol(name),
        AttrType::Model(name) => name.clone(),
        AttrType::Reference => "Lutaml::Lml::Types::Reference".into(),
    }
}

fn serialization_format(format: Option<&str>) -> &str {
    match format.unwrap_or("") {
        "yaml" | "json" | "toml" => "key_value",
        other => other,
    }
}

fn is_primitive_type(raw_type: &str) -> bool {
    matches!(
        raw_type,
        "String"
            | "string"
            | "Integer"
            | "integer"
            | "Boolean"
            | "boolean"
            | "Float"
            | "float"
            | "Date"
            | "date_time"
            | "DateTime"
            | "Time"
            | "Uri"
    )
}

fn resolve_type_meta(raw_type: &str, available: &BTreeSet<String>) -> Option<AttrType> {
    if is_primitive_type(raw_type) {
        let primitive = match raw_type {
            "String" | "string" | "Uri" => "string",
            "Integer" | "integer" => "integer",
            "Boolean" | "boolean" => "boolean",
            "Float" | "float" => "float",
            "Date" => "date",
            "date_time" | "DateTime" => "date_time",
            "Time" => "time",
            _ => "string",
        };
        return Some(AttrType::Primitive(primitive.into()));
    }
    if raw_type.starts_with("reference:(") {
        return Some(AttrType::Reference);
    }
    if available.contains(raw_type) {
        return Some(AttrType::Model(raw_type.to_string()));
    }
    None
}

fn declared_render_nil(attribute: &LmlAttribute) -> Option<bool> {
    attribute
        .properties
        .iter()
        .find(|property| property.name_str() == "render_nil")
        .map(|property| match property.value.as_ref() {
            Some(value) => {
                matches!(value.as_value(), serde_json::Value::Bool(true))
                    || value.as_str() == Some("true")
            }
            None => false,
        })
}

/// `None` when no `default` property is declared, `Some(None)` for an
/// explicit null default, and `Some(Some(value))` for a concrete default.
fn declared_default(attribute: &LmlAttribute) -> Option<Option<String>> {
    let property = attribute
        .properties
        .iter()
        .find(|property| property.name_str() == "default")?;
    Some(property.value.as_ref().and_then(literal_text))
}

fn literal_text(literal: &LmlLiteral) -> Option<String> {
    match literal.as_value() {
        serde_json::Value::Null => None,
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        other => Some(other.to_string()),
    }
}

fn build_options(attribute: &LmlAttribute) -> LmlResult<Vec<(String, Option<String>)>> {
    let declared = declared_default(attribute);
    let mut options: Vec<(String, Option<String>)> = Vec::new();
    fn set(options: &mut Vec<(String, Option<String>)>, key: &str, value: Option<String>) {
        if let Some(slot) = options.iter_mut().find(|(existing, _)| existing == key) {
            slot.1 = value;
        } else {
            options.push((key.to_string(), value));
        }
    }
    if let Some(definition) = &attribute.definition {
        set(&mut options, "desc", Some(definition.clone()));
    }
    let Some(cardinality) = &attribute.cardinality else {
        set(
            &mut options,
            "default",
            declared.as_ref().and_then(Clone::clone),
        );
        return Ok(options);
    };
    let min = parse_cardinality_value(cardinality.min.as_deref())?;
    let max = parse_cardinality_value(cardinality.max.as_deref())?;
    let collection = max.is_some_and(|value| value > 1.0 || value == f64::INFINITY)
        || (max.is_none() && min.is_some_and(|value| value > 1.0));
    if collection {
        set(&mut options, "collection", Some("true".into()));
    } else if min == Some(0.0) {
        set(&mut options, "default", None);
    }
    if let Some(value) = &declared {
        set(&mut options, "default", value.clone());
    }
    Ok(options)
}

fn parse_cardinality_value(value: Option<&str>) -> LmlResult<Option<f64>> {
    let Some(value) = value else {
        return Ok(None);
    };
    if matches!(value, "*" | "n" | "N" | "unbounded") {
        return Ok(Some(f64::INFINITY));
    }
    if value.chars().all(|c| c.is_ascii_digit()) && !value.is_empty() {
        return Ok(value.parse::<f64>().ok());
    }
    Err(LmlError::validation(format!(
        "Unrecognized cardinality token: {:?}",
        value
    )))
}

fn normalize_namespace(namespace: &str) -> LmlResult<Vec<String>> {
    let trimmed = namespace.trim_start_matches("::");
    if trimmed.is_empty() {
        return Err(LmlError::invalid(
            "namespace must be a named Module or constant path",
        ));
    }
    let parts: Vec<String> = trimmed.split("::").map(str::to_string).collect();
    for part in &parts {
        let mut chars = part.chars();
        let valid = chars.next().is_some_and(|first| first.is_ascii_uppercase())
            && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
        if !valid {
            return Err(LmlError::invalid(
                "namespace must be a named Module or constant path",
            ));
        }
    }
    Ok(parts)
}

fn is_constant_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_uppercase())
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// Ruby `Lutaml::Model::Utils.snake_case`.
///
/// Mirrors the Ruby algorithm without look-ahead regex support: `::` becomes
/// `/`, each uppercase run matching `([A-Z][A-Z]*)(?=[A-Z][a-z])` and each
/// `([a-z\d])(?=[A-Z])` boundary receives `_`, `-` becomes `_`, and the
/// result is lowercased.
pub fn snake_case(input: &str) -> String {
    let normalized = input.replace('.', "_");
    if !normalized
        .chars()
        .any(|ch| ch.is_ascii_uppercase() || ch == '-' || normalized.contains("::"))
    {
        return normalized;
    }
    let slashes: Vec<char> = normalized.replace("::", "/").chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < slashes.len() {
        let ch = slashes[i];
        if ch.is_ascii_uppercase() {
            let mut run = i;
            while run < slashes.len() && slashes[run].is_ascii_uppercase() {
                run += 1;
            }
            // Greedy `[A-Z][A-Z]*` backtracking for the look-ahead
            // `(?=[A-Z][a-z])`: the largest prefix whose following two
            // characters are `Upper lower`.
            let mut matched_end = None;
            for end in (i + 1..=run).rev() {
                if end + 1 < slashes.len()
                    && slashes[end].is_ascii_uppercase()
                    && slashes[end + 1].is_ascii_lowercase()
                {
                    matched_end = Some(end);
                    break;
                }
            }
            if let Some(end) = matched_end {
                out.extend(&slashes[i..end]);
                out.push('_');
                i = end;
                continue;
            }
            out.push(ch);
            i += 1;
            continue;
        }
        if (ch.is_ascii_lowercase() || ch.is_ascii_digit())
            && slashes
                .get(i + 1)
                .is_some_and(|next| next.is_ascii_uppercase())
        {
            out.push(ch);
            out.push('_');
            i += 1;
            continue;
        }
        out.push(ch);
        i += 1;
    }
    out.replace('-', "_").to_lowercase()
}

fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from_parts: Vec<Component> = from.components().collect();
    let to_parts: Vec<Component> = to.components().collect();
    let common = from_parts
        .iter()
        .zip(&to_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut result = PathBuf::new();
    for _ in common..from_parts.len() {
        result.push("..");
    }
    for part in &to_parts[common..] {
        result.push(part.as_os_str());
    }
    result
}

// ---- Ruby literal rendering ------------------------------------------------

fn ruby_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '#' => out.push_str("\\#"),
            '\0' => out.push_str("\\0"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn ruby_symbol(name: &str) -> String {
    let mut chars = name.chars();
    let simple = chars
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
    if simple {
        format!(":{name}")
    } else {
        format!(":{}", ruby_string(name))
    }
}

fn ruby_literal_array_strings(values: &[String]) -> String {
    let rendered: Vec<String> = values.iter().map(|value| ruby_string(value)).collect();
    format!("[{}]", rendered.join(", "))
}

fn ruby_literal_string(value: Option<&str>) -> String {
    match value {
        Some(value) => ruby_string(value),
        None => "nil".into(),
    }
}

fn ruby_literal_put(put: &[(String, String)]) -> String {
    let pairs: Vec<String> = put
        .iter()
        .map(|(key, value)| format!("{} => {}", ruby_string(key), ruby_string(value)))
        .collect();
    format!("{{{}}}", pairs.join(", "))
}

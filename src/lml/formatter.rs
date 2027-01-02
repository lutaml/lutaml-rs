//! The canonical LML formatter (`Lutaml::Formatter::Canonical` port).
//!
//! Deterministic rendering of the native document graph, with the same
//! quoting rules, layout algorithm, numeric expansion, and block ordering as
//! the Ruby implementation. Canonicalization is a formatting operation: the
//! output re-parses to the same document graph and is a fixed point.

use super::document::*;

/// Quote a scalar: bare only for a run of `[A-Za-z0-9_]` (the grammar's word
/// rule), double quotes with the two RS 3001 escapes otherwise.
pub fn quote_scalar(scalar: &str) -> String {
    if is_bare_word(scalar) {
        scalar.to_string()
    } else {
        quote_always(scalar)
    }
}

/// Double-quoted form even when the scalar is a bare word.
pub fn quote_always(scalar: &str) -> String {
    let escaped = scalar.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

pub fn is_bare_word(scalar: &str) -> bool {
    !scalar.is_empty()
        && scalar
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Ruby `Canonical#bare_name?`: attribute names allow the grammar's
/// `namechar` set (`/` and `+` included), unlike the scalar `word` rule.
fn is_bare_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '+'))
}

/// Ruby `Canonical#include_path`: bare when the grammar's `path_run`
/// accepts it (no whitespace, quotes or braces), otherwise quoted.
fn include_path(path: &str) -> String {
    let bare = !path.is_empty()
        && !path
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\'' | '{' | '}'));
    if bare {
        path.to_string()
    } else {
        quote_always(path)
    }
}

/// Ruby `Quoting.number_scalar`: `Float#to_s` may use exponent notation,
/// which LML has no literal for; expand it to a plain decimal.
pub fn number_scalar(number: &str, is_float: bool) -> String {
    if !is_float {
        return number.to_string();
    }
    let value = match number.parse::<f64>() {
        Ok(value) if value.is_finite() => value,
        _ => return number.to_string(),
    };
    let text = crate::values::float_wire(value);
    expand_exponent(&text).unwrap_or(text)
}

fn expand_exponent(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut pos = 0;
    let negative = bytes.first() == Some(&b'-');
    if negative || bytes.first() == Some(&b'+') {
        pos += 1;
    }
    let integer_start = pos;
    while pos < bytes.len() && bytes[pos].is_ascii_digit() {
        pos += 1;
    }
    if pos == integer_start {
        return None;
    }
    let integer = &text[integer_start..pos];
    let mut fraction = "";
    if pos < bytes.len() && bytes[pos] == b'.' {
        pos += 1;
        let start = pos;
        while pos < bytes.len() && bytes[pos].is_ascii_digit() {
            pos += 1;
        }
        fraction = &text[start..pos];
    }
    if pos >= bytes.len() || !matches!(bytes[pos], b'e' | b'E') {
        return None;
    }
    pos += 1;
    let exponent: i32 = text[pos..].parse().ok()?;
    let digits = format!("{integer}{fraction}");
    let point = integer.len() as i32 + exponent;
    let sign = if negative { "-" } else { "" };
    let plain = if point <= 0 {
        format!("0.{}{}", "0".repeat((-point) as usize), digits)
    } else if point as usize >= digits.len() {
        format!("{}{}.0", digits, "0".repeat(point as usize - digits.len()))
    } else {
        let split = point as usize;
        format!("{}.{}", &digits[..split], &digits[split..])
    };
    Some(format!("{sign}{plain}"))
}

/// Render a document graph to canonical LML text.
pub fn format_canonical(document: &LmlDocument) -> String {
    CanonicalFormatter::new(document).render()
}

pub struct CanonicalFormatter<'a> {
    document: &'a LmlDocument,
    lines: Vec<String>,
    level: usize,
    bodies: Vec<usize>,
}

impl<'a> CanonicalFormatter<'a> {
    pub fn new(document: &'a LmlDocument) -> Self {
        Self {
            document,
            lines: Vec::new(),
            level: 0,
            bodies: Vec::new(),
        }
    }

    pub fn render(mut self) -> String {
        self.render_document();
        self.trim_trailing_blanks();
        if self.lines.is_empty() {
            return String::new();
        }
        format!("{}\n", self.lines.join("\n"))
    }

    // ---- layout primitives ----

    fn line(&mut self, text: impl AsRef<str>) {
        let indent = "  ".repeat(self.level);
        self.lines.push(format!("{indent}{}", text.as_ref()));
    }

    fn blank_line(&mut self) {
        if !self.lines.is_empty() && self.lines.last().map(String::as_str) != Some("") {
            self.lines.push(String::new());
        }
    }

    fn trim_trailing_blanks(&mut self) {
        while self.lines.last().map(String::as_str) == Some("") {
            self.lines.pop();
        }
    }

    fn render_block(&mut self, header: impl AsRef<str>, body: impl FnOnce(&mut Self)) {
        self.line(format!("{} {{", header.as_ref()));
        self.level += 1;
        self.bodies.push(self.lines.len());
        body(self);
        self.bodies.pop();
        self.level -= 1;
        self.trim_trailing_blanks();
        self.line("}");
    }

    fn member(&mut self, body: impl FnOnce(&mut Self)) {
        if !self.bodies.is_empty() && self.lines.len() > *self.bodies.last().unwrap() {
            self.blank_line();
        }
        body(self);
    }

    fn top(&mut self, body: impl FnOnce(&mut Self)) {
        let needs_blank = match self.bodies.last() {
            None => !self.lines.is_empty(),
            Some(body_start) => self.lines.len() > *body_start,
        };
        if needs_blank {
            self.blank_line();
        }
        body(self);
    }

    // ---- document ----

    fn render_document(&mut self) {
        let doc = self.document;
        if let Some(version) = &doc.lml_version {
            if !version.is_empty() {
                self.line(format!("lml {}", quote_always(version)));
                self.blank_line();
            }
        }
        for path in &doc.requires {
            self.line(format!("require {}", quote_always(path)));
        }
        if !doc.requires.is_empty() {
            self.blank_line();
        }
        for path in &doc.include_paths {
            self.line(format!("include {}", include_path(path)));
        }
        if !doc.include_paths.is_empty() {
            self.blank_line();
        }
        for comment in &doc.comments {
            self.top(|f| f.render_comment(comment));
        }
        self.render_scope();
        if let Some(instance) = &doc.instance {
            let instance = instance.clone();
            self.top(|f| f.render_instance(&instance, ""));
        }
        if let Some(collection) = &doc.instances {
            let collection = collection.clone();
            self.top(|f| f.render_instance_collection(&collection));
        }
        self.render_views();
        self.render_grammars();
    }

    fn render_scope(&mut self) {
        let doc = self.document;
        let name = doc.name.as_deref().unwrap_or("");
        if name.is_empty() {
            self.render_model_members();
            return;
        }
        let header = format!("models {}{}", quote_scalar(name), self.version_suffix());
        self.top(move |f| {
            f.render_block(&header, |f| f.render_model_members());
        });
    }

    fn version_suffix(&self) -> String {
        let doc = self.document;
        let name = doc.name.as_deref().unwrap_or("");
        match doc.version_for(name) {
            Some(version) => format!(" version {}", quote_always(version)),
            None => String::new(),
        }
    }

    fn render_model_members(&mut self) {
        let doc = self.document;
        for (attribute, value) in [
            ("title", &doc.title),
            ("caption", &doc.caption),
            ("fontname", &doc.fontname),
        ] {
            if let Some(value) = value {
                if !value.is_empty() {
                    let text = format!("{attribute} {}", quote_always(value));
                    self.top(|f| f.line(&text));
                }
            }
        }
        let doc = self.document;
        for namespace in &doc.namespaces {
            let namespace = namespace.clone();
            self.top(|f| f.render_namespace(&namespace));
        }
        for package in &doc.packages {
            let package = package.clone();
            self.top(|f| f.render_package(&package));
        }
        for class in &doc.classes {
            let class = class.clone();
            self.top(|f| f.render_class(&class));
        }
        for enumeration in &doc.enums {
            let enumeration = enumeration.clone();
            self.top(|f| f.render_enum(&enumeration));
        }
        for data_type in &doc.data_types {
            let data_type = data_type.clone();
            self.top(|f| f.render_data_type(&data_type));
        }
        for primitive in &doc.primitives {
            let primitive = primitive.clone();
            self.top(|f| f.render_primitive(&primitive));
        }
        for mapping in &doc.serialization_mappings {
            let mapping = mapping.clone();
            self.top(|f| f.render_mapping(&mapping, true));
        }
        for association in &doc.associations {
            let association = association.clone();
            self.top(|f| f.render_association(&association));
        }
        for diagram in &doc.diagrams {
            let diagram = diagram.clone();
            self.top(|f| f.render_diagram(&diagram));
        }
    }

    fn render_views(&mut self) {
        let doc = self.document;
        let show = doc.show_filter.as_ref();
        let hide = doc.hide_filter.as_ref();
        if doc.view_imports.is_empty() && show.is_none() && hide.is_none() {
            return;
        }
        let title = format!("view {}", quote_scalar(doc.name.as_deref().unwrap_or("")));
        let imports = doc.view_imports.clone();
        let show = show.cloned();
        let hide = hide.cloned();
        self.top(move |f| {
            f.render_block(&title, |f| {
                for entry in &imports {
                    let text = format!(
                        "import {}",
                        quote_always(entry.path.as_deref().unwrap_or(""))
                    );
                    f.member(|f| f.line(&text));
                }
                if let Some(show) = &show {
                    let text = format!("show {}", show.entity_names.join(", "));
                    f.member(|f| f.line(&text));
                }
                if let Some(hide) = &hide {
                    let text = format!("hide {}", hide.entity_names.join(", "));
                    f.member(|f| f.line(&text));
                }
            });
        });
    }

    fn render_grammars(&mut self) {
        let grammars = self.document.grammars.clone();
        for grammar in &grammars {
            let grammar = grammar.clone();
            self.top(move |f| {
                let header = format!(
                    "grammar {}",
                    quote_scalar(grammar.name.as_deref().unwrap_or(""))
                );
                f.render_block(&header, |f| {
                    if let Some(source) = &grammar.source {
                        if !source.is_empty() {
                            f.line(format!("source {}", quote_always(source)));
                        }
                    }
                    if let Some(root) = &grammar.root {
                        if !root.is_empty() {
                            f.line(format!("root {}", quote_scalar(root)));
                        }
                    }
                    for entry in &grammar.rule {
                        f.line(format!("rule {entry}"));
                    }
                    for entry in &grammar.put {
                        f.line(format!("put {entry}"));
                    }
                    for (key, value) in grammar.bounds.grammar_entries() {
                        f.line(format!("{key} {value}"));
                    }
                });
            });
        }
    }

    // ---- declarations ----

    fn render_namespace(&mut self, namespace: &LmlNamespace) {
        let header = format!("namespace {}", namespace.name.as_deref().unwrap_or(""));
        self.render_block(&header, |f| {
            if let Some(uri) = &namespace.uri {
                f.line(format!("uri {}", quote_scalar(uri)));
            }
            if let Some(prefix) = &namespace.prefix {
                f.line(format!("prefix {}", quote_scalar(prefix)));
            }
        });
    }

    fn render_package(&mut self, package: &LmlPackage) {
        let header = format!(
            "{}package {}",
            declaration_visibility(&package.visibility),
            package.name.as_deref().unwrap_or("")
        );
        self.render_block(&header, |f| {
            for class in &package.classes {
                let class = class.clone();
                f.member(|f| f.render_class(&class));
            }
            for enumeration in &package.enums {
                let enumeration = enumeration.clone();
                f.member(|f| f.render_enum(&enumeration));
            }
            for data_type in &package.data_types {
                let data_type = data_type.clone();
                f.member(|f| f.render_data_type(&data_type));
            }
            for nested in &package.packages {
                let nested = nested.clone();
                f.member(|f| f.render_package(&nested));
            }
        });
    }

    fn render_class(&mut self, class: &LmlUmlClass) {
        let header = class_header(class);
        self.render_block(&header, |f| {
            for comment in &class.comments {
                let comment = comment.clone();
                f.member(|f| f.render_comment(&comment));
            }
            if definition_present(class.definition.as_deref()) {
                let definition = class.definition.clone();
                f.member(|f| f.render_definition(definition.as_deref(), false));
            }
            if let Some(namespace) = &class.xml_namespace {
                if namespace.uri.is_some() {
                    let namespace = namespace.clone();
                    f.member(|f| f.render_class_namespace(&namespace));
                }
            }
            for attribute in &class.attributes {
                let attribute = attribute.clone();
                f.member(|f| f.render_attribute(&attribute));
            }
            for operation in &class.operations {
                let operation = operation.clone();
                f.member(|f| f.render_operation(&operation));
            }
            for field in &class.derived_fields {
                let text = format!(
                    "derive {}: {}",
                    field.name.as_deref().unwrap_or(""),
                    field.r#type.as_deref().unwrap_or("")
                );
                f.member(|f| f.line(&text));
            }
            for string_format in &class.string_formats {
                let string_format = string_format.clone();
                f.member(|f| f.render_string_format(&string_format));
            }
            for mapping in &class.serialization_mappings {
                let mapping = mapping.clone();
                f.member(|f| f.render_mapping(&mapping, false));
            }
        });
    }

    fn render_class_namespace(&mut self, namespace: &LmlNamespace) {
        let mut text = format!(
            "namespace {}",
            quote_always(namespace.uri.as_deref().unwrap_or(""))
        );
        if let Some(prefix) = &namespace.prefix {
            text.push_str(&format!(" prefix {}", quote_always(prefix)));
        }
        self.line(text);
    }

    fn render_enum(&mut self, enumeration: &LmlEnum) {
        let header = format!(
            "{}enum {}{}",
            declaration_visibility(&enumeration.visibility),
            enumeration.name.as_deref().unwrap_or(""),
            stereotype_suffix(&enumeration.stereotype)
        );
        self.render_block(&header, |f| {
            if definition_present(enumeration.definition.as_deref()) {
                let definition = enumeration.definition.clone();
                f.member(|f| f.render_definition(definition.as_deref(), false));
            }
            if enumeration.is_abstract {
                f.member(|f| f.line("abstract true"));
            }
            if !enumeration.member_fields.is_empty() {
                let fields = enumeration.member_fields.clone();
                f.member(|f| f.render_member_fields(&fields));
            }
            if enumeration.from_table_name.is_some() {
                let enumeration = enumeration.clone();
                f.member(|f| f.render_from_table(&enumeration));
            }
            for attribute in &enumeration.attributes {
                let attribute = attribute.clone();
                f.member(|f| f.render_enum_member(&attribute));
            }
        });
    }

    fn render_member_fields(&mut self, fields: &[LmlMemberField]) {
        self.render_block("member_fields", |f| {
            for field in fields {
                f.line(format!(
                    "{} {}",
                    field.name.as_deref().unwrap_or(""),
                    field.r#type.as_deref().unwrap_or("")
                ));
            }
        });
    }

    fn render_from_table(&mut self, enumeration: &LmlEnum) {
        let header = format!(
            "from_table {}",
            quote_scalar(enumeration.from_table_name.as_deref().unwrap_or(""))
        );
        match enumeration.from_table_artifact.as_deref() {
            None | Some("") => self.line(header),
            Some(artifact) => {
                let artifact = artifact.to_string();
                self.render_block(&header, move |f| {
                    f.line(format!("artifact {}", quote_scalar(&artifact)));
                });
            }
        }
    }

    fn render_enum_member(&mut self, value: &LmlAttribute) {
        if attribute_member(value) {
            self.render_attribute(value);
            return;
        }
        let description = value
            .attributes
            .iter()
            .find(|attribute| attribute.name_str() == "description");
        let payload =
            description.is_some() || !value.properties.is_empty() || !value.instances.is_empty();
        if !payload {
            self.line(format!("value {}", quote_scalar(value.name_str())));
            return;
        }
        let header = format!("value {}", quote_scalar(value.name_str()));
        let description = description.cloned();
        let properties = value.properties.clone();
        let instances = value.instances.clone();
        self.render_block(&header, |f| {
            if let Some(description) = &description {
                let definition = description.r#type.clone();
                f.member(|f| f.render_definition(definition.as_deref(), false));
            }
            for property in &properties {
                let text = format!(
                    "{} = {}",
                    property.name_str(),
                    f.render_literal(property.value.as_ref())
                );
                f.member(|f| f.line(&text));
            }
            for instance in &instances {
                let instance = instance.clone();
                f.member(|f| f.render_instance(&instance, ""));
            }
        });
    }

    fn render_data_type(&mut self, data_type: &LmlDataType) {
        let header = format!(
            "{}data_type {}{}",
            declaration_visibility(&data_type.visibility),
            data_type.name.as_deref().unwrap_or(""),
            stereotype_suffix(&data_type.stereotype)
        );
        self.render_block(&header, |f| {
            if definition_present(data_type.definition.as_deref()) {
                let definition = data_type.definition.clone();
                f.member(|f| f.render_definition(definition.as_deref(), false));
            }
            for attribute in &data_type.attributes {
                let attribute = attribute.clone();
                f.member(|f| f.render_attribute(&attribute));
            }
        });
    }

    fn render_primitive(&mut self, primitive: &LmlPrimitiveType) {
        self.line(format!(
            "{}primitive {}",
            declaration_visibility(&primitive.visibility),
            primitive.name.as_deref().unwrap_or("")
        ));
    }

    fn render_mapping(&mut self, mapping: &LmlSerializationMapping, with_target: bool) {
        let target = if with_target {
            match mapping.target.as_deref() {
                Some(target) if !target.is_empty() => format!(" {target}"),
                _ => String::new(),
            }
        } else {
            String::new()
        };
        let header = format!(
            "mapping {}{}",
            mapping.format.as_deref().unwrap_or(""),
            target
        );
        self.render_block(&header, |f| {
            if let Some(element) = &mapping.element_name {
                f.line(format!("element {}", quote_always(element)));
            }
            if let Some(namespace) = &mapping.namespace_ref {
                f.line(format!("namespace {namespace}"));
            }
            if mapping.mixed_content {
                f.line("mixed_content");
            }
            for rule in &mapping.rules {
                if let Some(text) = mapping_rule(rule) {
                    f.line(text);
                }
            }
        });
    }

    fn render_association(&mut self, association: &LmlAssociation) {
        let name = match association.name.as_deref() {
            Some(name) if !name.is_empty() => format!(" {name}"),
            _ => String::new(),
        };
        let header = format!("association{name}");
        self.render_block(&header, |f| {
            if let Some(owner_type) = &association.owner_end_type {
                let text = format!("owner_type {owner_type}");
                f.member(|f| f.line(&text));
            }
            if let Some(member_type) = &association.member_end_type {
                let text = format!("member_type {member_type}");
                f.member(|f| f.line(&text));
            }
            if association.owner_end.is_some() {
                let text = association_end(
                    "owner",
                    association.owner_end.as_deref(),
                    association.owner_end_attribute_name.as_deref(),
                    association.owner_end_cardinality.as_ref(),
                );
                f.member(|f| f.line(&text));
            }
            if association.member_end.is_some() {
                let text = association_end(
                    "member",
                    association.member_end.as_deref(),
                    association.member_end_attribute_name.as_deref(),
                    association.member_end_cardinality.as_ref(),
                );
                f.member(|f| f.line(&text));
            }
        });
    }

    fn render_diagram(&mut self, diagram: &LmlDiagram) {
        let name = diagram.name.as_deref().unwrap_or("");
        if name.is_empty() {
            return;
        }
        let header = format!("diagram {name}");
        self.render_block(&header, |f| {
            if definition_present(diagram.definition.as_deref()) {
                let definition = diagram.definition.clone();
                f.member(|f| f.render_definition(definition.as_deref(), false));
            }
        });
    }

    // ---- attributes ----

    fn render_attribute(&mut self, attribute: &LmlAttribute) {
        let name = attribute.name_str();
        if name.is_empty() {
            return;
        }
        if attribute.xml_role.is_some() && attribute_block_options(attribute) {
            self.render_attribute_block(attribute);
            return;
        }
        if terse_attribute(attribute) {
            self.line(format!(
                "attribute {}, {}",
                name,
                attribute.r#type.as_deref().unwrap_or("")
            ));
        } else if naked_attribute(attribute) {
            let text = format!(
                "{}{}",
                visibility_symbol(&attribute.visibility),
                attribute_name_text(name)
            );
            self.line(text);
        } else if bare_attribute(attribute) {
            self.render_bare_attribute(attribute);
        } else {
            self.render_attribute_block(attribute);
        }
    }

    fn render_bare_attribute(&mut self, attribute: &LmlAttribute) {
        let mut header = format!(
            "{}{}",
            visibility_symbol(&attribute.visibility),
            attribute_name_text(attribute.name_str())
        );
        let kind = attribute_type_text(attribute);
        if !kind.is_empty() {
            header.push_str(&format!(": {kind}"));
        }
        if let Some(cardinality) = attribute_cardinality(attribute) {
            header.push_str(&format!(" [{cardinality}]"));
        }
        if let Some(role) = &attribute.xml_role {
            header.push_str(&format!(" as :{role}"));
        }
        if definition_present(attribute.definition.as_deref()) {
            let definition = attribute.definition.clone();
            self.render_block(&header, move |f| {
                f.render_definition(definition.as_deref(), false);
            });
        } else {
            self.line(header);
        }
    }

    fn render_attribute_block(&mut self, attribute: &LmlAttribute) {
        let mut header = format!("attribute {}", attribute_name_text(attribute.name_str()));
        if let Some(role) = &attribute.xml_role {
            header.push_str(&format!(" as :{role}"));
        }
        self.render_block(&header, |f| {
            if let Some(kind) = &attribute.r#type {
                if !kind.is_empty() {
                    f.line(format!("type {kind}"));
                }
            }
            if let Some(cardinality) = attribute_cardinality(attribute) {
                f.line(format!("cardinality {cardinality}"));
            }
            if !attribute.value_set.is_empty() {
                let values = attribute
                    .value_set
                    .iter()
                    .map(|value| quote_scalar(value))
                    .collect::<Vec<_>>()
                    .join(", ");
                f.line(format!("values {{ {values} }}"));
            }
            if let Some(default) = &attribute.default {
                f.line(format!(
                    "default {}",
                    render_data_value(&LmlLiteral::string(default.clone()))
                ));
            }
            let mut defaults = Vec::new();
            let mut others = Vec::new();
            for property in &attribute.properties {
                if property.name_str() == "default" {
                    defaults.push(property.clone());
                } else {
                    others.push(property.clone());
                }
            }
            for property in &defaults {
                let text = property_line(property);
                f.line(&text);
            }
            if let Some(pattern) = &attribute.pattern {
                f.line(format!("pattern /{pattern}/"));
            }
            others.sort_by(|a, b| a.name_str().cmp(b.name_str()));
            for property in &others {
                let text = property_line(property);
                f.line(&text);
            }
        });
    }

    fn render_operation(&mut self, operation: &LmlOperation) {
        let parameters = operation
            .owned_parameter
            .iter()
            .map(operation_parameter)
            .collect::<Vec<_>>()
            .join(", ");
        let mut text = format!(
            "{}{}({})",
            visibility_symbol(&operation.visibility),
            operation.name.as_deref().unwrap_or(""),
            parameters
        );
        if let Some(return_type) = &operation.return_type {
            if !return_type.is_empty() {
                text.push_str(&format!(": {return_type}"));
            }
        }
        if let Some(cardinality) = &operation.return_cardinality {
            text.push_str(&format!("[{}]", cardinality_token(cardinality)));
        }
        if !operation.stereotype.is_empty() {
            text.push_str(&format!(" {{ {} }}", operation.stereotype.join(", ")));
        }
        self.line(text);
    }

    fn render_string_format(&mut self, format: &LmlStringFormat) {
        let header = format!(
            "string_format {}",
            quote_scalar(format.format.as_deref().unwrap_or(""))
        );
        self.render_block(&header, |f| {
            if let Some(artifact) = &format.artifact {
                f.line(format!("artifact {}", quote_scalar(artifact)));
            }
            if let Some(root) = &format.root {
                f.line(format!("root {}", quote_scalar(root)));
            }
        });
    }

    // ---- instances ----

    fn render_instance_collection(&mut self, collection: &LmlInstanceCollection) {
        let name = match collection.name.as_deref() {
            Some(name) if !name.is_empty() => format!(" {}", quote_scalar(name)),
            _ => String::new(),
        };
        let header = format!("instances{name}");
        self.render_block(&header, |f| {
            for import in &collection.imports {
                let import = import.clone();
                f.member(|f| f.render_import(&import));
            }
            for collection in &collection.collections {
                let collection = collection.clone();
                f.member(|f| f.render_collection_decl(&collection));
            }
            for export in &collection.exports {
                let export = export.clone();
                f.member(|f| f.render_export(&export));
            }
            for instance in &collection.instances {
                let instance = instance.clone();
                f.member(|f| f.render_instance(&instance, ""));
            }
        });
    }

    fn render_import(&mut self, entry: &LmlInstancesImport) {
        let format_type = entry.format_type.clone().unwrap_or_default();
        let file = entry.file.clone().unwrap_or_default();
        let attributes = entry.attributes.clone();
        self.render_block("import", move |f| {
            let header = format!("{format_type} {}", quote_always(&file));
            f.member(move |f| {
                f.render_block(&header, |f| {
                    for attribute in &attributes {
                        let attribute = attribute.clone();
                        f.member(|f| f.render_instance_attribute(&attribute));
                    }
                });
            });
        });
    }

    fn render_export(&mut self, entry: &LmlInstancesExport) {
        let format_type = entry.format_type.clone().unwrap_or_default();
        let attributes = entry.attributes.clone();
        self.render_block("export", move |f| {
            let header = format!("format {format_type}");
            f.member(move |f| {
                f.render_block(&header, |f| {
                    for attribute in &attributes {
                        let attribute = attribute.clone();
                        f.member(|f| f.render_instance_attribute(&attribute));
                    }
                });
            });
        });
    }

    fn render_collection_decl(&mut self, collection: &LmlCollection) {
        let header = format!(
            "collection {}",
            quote_always(collection.name.as_deref().unwrap_or(""))
        );
        self.render_block(&header, |f| {
            if !collection.includes.is_empty() {
                let values = collection
                    .includes
                    .iter()
                    .map(|value| quote_always(value))
                    .collect::<Vec<_>>()
                    .join(", ");
                f.member(|f| f.line(format!("includes [{values}]")));
            }
            if collection.validations.is_empty() {
                return;
            }
            let validations = collection.validations.clone();
            f.member(move |f| {
                f.render_block("validation", |f| {
                    for condition in &validations {
                        f.line(format!("condition {}", quote_always(condition)));
                    }
                });
            });
        });
    }

    fn render_instance(&mut self, instance: &LmlInstance, prefix: &str) {
        let header = format!("{prefix}{}", instance_header(instance));
        self.render_block(&header, |f| {
            if let Some(isa) = &instance.isa {
                if !isa.is_empty() {
                    f.member(|f| f.line(format!("isa {}", quote_scalar(isa))));
                }
            }
            if !instance.template.is_empty() {
                let template = instance.template.clone();
                f.member(|f| f.render_template(&template));
            } else {
                for attribute in &instance.attributes {
                    let attribute = attribute.clone();
                    f.member(|f| f.render_instance_attribute(&attribute));
                }
            }
            if let Some(nested) = &instance.instance {
                let nested = (**nested).clone();
                f.member(|f| f.render_instance(&nested, ""));
            }
        });
    }

    fn render_instance_attribute(&mut self, attribute: &LmlAttribute) {
        let name = attribute.name_str();
        if name.is_empty() {
            if definition_present(attribute.definition.as_deref()) {
                let definition = attribute.definition.clone();
                self.render_definition(definition.as_deref(), true);
            }
            return;
        }
        if name == "Comment" && attribute.r#type.as_deref().unwrap_or("").is_empty() {
            let text = plain_literal_text(attribute.value.as_ref());
            self.line(format!("# {text}"));
            return;
        }
        if !attribute.instances.is_empty() {
            self.render_instance_values(attribute);
        } else {
            let text = format!(
                "{}{}",
                assignment_prefix(attribute),
                render_data_value_opt(attribute.value.as_ref())
            );
            self.line(text);
        }
    }

    fn render_instance_values(&mut self, attribute: &LmlAttribute) {
        let values = &attribute.instances;
        if values.len() == 1 {
            let value = values[0].clone();
            let prefix = assignment_prefix(attribute);
            self.render_instance(&value, &prefix);
            return;
        }
        self.line(format!("{}[", assignment_prefix(attribute)));
        self.level += 1;
        for value in values {
            let value = value.clone();
            self.render_instance(&value, "");
        }
        self.level -= 1;
        self.line("]");
    }

    fn render_template(&mut self, entries: &[LmlAttribute]) {
        self.render_block("template", |f| {
            for entry in entries {
                let entry = entry.clone();
                f.member(|f| f.render_instance_attribute(&entry));
            }
        });
    }

    // ---- definitions and comments ----

    fn render_definition(&mut self, definition: Option<&str>, force_block: bool) {
        let Some(text) = definition else {
            return;
        };
        if text.is_empty() {
            return;
        }
        if force_block || text.contains('\n') {
            self.render_definition_block(text);
        } else {
            self.line(format!("definition {}", quote_always(text)));
        }
    }

    fn render_definition_block(&mut self, text: &str) {
        self.line("definition {");
        self.level += 1;
        for part in text.split('\n') {
            if part.is_empty() {
                self.lines.push(String::new());
            } else {
                self.line(escape_braces(part));
            }
        }
        self.level -= 1;
        self.trim_trailing_blanks();
        self.line("}");
    }

    fn render_comment(&mut self, comment: &str) {
        if comment.contains('\n') {
            self.line(format!("*|{comment}|*"));
        } else if comment.is_empty() {
            self.line("**");
        } else {
            self.line(format!("** {comment}"));
        }
    }

    fn render_literal(&self, literal: Option<&LmlLiteral>) -> String {
        render_data_value_opt(literal)
    }
}

// ---- pure helper functions ----

fn declaration_visibility(visibility: &str) -> String {
    match visibility {
        "private" | "protected" | "package" => format!("{visibility} "),
        _ => String::new(),
    }
}

fn visibility_symbol(visibility: &str) -> &'static str {
    match visibility {
        "private" => "-",
        "protected" => "#",
        "package" => "~",
        _ => "",
    }
}

fn public_visibility(visibility: &str) -> bool {
    visibility.is_empty() || visibility == "public"
}

fn stereotype_suffix(stereotypes: &[String]) -> String {
    match stereotypes.first() {
        Some(stereotype) => format!(" <<{stereotype}>>"),
        None => String::new(),
    }
}

fn class_header(class: &LmlUmlClass) -> String {
    let mut text = format!(
        "{}{}",
        declaration_visibility(&class.visibility),
        class_modifier(class)
    );
    text.push_str(&format!("class {}", class.name_str()));
    if let Some(parent) = class.parent() {
        text.push_str(&format!(" < {parent}"));
    }
    text.push_str(&stereotype_suffix(&class.stereotype));
    text
}

fn class_modifier(class: &LmlUmlClass) -> String {
    match class.modifier.as_deref() {
        Some(modifier) if !modifier.is_empty() => format!("{modifier} "),
        _ => {
            if class.is_abstract {
                "abstract ".into()
            } else {
                String::new()
            }
        }
    }
}

fn definition_present(definition: Option<&str>) -> bool {
    definition.is_some_and(|text| !text.is_empty())
}

fn attribute_block_options(attribute: &LmlAttribute) -> bool {
    !attribute.value_set.is_empty()
        || !attribute.properties.is_empty()
        || attribute.pattern.is_some()
        || attribute.default.is_some()
}

fn terse_attribute(attribute: &LmlAttribute) -> bool {
    public_visibility(&attribute.visibility)
        && is_bare_name(attribute.name_str())
        && !attribute.type_str().is_empty()
        && attribute_cardinality(attribute).is_none()
        && attribute.value_set.is_empty()
        && attribute.properties.is_empty()
        && attribute.pattern.is_none()
        && attribute.default.is_none()
        && attribute.stereotype.is_empty()
        && !attribute.literal
        && attribute.xml_role.is_none()
        && !definition_present(attribute.definition.as_deref())
}

fn naked_attribute(attribute: &LmlAttribute) -> bool {
    public_visibility(&attribute.visibility)
        && attribute.type_str().is_empty()
        && attribute_cardinality(attribute).is_none()
        && attribute.value_set.is_empty()
        && attribute.properties.is_empty()
        && attribute.pattern.is_none()
        && attribute.default.is_none()
        && attribute.stereotype.is_empty()
        && !attribute.literal
        && attribute.xml_role.is_none()
        && !definition_present(attribute.definition.as_deref())
}

fn bare_attribute(attribute: &LmlAttribute) -> bool {
    !public_visibility(&attribute.visibility)
        || !is_bare_name(attribute.name_str())
        || !attribute.stereotype.is_empty()
        || attribute.literal
        || attribute.xml_role.is_some()
        || definition_present(attribute.definition.as_deref())
}

fn attribute_name_text(name: &str) -> String {
    if is_bare_name(name) {
        name.to_string()
    } else {
        quote_always(name)
    }
}

fn attribute_type_text(attribute: &LmlAttribute) -> String {
    if attribute.type_str().is_empty() {
        return String::new();
    }
    let kind = if attribute.literal {
        quote_always(attribute.type_str())
    } else {
        attribute.type_str().to_string()
    };
    match attribute.stereotype.first() {
        Some(stereotype) => format!("<<{stereotype}>> {kind}"),
        None => kind,
    }
}

fn attribute_cardinality(attribute: &LmlAttribute) -> Option<String> {
    let cardinality = attribute.cardinality.as_ref()?;
    let token = cardinality_token(cardinality);
    if token == "0..1" {
        None
    } else {
        Some(token)
    }
}

fn cardinality_token(cardinality: &LmlCardinality) -> String {
    let min = cardinality.min.as_deref().unwrap_or("");
    let mut max = cardinality.max.as_deref().unwrap_or("").to_string();
    if max == "*" {
        max = "n".into();
    }
    if max.is_empty() {
        min.to_string()
    } else {
        format!("{min}..{max}")
    }
}

fn property_line(property: &LmlAttribute) -> String {
    format!(
        "{} = {}",
        property.name_str(),
        render_data_value_opt(property.value.as_ref())
    )
}

fn operation_parameter(parameter: &LmlOperationParameter) -> String {
    let mut parts = Vec::new();
    let direction = parameter.direction.as_str();
    if !direction.is_empty() && direction != "in" {
        parts.push(direction.to_string());
    }
    parts.push(parameter.name.as_deref().unwrap_or("").to_string());
    if let Some(kind) = &parameter.r#type {
        if !kind.is_empty() {
            parts.push(format!(": {kind}"));
        }
    }
    if let Some(default) = &parameter.default {
        let rendered = render_data_value(&LmlLiteral::string(default.clone()));
        parts.push(format!("= {rendered}"));
    }
    parts.join(" ")
}

fn attribute_member(value: &LmlAttribute) -> bool {
    !value.type_str().is_empty()
        || !public_visibility(&value.visibility)
        || definition_present(value.definition.as_deref())
        || value.cardinality.is_some()
        || !value.value_set.is_empty()
        || value.pattern.is_some()
        || value.default.is_some()
        || !value.stereotype.is_empty()
        || value.literal
}

fn mapping_rule(rule: &LmlMappingRule) -> Option<String> {
    let wire_and_field = || {
        let mut parts = Vec::new();
        if let Some(wire) = &rule.wire {
            parts.push(quote_always(wire));
        }
        if let Some(field) = &rule.field {
            parts.push(field.clone());
        }
        parts.join(" ")
    };
    match rule.kind.as_deref().unwrap_or("") {
        "element" => Some(format!("map_element {}", wire_and_field())),
        "attribute" => Some(format!("map_attribute {}", wire_and_field())),
        "content" => Some(format!(
            "map_content {}{}",
            rule.field.clone().unwrap_or_default(),
            value_map_suffix(rule)
        )),
        "namespace" => Some(format!(
            "namespace {}",
            rule.field
                .clone()
                .or_else(|| rule.wire.clone())
                .unwrap_or_default()
        )),
        "key" => Some(format!(
            "map_key to_instance {}",
            rule.field.clone().unwrap_or_default()
        )),
        "value" => {
            let mode = match rule.mode.as_deref() {
                Some(mode) if !mode.is_empty() => mode.to_string(),
                _ => "to_instance".into(),
            };
            Some(format!(
                "map_value {mode} {}",
                rule.field.clone().unwrap_or_default()
            ))
        }
        _ => Some(format!("map {}", wire_and_field())),
    }
}

fn value_map_suffix(rule: &LmlMappingRule) -> String {
    let Some(value_map) = &rule.value_map else {
        return String::new();
    };
    let render = |entries: &std::collections::BTreeMap<String, String>| -> String {
        let parts: Vec<String> = entries
            .iter()
            .map(|(key, value)| format!("{key} {value}"))
            .collect();
        format!("{{ {} }}", parts.join(" "))
    };
    let mut sections = Vec::new();
    if !value_map.from.is_empty() {
        sections.push(format!("from {}", render(&value_map.from)));
    }
    if !value_map.to.is_empty() {
        sections.push(format!("to {}", render(&value_map.to)));
    }
    format!(" value_map {{ {} }}", sections.join(" "))
}

fn association_end(
    keyword: &str,
    name: Option<&str>,
    attribute_name: Option<&str>,
    cardinality: Option<&LmlCardinality>,
) -> String {
    let mut text = format!("{keyword} {}", quote_scalar(name.unwrap_or("")));
    if let Some(attribute_name) = attribute_name {
        if !attribute_name.is_empty() {
            text.push_str(&format!("#{attribute_name}"));
        }
    }
    if let Some(cardinality) = cardinality {
        text.push_str(&format!(" [{}]", cardinality_token(cardinality)));
    }
    text
}

fn instance_header(instance: &LmlInstance) -> String {
    let name = instance.name.as_deref().unwrap_or("");
    let kind = instance.r#type.as_deref().unwrap_or("");
    let mut label = if name.is_empty() {
        if kind.is_empty() {
            "instance".into()
        } else {
            format!("instance {kind}")
        }
    } else if kind.is_empty() {
        format!("instance {}", quote_always(name))
    } else if is_bare_word(kind) {
        format!("{kind} {}", quote_always(name))
    } else {
        // A namespaced type (`primmel::Profile`) is not a bare `word`: the
        // compact `Type "name"` form would not re-parse, so use the named
        // instance form `instance "name" Type`.
        format!("instance {} {kind}", quote_always(name))
    };
    if let Some(parent) = &instance.parent {
        if !parent.is_empty() {
            label.push_str(&format!(" extends {}", quote_always(parent)));
        }
    }
    label
}

fn assignment_prefix(attribute: &LmlAttribute) -> String {
    let marker = if attribute.extended == Some(true) {
        "+"
    } else {
        ""
    };
    format!("{} {marker}= ", quote_scalar(attribute.name_str()))
}

fn plain_literal_text(literal: Option<&LmlLiteral>) -> String {
    match literal {
        // Ruby interpolates `nil` as the empty string in the `# text`
        // comment form, so an absent or null comment value prints no text.
        None => String::new(),
        Some(literal) => match literal.as_value() {
            serde_json::Value::Null => String::new(),
            serde_json::Value::Bool(value) => value.to_string(),
            serde_json::Value::Number(value) => value.to_string(),
            serde_json::Value::String(value) => value.clone(),
            other => other.to_string(),
        },
    }
}

/// Render a literal exactly as the canonical formatter does (`None` renders
/// as `null`). Used by incremental writers so spliced values match full
/// re-emission byte-for-byte.
pub fn render_literal_value(literal: Option<&LmlLiteral>) -> String {
    render_data_value_opt(literal)
}

/// Render one instance assignment (`name = value`) as the canonical formatter
/// writes it, without leading indentation.
pub fn render_assignment(name: &str, literal: Option<&LmlLiteral>, extended: bool) -> String {
    let marker = if extended { "+" } else { "" };
    format!(
        "{} {marker}= {}",
        quote_scalar(name),
        render_data_value_opt(literal)
    )
}

fn render_data_value_opt(literal: Option<&LmlLiteral>) -> String {
    match literal {
        None => "null".into(),
        Some(literal) => render_data_value(literal),
    }
}

fn render_data_value(literal: &LmlLiteral) -> String {
    match literal.as_value() {
        serde_json::Value::Null => "null".into(),
        serde_json::Value::Bool(value) => value.to_string(),
        serde_json::Value::Number(number) => {
            let text = number.to_string();
            let is_float = number.is_f64() || text.contains(['.', 'e', 'E']);
            if is_float {
                number_scalar(&text, true)
            } else {
                text
            }
        }
        serde_json::Value::String(value) => quote_always(value),
        serde_json::Value::Array(items) => {
            let rendered = items
                .iter()
                .map(|item| render_data_value(&LmlLiteral(item.clone())))
                .collect::<Vec<_>>()
                .join(", ");
            format!("[{rendered}]")
        }
        serde_json::Value::Object(map) => {
            if let Some(reference) = map
                .get("reference")
                .or_else(|| map.get("ref"))
                .and_then(serde_json::Value::as_str)
            {
                return format!("ref:({reference})");
            }
            let pairs = map
                .iter()
                .map(|(key, item)| {
                    format!(
                        "{} = {}",
                        quote_scalar(key),
                        render_data_value(&LmlLiteral(item.clone()))
                    )
                })
                .collect::<Vec<_>>()
                .join(" ");
            format!("{{ {pairs} }}")
        }
    }
}

fn escape_braces(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '{' || ch == '}' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

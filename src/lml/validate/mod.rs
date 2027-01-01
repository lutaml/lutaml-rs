use super::{failure, pointer, Node};
use crate::contracts::{ContractResult, ErrorReason};
use std::collections::BTreeSet;

pub(crate) const BUILTINS: &[&str] = &[
    "string",
    "token",
    "uri",
    "email",
    "hostname",
    "ip",
    "boolean",
    "integer",
    "decimal",
    "rational",
    "float",
    "date",
    "time",
    "date_time",
    "time_without_date",
    "duration",
    "qname",
    "base64_binary",
    "hex_binary",
    "symbol",
    "hash",
    "email_address",
    "ip_v4_address",
    "ip_v6_address",
    "uuid",
    "reference",
    "uri_reference",
    "date_with_timezone",
    "date_time_with_timezone",
    "day_time_duration",
    "year_month_duration",
    "positive_integer",
    "non_negative_integer",
    "g_year",
    "g_year_month",
    "g_month",
    "g_month_day",
    "g_day",
    "idrefs",
    "nmtokens",
];
pub(super) const INTEGER_BUILTINS: &[&str] =
    &["integer", "positive_integer", "non_negative_integer"];
const MAX_INTEGER: u64 = 9_007_199_254_740_991;
mod defaults;
mod graph;
mod mapping;
use defaults::{attribute, validate_member, value_type};
use graph::{bundle, discriminator, validate_refs};
use mapping::{hook_directions, key_mapping, rdf as rdf_mapping, xml};
fn invalid(at: &str, detail: impl Into<String>) -> Box<crate::contracts::ContractError> {
    failure(ErrorReason::InvalidDocument, at, detail)
}
fn object<'a>(n: &'a Node, at: &str) -> ContractResult<&'a [(String, Node)]> {
    n.object().ok_or_else(|| invalid(at, "expected object"))
}
fn array<'a>(n: &'a Node, at: &str) -> ContractResult<&'a [Node]> {
    n.array().ok_or_else(|| invalid(at, "expected array"))
}
fn string<'a>(n: &'a Node, at: &str) -> ContractResult<&'a str> {
    n.string()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| invalid(at, "expected nonempty string"))
}
fn field<'a>(n: &'a Node, k: &str, at: &str) -> ContractResult<&'a Node> {
    n.get(k)
        .ok_or_else(|| invalid(&pointer(at, k), "required member missing"))
}
fn text<'a>(n: &'a Node, k: &str, at: &str) -> ContractResult<&'a str> {
    string(field(n, k, at)?, &pointer(at, k))
}
fn boolean(n: &Node, at: &str) -> ContractResult<()> {
    if matches!(n, Node::Bool(_)) {
        Ok(())
    } else {
        Err(invalid(at, "expected boolean"))
    }
}
fn keys(n: &Node, allowed: &[&str], at: &str) -> ContractResult<()> {
    for (key, _) in object(n, at)? {
        if !allowed.contains(&key.as_str()) {
            if let Some((clause, reason)) = crate::capability::model_member_refusal(key) {
                return Err(failure(
                    reason,
                    &pointer(at, key),
                    crate::capability::clause_detail(clause, format!("unsupported member {key}")),
                ));
            }
            let reason = match key.as_str() {
                "custom_initialize" => ErrorReason::CustomInitialize,
                _ => ErrorReason::InvalidDocument,
            };
            return Err(failure(
                reason,
                &pointer(at, key),
                format!("unsupported member {key}"),
            ));
        }
    }
    Ok(())
}
fn bounded(n: &Node, at: &str) -> ContractResult<u64> {
    n.integer()
        .filter(|v| *v <= MAX_INTEGER)
        .ok_or_else(|| invalid(at, "expected bounded nonnegative integer"))
}
fn bounds(n: &Node, at: &str) -> ContractResult<()> {
    let min = bounded(field(n, "min", at)?, &pointer(at, "min"))?;
    let max = field(n, "max", at)?;
    if max != &Node::Null && bounded(max, &pointer(at, "max"))? < min {
        return Err(invalid(&pointer(at, "max"), "maximum is less than minimum"));
    }
    Ok(())
}
fn strings(n: &Node, at: &str, sorted: bool) -> ContractResult<()> {
    let mut seen = BTreeSet::new();
    let mut previous = None;
    for (i, v) in array(n, at)?.iter().enumerate() {
        let s = string(v, &pointer(at, &i.to_string()))?;
        if !seen.insert(s) {
            return Err(failure(
                ErrorReason::DuplicateId,
                at,
                "duplicate identifier/alias",
            ));
        }
        if sorted && previous.is_some_and(|p| p > s) {
            return Err(invalid(at, "array must be sorted"));
        }
        previous = Some(s);
    }
    Ok(())
}
/// Pinned names that break Serializable (Ruby RESERVED_ATTRIBUTE_NAMES).
const RESERVED_ATTRIBUTE_NAMES: &[&str] = &[
    "__id__",
    "__send__",
    "attribute_order",
    "class",
    "doctype",
    "element_order",
    "encoding",
    "extract_register_id",
    "import_declaration_plan",
    "initialize",
    "initialize_clone",
    "initialize_copy",
    "initialize_dup",
    "lutaml_register",
    "pending_plan_root_element",
    "prepare_instance_format_options",
    "public_send",
    "record_mutation",
    "to_format",
    "to_json",
    "to_xml",
    "to_yaml",
    "value_set_for",
    "xml_declaration",
    "xml_ns_prefixes",
];
/// Attribute names match `\\A[a-z_][a-zA-Z0-9_]*\\z` and avoid the reserved list.
fn attribute_name(name: &str, at: &str) -> ContractResult<()> {
    let mut chars = name.chars();
    let lexical = chars
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !lexical {
        return Err(invalid(
            at,
            format!("attribute name {name:?} must match \\A[a-z_][a-zA-Z0-9_]*\\z"),
        ));
    }
    if RESERVED_ATTRIBUTE_NAMES.contains(&name) {
        return Err(failure(
            ErrorReason::ReservedMember,
            at,
            format!("attribute name {name} breaks Serializable (reserved attribute name)"),
        ));
    }
    Ok(())
}
fn portable_name(s: &str) -> bool {
    !s.is_empty()
        && s.split("::").all(|part| {
            let mut c = part.chars();
            c.next().is_some_and(|c| c.is_ascii_uppercase())
                && c.all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
}
fn register(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_.:-".contains(c))
}
fn neutral(n: &Node, at: &str) -> ContractResult<()> {
    match n {
        Node::Number(num)
            if num.as_u64().is_none_or(|v| v > MAX_INTEGER)
                && num.as_i64().is_none_or(|v| v.unsigned_abs() > MAX_INTEGER) =>
        {
            return Err(invalid(
                at,
                "structural number must be a bounded integer; exact values require strings",
            ));
        }
        Node::Array(v) => {
            for (i, n) in v.iter().enumerate() {
                neutral(n, &pointer(at, &i.to_string()))?;
            }
        }
        Node::Object(v) => {
            for (k, n) in v {
                neutral(n, &pointer(at, k))?;
            }
        }
        _ => {}
    }
    Ok(())
}
pub(super) fn validate(n: &Node) -> ContractResult<Option<Node>> {
    object(n, "")?;
    if n.get("lml_bundle").is_some() {
        neutral(n, "")?;
        bundle(n)
    } else {
        let version = field(n, "lml", "")?.integer();
        match version {
            Some(1) => {
                // Mirrors Ruby DocumentValidator#document_v1 exactly: present
                // members must have their declared shape (null is not "absent").
                string(field(n, "model", "")?, "/model")?;
                if let Some(v) = n.get("register") {
                    if !matches!(v, Node::Null | Node::String(_)) {
                        return Err(invalid("/register", "register must be a string"));
                    }
                }
                if let Some(v) = n.get("attributes") {
                    for (i, attr) in array(v, "/attributes")?.iter().enumerate() {
                        object(attr, &format!("/attributes/{i}"))?;
                    }
                }
                if let Some(v) = n.get("mappings") {
                    object(v, "/mappings")?;
                }
                Ok(None)
            }
            Some(2) => {
                neutral(n, "")?;
                model(n, None, "")?;
                let id = format!(
                    "{}@{}",
                    n.get("model").unwrap().string().unwrap(),
                    n.get("register").unwrap().string().unwrap()
                );
                let context = Node::Object(vec![
                    ("models".into(), Node::Object(vec![(id, n.clone())])),
                    ("value_types".into(), Node::Object(vec![])),
                ]);
                for (i, attr) in n
                    .get("attributes")
                    .unwrap()
                    .array()
                    .unwrap()
                    .iter()
                    .enumerate()
                {
                    validate_refs(attr, &context, &format!("/attributes/{i}"))?;
                }
                Ok(None)
            }
            _ => Err(failure(
                ErrorReason::UnsupportedVersion,
                "/lml",
                "unsupported document version",
            )),
        }
    }
}
fn model(n: &Node, id: Option<&str>, at: &str) -> ContractResult<()> {
    keys(
        n,
        &[
            "lml",
            "model",
            "register",
            "attributes",
            "mappings",
            "ordered_content",
            "choices",
            "custom_initialize",
            "evolution",
        ],
        at,
    )?;
    if let Some(marker) = n.get("custom_initialize") {
        if marker != &Node::Bool(true) {
            return Err(invalid(
                &pointer(at, "custom_initialize"),
                "custom_initialize must be true when present",
            ));
        }
    }
    if field(n, "lml", at)?.integer() != Some(2) {
        return Err(failure(
            ErrorReason::UnsupportedVersion,
            &pointer(at, "lml"),
            "v2 document required",
        ));
    }
    let name = text(n, "model", at)?;
    let reg = text(n, "register", at)?;
    if !portable_name(name) {
        return Err(invalid(&pointer(at, "model"), "unportable model name"));
    }
    if !register(reg) {
        return Err(invalid(
            &pointer(at, "register"),
            "invalid effective register",
        ));
    }
    if id.is_some_and(|id| id != format!("{name}@{reg}")) {
        return Err(failure(
            ErrorReason::DuplicateId,
            at,
            "model key does not match declared identity",
        ));
    }
    let attrs = field(n, "attributes", at)?;
    let mut names = BTreeSet::new();
    // Non-collection builtin `hash` attributes: the only `any_attribute` targets.
    let mut hashes = BTreeSet::new();
    // Scalar builtin `string` attributes (raw mapping targets) and string
    // collections (array-mode processing-instruction targets).
    let mut scalar_strings = BTreeSet::new();
    let mut collection_strings = BTreeSet::new();
    for (i, attr) in array(attrs, &pointer(at, "attributes"))?.iter().enumerate() {
        let loc = format!("{at}/attributes/{i}");
        let result = (|| {
            let name = text(attr, "name", &loc)?;
            attribute_name(name, &pointer(&loc, "name"))?;
            if name == "__lml_content" {
                return Err(failure(
                    ErrorReason::ReservedMember,
                    &pointer(&loc, "name"),
                    "reserved ordered content member",
                ));
            }
            if !names.insert(name) {
                return Err(failure(
                    ErrorReason::DuplicateId,
                    &pointer(&loc, "name"),
                    "duplicate attribute",
                ));
            }
            attribute(attr, &loc)?;
            let hash = attr.get("type").is_some_and(|t| {
                t.get("kind").and_then(Node::string) == Some("builtin")
                    && t.get("name").and_then(Node::string) == Some("hash")
            }) && attr
                .get("collection")
                .is_none_or(|c| c == &Node::Bool(false));
            if hash {
                hashes.insert(name);
            }
            let is_string = attr.get("type").is_some_and(|t| {
                t.get("kind").and_then(Node::string) == Some("builtin")
                    && t.get("name").and_then(Node::string) == Some("string")
            });
            if is_string {
                let collection = attr.get("collection");
                if collection.is_none() || collection == Some(&Node::Bool(false)) {
                    scalar_strings.insert(name);
                } else {
                    collection_strings.insert(name);
                }
            }
            Ok(())
        })();
        result.map_err(|mut e: Box<crate::contracts::ContractError>| {
            e.model_id = Some(format!("{name}@{reg}"));
            e.attribute = attr.get("name").and_then(Node::string).map(str::to_owned);
            e
        })?;
    }
    if let Some(choices) = n.get("choices") {
        model_choices(choices, &names, &pointer(at, "choices"))?;
    }
    if let Some(evolution) = n.get("evolution") {
        evolution_decl(evolution, &pointer(at, "evolution"))?;
    }
    if let Some(order) = n.get("ordered_content") {
        let loc = pointer(at, "ordered_content");
        keys(order, &["member", "version"], &loc)?;
        if text(order, "member", &loc)? != "__lml_content"
            || field(order, "version", &loc)?.integer() != Some(1)
        {
            return Err(failure(
                ErrorReason::InvalidOrderedContent,
                &loc,
                "invalid ordered content declaration",
            ));
        }
    }
    let empty = Node::Object(vec![]);
    let mappings = n.get("mappings").unwrap_or(&empty);
    object(mappings, &pointer(at, "mappings"))?;
    for (format, mapping) in mappings.object().unwrap() {
        let loc = pointer(&pointer(at, "mappings"), format);
        let result = match format.as_str() {
            "xml" => xml(
                mapping,
                &names,
                &hashes,
                &scalar_strings,
                &collection_strings,
                &loc,
            ),
            // toml validates like json/yaml; the typed view refuses it by name.
            // hash/jsonl/yamls are separate derived-format mappings (Ruby's
            // `hsh`/`jsonl`/`yamls` DSLs) with the same key-value contract;
            // Ruby's LML v2 exporter refuses divergent derived mappings and
            // drops identical twins, while the Rust wire accepts them so the
            // separate mapping spelling reaches plans and codecs.
            "json" | "yaml" | "toml" | "hash" | "jsonl" | "yamls" => {
                key_mapping(mapping, &names, &loc)
            }
            // One portable RDF declaration serves every RDF format, mirroring
            // Ruby's `rdf do ... end` DSL which registers the same mapping for
            // jsonld, yamlld and turtle.
            "rdf" => rdf_mapping(mapping, &names, &loc),
            "jsonld" | "yamlld" | "turtle" => Err(failure(
                ErrorReason::UnsupportedFormat,
                &loc,
                format!(
                    "format {format} RDF mappings are declared once under mappings.rdf \
                     (jsonld, yamlld and turtle share one RDF declaration)"
                ),
            )),
            // Ruby's LML v2 exporter collapses an lml mapping into its
            // json/yaml twin when identical and refuses it otherwise
            // ("format lml has no portable form"); the v2 wire has no slot.
            "lml" => Err(failure(
                ErrorReason::UnsupportedMapping,
                &loc,
                "format lml has no portable form (derived key-value mappings collapse into their json/yaml twin; Ruby LML v2 materializes xml/json/yaml/toml only)",
            )),
            _ => {
                let detail = crate::capability::refusal_clause(format)
                    .map(|clause| {
                        crate::capability::clause_detail(
                            clause,
                            format!("unsupported mapping format {format}"),
                        )
                    })
                    .unwrap_or_else(|| "unsupported mapping format".to_owned());
                Err(failure(ErrorReason::UnsupportedFormat, &loc, detail))
            }
        };
        result.map_err(|mut e| {
            e.format = Some(format.clone());
            e.model_id = Some(format!("{name}@{reg}"));
            e
        })?;
    }
    hook_directions(mappings, at).map_err(|mut e| {
        e.model_id = Some(format!("{name}@{reg}"));
        e
    })?;
    Ok(())
}

fn evolution_decl(n: &Node, at: &str) -> ContractResult<()> {
    keys(n, &["from", "steps"], at)?;
    string(field(n, "from", at)?, &pointer(at, "from"))?;
    for (i, step) in array(field(n, "steps", at)?, &pointer(at, "steps"))?
        .iter()
        .enumerate()
    {
        let loc = format!("{at}/steps/{i}");
        object(step, &loc)?;
        let kind = text(step, "kind", &loc)?;
        match kind {
            "wire_rename" => {
                keys(step, &["kind", "from", "to"], &loc)?;
                string(field(step, "from", &loc)?, &pointer(&loc, "from"))?;
                string(field(step, "to", &loc)?, &pointer(&loc, "to"))?;
            }
            "wire_move" => {
                keys(step, &["kind", "from", "to"], &loc)?;
                string(field(step, "from", &loc)?, &pointer(&loc, "from"))?;
                let to = field(step, "to", &loc)?;
                let segments: Vec<String> = match to {
                    Node::String(path) => path.split('.').map(str::to_owned).collect(),
                    Node::Array(items) => items
                        .iter()
                        .enumerate()
                        .map(|(j, item)| {
                            string(item, &pointer(&pointer(&loc, "to"), &j.to_string()))
                                .map(str::to_owned)
                        })
                        .collect::<ContractResult<_>>()?,
                    _ => {
                        return Err(invalid(
                            &pointer(&loc, "to"),
                            "wire_move to must be a dot path or segment array",
                        ))
                    }
                };
                if segments.is_empty() || segments.iter().any(String::is_empty) {
                    return Err(invalid(
                        &pointer(&loc, "to"),
                        "wire_move path segments must be non-empty",
                    ));
                }
            }
            "wire_merge" => {
                // `with:` is an executable Ruby transform; refused by name.
                if step.get("with").is_some() {
                    return Err(failure(
                        ErrorReason::UnsupportedMapping,
                        &pointer(&loc, "with"),
                        crate::capability::clause_detail(
                            &crate::capability::MODEL_EVOLUTION_EXECUTABLE,
                            "wire_merge with: is an executable Ruby transform",
                        ),
                    ));
                }
                keys(step, &["kind", "from", "to"], &loc)?;
                let from = array(field(step, "from", &loc)?, &pointer(&loc, "from"))?;
                if from.is_empty() {
                    return Err(invalid(
                        &pointer(&loc, "from"),
                        "wire_merge requires at least one source key",
                    ));
                }
                for (j, key) in from.iter().enumerate() {
                    string(key, &pointer(&pointer(&loc, "from"), &j.to_string()))?;
                }
                string(field(step, "to", &loc)?, &pointer(&loc, "to"))?;
            }
            "wire_drop" => {
                keys(step, &["kind", "keys"], &loc)?;
                let keys_list = array(field(step, "keys", &loc)?, &pointer(&loc, "keys"))?;
                if keys_list.is_empty() {
                    return Err(invalid(
                        &pointer(&loc, "keys"),
                        "wire_drop requires at least one key",
                    ));
                }
                for (j, key) in keys_list.iter().enumerate() {
                    string(key, &pointer(&pointer(&loc, "keys"), &j.to_string()))?;
                }
            }
            other => {
                return Err(invalid(
                    &pointer(&loc, "kind"),
                    format!("unknown evolution step kind {other}"),
                ))
            }
        }
    }
    Ok(())
}

fn model_choices(n: &Node, names: &BTreeSet<&str>, at: &str) -> ContractResult<()> {
    keys(n, &["version", "validation", "groups"], at)?;
    if field(n, "version", at)?.integer() != Some(1) {
        return Err(failure(
            ErrorReason::UnsupportedVersion,
            &pointer(at, "version"),
            "unsupported model choice version",
        ));
    }
    if text(n, "validation", at)? != "explicit" {
        return Err(invalid(at, "model choice validation must be explicit"));
    }
    for (i, group) in array(field(n, "groups", at)?, &pointer(at, "groups"))?
        .iter()
        .enumerate()
    {
        model_choice_group(group, names, &format!("{at}/groups/{i}"), 0)?;
    }
    Ok(())
}
fn model_choice_group(
    n: &Node,
    names: &BTreeSet<&str>,
    at: &str,
    depth: usize,
) -> ContractResult<()> {
    if depth >= 128 {
        return Err(invalid(at, "model choice depth exceeds limit"));
    }
    keys(n, &["min", "max", "format", "members"], at)?;
    let min = field(n, "min", at)?.integer();
    let max = field(n, "max", at)?;
    // integer() yields u64, so a present bound is already non-negative.
    if min.is_none() || !(matches!(max, Node::Null) || max.integer().is_some()) {
        return Err(invalid(at, "invalid model choice bounds"));
    }
    let format = field(n, "format", at)?;
    if !matches!(format, Node::Null) && format.string() != Some("xml") {
        return Err(invalid(at, "unsupported model choice format"));
    }
    for (i, member) in array(field(n, "members", at)?, &pointer(at, "members"))?
        .iter()
        .enumerate()
    {
        let loc = format!("{at}/members/{i}");
        if let Some(child) = member.get("choice") {
            keys(member, &["choice"], &loc)?;
            model_choice_group(child, names, &pointer(&loc, "choice"), depth + 1)?;
        } else {
            keys(member, &["attribute"], &loc)?;
            if !names.contains(text(member, "attribute", &loc)?) {
                return Err(failure(
                    ErrorReason::DanglingReference,
                    &loc,
                    "unknown model choice attribute",
                ));
            }
        }
    }
    Ok(())
}

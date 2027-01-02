use super::*;
fn mapping_keys(n: &Node, allowed: &[&str], at: &str) -> ContractResult<()> {
    keys(n, allowed, at).map_err(|mut e| {
        if e.reason == ErrorReason::InvalidDocument {
            e.reason = ErrorReason::UnsupportedMapping;
        }
        e
    })
}
pub(super) fn namespace(n: &Node, at: &str) -> ContractResult<()> {
    namespace_with(n, at, false)
}

/// `metadata`: the mapping-level namespace carries Ruby namespace-class
/// `schema_location` and form defaults; rule and key-value namespaces do not.
fn namespace_with(n: &Node, at: &str, metadata: bool) -> ContractResult<()> {
    let mut allowed = vec!["mode", "uri", "prefix"];
    if metadata {
        allowed.extend([
            "schema_location",
            "element_form_default",
            "attribute_form_default",
        ]);
    } else {
        for key in [
            "schema_location",
            "element_form_default",
            "attribute_form_default",
        ] {
            if n.get(key).is_some() {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &pointer(at, key),
                    "namespace metadata applies to the mapping namespace only",
                ));
            }
        }
    }
    mapping_keys(n, &allowed, at)?;
    let mode = text(n, "mode", at)?;
    if !matches!(mode, "inherit" | "unqualified" | "uri") {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            &pointer(at, "mode"),
            "unknown namespace mode",
        ));
    }
    if let Some(v) = n.get("prefix") {
        prefix(v, &pointer(at, "prefix"))?;
    }
    if metadata {
        if let Some(v) = n.get("schema_location") {
            let location = pointer(at, "schema_location");
            match v.string() {
                Some("") => {
                    return Err(failure(
                        ErrorReason::UnsupportedMapping,
                        &location,
                        "schema_location must not be empty",
                    ))
                }
                Some(_) => {}
                None => {
                    return Err(failure(
                        ErrorReason::UnsupportedMapping,
                        &location,
                        "schema_location must be a non-empty string",
                    ))
                }
            }
        }
        for key in ["element_form_default", "attribute_form_default"] {
            if let Some(v) = n.get(key) {
                let at_key = pointer(at, key);
                if !matches!(v.string(), Some("qualified" | "unqualified")) {
                    return Err(failure(
                        ErrorReason::UnsupportedMapping,
                        &at_key,
                        format!("{key} must be qualified or unqualified"),
                    ));
                }
            }
        }
    }
    if mode == "uri" {
        text(n, "uri", at)?;
        Ok(())
    } else if n.get("uri").is_some()
        || n.get("prefix").is_some()
        || n.get("schema_location").is_some()
        || n.get("element_form_default").is_some()
        || n.get("attribute_form_default").is_some()
    {
        Err(failure(
            ErrorReason::UnsupportedMapping,
            at,
            "uri/prefix/metadata only with mode uri",
        ))
    } else {
        Ok(())
    }
}
/// XML prefix lexical rule: `\A[A-Za-z_][A-Za-z0-9_.-]*\z` (Ruby XML_PREFIX).
fn prefix(n: &Node, at: &str) -> ContractResult<()> {
    let ok = n.string().is_some_and(|s| {
        let mut chars = s.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
    });
    if ok {
        Ok(())
    } else {
        Err(invalid(
            at,
            "prefix must match \\A[A-Za-z_][A-Za-z0-9_.-]*\\z",
        ))
    }
}
/// Root metadata scalars: object, non-empty `element`, boolean `mixed`.
fn root(n: &Node, at: &str) -> ContractResult<()> {
    object(n, at)?;
    if let Some(element) = n.get("element") {
        string(element, &pointer(at, "element"))?;
    }
    if let Some(mixed) = n.get("mixed") {
        boolean(mixed, &pointer(at, "mixed")).map_err(|mut e| {
            e.reason = ErrorReason::UnsupportedMapping;
            e
        })?;
    }
    Ok(())
}
pub(super) fn render(n: &Node, at: &str) -> ContractResult<()> {
    mapping_keys(n, &["nil", "empty", "default"], at)?;
    for (key, value) in object(n, at)? {
        if !matches!(value, Node::Bool(_) | Node::String(_)) {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                &pointer(at, key),
                "render policy must be a string or boolean",
            ));
        }
    }
    Ok(())
}
fn flags(n: &Node, at: &str, xml: bool) -> ContractResult<()> {
    for key in ["ordered", "mixed_content"] {
        if let Some(value) = n.get(key) {
            boolean(value, &pointer(at, key)).map_err(|mut e| {
                e.reason = ErrorReason::UnsupportedMapping;
                e
            })?;
        }
    }
    if let Some(ns) = n.get("namespace") {
        namespace_with(ns, &pointer(at, "namespace"), xml)?;
    }
    Ok(())
}
fn compositor(n: &Node, names: &BTreeSet<&str>, at: &str, xml: bool) -> ContractResult<()> {
    rule(n, names, at, xml)?;
    if !matches!(
        n.get("kind").and_then(Node::string),
        Some("sequence" | "choice")
    ) {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            &pointer(at, "kind"),
            "expected sequence or choice",
        ));
    }
    for (i, member) in array(field(n, "members", at)?, &pointer(at, "members"))?
        .iter()
        .enumerate()
    {
        let loc = format!("{at}/members/{i}");
        object(member, &loc)?;
        if member.get("kind").and_then(Node::string) == Some("any_attribute") {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                &pointer(&loc, "kind"),
                "any_attribute is not allowed inside a compositor",
            ));
        }
        if matches!(
            member.get("kind").and_then(Node::string),
            Some("sequence" | "choice")
        ) {
            compositor(member, names, &loc, xml)?;
        } else {
            rule(member, names, &loc, xml)?;
        }
    }
    Ok(())
}
fn rule(n: &Node, names: &BTreeSet<&str>, at: &str, xml: bool) -> ContractResult<()> {
    mapping_keys(
        n,
        &[
            "kind",
            "name",
            "key",
            "to",
            "namespace",
            "prefix",
            "cdata",
            "raw",
            "render",
            "discriminator",
            "members",
            "min",
            "max",
            "child_mappings",
            "root_mappings",
            "polymorphic_map",
            "custom",
            "when_attribute",
            "unmatched",
        ],
        at,
    )?;
    if xml {
        if let Some(kind) = n.get("kind") {
            if ![
                "attribute",
                "element",
                "content",
                "any_attribute",
                "sequence",
                "choice",
            ]
            .contains(&string(kind, &pointer(at, "kind"))?)
            {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &pointer(at, "kind"),
                    "unknown XML rule kind",
                ));
            }
        }
    }
    if let Some(to) = n.get("to") {
        let name = string(to, &pointer(at, "to"))?;
        if !names.contains(name) {
            return Err(failure(
                ErrorReason::DanglingReference,
                &pointer(at, "to"),
                "mapping target attribute missing",
            ));
        }
    }
    for key in ["name", "key"] {
        if let Some(value) = n.get(key) {
            strings(value, &pointer(at, key), false)?;
        }
    }
    if let Some(ns) = n.get("namespace") {
        namespace(ns, &pointer(at, "namespace"))?;
    }
    if let Some(value) = n.get("cdata") {
        boolean(value, &pointer(at, "cdata"))?;
    }
    if let Some(policy) = n.get("render") {
        render(policy, &pointer(at, "render"))?;
    }
    if let Some(d) = n.get("discriminator") {
        discriminator(d, &pointer(at, "discriminator"))?;
    }
    if let Some(c) = n.get("custom") {
        let kind = xml.then(|| n.get("kind").and_then(Node::string).unwrap_or(""));
        custom(c, &pointer(at, "custom"), kind)?;
    }
    if let Some(map) = n.get("polymorphic_map") {
        for (key, value) in object(map, &pointer(at, "polymorphic_map"))? {
            string(value, &pointer(&pointer(at, "polymorphic_map"), key))?;
        }
    }
    for key in ["child_mappings", "root_mappings"] {
        if let Some(value) = n.get(key) {
            object(value, &pointer(at, key))?;
        }
    }
    if let Some(raw) = n.get("raw") {
        let at_raw = pointer(at, "raw");
        let mode = match raw.string() {
            Some(mode @ ("element" | "content")) => mode,
            _ if raw == &Node::Bool(true) => "element",
            _ if raw == &Node::Bool(false) => "",
            _ => {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &at_raw,
                    "raw must be \"element\" or \"content\"",
                ))
            }
        };
        if !mode.is_empty() {
            if !xml || n.get("kind").and_then(Node::string) != Some("element") {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &at_raw,
                    "raw applies to XML element rules only",
                ));
            }
            if n.get("custom").is_some() {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &at_raw,
                    "raw cannot be combined with custom hooks",
                ));
            }
            if n.get("discriminator").is_some() {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &at_raw,
                    "raw cannot be combined with a discriminator",
                ));
            }
            if n.get("cdata") == Some(&Node::Bool(true)) {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &at_raw,
                    "raw cannot be combined with cdata",
                ));
            }
        }
    }
    when_attribute(n, at, xml)?;
    Ok(())
}

/// Ruby `when_attribute:`/`unmatched:` partition declaration (lutaml#88).
///
/// The canonical LML v2 spelling is the expanded per-rule form Ruby's DSL
/// produces: `when_attribute` maps non-empty wire attribute/key names to
/// expected string values (several pairs are AND); `unmatched` is `drop`
/// (default) or `raise`, and only an XML element or key-value rule may carry
/// either declaration. Non-portable combinations refuse by name.
fn when_attribute(n: &Node, at: &str, xml: bool) -> ContractResult<()> {
    let kind = n.get("kind").and_then(Node::string);
    let pairs = n.get("when_attribute");
    if let Some(node) = pairs {
        let at_pairs = pointer(at, "when_attribute");
        let entries = object(node, &at_pairs)?;
        if entries.is_empty() {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                &at_pairs,
                "when_attribute must declare at least one attribute/value pair",
            ));
        }
        for (name, value) in entries {
            if name.is_empty() || !matches!(value, Node::String(_)) {
                return Err(invalid(
                    &pointer(&at_pairs, name),
                    "when_attribute maps non-empty attribute names to string values",
                ));
            }
        }
        if xml && kind.is_some_and(|kind| kind != "element") {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                &at_pairs,
                crate::capability::clause_detail(
                    &crate::capability::MODEL_WHEN_ATTRIBUTE,
                    "when_attribute applies only to XML element rules",
                ),
            ));
        }
    }
    if let Some(node) = n.get("unmatched") {
        let at_unmatched = pointer(at, "unmatched");
        let value = match node.string() {
            Some(value @ ("drop" | "raise")) => value,
            _ => {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &at_unmatched,
                    "unmatched must be drop or raise",
                ))
            }
        };
        if xml && kind.is_some_and(|kind| kind != "element") {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                &at_unmatched,
                crate::capability::clause_detail(
                    &crate::capability::MODEL_WHEN_ATTRIBUTE,
                    "unmatched applies only to XML element rules",
                ),
            ));
        }
        let has_pairs = pairs
            .and_then(Node::object)
            .is_some_and(|entries| !entries.is_empty());
        if value == "raise" && !has_pairs {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                &at_unmatched,
                "unmatched: raise requires a when_attribute declaration",
            ));
        }
    }
    let has_pairs = pairs
        .and_then(Node::object)
        .is_some_and(|entries| !entries.is_empty());
    if has_pairs && !xml && n.get("custom").is_some() {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            &pointer(at, "when_attribute"),
            crate::capability::clause_detail(
                &crate::capability::MODEL_WHEN_ATTRIBUTE,
                "when_attribute cannot be combined with custom with:/delegate hooks in key-value mappings",
            ),
        ));
    }
    Ok(())
}
fn hook_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !name.starts_with("__lml_absent_")
}
/// Names (never bodies) of handwritten serialization hooks on a key-value rule, or on an XML
/// `content`/`element`/`attribute` rule (never `any_attribute`, `sequence` or `choice`).
fn custom(n: &Node, at: &str, xml: Option<&str>) -> ContractResult<()> {
    if let Some(kind) = xml {
        if !["content", "element", "attribute"].contains(&kind) {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                at,
                "custom serialization hooks apply to xml content, element and attribute rules only",
            ));
        }
    }
    let entries = match n.object() {
        Some(entries) if !entries.is_empty() => entries,
        _ => {
            return Err(invalid(
                at,
                "custom must be a non-empty object of hook names",
            ))
        }
    };
    for (key, _) in entries {
        if key != "to" && key != "from" {
            return Err(invalid(
                &pointer(at, key),
                format!("unknown custom key {key}"),
            ));
        }
    }
    for key in ["to", "from"] {
        if let Some(value) = n.get(key) {
            if !value.string().is_some_and(hook_name) {
                return Err(invalid(
                    &pointer(at, key),
                    format!("custom {key} must match [A-Za-z_][A-Za-z0-9_]* (not __lml_absent_*)"),
                ));
            }
        }
    }
    if let (Some(to), Some(from)) = (n.get("to"), n.get("from")) {
        if to == from {
            return Err(invalid(at, "custom to and from must differ"));
        }
    }
    Ok(())
}
/// A hook name has one direction AND one signature kind (key-value or xml) per model, across every
/// rule and format.
pub(super) fn hook_directions(mappings: &Node, at: &str) -> ContractResult<()> {
    let mut seen: std::collections::BTreeMap<&str, (&str, bool)> =
        std::collections::BTreeMap::new();
    for (format, mapping) in mappings.object().unwrap_or(&[]) {
        let Some(rules) = mapping.get("rules").and_then(Node::array) else {
            continue;
        };
        let is_xml = format == "xml";
        for (i, rule) in rules.iter().enumerate() {
            for direction in ["to", "from"] {
                let Some(name) = rule
                    .get("custom")
                    .and_then(|c| c.get(direction))
                    .and_then(Node::string)
                else {
                    continue;
                };
                if seen
                    .insert(name, (direction, is_xml))
                    .is_some_and(|before| before != (direction, is_xml))
                {
                    let loc = format!(
                        "{}/rules/{i}/custom/{direction}",
                        pointer(&pointer(at, "mappings"), format)
                    );
                    return Err(invalid(
                        &loc,
                        format!("hook {name} is used with another direction or signature kind"),
                    ));
                }
            }
        }
    }
    Ok(())
}
pub(super) fn pi_target_ok(target: &str) -> bool {
    let mut chars = target.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        && !target.eq_ignore_ascii_case("xml")
}

pub(super) fn xml(
    n: &Node,
    names: &BTreeSet<&str>,
    hashes: &BTreeSet<&str>,
    scalar_strings: &BTreeSet<&str>,
    collection_strings: &BTreeSet<&str>,
    at: &str,
) -> ContractResult<()> {
    mapping_keys(
        n,
        &[
            "root",
            "namespace",
            "rules",
            "root_mappings",
            "child_mappings",
            "ordered",
            "mixed_content",
            "sequence",
            "processing_instructions",
            "raw",
        ],
        at,
    )?;
    flags(n, at, true)?;
    if let Some(pis) = n.get("processing_instructions") {
        for (i, item) in array(pis, &pointer(at, "processing_instructions"))?
            .iter()
            .enumerate()
        {
            let loc = format!("{at}/processing_instructions/{i}");
            mapping_keys(item, &["target", "to"], &loc)?;
            let target = text(item, "target", &loc)?;
            if !pi_target_ok(target) {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &pointer(&loc, "target"),
                    "processing instruction target must be an XML name that is not xml",
                ));
            }
            let to = text(item, "to", &loc)?;
            if !names.contains(to) {
                return Err(failure(
                    ErrorReason::DanglingReference,
                    &pointer(&loc, "to"),
                    "mapping target attribute missing",
                ));
            }
            if !hashes.contains(to) && !collection_strings.contains(to) {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &pointer(&loc, "to"),
                    "processing instruction target must be a hash attribute or a string collection",
                ));
            }
        }
    }
    if let Some(raw) = n.get("raw") {
        let loc = pointer(at, "raw");
        mapping_keys(raw, &["to", "render"], &loc)?;
        let to = text(raw, "to", &loc)?;
        if !names.contains(to) {
            return Err(failure(
                ErrorReason::DanglingReference,
                &pointer(&loc, "to"),
                "mapping target attribute missing",
            ));
        }
        if !scalar_strings.contains(to) {
            return Err(failure(
                ErrorReason::UnsupportedMapping,
                &pointer(&loc, "to"),
                "raw mapping target must be a scalar string attribute",
            ));
        }
        if let Some(policy) = raw.get("render") {
            render(policy, &pointer(&loc, "render"))?;
        }
    }
    // Root metadata (including mixed) is kept by the typed root instead of
    // throwing away fields the Ruby validator deliberately leaves declarative.
    if let Some(value) = n.get("root") {
        root(value, &pointer(at, "root"))?;
    }
    if let Some(rules) = n.get("rules") {
        for (i, r) in array(rules, &pointer(at, "rules"))?.iter().enumerate() {
            let loc = format!("{at}/rules/{i}");
            rule(r, names, &loc, true).map_err(|mut e| {
                e.rule = Some(i.to_string());
                e.attribute = r.get("to").and_then(Node::string).map(str::to_owned);
                e
            })?;
        }
    }
    if let Some(rules) = n.get("rules") {
        for (i, rule) in array(rules, &pointer(at, "rules"))?.iter().enumerate() {
            if let Some(raw) = rule.get("raw") {
                if raw == &Node::Bool(false) {
                    continue;
                }
                let to = rule.get("to").and_then(Node::string).unwrap_or("");
                if !scalar_strings.contains(to) && !collection_strings.contains(to) {
                    return Err(failure(
                        ErrorReason::UnsupportedMapping,
                        &format!("{at}/rules/{i}/raw"),
                        "raw rules require a string attribute",
                    ));
                }
            }
        }
        any_attribute_rules(rules.array().unwrap_or(&[]), hashes, at, true)?;
        let ordered = n.get("ordered") == Some(&Node::Bool(true))
            || n.get("mixed_content") == Some(&Node::Bool(true))
            || n.get("root").and_then(|r| r.get("mixed")) == Some(&Node::Bool(true));
        if ordered {
            for (i, r) in rules.array().unwrap_or(&[]).iter().enumerate() {
                if r.get("custom").is_some() {
                    return Err(failure(
                        ErrorReason::ImperativeElementOrder,
                        &format!("{at}/rules/{i}/custom"),
                        crate::capability::clause_detail(
                            &crate::capability::MODEL_IMPERATIVE_ELEMENT_ORDER,
                            "an ordered or mixed mapping cannot be driven by a callback",
                        ),
                    ));
                }
            }
        }
    }
    // Ruby's only compositor shape: an array of sequence/choice groups whose
    // members are rule objects or nested groups (no `choice` key, no bare
    // compositor object, no attribute-name members).
    if let Some(groups) = n.get("sequence") {
        for (i, group) in array(groups, &pointer(at, "sequence"))?.iter().enumerate() {
            compositor(group, names, &format!("{at}/sequence/{i}"), true)?;
        }
    }
    for key in ["root_mappings", "child_mappings"] {
        if let Some(value) = n.get(key) {
            object(value, &pointer(at, key))?;
        }
    }
    Ok(())
}
pub(super) fn key_mapping(n: &Node, names: &BTreeSet<&str>, at: &str) -> ContractResult<()> {
    mapping_keys(
        n,
        &[
            "root",
            "namespace",
            "rules",
            "root_mappings",
            "child_mappings",
            "ordered",
            "mixed_content",
            "sequence",
        ],
        at,
    )?;
    flags(n, at, false)?;
    if let Some(value) = n.get("root") {
        root(value, &pointer(at, "root"))?;
    }
    if n.get("sequence").is_some() {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            &pointer(at, "sequence"),
            "sequence is xml only",
        ));
    }
    for key in ["root_mappings", "child_mappings"] {
        if let Some(value) = n.get(key) {
            object(value, &pointer(at, key))?;
        }
    }
    if let Some(rules) = n.get("rules") {
        for (i, r) in array(rules, &pointer(at, "rules"))?.iter().enumerate() {
            let loc = format!("{at}/rules/{i}");
            rule(r, names, &loc, false).map_err(|mut e| {
                e.rule = Some(i.to_string());
                e.attribute = r.get("to").and_then(Node::string).map(str::to_owned);
                e
            })?;
        }
        any_attribute_rules(rules.array().unwrap_or(&[]), &BTreeSet::new(), at, false)?;
        let mut groups: std::collections::BTreeMap<String, (bool, bool, bool)> =
            std::collections::BTreeMap::new();
        for r in rules.array().unwrap_or(&[]) {
            let key = r
                .get("key")
                .and_then(Node::array)
                .and_then(|keys| keys.first())
                .and_then(Node::string)
                .or_else(|| r.get("to").and_then(Node::string))
                .unwrap_or("")
                .to_owned();
            let keyed = ["child_mappings", "root_mappings"].iter().any(|key| {
                r.get(key)
                    .and_then(Node::object)
                    .is_some_and(|entries| !entries.is_empty())
            });
            let partitioned = r
                .get("when_attribute")
                .and_then(Node::object)
                .is_some_and(|entries| !entries.is_empty());
            let entry = groups.entry(key).or_insert((false, false, false));
            if keyed {
                entry.0 = true;
            } else {
                entry.1 = true;
            }
            if partitioned {
                entry.2 = true;
            }
        }
        for (wire, (keyed, item, partitioned)) in groups {
            if partitioned && keyed && item {
                return Err(failure(
                    ErrorReason::UnsupportedMapping,
                    &pointer(at, "rules"),
                    crate::capability::clause_detail(
                        &crate::capability::MODEL_WHEN_ATTRIBUTE,
                        format!(
                            "when_attribute cannot mix keyed/child-mapping rules with item rules on wire key {wire}"
                        ),
                    ),
                ));
            }
        }
    }
    Ok(())
}
/// `any_attribute` (Ruby `map_all_attributes`): xml only, top level only, at
/// most one per mapping, exactly `kind` and `to`, `to` a declared
/// non-collection builtin `hash` attribute (mirrors Ruby `any_attribute_rules`).
fn any_attribute_rules(
    rules: &[Node],
    hashes: &BTreeSet<&str>,
    at: &str,
    xml: bool,
) -> ContractResult<()> {
    let found: Vec<usize> = rules
        .iter()
        .enumerate()
        .filter(|(_, r)| r.get("kind").and_then(Node::string) == Some("any_attribute"))
        .map(|(i, _)| i)
        .collect();
    let Some(&first) = found.first() else {
        return Ok(());
    };
    let rule_at = |i: usize| format!("{at}/rules/{i}");
    if !xml {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            &rule_at(first),
            "any_attribute is xml only",
        ));
    }
    if let Some(&second) = found.get(1) {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            &rule_at(second),
            "at most one any_attribute rule per mapping",
        ));
    }
    let loc = rule_at(first);
    mapping_keys(&rules[first], &["kind", "to"], &loc)?;
    let to = string(field(&rules[first], "to", &loc)?, &pointer(&loc, "to"))?;
    if !hashes.contains(to) {
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            &pointer(&loc, "to"),
            "any_attribute `to` must be a non-collection hash attribute",
        ));
    }
    Ok(())
}

// ---- RDF / linked-data mapping wire (`mappings.rdf`) -------------------------

fn rdf_host_binding_refusal(at: &str, detail: &str) -> Box<crate::contracts::ContractError> {
    failure(
        ErrorReason::UnsupportedMapping,
        at,
        crate::capability::clause_detail(&crate::capability::FORMAT_RDF_HOST_BINDING, detail),
    )
}

fn rdf_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':'))
}

/// Object member check for RDF declarations whose executable Proc forms carry
/// the named host-binding refusal instead of a generic unknown-key error.
fn rdf_keys(n: &Node, allowed: &[&str], at: &str, subject: &str) -> ContractResult<()> {
    object(n, at)?;
    for (key, _) in object(n, at)? {
        if allowed.contains(&key.as_str()) {
            continue;
        }
        if matches!(
            key.as_str(),
            "proc" | "lambda" | "block" | "callable" | "function"
        ) {
            return Err(rdf_host_binding_refusal(
                &pointer(at, key),
                &format!("{subject} Proc has no portable form; declare a {{attribute}} template or a named host binding"),
            ));
        }
        return Err(failure(
            ErrorReason::UnsupportedMapping,
            &pointer(at, key),
            format!("unsupported {subject} member {key}"),
        ));
    }
    Ok(())
}

fn rdf_namespace_reference(
    n: &Node,
    prefixes: &std::collections::BTreeMap<String, String>,
    at: &str,
    missing: &'static str,
) -> ContractResult<()> {
    let namespace = n.get("namespace");
    let uri = n.get("namespace_uri");
    match (namespace, uri) {
        (Some(prefix), None) => {
            let prefix = string(prefix, &pointer(at, "namespace"))?;
            if !prefixes.contains_key(prefix) {
                return Err(failure(
                    ErrorReason::DanglingReference,
                    &pointer(at, "namespace"),
                    format!("namespace prefix {prefix:?} is not declared"),
                ));
            }
            Ok(())
        }
        (None, Some(uri)) => {
            string(uri, &pointer(at, "namespace_uri"))?;
            Ok(())
        }
        (Some(_), Some(_)) => Err(failure(
            ErrorReason::InvalidDocument,
            at,
            "namespace and namespace_uri are mutually exclusive",
        )),
        (None, None) => Err(failure(ErrorReason::InvalidDocument, at, missing)),
    }
}

fn rdf_subject(n: &Node, names: &BTreeSet<&str>, at: &str) -> ContractResult<()> {
    rdf_keys(n, &["template", "host"], at, "RDF subject")?;
    let template = n.get("template");
    let host = n.get("host");
    match (template, host) {
        (Some(template), None) => {
            let template = string(template, &pointer(at, "template"))?;
            rdf_template(template, names, &pointer(at, "template"))
        }
        (None, Some(host)) => {
            let host = string(host, &pointer(at, "host"))?;
            if rdf_identifier(host) {
                Ok(())
            } else {
                Err(invalid(
                    &pointer(at, "host"),
                    format!("host binding name {host:?} is not an identifier"),
                ))
            }
        }
        (Some(_), Some(_)) => Err(failure(
            ErrorReason::InvalidDocument,
            at,
            "subject declares both template and host",
        )),
        (None, None) => Err(failure(
            ErrorReason::InvalidDocument,
            at,
            "subject requires template or host",
        )),
    }
}

/// `{attribute}` template: every placeholder names a declared attribute and
/// braces are balanced. Literal `{`/`}` have no portable escape.
fn rdf_template(template: &str, names: &BTreeSet<&str>, at: &str) -> ContractResult<()> {
    let mut rest = template;
    loop {
        match (rest.find('{'), rest.find('}')) {
            (Some(open), Some(close)) if close < open => {
                return Err(invalid(at, "subject template has an unmatched '}'"))
            }
            (Some(open), _) => {
                let after = &rest[open + 1..];
                let Some(close) = after.find('}') else {
                    return Err(invalid(at, "subject template has an unclosed placeholder"));
                };
                let attribute = &after[..close];
                if attribute.is_empty() || attribute.contains(['{', '}']) {
                    return Err(invalid(at, "subject template placeholder is malformed"));
                }
                if !names.contains(attribute) {
                    return Err(failure(
                        ErrorReason::DanglingReference,
                        at,
                        format!("subject template names unknown attribute {attribute:?}"),
                    ));
                }
                rest = &after[close + 1..];
            }
            (None, Some(_)) => return Err(invalid(at, "subject template has an unmatched '}'")),
            (None, None) => return Ok(()),
        }
    }
}

fn rdf_predicate(
    n: &Node,
    names: &BTreeSet<&str>,
    prefixes: &std::collections::BTreeMap<String, String>,
    at: &str,
) -> ContractResult<()> {
    mapping_keys(
        n,
        &[
            "predicate",
            "namespace",
            "namespace_uri",
            "to",
            "kind",
            "lang_tagged",
            "uri_reference",
        ],
        at,
    )?;
    string(field(n, "predicate", at)?, &pointer(at, "predicate"))?;
    let to = string(field(n, "to", at)?, &pointer(at, "to"))?;
    if !names.contains(to) {
        return Err(failure(
            ErrorReason::DanglingReference,
            &pointer(at, "to"),
            "mapping target attribute missing",
        ));
    }
    rdf_namespace_reference(n, prefixes, at, "namespace or namespace_uri is required")?;
    let kind = match n.get("kind").map(|k| string(k, &pointer(at, "kind"))) {
        Some(Ok("plain")) => Some(crate::contracts::RdfPredicateKind::Plain),
        Some(Ok("lang_tagged")) => Some(crate::contracts::RdfPredicateKind::LangTagged),
        Some(Ok("uri_reference")) => Some(crate::contracts::RdfPredicateKind::UriReference),
        Some(Ok(other)) => {
            return Err(invalid(
                &pointer(at, "kind"),
                format!("unknown RDF predicate kind {other:?}"),
            ))
        }
        Some(Err(error)) => return Err(error),
        None => None,
    };
    for key in ["lang_tagged", "uri_reference"] {
        if let Some(value) = n.get(key) {
            boolean(value, &pointer(at, key))?;
        }
    }
    let lang_tagged = n.get("lang_tagged") == Some(&Node::Bool(true));
    let uri_reference = n.get("uri_reference") == Some(&Node::Bool(true));
    if lang_tagged && uri_reference {
        return Err(invalid(
            at,
            "lang_tagged and uri_reference are mutually exclusive",
        ));
    }
    let flagged = n.get("lang_tagged").is_some() || n.get("uri_reference").is_some();
    let flag_kind = if lang_tagged {
        crate::contracts::RdfPredicateKind::LangTagged
    } else if uri_reference {
        crate::contracts::RdfPredicateKind::UriReference
    } else {
        crate::contracts::RdfPredicateKind::Plain
    };
    if let (Some(kind), true) = (kind, flagged) {
        if kind != flag_kind {
            return Err(invalid(
                at,
                "predicate kind conflicts with lang_tagged/uri_reference",
            ));
        }
    }
    Ok(())
}

fn rdf_member(
    n: &Node,
    names: &BTreeSet<&str>,
    prefixes: &std::collections::BTreeMap<String, String>,
    at: &str,
) -> ContractResult<()> {
    rdf_keys(n, &["attr", "link"], at, "RDF member")?;
    let attr = string(field(n, "attr", at)?, &pointer(at, "attr"))?;
    if !names.contains(attr) {
        return Err(failure(
            ErrorReason::DanglingReference,
            &pointer(at, "attr"),
            "member attribute missing",
        ));
    }
    let Some(link) = n.get("link") else {
        return Ok(());
    };
    let loc = pointer(at, "link");
    match link {
        Node::String(text) => {
            if text.is_empty() {
                Err(invalid(&loc, "member link must not be empty"))
            } else {
                Ok(())
            }
        }
        Node::Object(_) => {
            rdf_keys(
                link,
                &["predicate", "namespace", "namespace_uri", "host"],
                &loc,
                "RDF member link",
            )?;
            let host = link.get("host");
            let predicate = link.get("predicate");
            match (host, predicate) {
                (Some(host), None) => {
                    if link.get("namespace").is_some() || link.get("namespace_uri").is_some() {
                        return Err(failure(
                            ErrorReason::InvalidDocument,
                            &loc,
                            "host binding cannot carry a predicate namespace",
                        ));
                    }
                    let host = string(host, &pointer(&loc, "host"))?;
                    if rdf_identifier(host) {
                        Ok(())
                    } else {
                        Err(invalid(
                            &pointer(&loc, "host"),
                            format!("host binding name {host:?} is not an identifier"),
                        ))
                    }
                }
                (Some(_), Some(_)) => Err(failure(
                    ErrorReason::InvalidDocument,
                    &loc,
                    "predicate_name and link are mutually exclusive",
                )),
                (None, Some(predicate)) => {
                    string(predicate, &pointer(&loc, "predicate"))?;
                    rdf_namespace_reference(
                        link,
                        prefixes,
                        &loc,
                        "namespace is required when predicate_name is provided",
                    )
                }
                (None, None) => Err(failure(
                    ErrorReason::InvalidDocument,
                    &loc,
                    "member link requires predicate or host",
                )),
            }
        }
        _ => Err(invalid(&loc, "member link must be a string or object")),
    }
}

fn rdf_context(n: &Node, at: &str) -> ContractResult<()> {
    mapping_keys(n, &["vocab", "language", "base", "terms"], at)?;
    for key in ["vocab", "language", "base"] {
        if let Some(value) = n.get(key) {
            string(value, &pointer(at, key))?;
        }
    }
    if let Some(terms) = n.get("terms") {
        for (i, term) in array(terms, &pointer(at, "terms"))?.iter().enumerate() {
            let loc = format!("{at}/terms/{i}");
            mapping_keys(
                term,
                &["name", "id", "type", "container", "language", "reverse"],
                &loc,
            )?;
            string(field(term, "name", &loc)?, &pointer(&loc, "name"))?;
            for key in ["id", "type", "container", "language"] {
                if let Some(value) = term.get(key) {
                    let value = string(value, &pointer(&loc, key))?;
                    if key == "container" && value.starts_with('@') {
                        return Err(invalid(
                            &pointer(&loc, key),
                            "container is a bare term-container token (language, set, list, index, id, type, graph, none, direction)",
                        ));
                    }
                }
            }
            if let Some(value) = term.get("reverse") {
                boolean(value, &pointer(&loc, "reverse"))?;
            }
        }
    }
    Ok(())
}

pub(super) fn rdf(n: &Node, names: &BTreeSet<&str>, at: &str) -> ContractResult<()> {
    mapping_keys(
        n,
        &[
            "version",
            "namespaces",
            "subject",
            "types",
            "predicates",
            "members",
            "context",
        ],
        at,
    )?;
    if field(n, "version", at)?.integer() != Some(1) {
        return Err(failure(
            ErrorReason::UnsupportedVersion,
            &pointer(at, "version"),
            "unsupported RDF mapping version",
        ));
    }
    let mut prefixes = std::collections::BTreeMap::new();
    if let Some(namespaces) = n.get("namespaces") {
        for (i, item) in array(namespaces, &pointer(at, "namespaces"))?
            .iter()
            .enumerate()
        {
            let loc = format!("{at}/namespaces/{i}");
            mapping_keys(item, &["prefix", "uri"], &loc)?;
            let prefix = string(field(item, "prefix", &loc)?, &pointer(&loc, "prefix"))?;
            if !rdf_identifier(prefix) {
                return Err(invalid(
                    &pointer(&loc, "prefix"),
                    format!("namespace prefix {prefix:?} is not an identifier"),
                ));
            }
            let uri = string(field(item, "uri", &loc)?, &pointer(&loc, "uri"))?;
            match prefixes.get(prefix) {
                Some(existing) if existing != uri => {
                    return Err(invalid(
                        &pointer(&loc, "prefix"),
                        format!("Prefix '{prefix}' conflicts: {existing} vs {uri}"),
                    ));
                }
                Some(_) => {}
                None => {
                    prefixes.insert(prefix.to_owned(), uri.to_owned());
                }
            }
        }
    }
    if let Some(subject) = n.get("subject") {
        rdf_subject(subject, names, &pointer(at, "subject"))?;
    }
    if let Some(types) = n.get("types") {
        for (i, value) in array(types, &pointer(at, "types"))?.iter().enumerate() {
            string(value, &pointer(&pointer(at, "types"), &i.to_string()))?;
        }
    }
    if let Some(predicates) = n.get("predicates") {
        for (i, item) in array(predicates, &pointer(at, "predicates"))?
            .iter()
            .enumerate()
        {
            rdf_predicate(item, names, &prefixes, &format!("{at}/predicates/{i}"))?;
        }
    }
    if let Some(members) = n.get("members") {
        for (i, item) in array(members, &pointer(at, "members"))?.iter().enumerate() {
            rdf_member(item, names, &prefixes, &format!("{at}/members/{i}"))?;
        }
    }
    if let Some(context) = n.get("context") {
        rdf_context(context, &pointer(at, "context"))?;
    }
    Ok(())
}

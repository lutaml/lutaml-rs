use super::*;
use std::collections::HashSet;

pub(super) fn builtin(n: &Node, at: &str) -> ContractResult<()> {
    let name = string(n, at)?;
    if name == "double" {
        return Err(failure(
            ErrorReason::UnsupportedType,
            at,
            "double is not a portable type; declare float",
        ));
    }
    if !BUILTINS.contains(&name) {
        return Err(failure(
            ErrorReason::UnknownType,
            at,
            format!("unknown builtin {name}"),
        ));
    }
    Ok(())
}
pub(super) fn type_ref(n: &Node, at: &str) -> ContractResult<()> {
    match text(n, "kind", at)? {
        "builtin" => {
            keys(n, &["kind", "name"], at)?;
            builtin(field(n, "name", at)?, &pointer(at, "name"))
        }
        "model" | "value" => {
            keys(n, &["kind", "id"], at)?;
            text(n, "id", at)?;
            Ok(())
        }
        "union" => union_type(n, at),
        _ => Err(failure(
            ErrorReason::UnknownType,
            &pointer(at, "kind"),
            "unknown type kind",
        )),
    }
}

fn union_type(n: &Node, at: &str) -> ContractResult<()> {
    keys(n, &["kind", "members"], at)?;
    let members = array(field(n, "members", at)?, &pointer(at, "members"))?;
    if members.is_empty() {
        return Err(invalid(
            &pointer(at, "members"),
            "union type must be a non-empty array of types",
        ));
    }
    for (index, member) in members.iter().enumerate() {
        let loc = format!("{at}/members/{index}");
        match text(member, "kind", &loc)? {
            "builtin" => {
                keys(member, &["kind", "name"], &loc)?;
                let name = text(member, "name", &pointer(&loc, "name"))?;
                if !matches!(name, "string" | "integer" | "float" | "decimal" | "boolean") {
                    return Err(failure(
                        ErrorReason::UnsupportedType,
                        &pointer(&loc, "name"),
                        format!("unsupported union member type: {name}"),
                    ));
                }
                if name == "string" && index + 1 != members.len() {
                    return Err(invalid(
                        &pointer(&loc, "name"),
                        "a universal catch-all type must be the last union member",
                    ));
                }
            }
            "model" => {
                keys(member, &["kind", "id"], &loc)?;
                text(member, "id", &loc)?;
            }
            _ => {
                return Err(failure(
                    ErrorReason::UnsupportedType,
                    &pointer(&loc, "kind"),
                    "unsupported union member type",
                ))
            }
        }
    }
    Ok(())
}
pub(super) fn attribute(n: &Node, at: &str) -> ContractResult<()> {
    keys(
        n,
        &[
            "name",
            "type",
            "required",
            "collection",
            "default",
            "initialize_empty",
            "discriminator",
            "scalar_members",
            "values",
            "facets",
        ],
        at,
    )?;
    let typ = field(n, "type", at)?;
    type_ref(typ, &pointer(at, "type"))?;
    if let Some(members) = n.get("scalar_members") {
        let loc = pointer(at, "scalar_members");
        if typ.get("kind").and_then(Node::string) != Some("model") {
            return Err(failure(
                ErrorReason::UnsupportedType,
                &loc,
                "polymorphic scalar members require a model attribute",
            ));
        }
        for (index, member) in array(members, &loc)?.iter().enumerate() {
            let member_loc = pointer(&loc, &index.to_string());
            type_ref(member, &member_loc)?;
            if !matches!(
                member.get("kind").and_then(Node::string),
                Some("builtin") | Some("value")
            ) {
                return Err(failure(
                    ErrorReason::UnsupportedType,
                    &pointer(&member_loc, "kind"),
                    "polymorphic scalar members must be builtin or value types",
                ));
            }
        }
    }
    for key in ["required", "initialize_empty"] {
        if let Some(value) = n.get(key) {
            boolean(value, &pointer(at, key))?;
        }
    }
    let collection = n.get("collection").unwrap_or(&Node::Bool(false));
    if collection != &Node::Bool(false) {
        keys(
            collection,
            &["min", "max", "class", "sort"],
            &pointer(at, "collection"),
        )?;
        bounds(collection, &pointer(at, "collection"))?;
        if let Some(c) = collection.get("class") {
            string(c, &format!("{at}/collection/class"))?;
        }
        if let Some(sort) = collection.get("sort") {
            let loc = format!("{at}/collection/sort");
            keys(sort, &["by", "direction", "ties", "missing"], &loc)?;
            attribute_name(text(sort, "by", &loc)?, &format!("{loc}/by"))?;
            for (key, allowed) in [
                ("direction", &["asc", "desc"][..]),
                ("ties", &["input_order"][..]),
                ("missing", &["last"][..]),
            ] {
                if !allowed.contains(&text(sort, key, &loc)?) {
                    return Err(invalid(
                        &pointer(&loc, key),
                        "unsupported collection sort policy",
                    ));
                }
            }
            if typ.get("kind").and_then(Node::string) != Some("model")
                || collection.get("class").is_some()
                || n.get("discriminator").is_some()
                || n.get("scalar_members").is_some()
            {
                return Err(invalid(&loc, "sort requires a plain model collection"));
            }
        }
    }
    let absent = Node::Object(vec![("present".into(), Node::Bool(false))]);
    let default = n.get("default").unwrap_or(&absent);
    let loc = pointer(at, "default");
    if default.get("proc").is_some() || default.get("lambda").is_some() {
        return Err(failure(
            ErrorReason::LambdaDefault,
            &loc,
            crate::capability::clause_detail(
                &crate::capability::MODEL_EXECUTABLE_DEFAULT,
                "executable default",
            ),
        ));
    }
    keys(default, &["present", "value"], &loc)?;
    match (field(default, "present", &loc)?, default.get("value")) {
        (Node::Bool(false), None) => {}
        (Node::Bool(true), Some(value)) => {
            // A float default is one canonical float string (Ruby's float_default):
            // never null, never a collection of floats.
            let float = typ.get("kind").and_then(Node::string) == Some("builtin")
                && typ.get("name").and_then(Node::string) == Some("float");
            if float && (value == &Node::Null || collection != &Node::Bool(false)) {
                return Err(invalid(
                    &pointer(&loc, "value"),
                    "float default must be a canonical float string",
                ));
            }
            if collection == &Node::Bool(false) {
                typed_value(value, typ, &pointer(&loc, "value"))?;
            } else if value != &Node::Null {
                let items = array(value, &pointer(&loc, "value"))?;
                check_count(items.len(), collection, &loc)?;
                for (i, item) in items.iter().enumerate() {
                    typed_value(item, typ, &format!("{loc}/value/{i}"))?;
                }
            }
        }
        _ => {
            return Err(failure(
                ErrorReason::NonSerializableDefault,
                &loc,
                "invalid default presence/value",
            ))
        }
    }
    if let Some(values) = n.get("values") {
        let mut keys = HashSet::new();
        let mut seen = Vec::new();
        for (i, value) in array(values, &pointer(at, "values"))?.iter().enumerate() {
            enum_value(value, typ, &format!("{at}/values/{i}"))?;
            // Hashed identity keeps the duplicate check linear in the list.
            let identity = serde_json::to_string(value).expect("tree nodes serialize");
            if !keys.insert(identity) {
                return Err(invalid(&pointer(at, "values"), "duplicate enum value"));
            }
            seen.push(value);
        }
        if let Some(value) = default.get("value") {
            if value != &Node::Null
                && collection == &Node::Bool(false)
                && !seen.iter().any(|entry| enum_equal(value, entry, typ))
            {
                return Err(failure(
                    ErrorReason::NonSerializableDefault,
                    &loc,
                    "default not in enum",
                ));
            }
        }
    }
    if let Some(d) = n.get("discriminator") {
        discriminator(d, &pointer(at, "discriminator"))?;
    }
    Ok(())
}
pub(super) fn check_count(len: usize, bounds: &Node, at: &str) -> ContractResult<()> {
    let len = len as u64;
    let min = bounds.get("min").and_then(Node::integer).unwrap();
    let max = bounds.get("max").and_then(Node::integer);
    if len < min || max.is_some_and(|m| len > m) {
        return Err(failure(
            ErrorReason::NonSerializableDefault,
            at,
            "collection default violates bounds",
        ));
    }
    Ok(())
}
/// The one lexical rule for exact numbers, shared with `values::ExactDecimal`
/// and `values::ExactInteger` (see `values::is_exact_decimal`/`is_exact_integer`).
pub(super) fn exact(s: &str, decimal: bool) -> bool {
    if decimal {
        crate::values::is_exact_decimal(s)
    } else {
        crate::values::is_exact_integer(s)
    }
}
fn is_integer_name(typ: &Node) -> bool {
    typ.get("name")
        .and_then(Node::string)
        .is_some_and(|n| INTEGER_BUILTINS.contains(&n))
}
pub(super) fn typed_value(value: &Node, typ: &Node, at: &str) -> ContractResult<()> {
    if value == &Node::Null {
        return Ok(());
    }
    let valid = match typ.get("kind").and_then(Node::string) {
        Some("builtin") => match typ.get("name").and_then(Node::string).unwrap() {
            "boolean" => matches!(value, Node::Bool(_)),
            // Ruby exports integer defaults as JSON numbers and refuses strings.
            name if INTEGER_BUILTINS.contains(&name) => {
                matches!(value, Node::Number(v) if (v.as_i64().is_some() || v.as_u64().is_some())
                && match name {
                    "positive_integer" => crate::values::integer_in_range(&v.to_string(), true),
                    "non_negative_integer" => crate::values::integer_in_range(&v.to_string(), false),
                    _ => true,
                })
            }
            "float" => value.string().is_some_and(crate::values::canonical_float),
            "hash" => matches!(value, Node::Object(_)),
            // Every other builtin (decimal, rational, date, time, qname, ...) is its
            // string spelling, exactly as Ruby's exporter writes it (a qname is
            // "prefix:local" or "{uri}local", never an object; decimal and rational
            // are shape-checked only, like Ruby and TS). Float keeps its own rule above.
            _ => matches!(value, Node::String(_)),
        },
        Some("model") => matches!(value, Node::Object(_)),
        Some("value") => true,
        Some("union") => typ
            .get("members")
            .and_then(Node::array)
            .is_some_and(|members| {
                members
                    .iter()
                    .any(|member| typed_value(value, member, at).is_ok())
            }),
        _ => false,
    };
    if !valid {
        return Err(failure(
            ErrorReason::NonSerializableDefault,
            at,
            "default/enum value does not match declared type",
        ));
    }
    Ok(())
}
fn enum_equal(a: &Node, b: &Node, typ: &Node) -> bool {
    if a == b {
        return true;
    }
    if !is_integer_name(typ) {
        return false;
    }
    let integer = |value: &Node| -> Option<num_bigint::BigInt> {
        match value {
            Node::String(s) => s.parse().ok(),
            Node::Number(v) => v
                .as_i64()
                .map(num_bigint::BigInt::from)
                .or_else(|| v.as_u64().map(num_bigint::BigInt::from)),
            _ => None,
        }
    };
    matches!((integer(a),integer(b)),(Some(a),Some(b))if a==b)
}
/// Integer enum literals are typed schema metadata, not instance wire values.
/// Their bounded JSON integer spelling remains numeric in the immutable tree.
pub(super) fn enum_value(value: &Node, typ: &Node, at: &str) -> ContractResult<()> {
    typed_value(value, typ, at)
}
fn facet_bound_text(value: &Node) -> Option<String> {
    match value {
        Node::String(text) => Some(text.clone()),
        Node::Number(number) => {
            if number.as_i64().is_some() || number.as_u64().is_some() {
                Some(number.to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}
pub(super) fn value_type(n: &Node, at: &str) -> ContractResult<()> {
    keys(n, &["base", "facets"], at)?;
    let base_node = field(n, "base", at)?;
    builtin(base_node, &pointer(at, "base"))?;
    let base_name = base_node.string().unwrap_or("");
    let temporal_base = matches!(
        base_name,
        "date" | "date_with_timezone" | "date_time" | "date_time_with_timezone" | "time"
    );
    let facets = field(n, "facets", at)?;
    let facet_entries = object(facets, &pointer(at, "facets"))?;
    let has_any = |keys: &[&str]| keys.iter().any(|key| facets.get(key).is_some());
    if has_any(&[
        "min_inclusive",
        "max_inclusive",
        "min_exclusive",
        "max_exclusive",
    ]) && !crate::values::facets::is_orderable_base(base_name)
    {
        return Err(invalid(
            &pointer(at, "facets"),
            "ordered facets require a numeric or temporal base",
        ));
    }
    if has_any(&[
        "length",
        "min_length",
        "max_length",
        "pattern",
        "white_space",
    ]) && !crate::values::facets::is_string_base(base_name)
    {
        return Err(invalid(
            &pointer(at, "facets"),
            "length and pattern facets require a string base",
        ));
    }
    if has_any(&["total_digits", "fraction_digits"])
        && !crate::values::facets::is_digit_base(base_name)
    {
        return Err(invalid(
            &pointer(at, "facets"),
            "digit facets require an integer or decimal base",
        ));
    }
    for (key, value) in facet_entries {
        let loc = pointer(&pointer(at, "facets"), key);
        match key.as_str() {
            "length" | "min_length" | "max_length" | "total_digits" | "fraction_digits" => {
                bounded(value, &loc)?;
                if key == "total_digits" && value.integer() == Some(0) {
                    return Err(invalid(&loc, "total_digits must be positive"));
                }
            }
            "pattern" => {
                let pattern = string(value, &loc)?;
                if let Some(refusal) = crate::values::facets::pattern_refusal(pattern) {
                    return Err(invalid(
                        &loc,
                        format!("facet pattern is not portable and does not compile in the supported subset: {refusal}"),
                    ));
                }
            }
            "white_space" => {
                if !matches!(string(value, &loc)?, "preserve" | "replace" | "collapse") {
                    return Err(invalid(&loc, "unknown white_space mode"));
                }
            }
            "min_inclusive" | "max_inclusive" | "min_exclusive" | "max_exclusive" => {
                // Ruby ValueDeclarations accepts a safe integer or a plain
                // decimal string; the exporter carries integer bounds verbatim.
                let ok = match value {
                    Node::String(s) => {
                        if temporal_base {
                            crate::values::facets::temporal_parse_ok(s)
                        } else {
                            exact(s, true)
                        }
                    }
                    Node::Number(n) => {
                        n.as_u64().is_some_and(|v| v <= MAX_INTEGER)
                            || n.as_i64().is_some_and(|v| v.unsigned_abs() <= MAX_INTEGER)
                    }
                    _ => false,
                };
                if !ok {
                    return Err(invalid(
                        &loc,
                        if temporal_base {
                            "temporal facet bound requires a date/time string"
                        } else {
                            "exact facet bound requires a bounded integer or decimal string"
                        },
                    ));
                }
            }
            "enumeration" => {
                array(value, &loc)?;
            }
            "source_binding_v1" => {
                if *value != Node::Bool(true) {
                    return Err(invalid(&loc, "source binding marker must be true"));
                }
            }
            _ => return Err(failure(ErrorReason::UnsupportedType, &loc, "unknown facet")),
        }
    }
    for (min, max) in [
        ("min_length", "max_length"),
        ("fraction_digits", "total_digits"),
    ] {
        if let (Some(min), Some(max)) = (
            facets.get(min).and_then(Node::integer),
            facets.get(max).and_then(Node::integer),
        ) {
            if min > max {
                return Err(invalid(&pointer(at, "facets"), "inconsistent facet bounds"));
            }
        }
    }
    if let Some(length) = facets.get("length").and_then(Node::integer) {
        if facets
            .get("min_length")
            .and_then(Node::integer)
            .is_some_and(|min| length < min)
            || facets
                .get("max_length")
                .and_then(Node::integer)
                .is_some_and(|max| length > max)
        {
            return Err(invalid(
                &pointer(at, "facets"),
                "length is outside min/max_length",
            ));
        }
    }
    // Every lower/upper pair must admit a value. Checking all pairs preserves
    // conjunctive bounds, including a weaker inclusive and tighter exclusive bound.
    for lower in ["min_inclusive", "min_exclusive"] {
        for upper in ["max_inclusive", "max_exclusive"] {
            if let (Some(lo), Some(hi)) = (
                facets.get(lower).and_then(facet_bound_text),
                facets.get(upper).and_then(facet_bound_text),
            ) {
                let (lo_after, hi_after) = if temporal_base {
                    let ordering =
                        crate::values::facets::temporal_compare(&lo, &hi).ok_or_else(|| {
                            invalid(
                                &pointer(at, "facets"),
                                "temporal facet bound requires a date/time string",
                            )
                        })?;
                    (
                        ordering == std::cmp::Ordering::Greater,
                        ordering == std::cmp::Ordering::Equal,
                    )
                } else {
                    let lo = crate::values::parse_decimal(&lo)?;
                    let hi = crate::values::parse_decimal(&hi)?;
                    (lo > hi, lo == hi)
                };
                if lo_after || (hi_after && (lower == "min_exclusive" || upper == "max_exclusive"))
                {
                    return Err(invalid(
                        &pointer(at, "facets"),
                        "ordered bounds define an empty interval",
                    ));
                }
            }
        }
    }
    Ok(())
}
// Model defaults are neutral instance data, validated in the resolved graph
// context. A recursive schema is legal; finite default data drives recursion.
pub(super) fn validate_member(
    value: &Node,
    attr: &Node,
    bundle: &Node,
    at: &str,
) -> ContractResult<()> {
    if value == &Node::Null {
        return Ok(());
    }
    let typ = attr.get("type").unwrap();
    let validate_one = |value: &Node, at: &str| -> ContractResult<()> {
        if value == &Node::Null {
            return Ok(());
        }
        let resolved = if let Some(d) = attr.get("discriminator") {
            let member = d.get("attribute").unwrap().string().unwrap();
            let tag = value.get(member).ok_or_else(|| {
                failure(
                    ErrorReason::UnknownDiscriminator,
                    &pointer(at, member),
                    "default discriminator missing",
                )
            })?;
            let wire = match tag {
                Node::String(s) => s.clone(),
                Node::Bool(v) => v.to_string(),
                Node::Number(v) => v.to_string(),
                _ => {
                    return Err(failure(
                        ErrorReason::UnknownDiscriminator,
                        &pointer(at, member),
                        "invalid discriminator value",
                    ))
                }
            };
            Some(
                d.get("cases")
                    .unwrap()
                    .get(&wire)
                    .and_then(Node::string)
                    .ok_or_else(|| {
                        failure(
                            ErrorReason::UnknownDiscriminator,
                            &pointer(at, member),
                            "unknown default discriminator",
                        )
                    })?,
            )
        } else if typ.get("kind").and_then(Node::string) == Some("model") {
            typ.get("id").and_then(Node::string)
        } else {
            None
        };
        if let Some(id) = resolved {
            let model = bundle.get("models").unwrap().get(id).ok_or_else(|| {
                failure(ErrorReason::DanglingReference, at, "unknown default model")
            })?;
            let attrs = model
                .get("attributes")
                .and_then(Node::array)
                .ok_or_else(|| invalid(at, "invalid target model"))?;
            for (key, _) in object(value, at)? {
                if !attrs
                    .iter()
                    .any(|a| a.get("name").and_then(Node::string) == Some(key))
                {
                    return Err(failure(
                        ErrorReason::NonSerializableDefault,
                        &pointer(at, key),
                        "unknown model default member",
                    ));
                }
            }
            for attr in attrs {
                let name = text(attr, "name", at)?;
                if let Some(value) = value.get(name) {
                    validate_member(value, attr, bundle, &pointer(at, name))?;
                } else if attr.get("required") == Some(&Node::Bool(true))
                    && attr.get("default").and_then(|d| d.get("present")) != Some(&Node::Bool(true))
                {
                    return Err(failure(
                        ErrorReason::NonSerializableDefault,
                        &pointer(at, name),
                        "required model default member missing",
                    ));
                }
            }
        } else if typ.get("kind").and_then(Node::string) == Some("value") {
            let id = typ.get("id").unwrap().string().unwrap();
            let definition =
                bundle.get("value_types").unwrap().get(id).ok_or_else(|| {
                    failure(ErrorReason::DanglingReference, at, "unknown value type")
                })?;
            let base = Node::Object(vec![
                ("kind".into(), Node::String("builtin".into())),
                ("name".into(), definition.get("base").unwrap().clone()),
            ]);
            typed_value(value, &base, at)?;
        } else {
            typed_value(value, typ, at)?;
        }
        if let Some(values) = attr.get("values") {
            if !values
                .array()
                .unwrap()
                .iter()
                .any(|entry| enum_equal(value, entry, typ))
            {
                return Err(failure(
                    ErrorReason::NonSerializableDefault,
                    at,
                    "value is not in enum",
                ));
            }
        }
        Ok(())
    };
    if attr
        .get("collection")
        .is_none_or(|v| v == &Node::Bool(false))
    {
        validate_one(value, at)
    } else {
        let items = array(value, at)?;
        check_count(items.len(), attr.get("collection").unwrap(), at)?;
        for (i, item) in items.iter().enumerate() {
            validate_one(item, &pointer(at, &i.to_string()))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod builtin_restriction_parity {
    use crate::{
        contracts::{ErrorReason, InputFormat},
        lml::load,
    };
    use serde_json::{json, Value};

    fn definition(facets: Value) -> Vec<u8> {
        let base = if facets.get("length").is_some() || facets.get("white_space").is_some() {
            "string"
        } else {
            "decimal"
        };
        serde_json::to_vec(
            &json!({"lml_bundle":1,"roots":[],"models":{},"value_types":{
            "Restricted":{"base":base,"facets":facets}
        },"capabilities":[]}),
        )
        .unwrap()
    }

    #[test]
    fn contradictory_facets_and_unknown_whitespace_are_rejected_at_their_location() {
        for (facets, suffix) in [
            (json!({"length":2,"min_length":3}), ""),
            (json!({"length":4,"max_length":3}), ""),
            (json!({"min_inclusive":"2","max_inclusive":"1"}), ""),
            (json!({"min_exclusive":"1","max_inclusive":"1.00"}), ""),
            (json!({"min_inclusive":"1","max_exclusive":"1"}), ""),
            (
                json!({"min_inclusive":"0","min_exclusive":"2","max_inclusive":"2"}),
                "",
            ),
            (
                json!({"min_inclusive":"9007199254740993.0002","max_inclusive":"9007199254740993.0001"}),
                "",
            ),
            (json!({"white_space":"trim"}), "/white_space"),
            (json!({"total_digits":0}), "/total_digits"),
        ] {
            let error = load(&definition(facets), InputFormat::Json).unwrap_err();
            assert_eq!(error.reason, ErrorReason::InvalidDocument);
            assert_eq!(
                error.location,
                format!("/value_types/Restricted/facets{suffix}")
            );
        }
        for facets in [
            json!({"length":3,"min_length":3,"max_length":3}),
            json!({"min_inclusive":"1","max_inclusive":"1.00"}),
            json!({"min_exclusive":"1","max_exclusive":"1.0000000000000001"}),
            json!({"white_space":"preserve"}),
            json!({"white_space":"replace"}),
            json!({"white_space":"collapse"}),
            json!({"total_digits":1,"fraction_digits":0}),
        ] {
            load(&definition(facets), InputFormat::Json).unwrap();
        }
    }

    #[test]
    fn restricted_integer_defaults_and_enums_enforce_the_builtin_domain() {
        for (name, value, accepted) in [
            ("positive_integer", 0, false),
            ("positive_integer", -1, false),
            ("positive_integer", 1, true),
            ("non_negative_integer", -1, false),
            ("non_negative_integer", 0, true),
            ("integer", -1, true),
        ] {
            for key in ["default", "values"] {
                let mut attr = json!({"name":"number","type":{"kind":"builtin","name":name}});
                attr[key] = if key == "default" {
                    json!({"present":true,"value":value})
                } else {
                    json!([value])
                };
                let doc =
                    json!({"lml":2,"model":"Numbers","register":"default","attributes":[attr]});
                let result = load(&serde_json::to_vec(&doc).unwrap(), InputFormat::Json);
                assert_eq!(result.is_ok(), accepted, "{name}: {key} {value}");
                if let Err(error) = result {
                    assert_eq!(error.reason, ErrorReason::NonSerializableDefault);
                    let suffix = if key == "default" {
                        "default/value"
                    } else {
                        "values/0"
                    };
                    assert!(error.location.ends_with(suffix), "{}", error.location);
                }
            }
        }
    }
}

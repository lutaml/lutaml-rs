//! Portable custom adapter contract and request-time engine selection
//! (lutaml-rs#153).

use lutaml_rs::capability::{lookup, CapabilityStatus};
use lutaml_rs::lanes::engine::{
    default_engine, engine_available, engine_names, engine_probe, engine_probes, engine_specs,
    select_engine, EngineError, EngineKind, EngineSelection,
};
use lutaml_rs::lanes::LaneFamily;
use lutaml_rs::plan::PlanFormat;
use lutaml_rs::registry::{
    CustomAdapter, DocumentDeclaration, DocumentQuery, FormatKind, ParsedBody, RegistryBuilder,
    RegistryError,
};
use lutaml_rs::value::Value;
use std::sync::Arc;

struct CommaAdapter;

impl CustomAdapter for CommaAdapter {
    fn parse(
        &self,
        _declaration: &DocumentDeclaration,
        input: &[u8],
    ) -> Result<ParsedBody, String> {
        let text = std::str::from_utf8(input).map_err(|e| e.to_string())?;
        Ok(ParsedBody::Value(Value::array(
            text.split(',').map(|item| Value::string(item.trim())),
        )))
    }

    fn emit(
        &self,
        _declaration: &DocumentDeclaration,
        body: &ParsedBody,
    ) -> Result<Vec<u8>, String> {
        let value = body.as_value().ok_or("expected a neutral value body")?;
        let items = value.as_array().ok_or("expected an array")?;
        let rendered: Vec<&str> = items
            .iter()
            .map(|item| item.as_str().ok_or("expected a string"))
            .collect::<Result<_, _>>()?;
        Ok(rendered.join(",").into_bytes())
    }
}

struct ReversingAdapter;

impl CustomAdapter for ReversingAdapter {
    fn parse(
        &self,
        _declaration: &DocumentDeclaration,
        input: &[u8],
    ) -> Result<ParsedBody, String> {
        let text = std::str::from_utf8(input).map_err(|e| e.to_string())?;
        Ok(ParsedBody::Value(Value::string(
            text.chars().rev().collect::<String>(),
        )))
    }

    fn emit(
        &self,
        _declaration: &DocumentDeclaration,
        body: &ParsedBody,
    ) -> Result<Vec<u8>, String> {
        let value = body.as_value().ok_or("expected a neutral value body")?;
        let text = value.as_str().ok_or("expected a string")?;
        Ok(text.chars().rev().collect::<String>().into_bytes())
    }
}

fn csv_declaration() -> DocumentDeclaration {
    DocumentDeclaration::new("csvlike", FormatKind::Custom)
        .with_extensions(["csvl"])
        .with_media_types(["text/csvlike"])
        .with_probes([lutaml_rs::registry::ContentProbe::leading("csv:")])
}

#[test]
fn bound_custom_adapter_parses_and_emits_through_the_registry() {
    let registry = RegistryBuilder::builtin()
        .register_custom(csv_declaration(), Arc::new(CommaAdapter))
        .unwrap()
        .build();
    assert!(registry.has_custom_adapter("csvlike"));
    let parsed = registry
        .parse(&DocumentQuery::from_path("data.csvl").with_content(b"a, b,c".as_slice()))
        .unwrap();
    assert_eq!(parsed.declaration(), "csvlike");
    assert_eq!(parsed.format(), FormatKind::Custom);
    let value = parsed.as_value().unwrap();
    assert_eq!(value.as_array().unwrap().len(), 3);
    assert_eq!(value.as_array().unwrap()[1].as_str(), Some("b"));
    let body = parsed.body.clone();
    let emitted = registry.emit("csvlike", &body).unwrap();
    assert_eq!(emitted, b"a,b,c");
    let round_trip = registry
        .parse(&DocumentQuery::from_path("data.csvl").with_content(emitted.as_slice()))
        .unwrap();
    assert_eq!(round_trip.as_value(), parsed.as_value());

    // Detection by media type and content probe uses the declaration.
    let by_media = registry
        .parse(
            &DocumentQuery::new()
                .with_media_type("text/csvlike")
                .with_content(b"x,y".as_slice()),
        )
        .unwrap();
    assert_eq!(by_media.declaration(), "csvlike");
    let by_probe = registry
        .parse(&DocumentQuery::new().with_content(b"csv:x,y".as_slice()))
        .unwrap();
    assert_eq!(by_probe.declaration(), "csvlike");

    // Cloning keeps the shared adapter; Debug prints without adapter internals.
    let clone = registry.clone();
    let text = format!("{clone:?}");
    assert!(text.contains("csvlike"), "{text}");
}

#[test]
fn unbound_and_replaced_custom_declarations_refuse_by_name() {
    let unbound = RegistryBuilder::new()
        .register(csv_declaration())
        .unwrap()
        .build();
    let error = unbound
        .parse(&DocumentQuery::from_path("x.csvl").with_content(b"a,b".as_slice()))
        .unwrap_err();
    match error {
        RegistryError::Parse { detail, .. } => {
            assert_eq!(
                lutaml_rs::capability::parse_refusal_clause(&detail),
                Some("format.custom-adapter")
            );
            assert!(detail.contains("custom format declaration has no bound adapter"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    let body = ParsedBody::Value(Value::array([Value::string("a")]));
    let error = unbound.emit("csvlike", &body).unwrap_err();
    match error {
        RegistryError::Parse { detail, .. } => {
            assert_eq!(
                lutaml_rs::capability::parse_refusal_clause(&detail),
                Some("format.custom-adapter")
            );
        }
        other => panic!("unexpected error: {other:?}"),
    }

    // replace/unregister drop the bound adapter; replace_custom rebinds it.
    let mut builder = RegistryBuilder::builtin()
        .register_custom(csv_declaration(), Arc::new(CommaAdapter))
        .unwrap();
    let registry = builder.clone().replace(csv_declaration()).unwrap().build();
    assert!(!registry.has_custom_adapter("csvlike"));
    let replaced = builder
        .clone()
        .replace_custom(csv_declaration(), Arc::new(ReversingAdapter))
        .unwrap()
        .build();
    let parsed = replaced
        .parse(&DocumentQuery::from_path("x.csvl").with_content(b"abc".as_slice()))
        .unwrap();
    assert_eq!(parsed.as_value().unwrap().as_str(), Some("cba"));
    assert!(builder.unregister("csvlike").is_some());
    assert!(!builder.build().has_custom_adapter("csvlike"));

    // A non-custom declaration cannot bind a custom adapter.
    let error = RegistryBuilder::new()
        .register_custom(
            DocumentDeclaration::new("json2", FormatKind::Json),
            Arc::new(CommaAdapter),
        )
        .unwrap_err();
    assert!(matches!(error, RegistryError::InvalidDeclaration { .. }));
    // Built-in formats keep their codecs; portable emit refuses them by name.
    let builtin = RegistryBuilder::builtin().build();
    let error = builtin
        .emit("json", &ParsedBody::Value(Value::Null))
        .unwrap_err();
    assert!(matches!(error, RegistryError::InvalidRequest { .. }));
}

#[test]
fn engine_selection_maps_ruby_names_to_compiled_engines() {
    // Serialization format names map to explicit selections; availability is
    // compiled-in, never environment-driven.
    let json_standard = select_engine(PlanFormat::Json, Some("standard")).unwrap();
    assert_eq!(json_standard, EngineSelection::HostCodec);
    assert_eq!(
        select_engine(PlanFormat::Json, Some("standard_json")).unwrap(),
        EngineSelection::HostCodec
    );
    assert_eq!(
        select_engine(PlanFormat::Json, Some("yeptris")).unwrap(),
        if cfg!(feature = "yaml") {
            EngineSelection::Lane(LaneFamily::Yeptris)
        } else {
            EngineSelection::Unavailable {
                engine: "yeptris",
                reason: "the yeptris lane feature (`yaml`) is not compiled into this build",
            }
        }
    );
    for ruby_only in ["oj", "multi_json"] {
        let selection = select_engine(PlanFormat::Json, Some(ruby_only)).unwrap();
        assert!(!selection.is_available(), "{ruby_only}");
        assert!(selection.describe().starts_with("unavailable:"));
    }
    assert_eq!(
        select_engine(PlanFormat::Yaml, Some("standard"))
            .unwrap()
            .lane(),
        if cfg!(feature = "yaml") {
            Some(LaneFamily::Yeptris)
        } else {
            None
        }
    );
    assert_eq!(
        select_engine(PlanFormat::Toml, Some("teptris")).unwrap(),
        if cfg!(feature = "toml") {
            EngineSelection::Lane(LaneFamily::Teptris)
        } else {
            EngineSelection::Unavailable {
                engine: "teptris",
                reason: "the teptris lane feature (`toml`) is not compiled into this build",
            }
        }
    );
    for ruby_only in ["tomlib", "toml_rb"] {
        assert!(!select_engine(PlanFormat::Toml, Some(ruby_only))
            .unwrap()
            .is_available());
    }
    assert_eq!(
        select_engine(PlanFormat::Xml, Some("moxml")).unwrap(),
        if cfg!(feature = "xml") {
            EngineSelection::HostCodec
        } else {
            EngineSelection::Unavailable {
                engine: "moxml",
                reason: "the xml feature (moxml binding) is not compiled",
            }
        }
    );
    assert_eq!(
        select_engine(PlanFormat::Xml, Some("leptris")).unwrap(),
        if cfg!(feature = "leptris") {
            EngineSelection::Lane(LaneFamily::Leptris)
        } else {
            EngineSelection::Unavailable {
                engine: "leptris",
                reason: "the leptris lane feature is not compiled into this build",
            }
        }
    );
    for ruby_only in ["nokogiri", "rexml"] {
        assert!(!select_engine(PlanFormat::Xml, Some(ruby_only))
            .unwrap()
            .is_available());
    }
    assert_eq!(
        select_engine(PlanFormat::Hash, Some("standard")).unwrap(),
        EngineSelection::HostCodec
    );
    assert!(engine_available(PlanFormat::Json, "standard"));
    assert!(!engine_available(PlanFormat::Json, "oj"));
    // Names are trimmed and case-insensitive.
    assert_eq!(
        select_engine(PlanFormat::Json, Some(" STANDARD ")).unwrap(),
        EngineSelection::HostCodec
    );
    // Default selection matches the compiled feature set.
    assert_eq!(
        default_engine(PlanFormat::Json),
        if cfg!(feature = "yaml") {
            EngineSelection::Lane(LaneFamily::Yeptris)
        } else {
            EngineSelection::HostCodec
        }
    );
    assert_eq!(default_engine(PlanFormat::Hash), EngineSelection::HostCodec);
    assert_eq!(
        select_engine(PlanFormat::Json, None).unwrap(),
        default_engine(PlanFormat::Json)
    );
}

#[test]
fn engine_selection_reports_unknown_names_like_ruby() {
    let error = select_engine(PlanFormat::Json, Some("bogus")).unwrap_err();
    match &error {
        EngineError::UnknownAdapter {
            format,
            engine,
            available,
        } => {
            assert_eq!(*format, PlanFormat::Json);
            assert_eq!(engine, "bogus");
            assert_eq!(available.as_slice(), engine_names(PlanFormat::Json));
        }
    }
    assert_eq!(
        error.to_string(),
        "Unknown adapter type: `bogus` for `json` format. Available adapters for `json`: `standard`, `standard_json`, `multi_json`, `oj`, `yeptris`"
    );
    for format in [
        PlanFormat::Xml,
        PlanFormat::Json,
        PlanFormat::Jsonl,
        PlanFormat::Yaml,
        PlanFormat::Yamls,
        PlanFormat::Toml,
        PlanFormat::Hash,
    ] {
        for name in engine_names(format) {
            let selection = select_engine(format, Some(*name))
                .unwrap_or_else(|error| panic!("{format} {name}: {error}"));
            let spec = engine_specs(format)
                .into_iter()
                .find(|spec| spec.name == *name)
                .unwrap();
            assert!(matches!(
                spec.selection,
                EngineKind::Lane | EngineKind::HostCodec | EngineKind::RubyHostOnly
            ));
            // The probe agrees with request-time selection for every name.
            let probe = engine_probe(format, name).unwrap();
            assert_eq!(probe.name, *name);
            assert_eq!(probe.kind, spec.selection);
            assert_eq!(probe.available, selection.is_available(), "{format} {name}");
            assert_eq!(probe.selection, selection.describe(), "{format} {name}");
            assert_eq!(
                probe.refusal_clause.is_some(),
                spec.selection == EngineKind::RubyHostOnly,
                "{format} {name}"
            );
        }
        assert_eq!(
            engine_probes(format).len(),
            engine_names(format).len(),
            "{format}"
        );
    }

    // JSONL and YAMLS engine names classify consistently with selection.
    for (format, name, kind) in [
        (PlanFormat::Jsonl, "standard", EngineKind::HostCodec),
        (PlanFormat::Jsonl, "standard_json", EngineKind::HostCodec),
        (PlanFormat::Jsonl, "yeptris", EngineKind::Lane),
        (PlanFormat::Jsonl, "oj", EngineKind::RubyHostOnly),
        (PlanFormat::Yamls, "standard", EngineKind::Lane),
        (PlanFormat::Yamls, "standard_yaml", EngineKind::Lane),
        (PlanFormat::Yamls, "yeptris", EngineKind::Lane),
        (PlanFormat::Hash, "standard_hash", EngineKind::HostCodec),
    ] {
        let spec = engine_specs(format)
            .into_iter()
            .find(|spec| spec.name == name)
            .unwrap();
        assert_eq!(spec.selection, kind, "{format} {name}");
    }
    let probe = engine_probe(PlanFormat::Json, "oj").unwrap();
    assert_eq!(probe.kind, EngineKind::RubyHostOnly);
    assert!(!probe.available);
    assert!(probe.selection.starts_with("unavailable:"));
    assert_eq!(
        probe.refusal_clause,
        Some("format.engine-selection.ruby-engine")
    );
    let probe = engine_probe(PlanFormat::Json, "standard").unwrap();
    assert_eq!(probe.kind, EngineKind::HostCodec);
    assert!(probe.available);
    assert_eq!(probe.refusal_clause, None);

    assert_eq!(
        lookup("format.engine-selection.ruby-engine")
            .unwrap()
            .status,
        CapabilityStatus::RubyHostOnly
    );
    assert_eq!(
        lookup("format.custom-adapter.ruby-host").unwrap().status,
        CapabilityStatus::RubyHostOnly
    );
    assert_eq!(
        lookup("format.engine-selection").unwrap().status,
        CapabilityStatus::Supported
    );
}

#[test]
fn adapter_probes_report_bound_and_unbound_custom_declarations() {
    let bound = RegistryBuilder::builtin()
        .register_custom(csv_declaration(), Arc::new(CommaAdapter))
        .unwrap()
        .build();
    let probe = bound.adapter_probe("csvlike").unwrap();
    assert_eq!(probe.declaration, "csvlike");
    assert_eq!(probe.format, FormatKind::Custom);
    assert!(probe.bound);
    assert_eq!(probe.refusal_clause, None);
    let json = bound.adapter_probe("json").unwrap();
    assert!(json.bound);
    assert_eq!(json.format, FormatKind::Json);
    assert_eq!(json.refusal_clause, None);
    assert!(bound
        .adapter_capabilities()
        .iter()
        .any(|probe| probe.declaration == "csvlike" && probe.bound));

    let unbound = RegistryBuilder::new()
        .register(csv_declaration())
        .unwrap()
        .build();
    let probe = unbound.adapter_probe("csvlike").unwrap();
    assert!(!probe.bound);
    assert_eq!(probe.refusal_clause, Some("format.custom-adapter"));
    assert!(unbound.adapter_probe("missing").is_err());
}

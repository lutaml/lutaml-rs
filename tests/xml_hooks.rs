//! XML serialization hooks on the shared tiny fixture (SymbolLike content hook, Mixed element hooks).
#![cfg(feature = "xml")]
mod support;

const BUNDLE: &[u8] = include_bytes!("fixtures/xml_hooks/bundle.json");
const CHECKSUM: &str = "sha256:a8521cab2de342127d6e109d21b6ad531cd946893133afc4710666f27756d613";

#[test]
fn the_shared_fixture_has_the_producer_checksum() {
    let snapshot = lutaml_rs::lml::load(BUNDLE, lutaml_rs::contracts::InputFormat::Json).unwrap();
    assert_eq!(snapshot.checksum(), CHECKSUM);
}

#[test]
fn generated_typed_xml_codecs_run_handwritten_hooks() {
    let run = support::run_consumer(
        "xml-hooks-consumer",
        BUNDLE,
        &[
            ("hooks.rs", include_str!("fixtures/xml_hooks/hooks.rs")),
            (
                "pilot_tests.rs",
                include_str!("fixtures/xml_hooks/consumer_tests.rs"),
            ),
        ],
        "pub mod hooks;\n#[cfg(test)]\nmod pilot_tests;\n",
        "\"xml\"",
        &Default::default(),
    );
    assert!(run.stdout.contains("3 passed"), "{}", run.stdout);
}

const NESTED_BUNDLE: &[u8] = include_bytes!("fixtures/nested_xml_hooks_bundle.json");
const NESTED_HOOKS: &str = r#"
//! Handwritten XML hooks for the nested hooked fixture.
use super::contracts::ContractResult;
use super::models::*;
use super::xml_codecs::*;
use super::xml_rt::moxml_binding::moxml::document::{ElementSpec, QName};
use super::xml_rt::moxml_binding::{XmlElement, XmlParent};

#[derive(Default, Debug)]
pub struct State {
    pub calls: Vec<&'static str>,
}

pub struct Real;
impl NestedXmlHookFixtures_LeafXmlHooks<State> for Real {
    fn name_from_xml(&self, model: &mut NestedXmlHookFixtures_Leaf, value: &XmlElement<'_>, state: &mut State) -> ContractResult<()> {
        state.calls.push("name_from_xml");
        model.name = Presence::Value(value.text());
        Ok(())
    }
    fn name_to_xml(&self, model: &NestedXmlHookFixtures_Leaf, parent: &mut XmlParent, state: &mut State) -> ContractResult<()> {
        state.calls.push("name_to_xml");
        if let Presence::Value(name) = &model.name {
            parent.add_element(ElementSpec::new(QName::local("name")).text(name));
        }
        Ok(())
    }
}
"#;
const NESTED_CONSUMER_TESTS: &str = r#"
//! Compiled inside the generated consumer: nested hooked XML model.
use super::contracts::ErrorReason;
use super::models::*;
use super::nested_hooks::{Real, State};
use super::xml_codecs::*;

const DOC: &str = "<holder><child><name>N</name></child></holder>";

#[test]
fn nested_xml_model_runs_child_hooks_in_both_directions() {
    let mut state = State::default();
    let model = read_NestedXmlHookFixtures_Holder_xml_with(DOC.as_bytes(), &Real, &mut state).unwrap();
    assert_eq!(state.calls, ["name_from_xml"]);
    match &model.child {
        Presence::Value(child) => assert_eq!(child.name, Presence::Value("N".to_string())),
        other => panic!("unexpected child {other:?}"),
    }
    let out = write_NestedXmlHookFixtures_Holder_xml_with(&model, &Real, &mut state).unwrap();
    assert_eq!(state.calls, ["name_from_xml", "name_to_xml"]);
    let again = read_NestedXmlHookFixtures_Holder_xml_with(out.as_bytes(), &Real, &mut State::default()).unwrap();
    assert_eq!(again, model);
}

#[test]
fn nested_xml_without_hooks_fails_by_name() {
    let error = read_NestedXmlHookFixtures_Holder_xml(DOC.as_bytes()).unwrap_err();
    assert_eq!(error.reason, ErrorReason::CustomSerialization);
    assert_eq!(error.location, "/");
    assert_eq!(error.rule.as_deref(), Some("name_from_xml"));
}
"#;

#[test]
fn nested_hooked_xml_models_thread_the_hook_context() {
    let run = support::run_consumer(
        "xml-nested-hooks-consumer",
        NESTED_BUNDLE,
        &[
            ("nested_hooks.rs", NESTED_HOOKS),
            ("nested_tests.rs", NESTED_CONSUMER_TESTS),
        ],
        "pub mod nested_hooks;\n#[cfg(test)]\nmod nested_tests;\n",
        "\"xml\"",
        &Default::default(),
    );
    assert!(run.stdout.contains("2 passed"), "{}", run.stdout);
}

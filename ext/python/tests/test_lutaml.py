import json
from pathlib import Path

import pytest
import yaml

import lutaml
import lutaml_rs

FIXTURE_PATH = (
    Path(__file__).resolve().parents[3]
    / "tests"
    / "fixtures"
    / "ruby_portable_interop.json"
)
FIXTURE = json.loads(FIXTURE_PATH.read_text(encoding="utf-8"))
BUNDLE = FIXTURE["bundle"]
BUNDLE_TEXT = json.dumps(BUNDLE)


def test_validate_bundle_reports_compiled_identity():
    identity = lutaml.validate_bundle()
    assert set(identity) == {"id", "version", "checksum"}
    assert identity["id"] == BUNDLE["roots"][0]
    assert identity["version"] == BUNDLE["lml_bundle"]
    assert identity["checksum"].startswith("sha256:")
    assert identity["checksum"] == lutaml.validate_portable(BUNDLE_TEXT)["checksum"]


def test_validate_bundle_takes_no_runtime_input():
    with pytest.raises(TypeError):
        lutaml.validate_bundle(BUNDLE_TEXT)


def test_lutaml_rs_reexports_the_same_surface():
    assert lutaml_rs.validate_bundle() == lutaml.validate_bundle()
    assert lutaml_rs.Record is lutaml.Record
    assert lutaml_rs.PortableBundle is lutaml.PortableBundle
    assert lutaml_rs.__version__ == lutaml.__version__


def test_record_round_trips_every_portable_output():
    outputs = FIXTURE["outputs"]
    assert outputs
    for portable in outputs:
        record = lutaml.Record.parse(portable)
        assert isinstance(record, lutaml.Record)
        assert record.serialize() == portable
        assert lutaml.Record.from_json(portable).to_json() == portable


def test_record_rejects_numeric_json_at_the_portable_boundary():
    with pytest.raises(ValueError) as error:
        lutaml.Record.parse('{"count":5}')
    assert isinstance(error.value, lutaml.LutamlError)
    assert "portable-exact-json-v1" in str(error.value)


def test_portable_validate_and_write():
    info = lutaml.validate_portable(BUNDLE_TEXT)
    assert info["id"] == BUNDLE["roots"][0]
    assert info["version"] == BUNDLE["lml_bundle"]
    checksum = info["checksum"]

    canonical = lutaml.write_portable(BUNDLE_TEXT)
    assert canonical == lutaml.write_portable(canonical)
    assert json.loads(canonical) == BUNDLE
    assert lutaml.validate_portable(canonical)["checksum"] == checksum

    # bytes input is accepted too
    assert lutaml.write_portable(BUNDLE_TEXT.encode("utf-8")) == canonical


def test_portable_bundle_object():
    bundle = lutaml.PortableBundle.load(BUNDLE_TEXT)
    assert bundle.id == BUNDLE["roots"][0]
    assert bundle.version == BUNDLE["lml_bundle"]
    assert bundle.roots == BUNDLE["roots"]
    assert bundle.checksum.startswith("sha256:")
    assert bundle.write() == bundle.canonical_json
    assert json.loads(bundle.canonical_json) == BUNDLE
    bundle.verify_checksum(bundle.checksum)
    with pytest.raises(ValueError):
        bundle.verify_checksum("sha256:" + "0" * 64)

    typed = json.loads(bundle.bundle_json())
    assert typed["roots"] == BUNDLE["roots"]
    assert set(typed["models"]) == set(BUNDLE["models"])
    assert repr(bundle).startswith("PortableBundle(")


def test_portable_bundle_accepts_yaml():
    yaml_text = yaml.safe_dump(BUNDLE, sort_keys=False)
    from_yaml = lutaml.PortableBundle.from_yaml(yaml_text)
    from_json = lutaml.PortableBundle.from_json(BUNDLE_TEXT)
    assert from_yaml.checksum == from_json.checksum
    assert from_yaml.canonical_json == from_json.canonical_json
    assert lutaml.validate_portable(yaml_text, format="yaml")["checksum"] == from_json.checksum
    assert lutaml.write_portable(yaml_text, format="yml") == from_json.canonical_json


def test_portable_validation_refusals():
    with pytest.raises(lutaml.LutamlError):
        lutaml.validate_portable("{")
    with pytest.raises(lutaml.LutamlError):
        lutaml.validate_portable(json.dumps({"lml": 2}))
    with pytest.raises(ValueError, match="unsupported portable format"):
        lutaml.validate_portable(BUNDLE_TEXT, format="toml")
    with pytest.raises(TypeError):
        lutaml.validate_portable(42)


def test_generator_surface_matches_compiled_model():
    names = lutaml.model_names(BUNDLE_TEXT)
    assert names == {model_id: "Interop_Rec" for model_id in [BUNDLE["roots"][0]]} | {
        model_id: "Interop_Tag"
        for model_id in BUNDLE["models"]
        if model_id != BUNDLE["roots"][0]
    }

    models = lutaml.generate_models(BUNDLE_TEXT)
    assert set(models) == {"models.rs"}
    assert f"pub struct {names[BUNDLE['roots'][0]]}" in models["models.rs"]

    codecs = lutaml.generate_json_codecs(BUNDLE_TEXT)
    assert set(codecs) == {"json_codecs.rs"}
    assert f"fn read_{names[BUNDLE['roots'][0]]}_json" in codecs["json_codecs.rs"]

    # bindings accepted in both direct and CLI shapes; empty bindings are fine.
    assert lutaml.generate_models(BUNDLE_TEXT, bindings={}) == models
    assert lutaml.generate_models(BUNDLE_TEXT, bindings={"types": {}}) == models


def test_capabilities_and_version():
    assert "compiled-interop" in lutaml.capabilities()
    assert "portable-v2" in lutaml.capabilities()
    assert isinstance(lutaml.__version__, str)
    assert lutaml.__version__


def test_canonical_equivalence_matches_rust_canon_when_compiled():
    if "canonical-equivalence" not in lutaml.capabilities():
        pytest.skip("build with the `canon` feature to expose canonical-equivalence")
    assert lutaml.canonical_form("xml", '<r b="2" a="1"/>') == '<r a="1" b="2"></r>'
    assert (
        lutaml.canonical_digest("xml", '<r b="2" a="1"/>')
        == "c26e858d13007de4510422bd23a80bd7fd6bababd661a242586896ab2fae7023"
    )
    assert lutaml.canonical_equivalent("json", '{"b":2,"a":1}', '{"a":1,"b":2}')
    assert not lutaml.canonical_equivalent("json", '{"a":1}', '{"a":2}')
    diff = json.loads(lutaml.canonical_diff("json", '{"a":1}', '{"a":2}'))
    assert diff["equivalent"] is False
    assert diff["differences"][0]["path"] == "a"
    with pytest.raises(lutaml.LutamlError):
        lutaml.canonical_form("toml", "a = 1")

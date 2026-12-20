"""Grammar-lens and constrained-decoding cross-runtime conformance.

Pins the same shared golden fixture as the Rust, Ruby and WASM suites:
``tests/fixtures/grammar/constrained_states.json`` (descriptors, states and
allowed tokens) plus the grammar-lens values/canonical-sha256 pins.
"""

import json
from pathlib import Path

import pytest

import lutaml

GRAMMAR_FIXTURE = (
    Path(__file__).resolve().parents[3] / "tests" / "fixtures" / "grammar"
)

pytestmark = pytest.mark.skipif(
    "grammar" not in lutaml.capabilities(),
    reason="build with the `grammar` feature to expose the grammar surface",
)

ARTIFACTS = {
    "ini": "ini.artifact.json",
    "ports": "ports.artifact.json",
    "pubid": "pubid_gb.artifact.json",
}


def _artifact(name: str) -> str:
    return (GRAMMAR_FIXTURE / name).read_text(encoding="utf-8")


def _golden() -> dict:
    return json.loads(
        (GRAMMAR_FIXTURE / "constrained_states.json").read_text(encoding="utf-8")
    )


def test_constrained_descriptors_match_the_shared_golden():
    golden = _golden()
    for name, pin in golden["descriptors"].items():
        descriptor = json.loads(
            lutaml.grammar_constrained_descriptor(
                _artifact(ARTIFACTS[name]), pin["entry"]
            )
        )
        assert descriptor["format"] == pin["format"], name
        assert descriptor["root"] == pin["root"], name
        assert descriptor["grammar"] == pin["grammar"], name
        assert descriptor["version"] == pin["version"], name
        assert descriptor["source_hash"] == pin["source_hash"], name
        assert descriptor["semantics_hash"] == pin["semantics_hash"], name
        assert descriptor["checksum"] == pin["checksum"], name
        assert len(descriptor["terminals"]) == pin["terminal_count"], name
        assert len(descriptor["bindings"]) == pin["binding_count"], name
        assert descriptor["descriptor_sha256"] == pin["descriptor_sha256"], name


def test_constrained_states_and_allowed_tokens_match_the_shared_golden():
    golden = _golden()
    for case in golden["cases"]:
        artifact = _artifact(ARTIFACTS[case["grammar"]])
        state = json.loads(
            lutaml.grammar_constrained_state(
                artifact, case["entry"], case["prefix"]
            )
        )
        assert state == case["state"], (case["grammar"], case["prefix"])
        allowed = json.loads(
            lutaml.grammar_constrained_allowed_tokens(
                artifact,
                case["entry"],
                case["prefix"],
                json.dumps(case["vocabulary"]),
            )
        )
        assert allowed == case["allowed_tokens"], (case["grammar"], case["prefix"])


def test_constrained_generation_matches_the_shared_golden():
    pubid = _artifact("pubid_gb.artifact.json")
    partial = json.loads(
        lutaml.grammar_constrained_generate(
            pubid, "main", "", json.dumps(["GB/T", " ", "1.1", "-2020"]), 8
        )
    )
    assert partial == {
        "text": "GB/T 1.1",
        "tokens": ["GB/T", " ", "1.1"],
        "complete": True,
    }
    full = json.loads(
        lutaml.grammar_constrained_generate(
            pubid, "main", "", json.dumps(["GB/T 1.1-2020"]), 4
        )
    )
    assert full == {
        "text": "GB/T 1.1-2020",
        "tokens": ["GB/T 1.1-2020"],
        "complete": True,
    }


def test_constrained_descriptor_refuses_a_stale_identity():
    ini = json.loads(
        lutaml.grammar_constrained_descriptor(_artifact("ini.artifact.json"), "main")
    )
    pin = json.dumps(
        {
            "source_hash": ini["source_hash"],
            "semantics_hash": ini["semantics_hash"],
            "checksum": ini["checksum"],
        }
    )
    with pytest.raises(lutaml.LutamlError, match="identity mismatch"):
        lutaml.grammar_constrained_descriptor(
            _artifact("ports.artifact.json"), "main", pin
        )


def test_grammar_lens_values_and_canonical_sha256_match_the_shared_fixture():
    ini = _artifact("ini.artifact.json")
    ini_input = "[core]\nname = x\n[extra]\ndebug = true\n"
    values = json.loads(lutaml.grammar_values(ini, "ini", "main", ini_input))
    assert values == {
        "sections": [{"name": "core"}, {"name": "extra"}],
        "settings": [{"key": "name", "value": "x"}, {"key": "debug", "value": "true"}],
    }
    assert (
        lutaml.grammar_canonical_sha256(ini, "ini", "main", ini_input)
        == "1ae756ad64921bd8b26a7dbaa237bae4c8a6329b02bb6f86334830f90006b307"
    )

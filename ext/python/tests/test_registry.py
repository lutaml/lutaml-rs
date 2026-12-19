import json
from pathlib import Path

import lutaml


FIXTURE_PATH = (
    Path(__file__).resolve().parents[3]
    / "tests"
    / "fixtures"
    / "registry"
    / "decisions.json"
)
FIXTURE = json.loads(FIXTURE_PATH.read_text(encoding="utf-8"))


def test_registry_detection_matches_shared_cross_runtime_fixture():
    cases = FIXTURE["cases"]
    assert cases
    for case in cases:
        request = json.dumps(case["request"], separators=(",", ":"))
        response = json.loads(lutaml.registry_detect_json(request))
        assert response == case["response"], case["name"]


def test_registry_invalid_request_is_structured():
    response = json.loads(lutaml.registry_detect_json("{not json"))
    assert response["ok"] is False
    assert response["error"]["kind"] == "invalid_request"

import json
from pathlib import Path

import pytest

import lutaml
import lutaml_rs

FIXTURE_PATH = (
    Path(__file__).resolve().parents[3]
    / "tests"
    / "fixtures"
    / "graph"
    / "binding_sequence.json"
)
FIXTURE = json.loads(FIXTURE_PATH.read_text(encoding="utf-8"))
SCHEMA = FIXTURE["schema"]


def expect_graph_error(code):
    def run(fn):
        with pytest.raises(lutaml.GraphError) as error:
            fn()
        assert error.value.code == code
        assert isinstance(error.value, lutaml.LutamlError)
        return error.value

    return run


def replay_protocol():
    graph = lutaml.Graph(SCHEMA)
    responses = [
        graph.execute_json(json.dumps(request, separators=(",", ":")))
        for request in FIXTURE["requests"]
    ]
    return graph, responses


def replay_direct():
    graph = lutaml.Graph(json.dumps(SCHEMA))
    root = graph.create("Person@default")
    assert root.handle == 1
    assert root.node_id == 1
    assert root.id == 1
    assert root.model_id == "Person@default"
    assert root.name == {"local_name": "person", "namespace_uri": "urn:test:person"}

    root.set_attribute("name", "Alice")
    root.set_attribute("age", 30)
    expect_graph_error("cast_failed")(lambda: root.set_attribute("age", "not-an-int"))
    expect_graph_error("unknown_attribute")(lambda: root.set_attribute("missing", "x"))

    address = graph.create("Address@default")
    assert address.handle == 2
    root.set_attribute("address", address)
    graph.set_path("address.city", "Paris")

    friend = graph.create("Person@default", parent=root, attribute="friends")
    assert friend.handle == 3
    graph.set_path("friends[0].name", "Bob")
    expect_graph_error("index_out_of_bounds")(lambda: graph.set_path("tags[9]", "A"))

    root.set_attribute("tags", ["a", "b"])
    root.insert("tags", "x", 1)
    graph.move_path("tags", 0, 2)
    graph.remove_path("tags[1]")
    graph.set_path("tags[0]", "A")

    other = graph.create("Person@default")
    assert other.handle == 4
    graph.link(root, other, "knows")
    graph.link(root, other, "knows")
    expect_graph_error("cyclic_reference")(lambda: graph.link(other, root))
    expect_graph_error("link_not_found")(lambda: graph.unlink(root, other, "other"))
    assert graph.get_path("tags[0]") == "A"

    child = graph.create("Person@default", parent=root)
    assert child.handle == 5
    extra = graph.create("Person@default")
    assert extra.handle == 6
    graph.attach_child(root, extra)
    graph.move_child(root, 0, 1)
    graph.remove_child(root, 1)
    expect_graph_error("index_out_of_bounds")(lambda: graph.move_path("tags", 0, 99))

    graph.add_residue(root, {"kind": "comment", "payload": "hello", "position": 0})
    root.set_attribute("meta", {"k": "v", "n": 2})
    root.set_attribute(
        {"by": "name", "namespace_uri": "urn:test:labels", "local_name": "display-name"},
        "Dr",
    )
    graph.clear_path("meta")
    graph.remove_path("address.city")
    root.set_attribute("title", "Ms")
    expect_graph_error("required_attribute")(lambda: root.remove_attribute("title"))
    expect_graph_error("required_attribute")(lambda: graph.remove_path("title"))
    expect_graph_error("invalid_path")(lambda: graph.get_path("tags..name"))

    mentor = graph.create("Person@default", parent=root, attribute="mentor")
    assert mentor.handle == 7
    mentor_slot = root.attribute("mentor")
    assert mentor_slot["value"] == {
        "kind": "single",
        "value": {"kind": "node", "node": 7},
    }
    absent = graph.get_path("address.city")
    assert absent["value"]["kind"] == "absent"

    graph.remove_path("tags")
    name_slot = root.attribute("name")
    assert name_slot["value"] == {
        "kind": "single",
        "value": {"kind": "text", "builtin": "string", "value": "Alice"},
    }

    removable = graph.create("Person@default")
    assert removable.handle == 8
    graph.remove_node(removable)
    root.set_attribute("name", "Alicia")
    return graph, root, friend, child


def test_protocol_sequence_matches_rust_kernel_outputs():
    graph, responses = replay_protocol()
    assert responses == FIXTURE["responses"]
    assert graph.snapshot_json() == FIXTURE["snapshot"]
    # Errors leave the graph and revision untouched.
    failed = [json.loads(response) for response in responses if not json.loads(response)["ok"]]
    assert [entry["error"]["code"] for entry in failed] == [
        "cast_failed",
        "unknown_attribute",
        "index_out_of_bounds",
        "cyclic_reference",
        "link_not_found",
        "index_out_of_bounds",
        "required_attribute",
        "required_attribute",
        "invalid_path",
    ]


def test_direct_methods_match_the_same_snapshot():
    graph, root, friend, child = replay_direct()
    assert graph.snapshot_json() == FIXTURE["direct_snapshot"]
    assert graph.snapshot_json() == FIXTURE["snapshot"]

    # Lens compilation, path reads, frame children and residue are views over
    # the same kernel state.
    lens = graph.compile_path("friends[0].name")
    assert lens == {
        "path": "friends[0].name",
        "kind": "attribute",
        "node": 3,
        "model_id": "Person@default",
        "attribute_id": "name",
        "name": {"local_name": "name"},
    }
    assert friend.compile_path("name")["attribute_id"] == "name"
    assert [view.handle for view in graph.children(root)] == [6]
    assert root.children()[0].handle == 6
    assert child.children() == []
    assert root.residue() == [
        {"kind": "comment", "payload": "hello", "position": 0}
    ]
    assert root.links() == [{"from": 1, "to": 4, "label": {"local_name": "knows"}}]
    assert graph.nodes()[0].handle == 1

    # Dirty state and mutation log materialize as neutral value maps.
    dirty = graph.dirty()
    assert 1 in dirty["nodes"]
    assert any(
        entry["node"] == 1
        and any(key["attribute_id"] == "name" for key in entry["attributes"])
        for entry in dirty["attributes"]
    )
    assert len(graph.mutation_log()) == json.loads(graph.snapshot_json())["revision"]
    graph.clear_dirty()
    assert graph.dirty() == {"nodes": []}


def test_from_snapshot_round_trips_and_validates():
    graph = lutaml.Graph.from_snapshot(FIXTURE["snapshot"])
    assert graph.snapshot_json() == FIXTURE["snapshot"]
    assert graph.revision() == json.loads(FIXTURE["snapshot"])["revision"]
    node = graph.node(1)
    assert node.handle == 1
    assert node.attribute("name")["value"]["value"]["value"] == "Alicia"
    assert graph.schema_json() == lutaml.Graph(SCHEMA).schema_json()

    with pytest.raises(lutaml.GraphError) as error:
        lutaml.Graph.from_snapshot("{}")
    assert error.value.code == "invalid_wire"


def test_error_attributes_and_neutral_value_maps():
    graph = lutaml.Graph(SCHEMA)
    root = graph.create("Person@default")
    error = expect_graph_error("cast_failed")(lambda: root.set_attribute("age", "x"))
    assert error.node == 1
    assert error.attribute == "age"
    assert error.path is None
    path_error = expect_graph_error("unknown_attribute")(
        lambda: root.set_attribute("missing", "x")
    )
    assert path_error.attribute == "missing"

    assert lutaml.to_neutral({"a": [1, True, None]}) == {"a": [1, True, None]}
    assert lutaml.from_neutral({"a": [1, True, None]}) == {"a": [1, True, None]}
    with pytest.raises(TypeError):
        lutaml.to_neutral(object())


def test_reexports_and_nodeview_identity():
    assert lutaml_rs.Graph is lutaml.Graph
    assert lutaml_rs.NodeView is lutaml.NodeView
    assert lutaml_rs.GraphError is lutaml.GraphError
    graph = lutaml.Graph(SCHEMA)
    root = graph.create("Person@default")
    same = graph.node(1)
    assert same == root
    assert same.handle == root.handle
    assert root != graph.create("Person@default")
    assert root.compile_path("")["kind"] == "node"

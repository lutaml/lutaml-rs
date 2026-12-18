import json
from pathlib import Path

import pytest

import lutaml
import lutaml_rs

LML_FIXTURES = (
    Path(__file__).resolve().parents[3] / "tests" / "fixtures" / "lml"
)

SHOP = r'''lml "1.0"

models Shop version "2.0.0" {
  namespace ShopNs {
    uri "https://example.org/shop"
    prefix "shop"
  }

  class Item < Base {
    attribute price, Float { cardinality 0..n }
    attribute kind, String { values { "a", "b" } }
    attribute sku, String { pattern /a[0-9]+/ }
    attribute note, String { default: "none" }
    attribute stock, Integer
  }

  class Base {
    attribute id, String
  }
}
'''

ALI = r'''namespace Namespace {
  uri "http://www.niso.org/schemas/ali/1.0/"
  prefix "ali"
}

class FreeToRead {
  attribute start_date, Date
  attribute end_date, Date
}

class LicenseRef {
  attribute start_date, Date
  attribute applies_to, String
  attribute uri, String
}

class Container {
  attribute free_to_read, FreeToRead { cardinality 0..n }
  attribute license_ref, LicenseRef { cardinality 0..n }
}

mapping xml FreeToRead {
  element "free_to_read"
  namespace Namespace
  map_attribute "start_date" start_date
  map_attribute "end_date" end_date
}

mapping xml LicenseRef {
  element "license_ref"
  namespace Namespace
  map_attribute "start_date" start_date
  map_attribute "applies_to" applies_to
  map_content uri
}

mapping xml Container {
  element "ali-container"
  namespace Namespace
  map_element "free_to_read" free_to_read
  map_element "license_ref" license_ref
}

mapping key_value FreeToRead {
  map "start_date" start_date
  map "end_date" end_date
}

mapping key_value LicenseRef {
  map "start_date" start_date
  map "applies_to" applies_to
  map "uri" uri
}

mapping key_value Container {
  map "free_to_read" free_to_read
  map "license_ref" license_ref
}
'''

REVIX = r'''class Location {
  attribute value, String { render_nil true }
  attribute type, String
}

class Revision {
  attribute edition, String
  attribute location, Location { cardinality 0..n }
  attribute change, String { default: "modify" }
  attribute relation_type, String
}

class RevisionHistory {
  attribute revisions, Revision { cardinality 0..n }
}

mapping xml Location {
  element "location"
  map_content value
  map_attribute "type" type
}

mapping xml Revision {
  element "revision"
  map_element "edition" edition
  map_element "location" location
  map_element "change" change
  map_element "relation" relation_type
}

mapping xml RevisionHistory {
  element "revision-history"
  map_element "revision" revisions
}

mapping key_value Revision {
  map "edition" edition
  map "location" location
  map "change" change
  map "relation" relation_type
}
'''


def test_lml_api_is_reexported():
    for name in (
        "load",
        "compile",
        "LmlCompiledModel",
        "LmlModel",
        "LmlMetadata",
        "LmlClassMetadata",
        "LmlAttributeMetadata",
        "LmlEnumMetadata",
        "LmlNamespaceMetadata",
        "LmlMappingMetadata",
        "LmlParseError",
        "LmlValidationError",
        "LmlCastError",
        "LmlIoError",
    ):
        assert hasattr(lutaml, name), name
        assert hasattr(lutaml_rs, name), name
        assert name in lutaml.__all__
    assert lutaml_rs.load is lutaml.load
    assert lutaml_rs.compile is lutaml.compile
    assert lutaml_rs.LmlModel is lutaml.LmlModel
    assert lutaml.LmlError is lutaml.LutamlError
    assert lutaml.CompiledModel is lutaml.LmlCompiledModel
    assert "lml-runtime" in lutaml.capabilities()


def test_compile_generates_classes_with_metadata():
    model = lutaml.compile(SHOP)
    assert isinstance(model, lutaml.LmlCompiledModel)
    assert model.name == "Shop"
    assert model.versions == {"Shop": "2.0.0"}
    assert model["Item"] is model.Item is model.classes["Item"]
    assert "Item" in model and len(model) == len(model.classes)
    assert model.class_names == list(model.classes)
    assert model.namespaces["ShopNs"].uri == "https://example.org/shop"
    assert model.namespaces["ShopNs"].prefix == "shop"

    Item = model.Item
    assert Item.__name__ == "Item"
    assert issubclass(Item, lutaml.LmlModel)
    assert Item.attribute_names == ("id", "price", "kind", "sku", "note", "stock")
    assert list(Item.attributes) == list(Item.attribute_names)
    assert Item.attributes["price"].collection is True
    assert Item.attributes["price"].base_kind == "builtin"
    assert Item.attributes["price"].base_name == "float"
    assert Item.attributes["price"].cardinality.min == "0"
    assert Item.attributes["price"].cardinality.max == "n"
    assert Item.attributes["kind"].values == ["a", "b"]
    assert Item.attributes["sku"].pattern == "a[0-9]+"
    assert Item.attributes["note"].default == "none"
    assert Item.attributes["note"].has_default is True
    assert Item.attributes["id"].required is False
    assert Item.defaults == {"note": "none"}
    assert model.class_metadata["Item"].parent == "Base"
    assert model.metadata["name"] == "Shop"


def test_instances_apply_defaults_and_collections():
    Item = lutaml.compile(SHOP).Item
    item = Item(id="i1", price=[1.5, 2], kind="a", sku="a123", stock=7)
    assert item.note == "none"
    assert item.stock == 7
    assert item.price == [1.5, 2.0]
    assert item.to_dict() == {
        "id": "i1",
        "price": [1.5, 2.0],
        "kind": "a",
        "sku": "a123",
        "note": "none",
        "stock": 7,
    }
    assert json.loads(item.to_json()) == {
        "id": "i1",
        "price": [1.5, 2.0],
        "kind": "a",
        "sku": "a123",
        "note": "none",
        "stock": 7,
    }
    # Positional construction follows declaration order.
    positional = Item("i2", None, "b", "a9", stock=3)
    assert positional.id == "i2"
    assert positional.note == "none"
    with pytest.raises(TypeError):
        Item(unknown="x")
    with pytest.raises(TypeError):
        Item(id="i1", id_other="x")


def test_round_trips_json_yaml_toml_xml():
    Item = lutaml.compile(SHOP).Item
    item = Item(id="i1", price=[1.5, 2], kind="a", sku="a123", stock=7)
    for fmt in ("json", "yaml", "toml", "xml"):
        text = getattr(item, f"to_{fmt}")()
        assert isinstance(text, str) and text
        parsed = getattr(Item, f"from_{fmt}")(text)
        assert parsed == item
        assert parsed.price == [1.5, 2.0]
        assert parsed.note == "none"
        assert parsed.to_dict() == item.to_dict()
        assert getattr(parsed, f"to_{fmt}")() == text


def test_enum_and_pattern_validation_errors():
    Item = lutaml.compile(SHOP).Item
    with pytest.raises(lutaml.LmlValidationError) as enum_error:
        Item.from_json('{"id":"i1","kind":"c","sku":"a1"}')
    assert isinstance(enum_error.value, lutaml.LutamlError)
    assert isinstance(enum_error.value, ValueError)
    assert "not one of" in str(enum_error.value)

    with pytest.raises(lutaml.LmlValidationError) as pattern_error:
        Item.from_json('{"id":"i1","kind":"a","sku":"zzz"}')
    assert "pattern" in str(pattern_error.value)

    with pytest.raises(lutaml.LmlCastError) as cast_error:
        Item.from_json('{"id":"i1","kind":"a","sku":"a1","price":["x"]}')
    assert "cast" in str(cast_error.value)


def test_required_attribute_validation():
    Required = lutaml.compile(
        "class Required {\n  attribute name, String { cardinality 1 }\n}"
    ).Required

    with pytest.raises(lutaml.LmlValidationError) as error:
        Required.from_json("{}")
    assert "required" in str(error.value)
    with pytest.raises(lutaml.LmlValidationError):
        Required().validate()


def test_defaults_and_value_set_from_fixture_files():
    Glaze = lutaml.load(
        LML_FIXTURES / "rs3001" / "08_attribute_default_colon.lml"
    ).Glaze
    glaze = Glaze.from_json("{}")
    assert glaze.color == "Clear"
    assert glaze.temperature == 1050
    assert json.loads(glaze.to_json()) == {"color": "Clear", "temperature": 1050}
    assert Glaze().to_json() == glaze.to_json()
    assert Glaze.from_xml(
        "<Glaze><color>Clear</color><temperature>1050</temperature></Glaze>"
    ).temperature == 1050

    Studio = lutaml.load(
        LML_FIXTURES / "rs3001" / "06_attribute_values_set.lml"
    ).Studio
    assert Studio.attributes["firing_profile"].values == [
        "low",
        "medium",
        "high",
    ]
    assert Studio.from_json('{"firing_profile":"low"}').firing_profile == "low"
    with pytest.raises(lutaml.LmlValidationError):
        Studio.from_json('{"firing_profile":"other"}')

    Batch = lutaml.load(
        LML_FIXTURES / "rs3001" / "05_attribute_cardinality_unbounded.lml"
    ).Studio
    assert Batch.attributes["batch_ids"].collection is True
    studio = Batch.from_json('{"batch_ids":["b1","b2"]}')
    assert studio.batch_ids == ["b1", "b2"]
    assert Batch.from_yaml(studio.to_yaml()).batch_ids == ["b1", "b2"]


def test_ali_shaped_model_namespaces_mappings_and_xml_round_trip():
    model = lutaml.compile(ALI)
    assert model.namespaces["Namespace"].uri == "http://www.niso.org/schemas/ali/1.0/"
    assert model.namespaces["Namespace"].prefix == "ali"

    Container = model.Container
    FreeToRead = model.FreeToRead
    assert Container.metadata.element_name == "ali-container"
    assert Container.metadata.namespace.uri == "http://www.niso.org/schemas/ali/1.0/"
    assert "xml" in Container.mappings and "key_value" in Container.mappings
    assert Container.attributes["free_to_read"].base_kind == "model"
    assert Container.attributes["free_to_read"].base_name == "FreeToRead"
    assert Container.attributes["free_to_read"].collection is True
    assert Container.attributes["license_ref"].wire["json"] == "license_ref"
    assert FreeToRead.attributes["start_date"].wire["xml"] == "start_date"

    xml = (
        '<ali-container xmlns="http://www.niso.org/schemas/ali/1.0/">'
        '<free_to_read start_date="2014-01-01" end_date="2014-12-31"/>'
        '<free_to_read start_date="2015-02-03"/>'
        '<license_ref start_date="2015-02-03" '
        'applies_to="http://www.examplesite.org/licenses">'
        "http://example.org/license</license_ref>"
        "</ali-container>"
    )
    container = Container.from_xml(xml)
    assert len(container.free_to_read) == 2
    assert isinstance(container.free_to_read[0], FreeToRead)
    assert container.free_to_read[0].start_date == "2014-01-01"
    assert container.license_ref[0].uri == "http://example.org/license"
    assert container.to_xml() == xml
    assert Container.from_xml(container.to_xml()) == container

    json_text = container.to_json()
    parsed = json.loads(json_text)
    assert parsed["free_to_read"][1]["start_date"] == "2015-02-03"
    assert parsed["license_ref"][0]["uri"] == "http://example.org/license"
    assert Container.from_json(json_text) == container
    assert Container.from_yaml(container.to_yaml()) == container

    constructed = Container(
        free_to_read=[{"start_date": "2014-01-01"}],
        license_ref=[
            model.LicenseRef(
                start_date="2015-02-03",
                applies_to="x",
                uri="http://example.org/license",
            )
        ],
    )
    assert isinstance(constructed.free_to_read[0], FreeToRead)
    assert json.loads(constructed.to_json())["license_ref"][0]["uri"] == (
        "http://example.org/license"
    )


def test_revix_shaped_renames_content_render_nil_and_toml():
    model = lutaml.compile(REVIX)
    Revision = model.Revision
    Location = model.Location
    History = model.RevisionHistory

    assert Revision.attributes["relation_type"].wire["xml"] == "relation"
    assert Revision.attributes["relation_type"].wire["json"] == "relation"
    assert Revision.attributes["change"].default == "modify"

    bare = Location.from_map({"type": "whole"})
    assert bare.to_xml() == '<location type="whole"/>'
    assert Location(type="whole").to_xml() == '<location type="whole"/>'
    content = Location.from_xml('<location type="clause">4.0</location>')
    assert content.value == "4.0"
    assert content.to_xml() == '<location type="clause">4.0</location>'

    revision = Revision.from_xml(
        '<revision><edition>1.0.0</edition>'
        "<relation>Related</relation></revision>"
    )
    assert revision.edition == "1.0.0"
    assert revision.relation_type == "Related"
    assert revision.change == "modify"
    emitted = revision.to_xml()
    assert "<relation>Related</relation>" in emitted
    assert "relation_type" not in emitted
    assert Revision.from_xml(emitted) == revision
    assert Revision.from_json(revision.to_json()) == revision
    assert Revision.from_yaml(revision.to_yaml()) == revision
    assert '"relation":"Related"' in revision.to_json()
    assert "relation_type" not in revision.to_json()

    history = History.from_xml(
        "<revision-history><revision><edition>1.0.0</edition></revision>"
        "<revision><edition>2.0.0</edition></revision></revision-history>"
    )
    assert [revision.edition for revision in history.revisions] == [
        "1.0.0",
        "2.0.0",
    ]
    toml_text = history.to_toml()
    assert "[[revisions]]" in toml_text
    assert History.from_toml(toml_text) == history
    assert History.from_xml(history.to_xml()) == history


def test_load_text_file_and_directory_with_requires(tmp_path):
    (tmp_path / "base.lml").write_text(
        "class Base {\n  attribute id, String\n}\n", encoding="utf-8"
    )
    (tmp_path / "mid.lml").write_text(
        'require "base.lml"\n\nclass Mid {\n  attribute base_ref, Base\n}\n',
        encoding="utf-8",
    )
    (tmp_path / "extra.lml").write_text(
        "class Extra {\n  attribute value, String\n}\n", encoding="utf-8"
    )
    (tmp_path / "root.lml").write_text(
        'require "mid.lml"\ninclude "extra.lml"\n\nclass Root {\n'
        "  attribute mid, Mid\n"
        "  attribute extra, Extra { cardinality 0..n }\n}\n",
        encoding="utf-8",
    )

    from_dir = lutaml.load(tmp_path)
    assert set(from_dir.class_names) == {"Base", "Mid", "Extra", "Root"}
    root = from_dir.Root.from_json(
        '{"mid":{"base_ref":{"id":"b1"}},"extra":[{"value":"e"}]}'
    )
    assert root.mid.base_ref.id == "b1"
    assert root.extra[0].value == "e"
    assert json.loads(root.to_json()) == {
        "mid": {"base_ref": {"id": "b1"}},
        "extra": [{"value": "e"}],
    }

    from_file = lutaml.load(str(tmp_path / "root.lml"))
    assert set(from_file.class_names) == {"Base", "Mid", "Extra", "Root"}

    from_text = lutaml.load("class Solo {\n  attribute name, String\n}\n")
    assert from_text.class_names == ["Solo"]
    assert from_text.Solo(name="x").to_json() == '{"name":"x"}'
    assert lutaml.compile("class Solo { attribute name, String }").class_names == [
        "Solo"
    ]


def test_lml_errors_map_to_clear_python_exceptions():
    with pytest.raises(TypeError):
        lutaml.compile(123)
    with pytest.raises(TypeError):
        lutaml.load(123)
    with pytest.raises(lutaml.LmlParseError) as parse_error:
        lutaml.compile("class Broken {")
    assert isinstance(parse_error.value, lutaml.LutamlError)
    with pytest.raises(lutaml.LmlIoError) as io_error:
        lutaml.load("/nonexistent/path/to/models.lml")
    assert isinstance(io_error.value, lutaml.LutamlError)

    model = lutaml.compile(SHOP)
    with pytest.raises(AttributeError):
        model.Missing
    with pytest.raises(KeyError):
        model["Missing"]
    with pytest.raises(KeyError):
        model.get_class("Missing")
    with pytest.raises(ValueError, match="unsupported LML format"):
        model.Item(id="i1").to_format("csv")
    with pytest.raises(TypeError):
        model.Item.from_map(["not", "a", "mapping"])
    with pytest.raises(TypeError):
        model.Item.from_json(123)

#!/usr/bin/env python3
"""Deterministic generator for the committed performance fixtures.

Writes the expressir-shaped KV document, its compiled plan graph, a companion
XML rendering, a portable declaration bundle for the same model shape, and a
representative LML model document into bench/fixtures/.

The corpus is synthetic and generated from fixed formulas: no external data,
no wall-clock or random input, and no absolute paths in the output. Re-running
the script reproduces the committed bytes exactly; `--check` verifies that.
"""

from __future__ import annotations

import argparse
import json
import pathlib
import sys
from xml.sax.saxutils import escape

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
FIXTURE_DIR = REPO_ROOT / "bench" / "fixtures"

# Expressir-shaped fixture dimensions. The same repository document feeds the
# plan executor and the portable runtime; the XML rendering mirrors it.
SCHEMAS = 16
ENTITIES_PER_SCHEMA = 24
ATTRIBUTES_PER_ENTITY = 8
WHERE_RULES_PER_ENTITY = 2
TYPES_PER_SCHEMA = 6
WHERE_RULES_PER_TYPE = 1
FUNCTIONS_PER_SCHEMA = 3
PROCEDURES_PER_SCHEMA = 2
RULES_PER_SCHEMA = 2
WHERE_RULES_PER_RULE = 1
SUBTYPE_CONSTRAINTS_PER_SCHEMA = 1
CONSTANTS_PER_SCHEMA = 4

# LML fixture dimensions.
LML_CLASSES = 32
LML_INSTANCES_PER_CLASS = 3


def attribute_name(entity: int, index: int) -> str:
    return f"attr_{index:02d}_{(entity + index) % 7}"


def where_rule(index: int) -> dict:
    return {"label": f"wr{index}"}


def schema_document(index: int) -> dict:
    entities = []
    for entity_index in range(ENTITIES_PER_SCHEMA):
        attributes = [
            {"name": attribute_name(entity_index, attribute_index)}
            for attribute_index in range(ATTRIBUTES_PER_ENTITY)
        ]
        where_rules = [
            where_rule(rule) for rule in range(WHERE_RULES_PER_ENTITY)
        ]
        entities.append(
            {
                "name": f"Entity_{index:02d}_{entity_index:02d}",
                "attributes": attributes,
                "whereRules": where_rules,
            }
        )

    types = [
        {
            "name": f"Type_{index:02d}_{type_index:02d}",
            "whereRules": [
                where_rule(rule) for rule in range(WHERE_RULES_PER_TYPE)
            ],
        }
        for type_index in range(TYPES_PER_SCHEMA)
    ]

    functions = []
    for function_index in range(FUNCTIONS_PER_SCHEMA):
        function = {"name": f"Function_{index:02d}_{function_index:02d}"}
        # Exercise the optional parameters array in both states.
        if function_index % 2 == 0:
            function["parameters"] = [
                f"param_{parameter:02d}" for parameter in range(3)
            ]
        functions.append(function)

    procedures = []
    for procedure_index in range(PROCEDURES_PER_SCHEMA):
        procedure = {"name": f"Procedure_{index:02d}_{procedure_index:02d}"}
        if procedure_index % 2 == 1:
            procedure["parameters"] = [
                f"param_{parameter:02d}" for parameter in range(2)
            ]
        procedures.append(procedure)

    rules = [
        {
            "name": f"Rule_{index:02d}_{rule_index:02d}",
            "whereRules": [
                where_rule(rule) for rule in range(WHERE_RULES_PER_RULE)
            ],
        }
        for rule_index in range(RULES_PER_SCHEMA)
    ]

    subtype_constraints = [
        {"name": f"SubtypeConstraint_{index:02d}_{constraint:02d}"}
        for constraint in range(SUBTYPE_CONSTRAINTS_PER_SCHEMA)
    ]
    constants = [
        {"name": f"Constant_{index:02d}_{constant:02d}"}
        for constant in range(CONSTANTS_PER_SCHEMA)
    ]

    schema = {"name": f"Schema_{index:02d}"}
    # Exercise the optional version field in both states.
    if index % 4 != 1:
        schema["version"] = f"{1 + index // 4}.0.{index}"
    schema["entities"] = entities
    schema["types"] = types
    schema["functions"] = functions
    schema["procedures"] = procedures
    schema["rules"] = rules
    schema["subtypeConstraints"] = subtype_constraints
    schema["constants"] = constants
    return schema


def repository_document() -> dict:
    return {"schemas": [schema_document(index) for index in range(SCHEMAS)]}


def scalar_row(wire: str, attribute: str, type_name: str, **extra) -> dict:
    row = {
        "kind": "scalar",
        "wire": wire,
        "attribute": attribute,
        "type": type_name,
    }
    row.update(extra)
    return row


def model_row(
    wire: str, attribute: str, plan: str, collection: bool, **extra
) -> dict:
    row = {
        "kind": "model",
        "wire": wire,
        "attribute": attribute,
        "plan": plan,
        "collection": collection,
    }
    row.update(extra)
    return row


def collection_extras() -> dict:
    return {"absent_action": "set", "empty_collection_default": True}


def optional_extras() -> dict:
    return {"absent_action": "skip"}


def plan_graph_document() -> dict:
    schema_plan = "Expressir::Schema@default"
    entity_plan = "Expressir::Entity@default"
    attribute_plan = "Expressir::Attribute@default"
    where_rule_plan = "Expressir::WhereRule@default"
    type_plan = "Expressir::TypeDecl@default"
    function_plan = "Expressir::FunctionDecl@default"
    procedure_plan = "Expressir::ProcedureDecl@default"
    rule_plan = "Expressir::RuleDecl@default"
    subtype_plan = "Expressir::SubtypeConstraintDecl@default"
    constant_plan = "Expressir::ConstantDecl@default"

    plans = {
        "Expressir::Repository@default": {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::Repository",
            "register": "default",
            "rows": [
                model_row(
                    "schemas", "schemas", schema_plan, True, **collection_extras()
                )
            ],
            "unmapped": None,
        },
        schema_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::Schema",
            "register": "default",
            "rows": [
                scalar_row("name", "name", "string"),
                scalar_row("version", "version", "string", **optional_extras()),
                model_row(
                    "entities", "entities", entity_plan, True, **collection_extras()
                ),
                model_row(
                    "types", "types", type_plan, True, **collection_extras()
                ),
                model_row(
                    "functions",
                    "functions",
                    function_plan,
                    True,
                    **collection_extras(),
                ),
                model_row(
                    "procedures",
                    "procedures",
                    procedure_plan,
                    True,
                    **collection_extras(),
                ),
                model_row(
                    "rules", "rules", rule_plan, True, **collection_extras()
                ),
                model_row(
                    "subtypeConstraints",
                    "subtypeConstraints",
                    subtype_plan,
                    True,
                    **collection_extras(),
                ),
                model_row(
                    "constants", "constants", constant_plan, True,
                    **collection_extras(),
                ),
            ],
            "unmapped": None,
        },
        entity_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::Entity",
            "register": "default",
            "rows": [
                scalar_row("name", "name", "string"),
                model_row(
                    "attributes",
                    "attributes",
                    attribute_plan,
                    True,
                    **collection_extras(),
                ),
                model_row(
                    "whereRules",
                    "whereRules",
                    where_rule_plan,
                    True,
                    **collection_extras(),
                ),
            ],
            "unmapped": None,
        },
        attribute_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::Attribute",
            "register": "default",
            "rows": [scalar_row("name", "name", "string")],
            "unmapped": None,
        },
        where_rule_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::WhereRule",
            "register": "default",
            "rows": [scalar_row("label", "label", "string")],
            "unmapped": None,
        },
        type_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::TypeDecl",
            "register": "default",
            "rows": [
                scalar_row("name", "name", "string"),
                model_row(
                    "whereRules",
                    "whereRules",
                    where_rule_plan,
                    True,
                    **collection_extras(),
                ),
            ],
            "unmapped": None,
        },
        function_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::FunctionDecl",
            "register": "default",
            "rows": [
                scalar_row("name", "name", "string"),
                scalar_row(
                    "parameters",
                    "parameters",
                    "string",
                    collection=True,
                    **optional_extras(),
                ),
            ],
            "unmapped": None,
        },
        procedure_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::ProcedureDecl",
            "register": "default",
            "rows": [
                scalar_row("name", "name", "string"),
                scalar_row(
                    "parameters",
                    "parameters",
                    "string",
                    collection=True,
                    **optional_extras(),
                ),
            ],
            "unmapped": None,
        },
        rule_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::RuleDecl",
            "register": "default",
            "rows": [
                scalar_row("name", "name", "string"),
                model_row(
                    "whereRules",
                    "whereRules",
                    where_rule_plan,
                    True,
                    **collection_extras(),
                ),
            ],
            "unmapped": None,
        },
        subtype_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::SubtypeConstraintDecl",
            "register": "default",
            "rows": [scalar_row("name", "name", "string")],
            "unmapped": None,
        },
        constant_plan: {
            "plan_version": 1,
            "format": "json",
            "model": "Expressir::ConstantDecl",
            "register": "default",
            "rows": [scalar_row("name", "name", "string")],
            "unmapped": None,
        },
    }
    return {"plan_version": 1, "plans": plans}


def model_attribute(name: str, type_spec: dict, collection: bool = False) -> dict:
    return {
        "name": name,
        "type": type_spec,
        "required": False,
        "collection": {"min": 0, "max": None} if collection else False,
        "default": {"present": False},
        "initialize_empty": False,
    }


def model_document(name: str, attributes: list[dict]) -> dict:
    rules = [
        {
            "key": [attribute["name"]],
            "to": attribute["name"],
            "render": {"nil": "omit", "empty": "omit", "default": False},
        }
        for attribute in attributes
    ]
    return {
        "lml": 2,
        "model": name,
        "register": "default",
        "attributes": attributes,
        "mappings": {"json": {"rules": rules}},
    }


def builtin(name: str) -> dict:
    return {"kind": "builtin", "name": name}


def model_ref(model: str) -> dict:
    return {"kind": "model", "id": model}


def portable_bundle_document() -> dict:
    models = {}
    schemas = [
        ("Expressir::Repository@default", "Expressir::Repository", [
            ("schemas", model_ref("Expressir::Schema@default"), True),
        ]),
        ("Expressir::Schema@default", "Expressir::Schema", [
            ("name", builtin("string"), False),
            ("version", builtin("string"), False),
            ("entities", model_ref("Expressir::Entity@default"), True),
            ("types", model_ref("Expressir::TypeDecl@default"), True),
            ("functions", model_ref("Expressir::FunctionDecl@default"), True),
            ("procedures", model_ref("Expressir::ProcedureDecl@default"), True),
            ("rules", model_ref("Expressir::RuleDecl@default"), True),
            ("subtypeConstraints", model_ref("Expressir::SubtypeConstraintDecl@default"), True),
            ("constants", model_ref("Expressir::ConstantDecl@default"), True),
        ]),
        ("Expressir::Entity@default", "Expressir::Entity", [
            ("name", builtin("string"), False),
            ("attributes", model_ref("Expressir::Attribute@default"), True),
            ("whereRules", model_ref("Expressir::WhereRule@default"), True),
        ]),
        ("Expressir::Attribute@default", "Expressir::Attribute", [
            ("name", builtin("string"), False),
        ]),
        ("Expressir::WhereRule@default", "Expressir::WhereRule", [
            ("label", builtin("string"), False),
        ]),
        ("Expressir::TypeDecl@default", "Expressir::TypeDecl", [
            ("name", builtin("string"), False),
            ("whereRules", model_ref("Expressir::WhereRule@default"), True),
        ]),
        ("Expressir::FunctionDecl@default", "Expressir::FunctionDecl", [
            ("name", builtin("string"), False),
            ("parameters", builtin("string"), True),
        ]),
        ("Expressir::ProcedureDecl@default", "Expressir::ProcedureDecl", [
            ("name", builtin("string"), False),
            ("parameters", builtin("string"), True),
        ]),
        ("Expressir::RuleDecl@default", "Expressir::RuleDecl", [
            ("name", builtin("string"), False),
            ("whereRules", model_ref("Expressir::WhereRule@default"), True),
        ]),
        ("Expressir::SubtypeConstraintDecl@default", "Expressir::SubtypeConstraintDecl", [
            ("name", builtin("string"), False),
        ]),
        ("Expressir::ConstantDecl@default", "Expressir::ConstantDecl", [
            ("name", builtin("string"), False),
        ]),
    ]
    for model_id, name, attributes in schemas:
        attrs = [
            model_attribute(attr_name, type_spec, collection)
            for attr_name, type_spec, collection in attributes
        ]
        models[model_id] = model_document(name, attrs)
    return {
        "lml_bundle": 1,
        "roots": ["Expressir::Repository@default"],
        "models": models,
        "value_types": {},
        "capabilities": ["json"],
    }


def xml_children(key: str) -> str:
    singular = {
        "schemas": "schema",
        "entities": "entity",
        "attributes": "attribute",
        "whereRules": "whereRule",
        "types": "type",
        "functions": "function",
        "procedures": "procedure",
        "rules": "rule",
        "subtypeConstraints": "subtypeConstraint",
        "constants": "constant",
        "parameters": "parameter",
    }
    return singular.get(key, key)


def to_xml(value, name: str, depth: int = 0) -> str:
    indent = "  " * depth
    if isinstance(value, dict):
        parts = [f"{indent}<{name}>"]
        for key, child in value.items():
            parts.append(to_xml(child, key, depth + 1))
        parts.append(f"{indent}</{name}>")
        return "\n".join(parts)
    if isinstance(value, list):
        item_name = xml_children(name)
        entries = [to_xml(item, item_name, depth + 1) for item in value]
        entries = [entry for entry in entries if entry]
        if not entries:
            return f"{indent}<{name}></{name}>"
        return "\n".join([f"{indent}<{name}>", *entries, f"{indent}</{name}>"])
    if isinstance(value, bool):
        text = "true" if value else "false"
    else:
        text = escape(str(value))
    return f"{indent}<{name}>{text}</{name}>"


def lml_document() -> str:
    lines = [
        'lml "1.0"',
        "",
        'models BenchModel version "1.0.0" {',
        "  namespace BenchNs {",
        '    uri "https://example.org/bench"',
        '    prefix "bench"',
        "  }",
        "",
    ]
    for class_index in range(LML_CLASSES):
        lines.append(f"  class C{class_index:02d} {{")
        lines.append(f'    definition "generated benchmark class {class_index:02d}"')
        lines.append("    attribute a00, String")
        lines.append("    attribute a01, Integer")
        lines.append("    attribute a02, Float { cardinality 0..n }")
        lines.append("    attribute a03, Boolean")
        lines.append("    attribute a04, String { cardinality 0..n }")
        lines.append(f"    attribute a05, String {{ default: \"d{class_index:02d}\" }}")
        lines.append("  }")
        lines.append("")
    for enum_index in range(8):
        lines.append(f"  enum E{enum_index:02d} {{")
        lines.append('    value "x"')
        lines.append("    value y")
        lines.append("  }")
        lines.append("")
    lines.append("}")
    lines.append("")
    lines.append("instances BenchInstances {")
    for class_index in range(LML_CLASSES):
        for instance_index in range(LML_INSTANCES_PER_CLASS):
            lines.append(f'  C{class_index:02d} "inst_{class_index:02d}_{instance_index}" {{')
            lines.append(f'    a00 = "value_{class_index:02d}_{instance_index}"')
            lines.append(f"    a01 = {class_index * 10 + instance_index}")
            lines.append(f"    a03 = {'true' if (class_index + instance_index) % 2 else 'false'}")
            lines.append("  }")
            lines.append("")
    lines.append("}")
    lines.append("")
    return "\n".join(lines)


def json_bytes(value) -> bytes:
    return (json.dumps(value, indent=2, ensure_ascii=False) + "\n").encode("utf-8")


def render_all() -> dict[str, bytes]:
    repository = repository_document()
    return {
        "expressir_kv.json": json_bytes(repository),
        "expressir_plan.json": json_bytes(plan_graph_document()),
        "expressir_kv.xml": (to_xml(repository, "repository") + "\n").encode("utf-8"),
        "portable_expressir_bundle.json": json_bytes(portable_bundle_document()),
        "lml_models.lml": lml_document().encode("utf-8"),
    }


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="verify committed fixtures match the regenerated bytes",
    )
    args = parser.parse_args(argv)
    outputs = render_all()
    if args.check:
        ok = True
        for name, expected in sorted(outputs.items()):
            path = FIXTURE_DIR / name
            if not path.exists():
                print(f"missing fixture: {path.relative_to(REPO_ROOT)}", file=sys.stderr)
                ok = False
                continue
            actual = path.read_bytes()
            if actual != expected:
                print(
                    f"fixture differs: {path.relative_to(REPO_ROOT)}",
                    file=sys.stderr,
                )
                ok = False
        if not ok:
            return 1
        print(f"fixtures match generator output ({len(outputs)} files)")
        return 0
    FIXTURE_DIR.mkdir(parents=True, exist_ok=True)
    for name, data in sorted(outputs.items()):
        path = FIXTURE_DIR / name
        path.write_bytes(data)
        print(f"wrote {path.relative_to(REPO_ROOT).as_posix()} ({len(data)} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

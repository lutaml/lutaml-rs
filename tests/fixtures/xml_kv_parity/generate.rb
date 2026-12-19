#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the shared Ruby fixtures for XML and key-value plan execution
# parity. Usage:
#
#   ruby tests/fixtures/xml_kv_parity/generate.rb /path/to/lutaml
#
# The expected outputs are produced by the Ruby lutaml gem from the same
# input documents; the plan wires mirror the compiled plan shapes the Rust
# executor consumes.

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checklist-root>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  ""
end

def xml_row(kind, attribute, spelling: nil, type: nil, **extra)
  row = { kind: kind, attribute: attribute }
  row[:spelling] = spelling if spelling
  row[:type] = type if type
  row.merge(extra)
end

def exact_ns(uri, prefix = nil)
  { mode: "exact", uri: uri, prefix: prefix }.compact
end

def xml_plan(model, rows, root: nil, namespace: nil, **extra)
  plan = { plan_version: 1, format: "xml", model: model, register: "default", rows: rows }
  plan[:root] = root if root
  plan[:namespace] = namespace if namespace
  plan.merge(extra)
end

def graph(plans)
  { plan_version: 1, plans: plans }
end

def xml_case(name, plan, plan_id, input_xml, model, input_neutral: nil, comment_pi: false)
  instance = model.from_xml(input_xml)
  c = {
    "name" => name,
    "plan_id" => plan_id,
    "graph" => plan,
    "input_xml" => input_xml,
    "expected_xml" => instance.to_xml,
  }
  c["input_neutral"] = input_neutral if input_neutral
  c["preserve_comment_pi"] = true if comment_pi
  c
end

def kv_case(name, plan, plan_id, input, model, formats: %w[json yaml toml hash])
  instance = model.from_json(input)
  c = {
    "name" => name,
    "plan_id" => plan_id,
    "graph" => plan,
    "input" => input,
  }
  if formats.include?("json")
    c["expected_json"] = instance.to_json
  end
  if formats.include?("yaml")
    c["expected_yaml"] = instance.to_yaml
  end
  if formats.include?("toml")
    c["expected_toml"] = begin
      instance.to_toml
    rescue StandardError
      nil
    end
  end
  if formats.include?("hash")
    c["expected_hash"] = JSON.generate(instance.to_hash)
  end
  c
end

# ---------------------------------------------------------------------------
# XML models
# ---------------------------------------------------------------------------

class ParityRootNs < Lutaml::Xml::Namespace
  uri "urn:root"
  prefix_default "r"
  element_form_default :qualified
  attribute_form_default :qualified
end

class ParityUnqualifiedNs < Lutaml::Xml::Namespace
  uri "urn:root"
  prefix_default "r"
  element_form_default :unqualified
end

class ParityDefaultNs < Lutaml::Xml::Namespace
  uri "urn:def"
  element_form_default :qualified
end

class ParityChildNs < Lutaml::Xml::Namespace
  uri "urn:child"
  prefix_default "c"
  element_form_default :qualified
end

class ParityChild
  include Lutaml::Model::Serialize
  attribute :label, :string

  xml do
    element "child"
    namespace ParityChildNs
    map_element "label", to: :label
  end
end

class ParityKid
  include Lutaml::Model::Serialize
  attribute :label, :string

  xml do
    element "kid"
    map_element "label", to: :label
  end
end

class ParityAttrs
  include Lutaml::Model::Serialize
  attribute :id, :string
  attribute :name, :string
  attribute :tags, :string, collection: true

  xml do
    element "root"
    map_attribute "id", to: :id
    map_element "name", to: :name
    map_element "tag", to: :tags
  end
end

class ParityPrefixed
  include Lutaml::Model::Serialize
  attribute :id, :string
  attribute :name, :string
  attribute :child, ParityChild

  xml do
    element "root"
    namespace ParityRootNs
    map_attribute "id", to: :id
    map_element "name", to: :name
    map_element "child", to: :child
  end
end

class ParityDefault
  include Lutaml::Model::Serialize
  attribute :name, :string

  xml do
    element "doc"
    namespace ParityDefaultNs
    map_element "name", to: :name
  end
end

class ParityUnqualified
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :code, :string

  xml do
    element "root"
    namespace ParityUnqualifiedNs
    map_element "name", to: :name
    map_element "code", to: :code, form: :qualified
  end
end

class ParitySpell
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :items, :string, collection: true

  xml do
    element "s"
    map_element %w[name alias], to: :name
    map_element %w[item entry], to: :items
  end
end

class ParityMixed
  include Lutaml::Model::Serialize
  attribute :a, :string
  attribute :b, :string
  attribute :parts, :string, collection: true

  xml do
    element "m2"
    mixed_content
    map_element "a", to: :a
    map_element "b", to: :b
    map_content to: :parts
  end
end

class ParityCdata
  include Lutaml::Model::Serialize
  attribute :label, :string

  xml do
    element "labeled"
    map_element "label", to: :label, cdata: true
  end
end

class ParityNested
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :child, ParityChild
  attribute :kids, ParityKid, collection: true

  xml do
    element "parent"
    map_element "name", to: :name
    map_element "child", to: :child
    map_element "kid", to: :kids
  end
end

class ParityRaw
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :body, :string

  xml do
    element "r"
    map_element "name", to: :name
    map_element "body", to: :body, raw: :element
  end
end

# ---------------------------------------------------------------------------
# XML cases
# ---------------------------------------------------------------------------

xml_cases = []

attrs_graph = graph(
  "ParityAttrs@default" => xml_plan(
    "ParityAttrs",
    [
      xml_row(:attribute, "id", spelling: ["id"], type: "string"),
      xml_row(:scalar, "name", spelling: ["name"], type: "string"),
      xml_row(:collection_native, "tags", spelling: ["tag"], type: "string", collection: true),
    ],
    root: "root"
  )
)
xml_cases << xml_case(
  "xml_attributes_collections",
  attrs_graph,
  "ParityAttrs@default",
  '<root id="7"><name>Widget</name><tag>a</tag><tag>b</tag></root>',
  ParityAttrs
)

prefixed_graph = graph(
  "ParityPrefixed@default" => xml_plan(
    "ParityPrefixed",
    [
      xml_row(:attribute, "id", spelling: ["id"], type: "string", ns: exact_ns("urn:root", "r")),
      xml_row(:scalar, "name", spelling: ["name"], type: "string"),
      xml_row(
        :nested, "child", spelling: ["child"], plan: "ParityChild@default",
        ns: exact_ns("urn:child", "c")
      ),
    ],
    root: "root",
    namespace: { uri: "urn:root", prefix: "r" }
  ),
  "ParityChild@default" => xml_plan(
    "ParityChild",
    [
      xml_row(:scalar, "label", spelling: ["label"], type: "string", ns: exact_ns("urn:child", "c")),
    ],
    root: "child",
    namespace: { uri: "urn:child", prefix: "c" }
  )
)
xml_cases << xml_case(
  "xml_prefixed_namespaces",
  prefixed_graph,
  "ParityPrefixed@default",
  '<r:root xmlns:r="urn:root" xmlns:c="urn:child" r:id="7"><r:name>Widget</r:name><c:child><c:label>inner</c:label></c:child></r:root>',
  ParityPrefixed
)

default_graph = graph(
  "ParityDefault@default" => xml_plan(
    "ParityDefault",
    [
      xml_row(:scalar, "name", spelling: ["name"], type: "string", ns: exact_ns("urn:def")),
    ],
    root: "doc",
    namespace: { uri: "urn:def" }
  )
)
xml_cases << xml_case(
  "xml_default_namespace",
  default_graph,
  "ParityDefault@default",
  '<doc xmlns="urn:def"><name>Widget</name></doc>',
  ParityDefault
)

unqualified_graph = graph(
  "ParityUnqualified@default" => xml_plan(
    "ParityUnqualified",
    [
      xml_row(:scalar, "name", spelling: ["name"], type: "string"),
      xml_row(:scalar, "code", spelling: ["code"], type: "string"),
    ],
    root: "root",
    namespace: { uri: "urn:root", prefix: "r" }
  )
)
xml_cases << xml_case(
  "xml_unqualified_namespace_form",
  unqualified_graph,
  "ParityUnqualified@default",
  '<r:root xmlns:r="urn:root"><name>Widget</name><r:code>C</r:code></r:root>',
  ParityUnqualified
)

spelling_graph = graph(
  "ParitySpell@default" => xml_plan(
    "ParitySpell",
    [
      xml_row(:spelling, "name", spelling: %w[name alias], type: "string"),
      xml_row(:spelling, "items", spelling: ["item"], type: "string", collection: true),
      xml_row(:spelling, "items", spelling: ["entry"], type: "string", collection: true),
    ],
    root: "s"
  )
)
xml_cases << xml_case(
  "xml_spelling_rows",
  spelling_graph,
  "ParitySpell@default",
  "<s><alias>n</alias><entry>e1</entry><item>i1</item><entry>e2</entry></s>",
  ParitySpell
)

mixed_graph = graph(
  "ParityMixed@default" => xml_plan(
    "ParityMixed",
    [
      xml_row(:scalar, "a", spelling: ["a"], type: "string"),
      xml_row(:scalar, "b", spelling: ["b"], type: "string"),
      xml_row(:content, "parts", type: "string", collection: true),
    ],
    root: "m2",
    mixed_content: true,
    ordered: true,
    element_order: %w[a b]
  )
)
xml_cases << xml_case(
  "xml_mixed_ordered_content",
  mixed_graph,
  "ParityMixed@default",
  "<m2>t1<a>A</a>t2<b>B</b>t3</m2>",
  ParityMixed
)

cdata_graph = graph(
  "ParityCdata@default" => xml_plan(
    "ParityCdata",
    [
      xml_row(:scalar, "label", spelling: ["label"], type: "string", cdata: true),
    ],
    root: "labeled"
  )
)
xml_cases << xml_case(
  "xml_cdata_rule",
  cdata_graph,
  "ParityCdata@default",
  "<labeled><label><![CDATA[<x & y>]]></label></labeled>",
  ParityCdata
)

nested_graph = graph(
  "ParityNested@default" => xml_plan(
    "ParityNested",
    [
      xml_row(:scalar, "name", spelling: ["name"], type: "string"),
      xml_row(:nested, "child", spelling: ["child"], plan: "ParityChild@default", ns: exact_ns("urn:child", "c")),
      xml_row(:nested, "kids", spelling: ["kid"], plan: "ParityKid@default", collection: true),
    ],
    root: "parent"
  ),
  "ParityChild@default" => xml_plan(
    "ParityChild",
    [
      xml_row(:scalar, "label", spelling: ["label"], type: "string", ns: exact_ns("urn:child", "c")),
    ],
    root: "child",
    namespace: { uri: "urn:child", prefix: "c" }
  ),
  "ParityKid@default" => xml_plan(
    "ParityKid",
    [
      xml_row(:scalar, "label", spelling: ["label"], type: "string"),
    ],
    root: "kid"
  )
)
xml_cases << xml_case(
  "xml_nested_collections",
  nested_graph,
  "ParityNested@default",
  "<parent xmlns:c=\"urn:child\"><name>P</name><c:child><c:label>a</c:label></c:child><kid><label>b</label></kid><kid><label>c</label></kid></parent>",
  ParityNested
)

raw_graph = graph(
  "ParityRaw@default" => xml_plan(
    "ParityRaw",
    [
      xml_row(:scalar, "name", spelling: ["name"], type: "string"),
      xml_row(:raw, "body", spelling: ["body"]),
    ],
    root: "r"
  )
)
raw_input = '<r><name>n</name><body><!-- c --><inner a="1">x</inner><?pi d?></body></r>'
raw_neutral = {
  "name" => "r",
  "content" => [
    { "name" => "name", "content" => ["n"] },
    {
      "name" => "body",
      "content" => [
        { "comment" => " c " },
        { "name" => "inner", "attributes" => [{ "name" => "a", "value" => "1" }], "content" => ["x"] },
        { "target" => "pi", "data" => "d" },
      ],
    },
  ],
}
xml_cases << xml_case(
  "xml_raw_element_and_comment_pi",
  raw_graph,
  "ParityRaw@default",
  raw_input,
  ParityRaw,
  input_neutral: raw_neutral,
  comment_pi: true
)

# ---------------------------------------------------------------------------
# Key-value models
# ---------------------------------------------------------------------------

class ParityKvChild
  include Lutaml::Model::Serialize
  attribute :id, :string
  attribute :label, :string

  key_value do
    map "id", to: :id
    map "label", to: :label
  end
end

class ParityKvRecord
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :active, :boolean
  attribute :tags, :string, collection: true
  attribute :child, ParityKvChild
  attribute :kids, ParityKvChild, collection: true

  key_value do
    map "name", to: :name
    map "active", to: :active
    map "tags", to: :tags
    map "child", to: :child
    map "kids", to: :kids
  end
end

class ParityKvKeyed
  include Lutaml::Model::Serialize
  attribute :entries, ParityKvChild, collection: true

  key_value do
    map "entries", to: :entries, child_mappings: { id: :key, label: :label }
  end
end

class ParityKvRootMap
  include Lutaml::Model::Serialize
  attribute :entries, ParityKvChild, collection: true

  key_value do
    map "entries", to: :entries, root_mappings: { id: :key, label: :label }
  end
end

class ParityKvUnmapped
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :extra, :hash

  key_value do
    map "name", to: :name
    map_unmapped to: :extra
  end
end

class ParityKvAlias
  include Lutaml::Model::Serialize
  attribute :name, :string

  key_value do
    map "full_name", to: :name
    map "fullName", to: :name
  end
end

class ParityKvDefaults
  include Lutaml::Model::Serialize
  attribute :name, :string, default: "def"
  attribute :active, :boolean, default: true
  attribute :tags, :string, collection: true, default: []

  key_value do
    map "name", to: :name
    map "active", to: :active
    map "tags", to: :tags
  end
end

class ParityKvRender
  include Lutaml::Model::Serialize
  attribute :as_nil, :string
  attribute :as_empty, :string
  attribute :omitted, :string
  attribute :empty_keep, :string, collection: true
  attribute :empty_nil, :string

  key_value do
    map "as_nil", to: :as_nil, render_nil: :as_nil
    map "as_empty", to: :as_empty, render_nil: :as_empty
    map "omitted", to: :omitted
    map "empty_keep", to: :empty_keep, render_empty: :as_empty
    map "empty_nil", to: :empty_nil, render_empty: :as_nil
  end
end

class ParityKvValueMap
  include Lutaml::Model::Serialize
  attribute :a, :string

  key_value do
    map "a", to: :a, value_map: {
      from: { omitted: :empty, nil: :empty, empty: :nil },
      to: { omitted: :omitted, nil: :empty, empty: :nil },
    }
  end
end

class ParityKvShape
  include Lutaml::Model::Serialize
  attribute :kind, :string, polymorphic_class: true
  attribute :name, :string

  key_value do
    map "kind", to: :kind, polymorphic_map: {
      "ParityKvCircle" => "ParityKvCircle",
      "ParityKvSquare" => "ParityKvSquare",
      "ParityKvShape" => "ParityKvShape",
    }
    map "name", to: :name
  end
end

class ParityKvCircle < ParityKvShape
  attribute :radius, :string

  key_value do
    map "kind", to: :kind
    map "name", to: :name
    map "radius", to: :radius
  end
end

class ParityKvSquare < ParityKvShape
  attribute :side, :string

  key_value do
    map "kind", to: :kind
    map "name", to: :name
    map "side", to: :side
  end
end

class ParityKvSheet
  include Lutaml::Model::Serialize
  attribute :shapes, ParityKvShape, collection: true

  key_value do
    map "shapes", to: :shapes
  end
end

# ---------------------------------------------------------------------------
# Key-value plan helpers and cases
# ---------------------------------------------------------------------------

def kv_plan(model, rows, register: "default", unmapped: nil)
  plan = { plan_version: 1, format: "json", model: model, register: register, rows: rows }
  plan[:unmapped] = unmapped if unmapped
  plan
end

def kv_scalar(wire, attribute, type: "string", collection: false, **extra)
  { kind: "scalar", wire: wire, attribute: attribute, type: type, collection: collection,
    absent_action: "set" }.merge(extra)
end

def kv_model(wire, attribute, plan, collection: false, **extra)
  { kind: "model", wire: wire, attribute: attribute, plan: plan, collection: collection,
    absent_action: "set" }.merge(extra)
end

kv_cases = []

kv_child_plan = kv_plan(
  "ParityKvChild",
  [kv_scalar("id", "id"), kv_scalar("label", "label")]
)
record_graph = graph(
  "ParityKvRecord@default" => kv_plan(
    "ParityKvRecord",
    [
      kv_scalar("name", "name"),
      kv_scalar("active", "active", type: "boolean"),
      kv_scalar("tags", "tags", collection: true),
      kv_model("child", "child", "ParityKvChild@default"),
      kv_model("kids", "kids", "ParityKvChild@default", collection: true),
    ]
  ),
  "ParityKvChild@default" => kv_child_plan
)
record_input = '{"name":"Ada","active":true,"tags":["x","y"],"child":{"id":"c1","label":"L"},"kids":[{"id":"k1","label":"A"},{"id":"k2","label":"B"}]}'
kv_cases << kv_case("kv_scalars_models_collections", record_graph, "ParityKvRecord@default", record_input, ParityKvRecord)

keyed_graph = graph(
  "ParityKvKeyed@default" => kv_plan(
    "ParityKvKeyed",
    [
      {
        kind: "child_map", wire: "entries", attribute: "entries",
        child_mappings: { "id" => "key", "label" => ["label"] },
        wire_names: { "id" => "id", "label" => "label" },
        paths: { "id" => "key", "label" => ["label"] },
        keys_only: false, attr_type: "ParityKvChild", plan: "ParityKvChild@default",
        collection: true, root: false, absent_action: "skip",
      },
    ]
  ),
  "ParityKvChild@default" => kv_child_plan
)
keyed_input = '{"entries":{"a":{"label":"x"},"b":{"label":"y"}}}'
kv_cases << kv_case("kv_child_map", keyed_graph, "ParityKvKeyed@default", keyed_input, ParityKvKeyed)

root_map_graph = graph(
  "ParityKvRootMap@default" => kv_plan(
    "ParityKvRootMap",
    [
      {
        kind: "child_map", wire: "entries", attribute: "entries",
        child_mappings: { "id" => "key", "label" => ["label"] },
        wire_names: { "id" => "id", "label" => "label" },
        paths: { "id" => "key", "label" => ["label"] },
        keys_only: false, attr_type: "ParityKvChild", plan: "ParityKvChild@default",
        collection: true, root: true, absent_action: "skip",
      },
    ]
  ),
  "ParityKvChild@default" => kv_child_plan
)
root_map_input = '{"a":{"label":"x"},"b":{"label":"y"}}'
kv_cases << kv_case("kv_root_map", root_map_graph, "ParityKvRootMap@default", root_map_input, ParityKvRootMap)

unmapped_graph = graph(
  "ParityKvUnmapped@default" => kv_plan(
    "ParityKvUnmapped",
    [kv_scalar("name", "name")],
    unmapped: { target: "extra", claimed: ["name"] }
  )
)
unmapped_input = '{"name":"n","other":"o","nested":{"x":"y"}}'
kv_cases << kv_case("kv_unmapped", unmapped_graph, "ParityKvUnmapped@default", unmapped_input, ParityKvUnmapped)

alias_graph = graph(
  "ParityKvAlias@default" => kv_plan(
    "ParityKvAlias",
    [kv_scalar("full_name", "name"), kv_scalar("fullName", "name")]
  )
)
alias_input = '{"fullName":"A"}'
kv_cases << kv_case("kv_aliases", alias_graph, "ParityKvAlias@default", alias_input, ParityKvAlias)
# Absent aliases: both spellings missing leave the object empty.
absent_alias_graph = graph(
  "ParityKvAlias@default" => kv_plan(
    "ParityKvAlias",
    [kv_scalar("full_name", "name"), kv_scalar("fullName", "name")]
  )
)
kv_cases << kv_case("kv_aliases_absent", absent_alias_graph, "ParityKvAlias@default", "{}", ParityKvAlias)

defaults_graph = graph(
  "ParityKvDefaults@default" => kv_plan(
    "ParityKvDefaults",
    [
      kv_scalar("name", "name", default: "def"),
      kv_scalar("active", "active", type: "boolean", default: true),
      kv_scalar("tags", "tags", collection: true, empty_collection_default: true),
    ]
  )
)
kv_cases << kv_case("kv_absent_defaults", defaults_graph, "ParityKvDefaults@default", "{}", ParityKvDefaults)

render_graph = graph(
  "ParityKvRender@default" => kv_plan(
    "ParityKvRender",
    [
      kv_scalar("as_nil", "as_nil", render_nil: "as_nil"),
      kv_scalar("as_empty", "as_empty", render_nil: "as_empty"),
      kv_scalar("omitted", "omitted"),
      kv_scalar("empty_keep", "empty_keep", collection: true, render_empty: "as_empty"),
      kv_scalar("empty_nil", "empty_nil", render_empty: "as_nil"),
    ]
  )
)
render_input = '{"as_nil":null,"as_empty":null,"omitted":null,"empty_keep":[],"empty_nil":""}'
kv_cases << kv_case("kv_render_nil_render_empty", render_graph, "ParityKvRender@default", render_input, ParityKvRender)

value_map_graph = graph(
  "ParityKvValueMap@default" => kv_plan(
    "ParityKvValueMap",
    [
      kv_scalar(
        "a", "a",
        value_map: {
          "from" => { "omitted" => "empty", "nil" => "empty", "empty" => "nil" },
          "to" => { "omitted" => "omitted", "nil" => "empty", "empty" => "nil" },
        }
      ),
    ]
  )
)
value_map_absent = graph(
  "ParityKvValueMap@default" => kv_plan(
    "ParityKvValueMap",
    [
      kv_scalar(
        "a", "a",
        value_map: {
          "from" => { "omitted" => "empty", "nil" => "empty", "empty" => "nil" },
          "to" => { "omitted" => "omitted", "nil" => "empty", "empty" => "nil" },
        }
      ),
    ]
  )
)
value_map_nil = graph(
  "ParityKvValueMap@default" => kv_plan(
    "ParityKvValueMap",
    [
      kv_scalar(
        "a", "a",
        value_map: {
          "from" => { "omitted" => "empty", "nil" => "empty", "empty" => "nil" },
          "to" => { "omitted" => "omitted", "nil" => "empty", "empty" => "nil" },
        }
      ),
    ]
  )
)
kv_cases << kv_case("kv_value_map_absent", value_map_absent, "ParityKvValueMap@default", "{}", ParityKvValueMap)
kv_cases << kv_case("kv_value_map_nil", value_map_nil, "ParityKvValueMap@default", '{"a":null}', ParityKvValueMap)

polymorphic_graph = graph(
  "ParityKvSheet@default" => kv_plan(
    "ParityKvSheet",
    [
      kv_model(
        "shapes", "shapes", "ParityKvShape@default", collection: true,
        polymorphic_map: {
          discriminator: "kind",
          cases: {
            "ParityKvCircle" => "ParityKvCircle@default",
            "ParityKvSquare" => "ParityKvSquare@default",
            "ParityKvShape" => "ParityKvShape@default",
          },
          fallthrough: "ParityKvShape@default",
        }
      ),
    ]
  ),
  "ParityKvShape@default" => kv_plan(
    "ParityKvShape",
    [kv_scalar("kind", "kind"), kv_scalar("name", "name")]
  ),
  "ParityKvCircle@default" => kv_plan(
    "ParityKvCircle",
    [kv_scalar("kind", "kind"), kv_scalar("name", "name"), kv_scalar("radius", "radius")]
  ),
  "ParityKvSquare@default" => kv_plan(
    "ParityKvSquare",
    [kv_scalar("kind", "kind"), kv_scalar("name", "name"), kv_scalar("side", "side")]
  )
)
poly_input = '{"shapes":[{"kind":"ParityKvCircle","name":"c","radius":"2"},{"kind":"ParityKvSquare","name":"s","side":"3"},{"kind":"ParityKvShape","name":"bare"}]}'
kv_cases << kv_case("kv_polymorphic_map", polymorphic_graph, "ParityKvSheet@default", poly_input, ParityKvSheet)

fixture = {
  "generator" => "tests/fixtures/xml_kv_parity/generate.rb",
  "ruby_commit" => RUBY_COMMIT,
  "xml" => xml_cases,
  "kv" => kv_cases,
}

output = File.join(__dir__, "cases.json")
File.write(output, JSON.pretty_generate(fixture) + "\n")
warn "wrote #{output}: #{xml_cases.size} xml, #{kv_cases.size} kv cases"

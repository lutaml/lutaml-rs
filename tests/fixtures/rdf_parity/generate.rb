#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the Ruby oracle for RDF namespaces/literals, JSON-LD/YAML-LD
# linked-data transforms and Turtle graph serialization/parsing.
# Usage:
#
#   bundle exec ruby tests/fixtures/rdf_parity/generate.rb /path/to/lutaml

require "json"
require "yaml"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-root>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/jsonld"
require "lutaml/yamlld"
require "lutaml/turtle"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  ""
end

class SkosNs < Lutaml::Rdf::Namespace
  uri "http://www.w3.org/2004/02/skos/core#"
  prefix "skos"
end

class ExNs < Lutaml::Rdf::Namespace
  uri "http://example.org/"
  prefix "ex"
end

class DctermsNs < Lutaml::Rdf::Namespace
  uri "http://purl.org/dc/terms/"
  prefix "dcterms"
end

class BasicModel < Lutaml::Model::Serializable
  attribute :name, :string
  attribute :description, :string
  rdf do
    namespace SkosNs, ExNs
    subject { |m| "http://example.org/#{m.name}" }
    type "skos:Concept"
    predicate :name, namespace: ExNs, to: :name
    predicate :description, namespace: ExNs, to: :description
  end
end

class MinimalModel < Lutaml::Model::Serializable
  attribute :value, :string
  rdf do
    namespace SkosNs
    predicate :notation, namespace: SkosNs, to: :value
  end
end

class TypedModel < Lutaml::Model::Serializable
  attribute :label, :string
  attribute :count, :integer
  attribute :active, :boolean
  rdf do
    namespace SkosNs
    subject { |_| "http://example.org/1" }
    type "skos:Concept"
    predicate :prefLabel, namespace: SkosNs, to: :label
    predicate :notation, namespace: SkosNs, to: :count
    predicate :note, namespace: SkosNs, to: :active
  end
end

class CollectionModel < Lutaml::Model::Serializable
  attribute :tags, :string, collection: true
  rdf do
    namespace SkosNs
    subject { |_| "http://example.org/1" }
    type "skos:Concept"
    predicate :notation, namespace: SkosNs, to: :tags
  end
end

class UriRefModel < Lutaml::Model::Serializable
  attribute :name, :string
  attribute :related, :string, collection: true
  rdf do
    namespace SkosNs, ExNs
    subject { |m| "http://example.org/#{m.name}" }
    type "skos:Concept"
    predicate :name, namespace: ExNs, to: :name
    predicate :related, namespace: SkosNs, to: :related, uri_reference: true
  end
end

class SingleUriRefModel < Lutaml::Model::Serializable
  attribute :name, :string
  attribute :link, :string
  rdf do
    namespace SkosNs, ExNs
    subject { |m| "http://example.org/#{m.name}" }
    type "skos:Concept"
    predicate :name, namespace: ExNs, to: :name
    predicate :related, namespace: SkosNs, to: :link, uri_reference: true
  end
end

class MultiTypeModel < Lutaml::Model::Serializable
  attribute :name, :string
  rdf do
    namespace SkosNs, DctermsNs
    subject { |m| "http://example.org/#{m.name}" }
    type ["skos:Concept", "dcterms:Agent"]
    predicate :name, namespace: ExNs, to: :name
  end
end

class FullUriTypeModel < Lutaml::Model::Serializable
  attribute :name, :string
  rdf do
    namespace SkosNs
    subject { |m| "http://example.org/#{m.name}" }
    type "http://example.org/MyType"
    predicate :prefLabel, namespace: SkosNs, to: :name
  end
end

class NoTypeModel < Lutaml::Model::Serializable
  attribute :name, :string
  rdf do
    namespace SkosNs
    subject { |m| "http://example.org/#{m.name}" }
    predicate :prefLabel, namespace: SkosNs, to: :name
  end
end

class ChildModel < Lutaml::Model::Serializable
  attribute :cid, :string
  attribute :label, :string
  rdf do
    namespace SkosNs, ExNs
    subject { |m| "http://example.org/item/#{m.cid}" }
    type "skos:Concept"
    predicate :prefLabel, namespace: SkosNs, to: :label
  end
end

class MemberParentModel < Lutaml::Model::Serializable
  attribute :name, :string
  attribute :children, ChildModel, collection: true
  rdf do
    namespace SkosNs, ExNs
    subject { |m| "http://example.org/group/#{m.name}" }
    type "skos:Collection"
    predicate :prefLabel, namespace: SkosNs, to: :name
    members :children, predicate_name: :member, namespace: SkosNs
  end
end

class LinkParentModel < Lutaml::Model::Serializable
  attribute :name, :string
  attribute :children, ChildModel, collection: true
  rdf do
    namespace SkosNs, ExNs
    subject { |m| "http://example.org/group/#{m.name}" }
    type "skos:Collection"
    predicate :prefLabel, namespace: SkosNs, to: :name
    members :children, link: "skos:member"
  end
end

class GraphChildModel < Lutaml::Model::Serializable
  attribute :code, :string
  attribute :name, :string
  rdf do
    namespace ExNs
    type "ex:Item"
    predicate :notation, namespace: ExNs, to: :code
    predicate :prefLabel, namespace: ExNs, to: :name
  end
end

class GraphContainerModel < Lutaml::Model::Serializable
  attribute :id, :string
  attribute :items, GraphChildModel, collection: true
  rdf do
    namespace ExNs
    subject { |m| "http://example.org/container/#{m.id}" }
    type "ex:Container"
    predicate :prefLabel, namespace: ExNs, to: :id
    members :items
  end
end

class LeafModel < Lutaml::Model::Serializable
  attribute :value, :string
  attribute :lid, :string
  rdf do
    namespace ExNs
    subject { |m| "http://example.org/leaf/#{m.lid}" }
    type "ex:Leaf"
    predicate :name, namespace: ExNs, to: :value
  end
end

class MidModel < Lutaml::Model::Serializable
  attribute :label, :string
  attribute :mid, :string
  attribute :leaves, LeafModel, collection: true
  rdf do
    namespace SkosNs, ExNs
    subject { |m| "http://example.org/mid/#{m.mid}" }
    type "skos:Concept"
    predicate :prefLabel, namespace: SkosNs, to: :label
    members :leaves, link: "skos:member"
  end
end

class RootModel < Lutaml::Model::Serializable
  attribute :title, :string
  attribute :mids, MidModel, collection: true
  rdf do
    namespace SkosNs
    subject { |m| "http://example.org/root/#{m.title}" }
    type "skos:Collection"
    predicate :prefLabel, namespace: SkosNs, to: :title
    members :mids, link: "skos:member"
  end
end

class LangModel < Lutaml::Model::Serializable
  attribute :name, :string
  rdf do
    namespace SkosNs
    subject { |m| "http://example.org/#{m.name}" }
    type "skos:Concept"
    predicate :prefLabel, namespace: SkosNs, to: :name, lang_tagged: true
  end
end

class NoSubjectTurtleModel < Lutaml::Model::Serializable
  attribute :name, :string
  rdf do
    namespace SkosNs
    type "skos:Concept"
    predicate :prefLabel, namespace: SkosNs, to: :name
  end
end

class TurtleTestModel < Lutaml::Model::Serializable
  attribute :name, :string
  attribute :description, :string
  attribute :code, :string
  rdf do
    namespace SkosNs, DctermsNs
    subject { |m| "http://example.org/concept/#{m.code}" }
    type "skos:Concept"
    predicate :prefLabel, namespace: SkosNs, to: :name, lang_tagged: true
    predicate :definition, namespace: SkosNs, to: :description
    predicate :notation, namespace: SkosNs, to: :code
  end
end

def json_data(value)
  JSON.parse(JSON.generate(value))
end

def model_attrs(model, klass)
  klass.attributes.keys.to_h do |name|
    value = model.public_send(name)
    [name.to_s, value.nil? ? nil : json_data(value)]
  end
end

def term_json(term, blanks)
  case term
  when RDF::URI
    { "kind" => "iri", "value" => term.to_s }
  when RDF::Node
    label = blanks[term] ||= "b#{blanks.size}"
    { "kind" => "blank", "value" => label }
  when RDF::Literal
    {
      "kind" => "literal",
      "value" => term.value.to_s,
      "datatype" => term.datatype&.to_s,
      "language" => term.language&.to_s,
    }
  else
    { "kind" => "other", "value" => term.to_s }
  end
end

def graph_json(graph)
  blanks = {}
  graph.map do |statement|
    {
      "subject" => term_json(statement.subject, blanks),
      "predicate" => statement.predicate.to_s,
      "object" => term_json(statement.object, blanks),
    }
  end
end

def turtle_out(instance)
  instance.to_turtle
rescue StandardError => e
  { "error" => "#{e.class}: #{e.message}" }
end

def turtle_graph(instance)
  text = turtle_out(instance)
  return nil if text.is_a?(Hash)

  graph_json(Lutaml::Turtle::Adapter.parse(text))
end

def case_entry(name, klass, attrs)
  instance = klass.new(**attrs)
  entry = {
    "name" => name,
    "attrs" => json_data(attrs),
  }
  begin
    jsonld = instance.to_jsonld
    entry["jsonld"] = JSON.parse(jsonld)
    entry["jsonld_output"] = jsonld
    entry["from_jsonld"] = model_attrs(klass.from_jsonld(jsonld), klass)
    yamlld = instance.to_yamlld
    entry["yamlld"] = YAML.safe_load(yamlld)
    entry["yamlld_output"] = yamlld
    entry["from_yamlld"] = model_attrs(klass.from_yamlld(yamlld), klass)
  rescue StandardError => e
    entry["jsonld_error"] = "#{e.class}: #{e.message}"
  end
  begin
    turtle = instance.to_turtle
    entry["turtle_output"] = turtle
    entry["turtle_graph"] = graph_json(Lutaml::Turtle::Adapter.parse(turtle))
    parsed = Lutaml::Model.const_get(klass.name.split("::").last).from_turtle(turtle)
    entry["turtle_read"] = model_attrs(parsed, klass)
  rescue StandardError => e
    entry["turtle_error"] = "#{e.class}: #{e.message}"
  end
  entry
end

transforms = [
  case_entry("basic", BasicModel, { name: "test", description: "A test concept" }),
  case_entry("basic_nil", BasicModel, { name: "test", description: nil }),
  case_entry("minimal", MinimalModel, { value: "x" }),
  case_entry("typed", TypedModel, { label: "test", count: 42, active: true }),
  case_entry("collection", CollectionModel, { tags: %w[en fr] }),
  case_entry("uri_ref", UriRefModel, { name: "test", related: ["skos:other"] }),
  case_entry("uri_ref_full", UriRefModel, { name: "test", related: ["http://example.org/foo"] }),
  case_entry("uri_ref_single", SingleUriRefModel, { name: "test", link: "skos:something" }),
  case_entry("multi_type", MultiTypeModel, { name: "multi" }),
  case_entry("full_uri_type", FullUriTypeModel, { name: "test" }),
  case_entry("no_type", NoTypeModel, { name: "test" }),
  case_entry("lang_tagged", LangModel, { name: "hello" }),
  case_entry("turtle_spec", TurtleTestModel, {
    name: "test concept", description: "A test description", code: "2119",
  }),
  case_entry("turtle_escapes", TurtleTestModel, {
    name: "has \"quotes\" and\nnewlines", description: "back\\slash", code: "1",
  }),
  case_entry("members", MemberParentModel, {
    name: "grp1",
    children: [{ cid: "a", label: "Alpha" }, { cid: "b", label: "Beta" }],
  }),
  case_entry("link_members", LinkParentModel, {
    name: "grp1",
    children: [{ cid: "a", label: "Alpha" }, { cid: "b", label: "Beta" }],
  }),
  case_entry("graph_container", GraphContainerModel, {
    id: "test",
    items: [{ code: "1", name: "First" }, { code: "2", name: "Second" }],
  }),
  case_entry("recursive", RootModel, {
    title: "r1",
    mids: [{
      label: "m1", mid: "a",
      leaves: [{ value: "l1", lid: "x" }],
    }],
  }),
]

no_subject = {}
begin
  NoSubjectTurtleModel.new(name: "test").to_turtle
rescue StandardError => e
  no_subject = { "error" => "#{e.class}: #{e.message}" }
end

# data_to_model cases (input documents parsed by Ruby and mapped by Ruby).
basic_input_jsonld = JSON.generate(
  "@context" => { "ex" => "http://example.org/" },
  "@type" => "skos:Concept",
  "@id" => "http://example.org/test",
  "name" => "from_jsonld",
  "description" => "Loaded from JSON-LD",
)
basic_from = BasicModel.from_jsonld(basic_input_jsonld)
graph_input_jsonld = JSON.generate(
  "@context" => { "ex" => "http://example.org/" },
  "@graph" => [{ "@type" => "skos:Concept", "name" => "first", "description" => "one" }],
)
graph_from = BasicModel.from_jsonld(graph_input_jsonld)
lang_input_jsonld = JSON.generate(
  "@context" => { "prefLabel" => { "@id" => "http://www.w3.org/2004/02/skos/core#prefLabel", "@container" => "@language" } },
  "prefLabel" => { "en" => "hello", "fr" => "bonjour" },
)
lang_from = LangModel.from_jsonld(lang_input_jsonld)

turtle_from_input = <<~TURTLE
  @prefix skos: <http://www.w3.org/2004/02/skos/core#> .
  @prefix dcterms: <http://purl.org/dc/terms/> .

  <http://example.org/concept/2119> a skos:Concept ;
    skos:prefLabel "test concept"@en ;
    skos:definition "A test description" ;
    skos:notation "2119" .
TURTLE
turtle_read_model = TypedModel.new(label: "test concept", count: 1, active: true)
turtle_read_attrs = begin
  parsed = TurtleTestModel.from_turtle(turtle_from_input)
  model_attrs(parsed, TurtleTestModel)
rescue StandardError => e
  { "error" => "#{e.class}: #{e.message}" }
end

adapter_sample = <<~TURTLE
  @prefix skos: <http://www.w3.org/2004/02/skos/core#> .
  <http://example.org/1> a skos:Concept ;
    skos:prefLabel "test"@en .
TURTLE

namespace_cases = [
  {
    "namespaces" => [
      { "uri" => SkosNs.uri, "prefix" => SkosNs.prefix },
      { "uri" => ExNs.uri, "prefix" => ExNs.prefix },
    ],
    "expand" => [
      { "input" => "skos:prefLabel", "output" => SkosNs["prefLabel"] },
      { "input" => "ex:name", "output" => ExNs["name"] },
      { "input" => "http://example.org/x", "output" => "http://example.org/x" },
      { "input" => "other:x", "output" => "other:x" },
    ],
    "compact" => [
      { "input" => "http://www.w3.org/2004/02/skos/core#prefLabel", "output" => "skos:prefLabel" },
      { "input" => "http://example.org/name", "output" => "ex:name" },
      { "input" => "http://unknown.org/x", "output" => nil },
    ],
  },
]

literal_cases = [
  ["plain", Lutaml::Rdf::Literal.new("hello")],
  ["language", Lutaml::Rdf::Literal.new("hello", language: "en")],
  ["datatype", Lutaml::Rdf::Literal.new("2024-01-01", datatype: "http://www.w3.org/2001/XMLSchema#date")],
  ["escapes", Lutaml::Rdf::Literal.new("has \"quotes\"\nline1\tback\\slash")],
].map do |name, literal|
  {
    "name" => name,
    "value" => literal.value,
    "datatype" => literal.datatype,
    "language" => literal.language,
    "turtle" => literal.to_turtle,
    "jsonld" => literal.to_jsonld_term,
  }
end

turtle_graph_text = turtle_out(
  GraphContainerModel.new(
    id: "test",
    items: [
      GraphChildModel.new(code: "1", name: "First"),
      GraphChildModel.new(code: "2", name: "Second"),
    ],
  ),
)

puts JSON.pretty_generate(
  "generator" => "tests/fixtures/rdf_parity/generate.rb",
  "ruby_commit" => RUBY_COMMIT,
  "namespace_cases" => namespace_cases,
  "literal_cases" => literal_cases,
  "transforms" => transforms,
  "no_subject_turtle" => no_subject,
  "from_cases" => {
    "jsonld_basic" => { "input" => basic_input_jsonld, "attrs" => model_attrs(basic_from, BasicModel) },
    "jsonld_graph" => { "input" => graph_input_jsonld, "attrs" => model_attrs(graph_from, BasicModel) },
    "jsonld_lang_tagged" => { "input" => lang_input_jsonld, "attrs" => model_attrs(lang_from, LangModel) },
    "turtle_basic" => { "input" => turtle_from_input, "attrs" => turtle_read_attrs },
    "turtle_graph_container" => {
      "input" => turtle_graph_text.is_a?(Hash) ? "" : turtle_graph_text,
      "attrs" => begin
        parsed = GraphContainerModel.from_turtle(turtle_graph_text)
        model_attrs(parsed, GraphContainerModel)
      rescue StandardError => e
        { "error" => "#{e.class}: #{e.message}" }
      end,
    },
  },
  "turtle_parse_cases" => {
    "valid" => { "input" => adapter_sample, "graph" => graph_json(Lutaml::Turtle::Adapter.parse(adapter_sample)) },
    "invalid_lenient" => {
      "input" => "not valid turtle !!!",
      "count" => Lutaml::Turtle::Adapter.parse("not valid turtle !!!").count,
    },
    "string_passthrough" => {
      "input" => "some turtle content",
      "output" => Lutaml::Turtle::Adapter.new("some turtle content").to_turtle,
    },
  },
)

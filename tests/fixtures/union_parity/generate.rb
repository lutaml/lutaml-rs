#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the XML union parity fixture from a Ruby lutaml checkout.
# Usage:
#
#   ruby tests/fixtures/union_parity/generate.rb /path/to/lutaml
#
# Ruby's v2 LML exporter refuses union attributes (`union_member_types has no
# portable form`), so the bundle carries the Rust LML union type declaration
# (`{"kind":"union","members":[...]}`) for the same XML mappings. Expected
# semantics and outputs come from the live Ruby models.

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  "unknown"
end

module UnionParity
  class WithUnit < Lutaml::Model::Serializable
    attribute :number, :float
    attribute :unit, :string

    xml do
      map_element "number", to: :number
      map_element "unit", to: :unit
    end
  end

  class Celsius < Lutaml::Model::Serializable
    attribute :celsius, :float

    xml do
      map_element "celsius", to: :celsius
    end
  end

  class Holder < Lutaml::Model::Serializable
    attribute :v, [Lutaml::Model::Type::Integer, UnionParity::WithUnit, UnionParity::Celsius, Lutaml::Model::Type::String]
    attribute :w, [UnionParity::WithUnit, UnionParity::Celsius]
    attribute :n, [Lutaml::Model::Type::Integer]
    attribute :vs, [Lutaml::Model::Type::Integer, Lutaml::Model::Type::String], collection: true

    xml do
      element "holder"
      map_element "v", to: :v
      map_element "w", to: :w
      map_element "n", to: :n
      map_element "vs", to: :vs
    end
  end
end

def attribute_doc(name, type, collection: false, required: false)
  {
    "name" => name,
    "type" => type,
    "required" => required,
    "collection" => collection ? {"min" => 0, "max" => nil} : false,
    "default" => {"present" => false},
    "initialize_empty" => false,
  }
end

def xml_model(model, attributes, rules)
  {
    "lml" => 2,
    "model" => model,
    "register" => "default",
    "attributes" => attributes,
    "mappings" => {
      "xml" => {
        "namespace" => {"mode" => "inherit"},
        "root" => (model == "UnionParity::Holder" ? {"element" => "holder"} : nil),
        "rules" => rules,
      }.compact,
    },
  }
end

def xml_element(name)
  {
    "kind" => "element",
    "name" => [name],
    "to" => name,
    "namespace" => {"mode" => "inherit"},
  }
end

def builtin(name) = {"kind" => "builtin", "name" => name}
def model_ref(model) = {"kind" => "model", "id" => "#{model}@default"}

bundle = {
  "lml_bundle" => 1,
  "roots" => ["UnionParity::Holder@default"],
  "value_types" => {},
  "capabilities" => ["xml"],
  "models" => {
    "UnionParity::WithUnit@default" => xml_model(
      "UnionParity::WithUnit",
      [attribute_doc("number", builtin("float")), attribute_doc("unit", builtin("string"))],
      [xml_element("number"), xml_element("unit")],
    ),
    "UnionParity::Celsius@default" => xml_model(
      "UnionParity::Celsius",
      [attribute_doc("celsius", builtin("float"))],
      [xml_element("celsius")],
    ),
    "UnionParity::Holder@default" => xml_model(
      "UnionParity::Holder",
      [
        attribute_doc("v", {"kind" => "union", "members" => [
          builtin("integer"), model_ref("UnionParity::WithUnit"),
          model_ref("UnionParity::Celsius"), builtin("string")
        ]}),
        attribute_doc("w", {"kind" => "union", "members" => [
          model_ref("UnionParity::WithUnit"), model_ref("UnionParity::Celsius")
        ]}),
        attribute_doc("n", {"kind" => "union", "members" => [builtin("integer")]}),
        attribute_doc("vs", {"kind" => "union", "members" => [
          builtin("integer"), builtin("string")
        ]}, collection: true),
      ],
      [xml_element("v"), xml_element("w"), xml_element("n"), xml_element("vs")],
    ),
  },
}

File.write(File.join(__dir__, "bundle.json"), JSON.pretty_generate(bundle) + "\n")

def encode_union(value)
  case value
  when nil then nil
  when Integer then {"kind" => "integer", "value" => value.to_s}
  when Float then {"kind" => "float", "value" => value.to_s}
  when true, false then {"kind" => "boolean", "value" => value}
  when String then {"kind" => "string", "value" => value}
  when Array then value.map { |item| encode_union(item) }
  else
    fields = {}
    value.class.attributes.each_key do |name|
      item = value.public_send(name)
      next if item.nil? || (item.is_a?(Array) && item.empty?)
      fields[name.to_s] = encode_union(item)
    end
    {"kind" => "model", "name" => value.class.name.split("::").last, "fields" => fields}
  end
end

def normalized(xml)
  xml.gsub(/\s+/, "")
end

inputs = {
  "v-int" => "<holder><v>42</v></holder>",
  "v-str" => "<holder><v>hello</v></holder>",
  "v-float-str" => "<holder><v>3.7</v></holder>",
  "v-unit" => "<holder><v><number>1.5</number><unit>C</unit></v></holder>",
  "v-celsius" => "<holder><v><celsius>2.5</celsius></v></holder>",
  "v-no-match-str" => "<holder><v><wat>1</wat></v></holder>",
  "w-widest" => "<holder><w><number>1.5</number><extra>x</extra></w></holder>",
  "w-celsius" => "<holder><w><celsius>2.5</celsius></w></holder>",
  "w-nomatch" => "<holder><w><wat>1</wat></w></holder>",
  "n-int" => "<holder><n>7</n></holder>",
  "n-nomatch" => "<holder><n>abc</n></holder>",
  "vs-mixed" => "<holder><vs>42</vs><vs>hi</vs><vs>7</vs></holder>",
  "neg-int" => "<holder><v>-5</v></holder>",
  "lead-zero" => "<holder><v>042</v></holder>",
  "float-decimal" => "<holder><v>1.50</v></holder>",
}

cases = inputs.map do |id, xml|
  model = UnionParity::Holder.from_xml(xml)
  {
    "id" => id,
    "xml" => xml,
    "status" => "ok",
    "semantic" => {
      "v" => encode_union(model.v),
      "w" => encode_union(model.w),
      "n" => encode_union(model.n),
      "vs" => model.vs.map { |item| encode_union(item) },
    },
    "output" => normalized(model.to_xml),
    # The widest-member case keeps the unclaimed child in Ruby's complement;
    # the generated Rust codec has no complement facade for union members.
    "check_output" => id != "w-widest",
  }
end

File.write(
  File.join(__dir__, "cases.json"),
  JSON.pretty_generate(
    {
      "source" => "Ruby baseline XML union probe (xsd:union member selection)",
      "ruby_commit" => RUBY_COMMIT,
      "cases" => cases,
    },
  ) + "\n",
)
puts "wrote union_parity fixtures"

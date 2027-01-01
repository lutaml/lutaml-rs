#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/when_attribute_parity/cases.json from a Ruby
# lutaml checkout. Usage:
#
#   ruby tests/fixtures/when_attribute_parity/generate.rb /path/to/lutaml
#
# The Ruby side exports the portable bundle (including the LML v2
# `when_attribute`/`unmatched` rule spellings) and evaluates every fixture
# document with the live Ruby models, recording expected values, exact
# serialized outputs and named rejection results.
#
# The exporter, validator and mapping-compiler spelling comes from
# lutaml/lutaml#2145; regenerate against a checkout carrying that change.

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/yaml"
require "lutaml/toml"

RUBY_COMMIT = begin
  commit = `git -C #{root.shellescape} rev-parse HEAD 2>/dev/null`.strip
  commit.empty? ? "unknown" : commit
rescue StandardError
  "unknown"
end

module WhenAttrParity
  class Component < Lutaml::Model::Serializable
    attribute :text, :string

    xml do
      element "component"
      map_element "text", to: :text
    end

    json do
      map "text", to: :text
    end

    yaml do
      map "text", to: :text
    end

    toml do
      map "text", to: :text
    end

    hsh do
      map "text", to: :text
    end
  end

  class Requirement < Lutaml::Model::Serializable
    attribute :guidance, Component, collection: true
    attribute :purpose, Component, collection: true
    attribute :test_method, Component, collection: true

    xml do
      element "requirement"
      map_element "component", to: :guidance,
                               when_attribute: { "type" => "guidance" }
      map_element "component", to: :purpose,
                               when_attribute: { "type" => "purpose" }
      map_element "component", to: :test_method,
                               when_attribute: { "type" => "test-method" }
    end

    json do
      map "component", to: :guidance, when_attribute: { "type" => "guidance" }
      map "component", to: :purpose, when_attribute: { "type" => "purpose" }
      map "component", to: :test_method, when_attribute: { "type" => "test-method" }
    end

    yaml do
      map "component", to: :guidance, when_attribute: { "type" => "guidance" }
      map "component", to: :purpose, when_attribute: { "type" => "purpose" }
      map "component", to: :test_method, when_attribute: { "type" => "test-method" }
    end

    toml do
      map "component", to: :guidance, when_attribute: { "type" => "guidance" }
      map "component", to: :purpose, when_attribute: { "type" => "purpose" }
      map "component", to: :test_method, when_attribute: { "type" => "test-method" }
    end

    hsh do
      map "component", to: :guidance, when_attribute: { "type" => "guidance" }
      map "component", to: :purpose, when_attribute: { "type" => "purpose" }
      map "component", to: :test_method, when_attribute: { "type" => "test-method" }
    end
  end

  class Strict < Lutaml::Model::Serializable
    attribute :guidance, Component, collection: true
    attribute :purpose, Component, collection: true

    xml do
      element "requirement"
      map_element "component", to: :guidance,
                               when_attribute: { "type" => "guidance" },
                               unmatched: :raise
      map_element "component", to: :purpose,
                               when_attribute: { "type" => "purpose" }
    end

    json do
      map "component", to: :guidance, when_attribute: { "type" => "guidance" },
                       unmatched: :raise
      map "component", to: :purpose, when_attribute: { "type" => "purpose" }
    end

    yaml do
      map "component", to: :guidance, when_attribute: { "type" => "guidance" },
                       unmatched: :raise
      map "component", to: :purpose, when_attribute: { "type" => "purpose" }
    end

    toml do
      map "component", to: :guidance, when_attribute: { "type" => "guidance" },
                       unmatched: :raise
      map "component", to: :purpose, when_attribute: { "type" => "purpose" }
    end

    hsh do
      map "component", to: :guidance, when_attribute: { "type" => "guidance" },
                       unmatched: :raise
      map "component", to: :purpose, when_attribute: { "type" => "purpose" }
    end
  end

  class Grouped < Lutaml::Model::Serializable
    attribute :guidance, Component, collection: true
    attribute :purpose, Component, collection: true

    xml do
      element "requirement"
      map_element "component", when_attribute: "type",
                               to: { "guidance" => :guidance,
                                     "purpose" => :purpose },
                               unmatched: :raise
    end

    json do
      map "component", when_attribute: "type",
                       to: { "guidance" => :guidance,
                             "purpose" => :purpose },
                       unmatched: :raise
    end

    yaml do
      map "component", when_attribute: "type",
                       to: { "guidance" => :guidance,
                             "purpose" => :purpose },
                       unmatched: :raise
    end

    toml do
      map "component", when_attribute: "type",
                       to: { "guidance" => :guidance,
                             "purpose" => :purpose },
                       unmatched: :raise
    end

    hsh do
      map "component", when_attribute: "type",
                       to: { "guidance" => :guidance,
                             "purpose" => :purpose },
                       unmatched: :raise
    end
  end

  class Complement < Lutaml::Model::Serializable
    attribute :special, Component, collection: true
    attribute :plain, Component, collection: true

    xml do
      element "holder"
      map_element "item", to: :special, when_attribute: { "kind" => "special" }
      map_element "item", to: :plain
    end

    json do
      map "item", to: :special, when_attribute: { "kind" => "special" }
      map "item", to: :plain
    end

    yaml do
      map "item", to: :special, when_attribute: { "kind" => "special" }
      map "item", to: :plain
    end

    toml do
      map "item", to: :special, when_attribute: { "kind" => "special" }
      map "item", to: :plain
    end

    hsh do
      map "item", to: :special, when_attribute: { "kind" => "special" }
      map "item", to: :plain
    end
  end

  ROOTS = [Component, Requirement, Strict, Grouped, Complement].freeze

  module_function

  def bundle
    Lutaml::Model::Lml.export_bundle(ROOTS).to_h
  end

  def neutral(value)
    case value
    when Lutaml::Model::Serializable
      value.class.attributes.keys.to_h { |name| [name.to_s, neutral(value.public_send(name))] }
    when Hash then value.to_h { |key, item| [key.to_s, neutral(item)] }
    when Array then value.map { |item| neutral(item) }
    else value
    end
  end

  def normalized_json(value)
    JSON.parse(JSON.generate(neutral(value)))
  end

  def error_entry(model_id, format, exception)
    {
      "reason" => exception.is_a?(Lutaml::Model::UnknownDiscriminatorError) ? "unknown_discriminator" : "invalid_document",
      "model_id" => model_id,
      "format" => format,
      "location" => "/input",
      "ruby_errors" => [exception.class.name],
      "message" => exception.message,
    }
  end

  def case_entry(id, model, format, input, comparison)
    model_id = "#{model.name}@default"
    begin
      record = case format
               when "xml" then model.from_xml(input)
               when "json" then model.from_json(input)
               when "yaml" then model.from_yaml(input)
               when "toml" then model.from_toml(input)
               when "hash" then model.from_hash(JSON.parse(input))
               else raise ArgumentError, "unknown format #{format}"
               end
      output = case format
               when "xml" then record.to_xml
               when "json" then record.to_json
               when "yaml" then record.to_yaml
               when "toml" then record.to_toml
               when "hash" then normalized_json(record.to_hash)
               end
      {
        "id" => id,
        "model_id" => model_id,
        "format" => format,
        "input" => input,
        "comparison" => comparison,
        "expected_data" => normalized_json(neutral(record)),
        "expected_output" => output,
        "expected_error" => nil,
      }
    rescue StandardError => e
      {
        "id" => id,
        "model_id" => model_id,
        "format" => format,
        "input" => input,
        "comparison" => comparison,
        "expected_data" => nil,
        "expected_output" => nil,
        "expected_error" => error_entry(model_id, format, e),
      }
    end
  end

  def cases
    requirement_xml = <<~XML
      <requirement>
        <component type="guidance"><text>g1</text></component>
        <component type="purpose"><text>p1</text></component>
        <component type="guidance"><text>g2</text></component>
        <component type="test-method"><text>t1</text></component>
      </requirement>
    XML
    unknown_xml = <<~XML
      <requirement>
        <component type="guidance"><text>g1</text></component>
        <component type="unknown"><text>x</text></component>
        <component type="purpose"><text>p1</text></component>
      </requirement>
    XML
    strict_unknown_xml = <<~XML
      <requirement>
        <component type="guidance"><text>g1</text></component>
        <component type="unknown"><text>x</text></component>
      </requirement>
    XML
    strict_missing_xml = "<requirement><component><text>x</text></component></requirement>"
    complement_xml = <<~XML
      <holder>
        <item kind="special"><text>b</text></item>
        <item><text>a</text></item>
        <item><text>x</text></item>
      </holder>
    XML
    grouped_xml = <<~XML
      <requirement>
        <component type="guidance"><text>g1</text></component>
        <component type="purpose"><text>p1</text></component>
        <component type="guidance"><text>g2</text></component>
      </requirement>
    XML

    requirement = {
      "component" => [
        { "type" => "guidance", "text" => "g1" },
        { "type" => "purpose", "text" => "p1" },
        { "type" => "guidance", "text" => "g2" },
        { "type" => "test-method", "text" => "t1" },
      ],
    }
    unknown = {
      "component" => [
        { "type" => "guidance", "text" => "g1" },
        { "type" => "unknown", "text" => "x" },
        { "type" => "purpose", "text" => "p1" },
      ],
    }
    single = { "component" => { "type" => "purpose", "text" => "p1" } }
    strict_unknown = {
      "component" => [
        { "type" => "guidance", "text" => "g1" },
        { "type" => "unknown", "text" => "x" },
      ],
    }
    strict_missing = { "component" => [{ "text" => "x" }] }
    complement = {
      "item" => [
        { "kind" => "special", "text" => "b" },
        { "text" => "a" },
        { "text" => "x" },
      ],
    }
    grouped = {
      "component" => [
        { "type" => "guidance", "text" => "g1" },
        { "type" => "purpose", "text" => "p1" },
        { "type" => "guidance", "text" => "g2" },
      ],
    }
    requirement_toml = <<~TOML
      [[component]]
      type = "guidance"
      text = "g1"

      [[component]]
      type = "purpose"
      text = "p1"

      [[component]]
      type = "guidance"
      text = "g2"

      [[component]]
      type = "test-method"
      text = "t1"
    TOML
    strict_toml = <<~TOML
      [[component]]
      type = "guidance"
      text = "g1"

      [[component]]
      type = "unknown"
      text = "x"
    TOML
    complement_toml = <<~TOML
      [[item]]
      kind = "special"
      text = "b"

      [[item]]
      text = "a"

      [[item]]
      text = "x"
    TOML

    entries = [
      case_entry("xml-partition", Requirement, "xml", requirement_xml, "xml_tree"),
      case_entry("xml-drop-unknown", Requirement, "xml", unknown_xml, "xml_tree"),
      case_entry("xml-strict-raise", Strict, "xml", strict_unknown_xml, "xml_tree"),
      case_entry("xml-strict-missing", Strict, "xml", strict_missing_xml, "xml_tree"),
      case_entry("xml-complement", Complement, "xml", complement_xml, "xml_tree"),
      case_entry("xml-grouped", Grouped, "xml", grouped_xml, "xml_tree"),
      case_entry("json-partition", Requirement, "json", requirement.to_json, "bytes"),
      case_entry("json-drop-unknown", Requirement, "json", unknown.to_json, "bytes"),
      case_entry("json-single-object", Requirement, "json", single.to_json, "bytes"),
      case_entry("json-strict-raise", Strict, "json", strict_unknown.to_json, "bytes"),
      case_entry("json-strict-missing", Strict, "json", strict_missing.to_json, "bytes"),
      case_entry("json-complement", Complement, "json", complement.to_json, "bytes"),
      case_entry("json-grouped", Grouped, "json", grouped.to_json, "bytes"),
      case_entry("yaml-partition", Requirement, "yaml", requirement.to_yaml, "bytes"),
      case_entry("yaml-complement", Complement, "yaml", complement.to_yaml, "bytes"),
      case_entry("yaml-strict-raise", Strict, "yaml", strict_unknown.to_yaml, "bytes"),
      case_entry("toml-partition", Requirement, "toml", requirement_toml, "bytes"),
      case_entry("toml-complement", Complement, "toml", complement_toml, "bytes"),
      case_entry("toml-strict-raise", Strict, "toml", strict_toml, "bytes"),
      case_entry("hash-partition", Requirement, "hash", requirement.to_json, "data"),
      case_entry("hash-complement", Complement, "hash", complement.to_json, "data"),
      case_entry("hash-strict-raise", Strict, "hash", strict_unknown.to_json, "data"),
    ]
    entries
  end

  def build
    Lutaml::Model::Config.with_adapter(
      json: :standard, yaml: :standard, toml: :toml_rb,
    ) do
      {
        "generator" => "when-attribute-parity-v1",
        "ruby_commit" => RUBY_COMMIT,
        "bundle" => bundle,
        "cases" => cases,
      }
    end
  end
end

out = File.expand_path("cases.json", __dir__)
File.write(out, JSON.pretty_generate(WhenAttrParity.build) + "\n")
puts "wrote #{out} (#{WhenAttrParity.cases.length} cases)"

#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/host_bridge_parity/cases.json from a Ruby lutaml
# checkout (lutaml/lutaml). Usage:
#
#   ruby tests/fixtures/host_bridge_parity/generate.rb /path/to/lutaml
#
# The Ruby side defines the two canonical executable-hook scenarios the Rust
# host bridge contract exercises:
#
#   * CustomJson mirrors spec/lutaml/model/custom_serialization_spec.rb:
#     `map "name", with: { to: :name_to_json, from: :name_from_json }` rules
#     whose Ruby methods mutate the model or output document.
#   * TransformedEvent mirrors the `transform: { export:, import: }` proc
#     scenario from spec/lutaml/model/value_transformation_comprehensive_spec.rb
#     (on a string attribute, because Ruby's built-in typed serializers take
#     precedence over transform procs).
#
# Every case records Ruby's exact JSON wire output and parsed attribute values.
# The Rust test (tests/host_bridge.rs) replays the same models on the native
# KV plan lane with mock host callbacks implementing the equivalent hook
# semantics from src/host.rs.

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"

RUBY_COMMIT = begin
  commit = `git -C #{root.shellescape} rev-parse HEAD 2>/dev/null`.strip
  commit.empty? ? "unknown" : commit
rescue StandardError
  "unknown"
end

module HostBridgeParity
  class CustomJson < Lutaml::Model::Serializable
    attribute :full_name, :string
    attribute :size, :integer
    attribute :color, :string
    attribute :description, :string

    json do
      map "name", with: { to: :name_to_json, from: :name_from_json }
      map "color", with: { to: :color_to_json, from: :color_from_json }
      map "size", with: { to: :size_to_json, from: :size_from_json }
      map "description",
          with: { to: :description_to_json, from: :description_from_json }
    end

    def name_to_json(model, doc)
      doc["name"] = "JSON Masterpiece: #{model.full_name}"
    end

    def name_from_json(model, value)
      model.full_name = value.sub(/^JSON Masterpiece: /, "")
    end

    def color_to_json(model, doc)
      doc["color"] = model.color.upcase
    end

    def color_from_json(model, value)
      model.color = value.downcase
    end

    def size_to_json(model, doc)
      doc["size"] = model.size + 3
    end

    def size_from_json(model, value)
      model.size = value - 3
    end

    def description_to_json(model, doc)
      doc["description"] = "JSON Description: #{model.description}"
    end

    def description_from_json(model, value)
      model.description = value.sub(/^JSON Description: /, "")
    end
  end

  class TransformedEvent < Lutaml::Model::Serializable
    attribute :event_date, :string
    attribute :name, :string

    json do
      map "eventDate", to: :event_date, transform: {
        export: ->(value) { value.nil? ? nil : value.split("-").reverse.join },
        import: lambda { |value|
          return value if value.nil? || value.to_s.length != 8

          "#{value[4..7]}-#{value[2..3]}-#{value[0..1]}"
        },
      }
      map "name", to: :name
    end
  end
end

def custom_fields(model)
  {
    "full_name" => model.full_name,
    "size" => model.size,
    "color" => model.color,
    "description" => model.description,
  }
end

def transform_fields(model)
  {
    "event_date" => model.event_date,
    "name" => model.name,
  }
end

custom_serialize = [
  {
    "id" => "custom-serialize-basic",
    "fields" => { "full_name" => "Alice", "size" => 10,
                  "color" => "Blue", "description" => "Hi" },
  },
  {
    "id" => "custom-serialize-defaults",
    "fields" => { "full_name" => "", "size" => 0,
                  "color" => "red", "description" => "" },
  },
  {
    "id" => "custom-serialize-unicode-and-quotes",
    "fields" => { "full_name" => "Zoë", "size" => -2,
                  "color" => "GrEen", "description" => "A \"quote\" & <tag>" },
  },
].map do |entry|
  model = HostBridgeParity::CustomJson.new(
    full_name: entry["fields"]["full_name"],
    size: entry["fields"]["size"],
    color: entry["fields"]["color"],
    description: entry["fields"]["description"],
  )
  entry.merge("output" => model.to_json)
end

custom_deserialize = [
  {
    "id" => "custom-deserialize-basic",
    "input" => '{"name":"JSON Masterpiece: Bob","color":"RED","size":13,' \
               '"description":"JSON Description: Yo"}',
  },
  {
    "id" => "custom-deserialize-negative-size",
    "input" => '{"name":"JSON Masterpiece: Ada","color":"Green",' \
               '"size":0,"description":"JSON Description: Zero"}',
  },
  {
    "id" => "custom-deserialize-partial",
    "input" => '{"name":"JSON Masterpiece: Sam"}',
    "partial" => true,
  },
].map do |entry|
  model = HostBridgeParity::CustomJson.from_json(entry["input"])
  result = entry.merge("expected_fields" => custom_fields(model))
  # Ruby's color_to_json assumes a non-nil color, so a partial document can
  # only be re-emitted when every hooked attribute was hydrated.
  result["reemitted"] = model.to_json unless entry["partial"]
  result
end

transform_serialize = [
  {
    "id" => "transform-serialize-basic",
    "fields" => { "event_date" => "2024-12-25", "name" => "Christmas" },
  },
  {
    "id" => "transform-serialize-another",
    "fields" => { "event_date" => "1999-01-02", "name" => "New Year" },
  },
].map do |entry|
  model = HostBridgeParity::TransformedEvent.new(
    event_date: entry["fields"]["event_date"],
    name: entry["fields"]["name"],
  )
  entry.merge("output" => model.to_json)
end

transform_deserialize = [
  {
    "id" => "transform-deserialize-basic",
    "input" => '{"eventDate":"25122024","name":"Christmas"}',
  },
  {
    "id" => "transform-deserialize-missing",
    "input" => '{"name":"Christmas"}',
  },
].map do |entry|
  model = HostBridgeParity::TransformedEvent.from_json(entry["input"])
  entry.merge(
    "expected_fields" => transform_fields(model),
    "reemitted" => model.to_json,
  )
end

fixture = {
  "source_revision" => RUBY_COMMIT,
  "custom_model" => "HostBridgeParity::CustomJson",
  "custom_rules" => [
    { "wire" => "name", "attribute" => "full_name",
      "to" => "name_to_json", "from" => "name_from_json" },
    { "wire" => "color", "attribute" => "color",
      "to" => "color_to_json", "from" => "color_from_json" },
    { "wire" => "size", "attribute" => "size",
      "to" => "size_to_json", "from" => "size_from_json" },
    { "wire" => "description", "attribute" => "description",
      "to" => "description_to_json", "from" => "description_from_json" },
  ],
  "custom_serialize_cases" => custom_serialize,
  "custom_deserialize_cases" => custom_deserialize,
  "transform_model" => "HostBridgeParity::TransformedEvent",
  "transform_rules" => [
    { "wire" => "eventDate", "attribute" => "event_date",
      "import" => "ddmmyyyy_to_iso", "export" => "iso_to_ddmmyyyy" },
    { "wire" => "name", "attribute" => "name" },
  ],
  "transform_note" => "Ruby's LML v2 exporter refuses transform declarations " \
                      "by name; these cases record Ruby's JSON oracle for the " \
                      "transform semantics that the Rust plan lane executes " \
                      "through a host import/export callback.",
  "transform_serialize_cases" => transform_serialize,
  "transform_deserialize_cases" => transform_deserialize,
}

path = File.join(__dir__, "cases.json")
File.write(path, JSON.pretty_generate(fixture) + "\n")
puts "wrote #{path} (#{custom_serialize.size + custom_deserialize.size + transform_serialize.size + transform_deserialize.size} cases, ruby #{RUBY_COMMIT[0, 12]})"

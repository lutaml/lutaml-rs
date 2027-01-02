#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/yaml_emit_options/cases.json: Ruby LutaML YAML and
# YAML-LD Psych representation-option oracle across the option matrix
# (indentation, line_width, canonical, header and combinations). Usage:
#
#   ruby tests/fixtures/yaml_emit_options/generate.rb /path/to/lutaml

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/yaml"
require "lutaml/yamlld"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD 2>/dev/null`.strip
rescue StandardError
  ""
end

# All shapes use this model with a fixed YAML mapping order so the stored
# attribute hash serializes in the same key order as the Ruby adapter bytes.
class YamlOptionRecord
  include Lutaml::Model::Serialize
  attribute :title, :string
  attribute :count, :integer
  attribute :active, :boolean
  attribute :meta, :hash
  attribute :text, :string

  yaml do
    map "title", to: :title
    map "count", to: :count
    map "active", to: :active
    map "meta", to: :meta
    map "text", to: :text
  end
end

MAP_ORDER = %w[title count active meta text].freeze

def ordered(attributes)
  MAP_ORDER.each_with_object({}) do |key, output|
    output[key] = attributes[key] if attributes.key?(key)
  end
end

SHAPES = {
  "short" => {
    "title" => "hello", "count" => 7, "active" => true,
    "meta" => { "nested" => { "k" => "v" } },
  },
  "wrap" => {
    "title" => "alpha beta gamma",
    "meta" => { "nested" => { "k" => "v" } },
  },
  "long" => {
    "title" => "a very long title " * 5,
    "meta" => { "nested" => { "k" => "v" }, "list" => [{ "x" => 1 }] },
  },
  "multiline" => { "text" => "line1\nline2" },
  "lead_multiline" => { "text" => "  indented\nline2" },
  "lead_multiline_trailing" => { "text" => "  indented\nline2\n" },
  "special" => {
    "title" => "has: colon", "text" => " leading",
    "meta" => { "octal" => "007", "yes" => "yes", "y" => "y", "trailing" => "trailing " },
  },
  "nulls" => {
    "meta" => {
      "nil" => nil, "empty_arr" => [], "empty_hash" => {},
      "empty_str" => "", "arr_nil" => [nil],
      "nested" => [{ "a" => nil, "b" => [] }],
    },
  },
}.freeze

OPTIONS = {
  "default" => {},
  "header" => { header: true },
  "indent0" => { indentation: 0 },
  "indent1" => { indentation: 1 },
  "indent3" => { indentation: 3 },
  "indent4" => { indentation: 4 },
  "indent9" => { indentation: 9 },
  "indent10" => { indentation: 10 },
  "line_width_unbounded" => { line_width: -1 },
  "line_width_0" => { line_width: 0 },
  "line_width_5" => { line_width: 5 },
  "line_width_20" => { line_width: 20 },
  "line_width_40" => { line_width: 40 },
  "line_width_80" => { line_width: 80 },
  "line_width_100" => { line_width: 100 },
  "line_width_negative_two" => { line_width: -2 },
  "line_width_too_big" => { line_width: 2**31 },
  "indent4_line_width_40" => { indentation: 4, line_width: 40 },
  "indent4_line_width_unbounded" => { indentation: 4, line_width: -1 },
  "indent4_line_width_100" => { indentation: 4, line_width: 100 },
  "indent4_header" => { indentation: 4, header: true },
  "line_width_unbounded_header" => { line_width: -1, header: true },
  "canonical" => { canonical: true },
  "canonical_indent4" => { canonical: true, indentation: 4 },
  "canonical_false_header_false" => { canonical: false, header: false },
  "unknown_options" => { pretty: true, register: "default" },
}.freeze

YAMLLD_CASES = [
  ["short", "indent4", { indentation: 4 }],
  ["short", "header", { header: true }],
  ["short", "line_width_unbounded", { line_width: -1 }],
  ["short", "line_width_0", { line_width: 0 }],
  ["wrap", "line_width_40", { line_width: 40 }],
  ["wrap", "line_width_5", { line_width: 5 }],
  ["long", "indent4_line_width_100", { indentation: 4, line_width: 100 }],
  ["long", "line_width_40", { line_width: 40 }],
  ["long", "canonical", { canonical: true }],
  ["long", "canonical_header", { canonical: true, header: true }],
  ["lead_multiline", "indent4", { indentation: 4 }],
  ["lead_multiline", "header", { header: true }],
  ["special", "canonical", { canonical: true }],
  ["nulls", "indent4", { indentation: 4 }],
  ["nulls", "canonical", { canonical: true }],
].freeze

def capture
  { "output" => yield }
rescue StandardError => e
  { "error" => "#{e.class}: #{e.message}" }
end

yaml_cases = []
Lutaml::Model::Config.with_adapter(yaml: :standard) do
  SHAPES.each do |shape, attributes|
    record = YamlOptionRecord.new(**attributes.transform_keys(&:to_sym))
    OPTIONS.each do |name, options|
      yaml_cases << {
        "name" => "#{shape}/#{name}",
        "data" => shape,
        "options" => options.transform_keys(&:to_s).transform_values { |v| v.is_a?(Symbol) ? v.to_s : v },
      }.merge(capture { record.to_yaml(options) })
    end
  end
end

yamlld_cases = YAMLLD_CASES.map do |shape, name, options|
  adapter = Lutaml::YamlLd::Adapter.new(ordered(SHAPES.fetch(shape)))
  {
    "name" => "#{shape}/#{name}",
    "data" => shape,
    "options" => options.transform_keys(&:to_s).transform_values { |v| v.is_a?(Symbol) ? v.to_s : v },
  }.merge(capture { adapter.to_yamlld(options) })
end

out = File.expand_path("cases.json", __dir__)
File.write(
  out,
  "#{JSON.pretty_generate(
    "generator" => "yaml-emit-options-v1",
    "ruby_commit" => RUBY_COMMIT,
    "data" => SHAPES.transform_values { |attrs| ordered(attrs) },
    "yaml" => yaml_cases,
    "yamlld" => yamlld_cases,
  )}\n",
)
puts "wrote #{out} (#{yaml_cases.length} yaml, #{yamlld_cases.length} yamlld cases)"

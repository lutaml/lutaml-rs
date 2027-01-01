#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/render_policy_parity/cases.json from a Ruby
# lutaml checkout. Usage:
#
#   ruby tests/fixtures/render_policy_parity/generate.rb /path/to/lutaml
#
# The model mirrors tests/fixtures/render_policy_bundle.json: string
# attributes a, b and c whose JSON/YAML and TOML rules resolve the Ruby
# render_nil/render_empty policies. Expected outputs are produced by the live
# Ruby models so the generated JSON, YAML and TOML codecs replay one corpus.

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/toml"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  "unknown"
end

class ParityRender < Lutaml::Model::Serializable
  attribute :a, :string
  attribute :b, :string
  attribute :c, :string

  json do
    map "a", to: :a, render_nil: true, render_empty: true
    map "b", to: :b, render_nil: false, render_empty: false
    map "c", to: :c, render_nil: false, render_empty: :as_nil
  end

  yaml do
    map "a", to: :a, render_nil: true, render_empty: true
    map "b", to: :b, render_nil: false, render_empty: false
    map "c", to: :c, render_nil: false, render_empty: :as_nil
  end

  toml do
    map "a", to: :a, render_nil: false, render_empty: true
    map "b", to: :b, render_nil: false, render_empty: false
    map "c", to: :c, render_nil: false, render_empty: false
  end
end

inputs = {
  "all-nil" => '{"a":null,"b":null,"c":null}',
  "all-absent" => "{}",
  "all-empty" => '{"a":"","b":"","c":""}',
  "values" => '{"a":"x","b":"y","c":"z"}',
  "c-empty" => '{"c":""}',
}

cases = Lutaml::Model::Config.with_adapter(
  json: :standard, yaml: :standard, toml: :toml_rb,
) do
  inputs.map do |id, input|
    model = ParityRender.from_json(input)
    json = model.to_json
    yaml = model.to_yaml
    yaml_input = ParityRender.from_yaml(yaml).to_yaml
    toml = model.to_toml
    toml_input = ParityRender.from_toml(toml).to_toml
    {
      "id" => id,
      "input" => input,
      "json" => json,
      "yaml" => yaml,
      "yaml_input" => yaml_input,
      "toml" => toml,
      "toml_input" => toml_input,
    }
  end
end

out = File.join(__dir__, "cases.json")
File.write(out, JSON.pretty_generate(
  {
    "source" => "Ruby baseline parityRender render-policy probe (JSON/YAML/TOML; adapters standard/toml_rb)",
    "ruby_commit" => RUBY_COMMIT,
    "cases" => cases,
  },
) + "\n")
puts "wrote #{out}"

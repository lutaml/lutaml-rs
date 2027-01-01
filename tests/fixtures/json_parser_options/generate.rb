#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/json_parser_options/cases.json from Ruby's json
# parser (`JSON.parse`, json 3.x duplicate-key semantics) and the LutaML JSON
# adapter (`from_json`). Usage:
#
#   ruby tests/fixtures/json_parser_options/generate.rb /path/to/lutaml

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/json"
require "lutaml/lml"

RUBY_COMMIT = begin
  commit = `git -C #{root.shellescape} rev-parse HEAD 2>/dev/null`.strip
  commit.empty? ? ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3") : commit
rescue StandardError
  ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3")
end

module JsonParserFixtures
  class DupRecord
    include Lutaml::Model::Serialize
    attribute :a, :string
    attribute :b, :string

    json do
      map "a", to: :a
      map "b", to: :b
    end
  end

  module_function

  def parse_case(id, input, options)
    begin
      parsed = JSON.parse(input, **options.transform_keys(&:to_sym))
      {
        "id" => id,
        "input" => input,
        "options" => options,
        "status" => "ok",
        "output" => JSON.generate(parsed, allow_nan: true),
        "keys" => parsed.is_a?(Hash) ? parsed.keys : nil,
      }
    rescue StandardError => e
      {
        "id" => id,
        "input" => input,
        "options" => options,
        "status" => "error",
        "error_class" => e.class.name,
        "error" => e.message,
      }
    end
  end

  def model_case(id, input, options = {})
    model = DupRecord.from_json(input, options)
    {
      "id" => id,
      "input" => input,
      "options" => options,
      "status" => "ok",
      "a" => model.a,
      "b" => model.b,
    }
  rescue StandardError => e
    {
      "id" => id,
      "input" => input,
      "options" => options,
      "status" => "error",
      "error_class" => e.class.name,
      "error" => e.message,
    }
  end

  def build
    {
      "generator" => "json-parser-options-v1",
      "ruby_commit" => RUBY_COMMIT,
      "ruby_json_version" => JSON::VERSION,
      "bundle" => Lutaml::Model::Lml.export_bundle([DupRecord]).to_h,
      "parse_cases" => [
        parse_case("strict-valid", %q({"a":"1","b":"2"}), {}),
        parse_case("strict-duplicate", %q({"a":"1","b":"2","a":"3"}), {}),
        parse_case("strict-duplicate-first", %q({"a":"1","a":"2"}), {}),
        parse_case("strict-nested-duplicate", %q({"a":{"x":"1","x":"2"},"b":"3"}), {}),
        parse_case("allow-duplicate", %q({"a":"1","b":"2","a":"3"}), { "allow_duplicate_key" => true }),
        parse_case("allow-duplicate-leading", %q({"b":"1","a":"2","b":"3"}), { "allow_duplicate_key" => true }),
        parse_case("allow-nested-duplicate", %q({"a":{"x":"1","y":"2","x":"3"},"b":"4"}), { "allow_duplicate_key" => true }),
        parse_case("allow-duplicate-false", %q({"a":"1","a":"2"}), { "allow_duplicate_key" => false }),
        parse_case("allow-duplicate-nil", %q({"a":"1","a":"2"}), { "allow_duplicate_key" => nil }),
        parse_case("allow-duplicate-truthy-string", %q({"a":"1","a":"2"}), { "allow_duplicate_key" => "yes" }),
        parse_case("allow-duplicate-truthy-zero", %q({"a":"1","a":"2"}), { "allow_duplicate_key" => 0 }),
        parse_case("allow-duplicate-empty-string", %q({"a":"1","a":"2"}), { "allow_duplicate_key" => "" }),
        parse_case("allow-valid", %q({"a":"1","b":"2"}), { "allow_duplicate_key" => true }),
        parse_case("max-nesting-ok", %q([[1]]), { "max_nesting" => 2 }),
        parse_case("max-nesting-one", %q([[1]]), { "max_nesting" => 1 }),
        parse_case("max-nesting-deep", %q([[[1]]]), { "max_nesting" => 2 }),
        parse_case("max-nesting-zero", %q([[[1]]]), { "max_nesting" => 0 }),
        parse_case("max-nesting-false", %q([[[1]]]), { "max_nesting" => false }),
        parse_case("max-nesting-negative", %q([1]), { "max_nesting" => -1 }),
        parse_case("allow-nan-default", %q([NaN]), {}),
        parse_case("allow-nan-true", %q([NaN,Infinity,-Infinity]), { "allow_nan" => true }),
        parse_case("allow-nan-false", %q([NaN]), { "allow_nan" => false }),
      ],
      "model_cases" => [
        model_case("model-valid", %q({"a":"1","b":"2"})),
        model_case("model-duplicate-strict", %q({"a":"1","b":"2","a":"3"})),
        model_case("model-duplicate-option-not-forwarded", %q({"a":"1","b":"2","a":"3"}), { allow_duplicate_key: true }),
        model_case("model-nested-duplicate-strict", %q({"a":"1","b":"2"})),
      ],
    }
  end
end

out = File.expand_path("cases.json", __dir__)
File.write(out, JSON.pretty_generate(JsonParserFixtures.build) + "\n")
puts "wrote #{out}"

#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the Ruby oracle for JSON generator options through the LutaML
# JSON adapter filter. Usage:
#
#   bundle exec ruby tests/fixtures/json_generator_options/generate.rb /path/to/lutaml

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-root>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/json/adapter/standard_adapter"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  ""
end

DATA_SOURCES = {
  "main" => <<~JSON,
    {"b":"café <x>/y","a":[1,true,null,1.5],"nested":{"z":"<>&","a":"line\\nbreak"},"empty_obj":{},"empty_arr":[],"script":"a/b</script><!--x--><script>t</script>","unicode":"é<>&/\\u2028\\u2029\\u0001\\b\\f"}
  JSON
  "floats" => <<~JSON,
    {"one":1.0,"big":1e21,"small":1e-7,"tiny":1e-9,"negzero":-0.0,"frac":0.125,"int":42,"huge":9007199254740993}
  JSON
  "sort" => <<~JSON,
    {"b":1,"a":{"d":4,"c":3},"list":[{"z":1,"y":2}]}
  JSON
  "deep" => <<~JSON,
    {"a":{"b":{"c":[1,2,3]}}}
  JSON
}.freeze

def adapter_json(data, options)
  options = options.transform_keys(&:to_sym)
  filtered = Lutaml::Json::GeneratorOptions.filter(options)
  if options[:pretty]
    JSON.pretty_generate(data, filtered)
  else
    JSON.generate(data, filtered)
  end
end

CASES = [
  ["default", "main", {}],
  ["pretty", "main", { "pretty" => true }],
  ["pretty_indent4", "main", { "pretty" => true, "indent" => "    " }],
  ["pretty_object_nl", "main", { "pretty" => true, "object_nl" => "\n\n" }],
  ["pretty_indent_empty", "main", { "pretty" => true, "indent" => "" }],
  ["indent_only", "main", { "indent" => "  " }],
  ["space_only", "main", { "space" => " " }],
  ["custom_format", "main", { "indent" => "  ", "object_nl" => "|", "array_nl" => "#", "space" => " ", "space_before" => "^" }],
  ["sort_keys", "main", { "sort_keys" => true }],
  ["sort_keys_false", "sort", { "sort_keys" => false }],
  ["sort_keys_nested", "sort", { "sort_keys" => true }],
  ["ascii_only", "main", { "ascii_only" => true }],
  ["script_safe", "main", { "script_safe" => true }],
  ["script_safe_ascii", "main", { "script_safe" => true, "ascii_only" => true }],
  ["escape_slash", "main", { "escape_slash" => true }],
  ["escape_slash_ascii", "main", { "escape_slash" => true, "ascii_only" => true }],
  ["allow_nan", "main", { "allow_nan" => true }],
  ["allow_duplicate_key", "main", { "allow_duplicate_key" => true }],
  ["strict", "main", { "strict" => true }],
  ["depth", "main", { "depth" => 2 }],
  ["depth_pretty", "main", { "pretty" => true, "depth" => 2 }],
  ["depth_custom_format", "main", { "indent" => "  ", "object_nl" => "|", "array_nl" => "#", "space" => " ", "space_before" => "^", "depth" => 1 }],
  ["depth_max_nesting", "deep", { "depth" => 2, "max_nesting" => 3 }],
  ["depth_max_nesting_ok", "deep", { "depth" => 2, "max_nesting" => 6 }],
  ["buffer_initial_length", "main", { "buffer_initial_length" => 16 }],
  ["max_nesting_ok", "deep", { "max_nesting" => 5 }],
  ["max_nesting_fail", "deep", { "max_nesting" => 2 }],
  ["max_nesting_false", "deep", { "max_nesting" => false }],
  ["max_nesting_zero", "deep", { "max_nesting" => 0 }],
  ["max_nesting_negative", "deep", { "max_nesting" => -1 }],
  ["max_nesting_true", "deep", { "max_nesting" => true }],
  ["max_nesting_string", "deep", { "max_nesting" => "2" }],
  ["max_nesting_float", "deep", { "max_nesting" => 2.0 }],
  ["rfc8785", "floats", { "rfc8785" => true }],
  ["rfc8785_sort", "sort", { "rfc8785" => true }],
  ["rfc8785_indent", "sort", { "rfc8785" => true, "indent" => "  " }],
  ["rfc8785_ascii", "sort", { "rfc8785" => true, "ascii_only" => true }],
  ["rfc8785_space_empty", "sort", { "rfc8785" => true, "space" => "" }],
  ["as_json_true", "main", { "as_json" => true }],
  ["as_json_false", "main", { "as_json" => false }],
  ["unknown_options", "main", { "register" => "default_register", "some_unknown_option" => 1, "pretty" => true }],
  ["floats_default", "floats", {}],
  ["floats_pretty", "floats", { "pretty" => true }],
].freeze

cases = CASES.map do |name, source, options|
  data = JSON.parse(DATA_SOURCES.fetch(source))
  begin
    {
      "name" => name,
      "data" => source,
      "options" => options,
      "output" => adapter_json(data, options),
    }
  rescue StandardError => e
    {
      "name" => name,
      "data" => source,
      "options" => options,
      "error_class" => e.class.name,
      "error" => e.message,
    }
  end
end

puts JSON.pretty_generate(
  "generator" => "tests/fixtures/json_generator_options/generate.rb",
  "ruby_commit" => RUBY_COMMIT,
  "ruby_json_version" => JSON::VERSION,
  "data" => DATA_SOURCES,
  "cases" => cases,
)

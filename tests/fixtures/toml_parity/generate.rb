#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/toml_parity/cases.json from Ruby toml_rb.
#
# The Rust generated TOML codec and `lutaml_rs::toml_rt::dump` / `dump_to`
# follow Ruby toml_rb's output spellings: basic double-quoted strings and
# quoted keys, Float#inspect floats, BigDecimal#inspect lexemes, arbitrary
# precision integers, sorted simple pairs then nested tables then arrays of
# tables, and implicit parent table headers omitted. Each case records the
# equivalent JSON wire document and the exact Ruby TOML bytes.
#
# Usage:
#
#   ruby tests/fixtures/toml_parity/generate.rb > tests/fixtures/toml_parity/cases.json

require "json"
require "bigdecimal"
require "toml-rb"

def json_string(text)
  JSON.generate(text).gsub("\u007f", "\\u007f")
end

def wire(value)
  case value
  when Hash
    pairs = value.map { |key, item| "#{json_string(key.to_s)}:#{wire(item)}" }
    "{#{pairs.join(',')}}"
  when Array
    "[#{value.map { |item| wire(item) }.join(',')}]"
  when BigDecimal
    raise "non-finite BigDecimal has no TOML form" unless value.finite?

    value.inspect
  when Integer, Float
    value.inspect
  when String
    json_string(value)
  when true, false
    value.to_s
  else
    raise "unsupported fixture value #{value.class}"
  end
end

def case_entry(id, value)
  {
    "id" => id,
    "wire" => wire(value),
    "expected" => TomlRB.dump(value),
  }
end

KEYS = {
  "bare-key_1" => 1,
  "a.b" => 2,
  %q{say "hi"} => 3,
  "back\\slash" => 4,
  "tab\there" => 5,
  "ctrl\u0001" => 6,
  "del\u007f" => 7,
  "it's" => 8,
}.freeze

STRINGS = {
  "apostrophe" => "it's",
  "ctrl" => "\u0001\u0008\u000c\u007f",
  "empty" => "",
  "esc" => "back\\slash",
  "hash" => "has # hash",
  "lines" => "a\nb\tc",
  "multiline" => "multi\nline",
  "quoted" => %q{say "hi"},
  "single" => "single",
}.freeze

NESTED = {
  "label" => "hi",
  "extra" => {},
  "items" => {
    "a" => { "path" => { "name" => "A" } },
    "b" => { "path" => { "name" => "B" } },
  },
}.freeze

MIXED = {
  "a" => { "x" => 1, "b" => { "y" => 2 } },
  "items" => [{ "x" => 1 }, { "x" => 2 }],
  "t" => { "q" => 1 },
}.freeze

NUMBERS = {
  "big" => 10**30,
  "dec" => BigDecimal("1.5"),
  "dec2" => BigDecimal("1.2300"),
  "decneg" => BigDecimal("-0.5"),
  "dec_zero" => BigDecimal("0"),
  "dec_neg_zero" => BigDecimal("-0"),
  "fixed" => 0.0001,
  "large" => 1e15,
  "negbig" => -(10**30),
  "precise" => BigDecimal("12345678901234567890.123456789"),
  "ratio" => 1e-5,
  "zero" => -0.0,
}.freeze

RAW_ARRAY = {
  "arr" => [BigDecimal("1.5"), 10**30, 0.00001],
  "inline" => { "n" => BigDecimal("-0.5") },
}.freeze

NESTED_QUOTED = {
  "a.b" => { "c" => 1 },
  "q.r" => { "s" => { "v" => 3 } },
  "t" => { "x.y" => { "z" => 2 } },
}.freeze

cases = [
  case_entry("keys", KEYS),
  case_entry("strings", STRINGS),
  case_entry("nested-implicit-parents", NESTED),
  case_entry("nested-quoted-keys", NESTED_QUOTED),
  case_entry("mixed-tables-and-array-of-tables", MIXED),
  case_entry("numbers", NUMBERS),
  case_entry("raw-numbers-in-arrays-and-inline-table", RAW_ARRAY),
]

document = {
  "schema_version" => 1,
  "generator" => "tests/fixtures/toml_parity/generate.rb",
  "ruby_release" => RUBY_VERSION,
  "toml_rb_version" => Gem.loaded_specs.fetch("toml-rb").version.to_s,
  "cases" => cases,
}

puts JSON.pretty_generate(document)

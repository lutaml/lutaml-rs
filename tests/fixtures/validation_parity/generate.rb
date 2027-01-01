#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/validation_parity/cases.json from a Ruby lutaml
# checkout. Usage:
#
#   ruby tests/fixtures/validation_parity/generate.rb /path/to/lutaml
#
# The Ruby side defines the reference models with Layer-1 attribute options
# and Layer-2 named value facets, validates every fixture document with the
# live Ruby implementation, and records expected values, serialized outputs,
# exact error classes/messages and named rejection results. The portable
# bundle carries Layer-1 attribute constraints in `attributes[].facets`.

require "json"
require "date"
require "bigdecimal"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD 2>/dev/null`.strip
rescue StandardError
  "unknown"
end

module ValidationParity
  class Slug < Lutaml::Model::Type::String
    pattern "\\A(?:[a-z]+)\\z"
    length min: 2, max: 5
  end

  class Title < Lutaml::Model::Type::String
    length min: 2, max: 6
  end

  class ExactCode < Lutaml::Model::Type::String
    length 5
  end

  class Spaced < Lutaml::Model::Type::String
    white_space :collapse
    pattern "\\A(?:[a-z ]+)\\z"
    length min: 1
  end

  class SpacedReplace < Lutaml::Model::Type::String
    white_space :replace
    pattern "\\A(?:[a-z ]+)\\z"
  end

  class SpacedPreserve < Lutaml::Model::Type::String
    white_space :preserve
    length min: 2
  end

  class Status < Lutaml::Model::Type::String
    length min: 1
    enumeration "active", "inactive"
  end

  class Price < Lutaml::Model::Type::Decimal
    exclusive min: "0", max: "1000"
    total_digits 5
    fraction_digits 2
  end

  class Ratio < Lutaml::Model::Type::Float
    exclusive min: 0.0, max: 1.0
  end

  class Whole < Lutaml::Model::Type::Integer
    inclusive min: 0, max: 1000
    total_digits 2
  end

  class OpenDay < Lutaml::Model::Type::Date
    exclusive min: Date.new(2000, 1, 1), max: Date.new(2020, 1, 1)
  end

  class Moment < Lutaml::Model::Type::DateTime
    inclusive min: "2020-01-01T00:00:00+00:00"
    exclusive max: "2020-01-02T00:00:00+00:00"
  end

  class Clock < Lutaml::Model::Type::Time
    inclusive min: "2020-01-01T00:00:00Z", max: "2020-01-01T12:00:00Z"
  end

  ATTRIBUTES = {
    code: [:string, { min_length: 2, max_length: 4 }],
    tag: [:string, { pattern: /\A[A-Z]{2}\d+\z/ }],
    loose: [:string, { pattern: /[a-z]+/ }],
    slug: [Slug, { max_length: 4 }],
    title: [Title, { min_length: 4 }],
    exact: [ExactCode, { min_length: 3 }],
    spaced: [Spaced, {}],
    spaced_replace: [SpacedReplace, {}],
    spaced_preserve: [SpacedPreserve, {}],
    status: [Status, {}],
    age: [:integer, { min: 0, max: 120 }],
    count: [:integer, { signed: false, max: 100 }],
    floored: [:integer, { min: -10, signed: false }],
    signed_ok: [:integer, { signed: true }],
    ratio: [:float, { min: 0.1, max: 1.0 }],
    ratio_named: [Ratio, { max: 0.5 }],
    price: [Price, { min: 1, max: 500 }],
    price2: [Price, {}],
    whole: [Whole, {}],
    day: [:date, { min: "2000-01-01", max: "2020-12-31" }],
    open_day: [OpenDay, { max: Date.new(2019, 1, 1) }],
    stamp: [:date_with_timezone, { min: "2000-01-01T00:00:00+00:00" }],
    moment: [Moment, { min: "2020-01-01T06:00:00+00:00" }],
    clock: [Clock, {}],
  }.freeze

  class Options < Lutaml::Model::Serializable
    ATTRIBUTES.each do |name, (type, options)|
      attribute name, type, **options
    end

    json do
      ATTRIBUTES.each_key { |name| map name.to_s, to: name }
    end
  end
end

MODEL_ID = "ValidationParity::Options@default"
CUSTOM_TYPES = {
  "ValidationParity::Slug" => ValidationParity::Slug,
  "ValidationParity::Title" => ValidationParity::Title,
  "ValidationParity::ExactCode" => ValidationParity::ExactCode,
  "ValidationParity::Spaced" => ValidationParity::Spaced,
  "ValidationParity::SpacedReplace" => ValidationParity::SpacedReplace,
  "ValidationParity::SpacedPreserve" => ValidationParity::SpacedPreserve,
  "ValidationParity::Status" => ValidationParity::Status,
  "ValidationParity::Price" => ValidationParity::Price,
  "ValidationParity::Ratio" => ValidationParity::Ratio,
  "ValidationParity::Whole" => ValidationParity::Whole,
  "ValidationParity::OpenDay" => ValidationParity::OpenDay,
  "ValidationParity::Moment" => ValidationParity::Moment,
  "ValidationParity::Clock" => ValidationParity::Clock,
}.freeze

RUBY_BASE_TYPES = {
  Lutaml::Model::Type::String => "string",
  Lutaml::Model::Type::Integer => "integer",
  Lutaml::Model::Type::Decimal => "decimal",
  Lutaml::Model::Type::Float => "float",
  Lutaml::Model::Type::Date => "date",
  Lutaml::Model::Type::DateTime => "date_time",
  Lutaml::Model::Type::Time => "time",
  Lutaml::Model::Type::DateWithTimezone => "date_with_timezone",
}.freeze

# A facet base string for a Ruby type class (walking to a builtin ancestor).
def type_base_name(type)
  klass = type.is_a?(Class) ? type : type
  while klass && !RUBY_BASE_TYPES.key?(klass)
    klass = klass.superclass
  end
  RUBY_BASE_TYPES[klass] || raise("no portable base for #{type}")
end

def facet_bound_text(value)
  case value
  when ::DateTime then value.iso8601
  when ::Date then value.iso8601
  when ::Time then value.iso8601
  when ::BigDecimal then value.to_s("F")
  when ::Float then value.to_s
  when ::Integer then value.to_s
  else value.to_s
  end
end

def ruby_type_to_portable(type)
  if type.is_a?(Class) && CUSTOM_TYPES.value?(type)
    { "kind" => "value", "id" => "#{type.name}@default" }
  else
    { "kind" => "builtin", "name" => type_base_name(type) }
  end
end

def ruby_facets_to_portable(facets)
  out = {}
  facets.each do |key, value|
    case key
    when :min_inclusive, :max_inclusive, :min_exclusive, :max_exclusive
      out[key.to_s] = facet_bound_text(value)
    when :min_length, :max_length, :length, :total_digits, :fraction_digits
      out[key.to_s] = value
    when :pattern
      patterns = Array(value)
      raise "expected one pattern facet, got #{patterns.length}" if patterns.length != 1

      out["pattern"] = patterns.first.source
    when :white_space
      out["white_space"] = value.to_s
    when :enumeration
      out["enumeration"] = value.map(&:to_s)
    end
  end
  out
end

def ruby_attribute_to_portable(attr)
  base = {
    "name" => attr.name.to_s,
    "type" => ruby_type_to_portable(attr.type),
    "required" => attr.options[:required] ? true : false,
    "collection" => false,
    "default" => { "present" => false },
    "initialize_empty" => false,
  }
  values = attr.enum_values
  base["values"] = values.map { |v| facet_bound_text(v) } if values && !values.empty?
  facets = {}
  options = attr.options
  facets["min_inclusive"] = facet_bound_text(options[:min]) if options.key?(:min) && !options[:min].nil?
  facets["max_inclusive"] = facet_bound_text(options[:max]) if options.key?(:max) && !options[:max].nil?
  facets["signed"] = options[:signed] if options.key?(:signed)
  facets["min_length"] = options[:min_length] if options.key?(:min_length)
  facets["max_length"] = options[:max_length] if options.key?(:max_length)
  if options.key?(:pattern)
    pattern = options[:pattern]
    facets["pattern"] = pattern.is_a?(Regexp) ? pattern.source : pattern.to_s
  end
  base["facets"] = facets unless facets.empty?
  base
end

def portable_bundle
  value_types = {}
  CUSTOM_TYPES.each do |name, klass|
    value_types["#{name}@default"] = {
      "base" => type_base_name(klass),
      "facets" => ruby_facets_to_portable(klass.facets),
    }
  end
  attributes = ValidationParity::Options.attributes.map do |_name, attr|
    ruby_attribute_to_portable(attr)
  end
  rules = attributes.map { |attr| { "key" => [attr["name"]], "to" => attr["name"] } }
  {
    "lml_bundle" => 1,
    "roots" => [MODEL_ID],
    "capabilities" => ["json"],
    "value_types" => value_types,
    "models" => {
      MODEL_ID => {
        "lml" => 2,
        "model" => "ValidationParity::Options",
        "register" => "default",
        "attributes" => attributes,
        "mappings" => { "json" => { "rules" => rules } },
      },
    },
  }
end

def neutral_value(name, value)
  return nil if value.nil?

  attr = ValidationParity::Options.attributes[name]
  base = type_base_name(attr.type)
  case base
  when "integer"
    value.to_s
  when "decimal"
    value.to_s("F")
  when "float"
    value.to_f
  when "date", "date_time", "time", "date_with_timezone"
    value.iso8601
  else
    if attr.type.name == "ValidationParity::ExactCode" ||
       attr.type.name == "ValidationParity::Status" ||
       attr.type.is_a?(Class) && attr.type < Lutaml::Model::Type::Integer
      # Named integer types serialize as exact integer strings in Rust.
      attr.type < Lutaml::Model::Type::Integer ? value.to_s : value.to_s
    elsif attr.type.is_a?(Class) && attr.type < Lutaml::Model::Type::Decimal
      value.to_s("F")
    elsif attr.type.is_a?(Class) && attr.type < Lutaml::Model::Type::Float
      value.to_f
    else
      value.to_s
    end
  end
end

def expected_data(model)
  ValidationParity::Options.attributes.each_key.to_h do |name|
    [name.to_s, neutral_value(name, model.public_send(name))]
  end
end

def case_for(id, input, attr_name, features)
  model = ValidationParity::Options.from_json(JSON.generate(input))
  errors = model.validate
  if errors.empty?
    {
      "id" => id,
      "model_id" => MODEL_ID,
      "feature_ids" => features,
      "feature_id" => features.first,
      "format" => "json",
      "comparison" => "data",
      "wire_profile" => "ruby-native-v1",
      "data_profile" => "exact-values-decimal-v1",
      "input" => JSON.generate(input),
      "expected_data" => expected_data(model),
      "expected_output" => model.to_json,
      "expected_error" => nil,
    }
  else
    {
      "id" => id,
      "model_id" => MODEL_ID,
      "feature_ids" => features,
      "feature_id" => features.first,
      "format" => "json",
      "comparison" => "data",
      "wire_profile" => "ruby-native-v1",
      "data_profile" => "exact-values-decimal-v1",
      "input" => JSON.generate(input),
      "expected_data" => nil,
      "expected_output" => nil,
      "expected_error" => {
        "reason" => "invalid_document",
        "model_id" => MODEL_ID,
        "format" => "json",
        "location" => "/input",
        "attribute" => attr_name.to_s,
        "ruby_errors" => errors.map { |e| e.class.name },
        "ruby_messages" => errors.map(&:message),
      },
    }
  end
end

cases = []

# Layer-1 string length / pattern / Layer-2 merged string facets
cases << case_for("layer1-code-valid", { code: "abc" }, :code,
  %w[restriction.min-length restriction.max-length validation])
cases << case_for("layer1-code-min-length-invalid", { code: "a" }, :code,
  %w[restriction.min-length validation])
cases << case_for("aggregation-multiple-attributes", { code: "a", age: "-1" }, :code,
  %w[validation])
cases << case_for("layer1-code-max-length-invalid", { code: "abcde" }, :code,
  %w[restriction.max-length validation])
cases << case_for("layer1-tag-valid", { tag: "AB12" }, :tag,
  %w[restriction.pattern validation])
cases << case_for("layer1-tag-pattern-invalid", { tag: "ab12" }, :tag,
  %w[restriction.pattern validation])
cases << case_for("layer1-tag-anchored-invalid", { tag: "AB12x" }, :tag,
  %w[restriction.pattern validation])
cases << case_for("layer1-loose-valid", { loose: "ABc!" }, :loose,
  %w[restriction.pattern validation])
cases << case_for("layer1-loose-invalid", { loose: "ABC" }, :loose,
  %w[restriction.pattern validation])
cases << case_for("merged-slug-valid", { slug: "abc" }, :slug,
  %w[restriction.pattern restriction.min-length restriction.max-length validation])
cases << case_for("merged-slug-min-invalid", { slug: "a" }, :slug,
  %w[restriction.min-length validation])
cases << case_for("merged-slug-max-invalid", { slug: "abcde" }, :slug,
  %w[restriction.max-length validation])
cases << case_for("merged-title-valid", { title: "abcd" }, :title,
  %w[restriction.min-length restriction.max-length validation])
cases << case_for("merged-title-min-invalid", { title: "abc" }, :title,
  %w[restriction.min-length validation])
cases << case_for("merged-title-max-invalid", { title: "abcdefg" }, :title,
  %w[restriction.max-length validation])
cases << case_for("merged-exact-valid", { exact: "abcde" }, :exact,
  %w[restriction.length restriction.min-length validation])
cases << case_for("merged-exact-invalid", { exact: "ab" }, :exact,
  %w[restriction.length restriction.min-length validation])
cases << case_for("layer2-spaced-collapse", { spaced: "  hello   world  " }, :spaced,
  %w[restriction.white-space restriction.pattern validation])
cases << case_for("layer2-spaced-pattern-invalid", { spaced: "HELLO" }, :spaced,
  %w[restriction.pattern restriction.white-space validation])
cases << case_for("layer2-spaced-replace", { spaced_replace: "a\tb\nc" }, :spaced_replace,
  %w[restriction.white-space validation])
cases << case_for("layer2-spaced-preserve", { spaced_preserve: "a\tb" }, :spaced_preserve,
  %w[restriction.white-space validation])
cases << case_for("layer2-status-valid", { status: "active" }, :status,
  %w[type.value validation])
cases << case_for("layer2-status-enumeration-invalid", { status: "deleted" }, :status,
  %w[type.value validation])

# Numeric Layer-1 and Layer-2 facets, float and decimal bounds
cases << case_for("layer1-age-min-valid", { age: "0" }, :age,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-age-max-valid", { age: "120" }, :age,
  %w[restriction.max-inclusive validation])
cases << case_for("layer1-age-min-invalid", { age: "-1" }, :age,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-age-max-invalid", { age: "121" }, :age,
  %w[restriction.max-inclusive validation])
cases << case_for("layer1-count-valid", { count: "0" }, :count,
  %w[restriction.min-inclusive restriction.max-inclusive validation])
cases << case_for("layer1-count-signed-min-invalid", { count: "-1" }, :count,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-count-max-invalid", { count: "101" }, :count,
  %w[restriction.max-inclusive validation])
cases << case_for("layer1-floored-valid", { floored: "0" }, :floored,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-floored-min-invalid", { floored: "-5" }, :floored,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-signed-ok-negative-valid", { signed_ok: "-5" }, :signed_ok,
  %w[validation])
cases << case_for("layer1-ratio-min-valid", { ratio: "0.1" }, :ratio,
  %w[restriction.min-inclusive restriction.max-inclusive validation])
cases << case_for("layer1-ratio-binary-equality-valid", { ratio: "0.1000000000000000055511151231257827021181583404541015625" }, :ratio,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-ratio-min-invalid", { ratio: "0.09999999999999999" }, :ratio,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-ratio-max-valid", { ratio: "1.0" }, :ratio,
  %w[restriction.max-inclusive validation])
cases << case_for("layer1-ratio-max-invalid", { ratio: "1.0000000000000002" }, :ratio,
  %w[restriction.max-inclusive validation])
cases << case_for("merged-ratio-named-valid", { ratio_named: "0.25" }, :ratio_named,
  %w[restriction.min-exclusive restriction.max-inclusive validation])
cases << case_for("merged-ratio-named-min-invalid", { ratio_named: "0.0" }, :ratio_named,
  %w[restriction.min-exclusive validation])
cases << case_for("merged-ratio-named-max-valid", { ratio_named: "0.5" }, :ratio_named,
  %w[restriction.max-inclusive validation])
cases << case_for("merged-ratio-named-max-invalid", { ratio_named: "0.5000000000000001" }, :ratio_named,
  %w[restriction.max-inclusive validation])
cases << case_for("merged-price-min-valid", { price: "1" }, :price,
  %w[restriction.min-inclusive restriction.total-digits restriction.fraction-digits validation])
cases << case_for("merged-price-min-invalid", { price: "0.99" }, :price,
  %w[restriction.min-inclusive validation])
cases << case_for("merged-price-max-valid", { price: "500" }, :price,
  %w[restriction.max-inclusive validation])
cases << case_for("merged-price-max-invalid", { price: "500.01" }, :price,
  %w[restriction.max-inclusive validation])
cases << case_for("layer2-price-min-exclusive-invalid", { price2: "0" }, :price2,
  %w[restriction.min-exclusive restriction.total-digits restriction.fraction-digits validation])
cases << case_for("layer2-price-max-exclusive-invalid", { price2: "1000" }, :price2,
  %w[restriction.max-exclusive validation])
cases << case_for("layer2-price-total-digits-invalid", { price2: "999.999" }, :price2,
  %w[restriction.total-digits validation])
cases << case_for("layer2-price-fraction-digits-invalid", { price2: "99.999" }, :price2,
  %w[restriction.fraction-digits validation])
cases << case_for("layer2-whole-valid", { whole: "10" }, :whole,
  %w[restriction.min-inclusive restriction.max-inclusive restriction.total-digits validation])
cases << case_for("layer2-whole-zero-valid", { whole: "0" }, :whole,
  %w[restriction.total-digits restriction.min-inclusive validation])
cases << case_for("layer2-whole-total-digits-invalid", { whole: "100" }, :whole,
  %w[restriction.total-digits validation])

# Temporal bounds, including date_with_timezone/time variants
cases << case_for("layer1-day-min-valid", { day: "2000-01-01" }, :day,
  %w[restriction.min-inclusive restriction.max-inclusive validation])
cases << case_for("layer1-day-max-valid", { day: "2020-12-31" }, :day,
  %w[restriction.max-inclusive validation])
cases << case_for("layer1-day-min-invalid", { day: "1999-12-31" }, :day,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-day-max-invalid", { day: "2021-01-01" }, :day,
  %w[restriction.max-inclusive validation])
cases << case_for("merged-open-day-min-exclusive-invalid", { open_day: "2000-01-01" }, :open_day,
  %w[restriction.min-exclusive validation])
cases << case_for("merged-open-day-valid", { open_day: "2010-06-15" }, :open_day,
  %w[restriction.min-exclusive restriction.max-inclusive validation])
cases << case_for("merged-open-day-max-valid", { open_day: "2019-01-01" }, :open_day,
  %w[restriction.max-inclusive validation])
cases << case_for("merged-open-day-max-invalid", { open_day: "2020-12-31" }, :open_day,
  %w[restriction.max-inclusive validation])
cases << case_for("layer1-stamp-valid", { stamp: "2000-01-01T00:00:00+00:00" }, :stamp,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-stamp-offset-valid", { stamp: "1999-12-31T23:00:00-01:00" }, :stamp,
  %w[restriction.min-inclusive validation])
cases << case_for("layer1-stamp-min-invalid", { stamp: "1999-12-31T22:59:59-01:00" }, :stamp,
  %w[restriction.min-inclusive validation])
cases << case_for("merged-moment-min-valid", { moment: "2020-01-01T06:00:00+00:00" }, :moment,
  %w[restriction.min-inclusive restriction.max-exclusive validation])
cases << case_for("merged-moment-min-offset-valid", { moment: "2020-01-01T08:00:00+02:00" }, :moment,
  %w[restriction.min-inclusive validation])
cases << case_for("merged-moment-min-invalid", { moment: "2020-01-01T05:59:59+00:00" }, :moment,
  %w[restriction.min-inclusive validation])
cases << case_for("merged-moment-max-exclusive-invalid", { moment: "2020-01-02T00:00:00+00:00" }, :moment,
  %w[restriction.max-exclusive validation])
cases << case_for("layer2-clock-valid", { clock: "2020-01-01T06:00:00Z" }, :clock,
  %w[restriction.min-inclusive restriction.max-inclusive validation])
cases << case_for("layer2-clock-min-invalid", { clock: "2019-12-31T23:59:59Z" }, :clock,
  %w[restriction.min-inclusive validation])
cases << case_for("layer2-clock-max-invalid", { clock: "2020-01-01T12:00:01Z" }, :clock,
  %w[restriction.max-inclusive validation])

# Exact Ruby error messages for every restriction facet and base variant.
def ruby_facet_model(base, facets, text)
  base_types = {
    "string" => Lutaml::Model::Type::String,
    "integer" => Lutaml::Model::Type::Integer,
    "decimal" => Lutaml::Model::Type::Decimal,
    "float" => Lutaml::Model::Type::Float,
    "date" => Lutaml::Model::Type::Date,
    "date_time" => Lutaml::Model::Type::DateTime,
    "date_with_timezone" => Lutaml::Model::Type::DateWithTimezone,
    "time" => Lutaml::Model::Type::Time,
    "positive_integer" => Lutaml::Model::Type::PositiveInteger,
    "non_negative_integer" => Lutaml::Model::Type::NonNegativeInteger,
  }
  klass = Class.new(base_types.fetch(base))
  facets.each do |key, value|
    case key
    when "min_inclusive" then klass.inclusive min: value.is_a?(String) && %w[integer positive_integer non_negative_integer].include?(base) ? value.to_i : value
    when "max_inclusive" then klass.inclusive max: value.is_a?(String) && %w[integer positive_integer non_negative_integer].include?(base) ? value.to_i : value
    when "min_exclusive" then klass.exclusive min: value.is_a?(String) && %w[integer].include?(base) ? value.to_i : value
    when "max_exclusive" then klass.exclusive max: value.is_a?(String) && %w[integer].include?(base) ? value.to_i : value
    when "length" then klass.length(value)
    when "min_length" then klass.length min: value
    when "max_length" then klass.length max: value
    when "pattern" then klass.pattern(value)
    when "total_digits" then klass.total_digits(value)
    when "fraction_digits" then klass.fraction_digits(value)
    when "enumeration" then klass.enumeration(*value)
    end
  end
  model = Class.new(Lutaml::Model::Serializable) do
    attribute :n, klass
    json { map "n", to: :n }
  end
  model.new(n: text).validate
end

ERROR_CASES = [
  { "id" => "error-min-inclusive-integer", "base" => "integer", "attribute" => "n", "text" => "-1", "facets" => { "min_inclusive" => "0" } },
  { "id" => "error-max-inclusive-integer", "base" => "integer", "attribute" => "n", "text" => "121", "facets" => { "max_inclusive" => "120" } },
  { "id" => "error-min-exclusive-integer", "base" => "integer", "attribute" => "n", "text" => "0", "facets" => { "min_exclusive" => "0" } },
  { "id" => "error-max-exclusive-integer", "base" => "integer", "attribute" => "n", "text" => "10", "facets" => { "max_exclusive" => "10" } },
  { "id" => "error-positive-domain", "base" => "positive_integer", "attribute" => "n", "text" => "0", "facets" => {} },
  { "id" => "error-non-negative-domain", "base" => "non_negative_integer", "attribute" => "n", "text" => "-1", "facets" => {} },
  { "id" => "error-min-inclusive-decimal", "base" => "decimal", "attribute" => "n", "text" => "1.49", "facets" => { "min_inclusive" => "1.5" } },
  { "id" => "error-total-digits-decimal", "base" => "decimal", "attribute" => "n", "text" => "1234.56", "facets" => { "total_digits" => 5 } },
  { "id" => "error-fraction-digits-decimal", "base" => "decimal", "attribute" => "n", "text" => "99.999", "facets" => { "fraction_digits" => 2 } },
  { "id" => "error-min-inclusive-float", "base" => "float", "attribute" => "n", "text" => "0.09999999999999999", "facets" => { "min_inclusive" => "0.1" } },
  { "id" => "error-length-string", "base" => "string", "attribute" => "n", "text" => "AB", "facets" => { "length" => 3 } },
  { "id" => "error-min-length-string", "base" => "string", "attribute" => "n", "text" => "a", "facets" => { "min_length" => 2 } },
  { "id" => "error-max-length-string", "base" => "string", "attribute" => "n", "text" => "abcde", "facets" => { "max_length" => 4 } },
  { "id" => "error-pattern-string", "base" => "string", "attribute" => "n", "text" => "ab12", "facets" => { "pattern" => "\\A[A-Z]{2}\\d+\\z" } },
  { "id" => "error-enumeration-string", "base" => "string", "attribute" => "n", "text" => "deleted", "facets" => { "enumeration" => %w[active inactive] } },
  { "id" => "error-min-inclusive-date", "base" => "date", "attribute" => "n", "text" => "1999-12-31", "facets" => { "min_inclusive" => "2000-01-01" } },
  { "id" => "error-min-inclusive-date-with-timezone", "base" => "date_with_timezone", "attribute" => "n", "text" => "1999-12-31T23:00:00+00:00", "facets" => { "min_inclusive" => "2000-01-01T00:00:00+00:00" } },
  { "id" => "error-min-inclusive-date-time", "base" => "date_time", "attribute" => "n", "text" => "2019-12-31T23:00:00+00:00", "facets" => { "min_inclusive" => "2020-01-01T00:00:00+00:00" } },
  { "id" => "error-min-inclusive-time", "base" => "time", "attribute" => "n", "text" => "2019-12-31T23:59:59Z", "facets" => { "min_inclusive" => "2020-01-01T00:00:00Z" } },
].freeze

facet_error_cases = ERROR_CASES.map do |entry|
  errors = ruby_facet_model(entry["base"], entry["facets"], entry["text"])
  raise "expected one error for #{entry['id']}, got #{errors.inspect}" unless errors.length == 1

  entry.merge(
    "ruby_class" => errors.first.class.name,
    "ruby_message" => errors.first.message,
  )
end

# Ruby pattern verdicts over the supported subset and unsupported Onigmo forms.
PATTERN_CASES = [
  ["anchored-full", "\\A(?:[a-z]+)\\z", ["abc", "ab1", "ABC", "abc\n"], true],
  ["unanchored", "[a-z]+", ["ab1", "ABC", "abc"], true],
  ["line-anchors", "^a$", ["b\na\nc", "a\n", "a", "ab"], true],
  ["absolute-end", "\\Ay\\z", ["y", "y\n"], true],
  ["Z-anchor", "a\\Z", ["a", "a\n", "a\n\n"], false],
  ["ascii-word", "\\w+", ["abc_1", "é", "aé"], true],
  ["ascii-digit", "\\d+", ["123", "٣"], true],
  ["ascii-space", "\\s", [" ", "\u00a0", "\t"], true],
  ["hex-digit", "\\h+", ["ff", "gg"], true],
  ["non-hex", "\\H+", ["gg", "ff"], true],
  ["posix-alpha", "[[:alpha:]]+", ["é", "日本", "123"], true],
  ["posix-word", "[[:word:]]+", ["e\u0301", "é", "a b", "!!!"], true],
  ["posix-digit", "[[:digit:]]+", ["٣", "a"], true],
  ["posix-space", "[[:space:]]", ["\u00a0", "x"], true],
  ["posix-punct", "[[:punct:]]", ["$", "é", "«", "€"], true],
  ["posix-upper", "[[:upper:]]", ["É", "é"], true],
  ["posix-lower", "[[:lower:]]", ["é", "É"], true],
  ["posix-xdigit", "[[:xdigit:]]+", ["abcFF", "xyz"], true],
  ["posix-negated", "[[:^alpha:]]", ["é", "1"], true],
  ["property-word", "\\p{Word}+", ["é", "e\u0301"], true],
  ["property-alpha", "\\p{Alpha}+", ["é", "1"], true],
  ["inline-ignorecase", "(?i)ab", ["AB", "ab", "ac"], true],
  ["ruby-dotall", "(?m:.)", ["a\n", "a"], true],
  ["dot-excludes-newline", "a.", ["a\n", "ab"], true],
  ["named-group", "(?<n>a)", ["a", "b"], true],
  ["noncapturing", "(?:abc)", ["abc", "ab"], true],
  ["class-intersection", "[a-z&&[^aeiou]]", ["b", "a", "z"], true],
  ["word-boundary", "\\bé", [" é", "aé", "é"], true],
  ["escaped-class-perl", "[\\w]+", ["é", "abc"], true],
  ["negated-class", "[^a]", ["b", "a"], true],
  ["escaped-hyphen", "\\-", ["-", "a"], true],
  ["quantifier-range", "a{2,3}", ["aa", "a", "aaaa"], true],
  ["comment-group", "(?#comment)a", ["a", "b"], true],
  ["control-escape", "\\cA", ["\u0001", "A"], true],
  ["hex-escape", "\\x41", ["A", "B"], true],
  ["escape-char", "\\e", ["\e", "a"], true],
].freeze

pattern_cases = PATTERN_CASES.map do |id, pattern, values, check_full|
  re = Regexp.new(pattern)
  full = Regexp.new("\\A(?:#{pattern})\\z")
  {
    "id" => id,
    "pattern" => pattern,
    "check_full_match" => check_full,
    "values" => values.map do |value|
      {
        "value" => value,
        "match" => re.match?(value),
        "full_match" => full.match?(value),
      }
    end,
  }
end

PATTERN_REFUSALS = [
  ["lookahead", "a(?=b)", "lookahead"],
  ["negative-lookahead", "a(?!b)", "lookahead"],
  ["lookbehind", "(?<=a)b", "lookbehind"],
  ["negative-lookbehind", "(?<!a)b", "lookbehind"],
  ["backreference", "(a)\\1", "backreference"],
  ["named-backreference", "(?<n>a)\\k<n>", "backreference"],
  ["atomic-group", "(?>a)", "atomic group"],
  ["possessive-star", "a*+", "possessive quantifier"],
  ["possessive-plus", "a++", "possessive quantifier"],
  ["linebreak", "\\R", "\\R linebreak"],
  ["grapheme", "\\X", "\\X grapheme cluster"],
  ["match-reset", "a\\Kb", "\\K match reset"],
  ["anchor-g", "\\Ga", "\\G anchor"],
  ["absent-operator", "(?~a)", "absent operator"],
].freeze

pattern_refusals = PATTERN_REFUSALS.map do |id, pattern, construct|
  ruby_accepts = begin
    Regexp.new(pattern)
    true
  rescue RegexpError
    false
  end
  { "id" => id, "pattern" => pattern, "construct" => construct, "ruby_accepts" => ruby_accepts }
end

# Declaration-level refusals and configuration checks with the Ruby verdict.
def ruby_probe(type, options, sample)
  klass = Class.new(Lutaml::Model::Serializable) do
    attribute :bad, type, **options
    json { map "bad", to: :bad }
  end
  instance = klass.new(bad: sample)
  errors = instance.validate
  if errors.empty?
    { "ruby_verdict" => "accepted", "ruby_error" => nil, "ruby_message" => nil }
  else
    error = errors.first
    { "ruby_verdict" => "invalid", "ruby_error" => error.class.name, "ruby_message" => error.message }
  end
rescue StandardError => e
  { "ruby_verdict" => "raised", "ruby_error" => e.class.name, "ruby_message" => e.message }
end

FloatDigitsType = Class.new(Lutaml::Model::Type::Float) { total_digits 2 }
OpenTimeType = Class.new(Lutaml::Model::Type::TimeWithoutDate) { inclusive min: "12:00:00" }
PatternIntType = Class.new(Lutaml::Model::Type::Integer) { pattern "[0-9]+" }
WhiteSpaceType = begin
  Class.new(Lutaml::Model::Type::String) { white_space :trim }
  nil
rescue StandardError => e
  { "ruby_verdict" => "raised", "ruby_error" => e.class.name, "ruby_message" => e.message }
end
WhiteSpaceOnIntegerType = begin
  Class.new(Lutaml::Model::Type::Integer) { white_space :collapse }
  nil
rescue StandardError => e
  { "ruby_verdict" => "raised", "ruby_error" => e.class.name, "ruby_message" => e.message }
end
TotalDigitsZeroType = begin
  Class.new(Lutaml::Model::Type::Decimal) { total_digits 0 }
  nil
rescue StandardError => e
  { "ruby_verdict" => "raised", "ruby_error" => e.class.name, "ruby_message" => e.message }
end
FractionExceedsType = begin
  Class.new(Lutaml::Model::Type::Decimal) do
    total_digits 2
    fraction_digits 3
  end
rescue StandardError => e
  e
end

DECLARATION_CASES = [
  {
    "id" => "layer1-min-on-string",
    "kind" => "attribute_facets",
    "base" => "string",
    "facets" => { "min_inclusive" => "0" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "numeric or temporal" },
    "ruby" => ruby_probe(:string, { min: 0 }, "a"),
  },
  {
    "id" => "layer1-min-length-on-integer",
    "kind" => "attribute_facets",
    "base" => "integer",
    "facets" => { "min_length" => 1 },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "string base" },
    "ruby" => ruby_probe(:integer, { min_length: 1 }, 1),
  },
  {
    "id" => "layer1-signed-on-string",
    "kind" => "attribute_facets",
    "base" => "string",
    "facets" => { "signed" => false },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/signed", "detail_contains" => "`signed` is only allowed for numeric types" },
    "ruby" => ruby_probe(:string, { signed: false }, "a"),
  },
  {
    "id" => "layer1-signed-non-boolean",
    "kind" => "attribute_facets",
    "base" => "integer",
    "facets" => { "signed" => "false" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/signed", "detail_contains" => "`signed` must be true or false" },
    "ruby" => ruby_probe(:integer, { signed: "false" }, 1),
  },
  {
    "id" => "layer1-pattern-on-integer",
    "kind" => "attribute_facets",
    "base" => "integer",
    "facets" => { "pattern" => "[0-9]+" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/pattern", "detail_contains" => "only allowed for :string" },
    "ruby" => ruby_probe(:integer, { pattern: /[0-9]+/ }, 1),
  },
  {
    "id" => "layer1-unparseable-bound",
    "kind" => "attribute_facets",
    "base" => "integer",
    "facets" => { "min_inclusive" => "abc" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/min_inclusive", "detail_contains" => "decimal" },
    "ruby" => ruby_probe(:integer, { min: "abc" }, 5),
  },
  {
    "id" => "layer1-min-length-exceeds-max",
    "kind" => "attribute_facets",
    "base" => "string",
    "facets" => { "min_length" => 2, "max_length" => 1 },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "inconsistent facet bounds" },
    "ruby" => ruby_probe(:string, { min_length: 2, max_length: 1 }, "ab"),
  },
  {
    "id" => "layer1-ordered-empty-interval",
    "kind" => "attribute_facets",
    "base" => "integer",
    "facets" => { "min_inclusive" => "5", "max_inclusive" => "1" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "empty interval" },
    "ruby" => ruby_probe(:integer, { min: 5, max: 1 }, 5),
  },
  {
    "id" => "layer1-negative-min-length",
    "kind" => "attribute_facets",
    "base" => "string",
    "facets" => { "min_length" => -1 },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/min_length", "detail_contains" => "nonnegative" },
    "ruby" => ruby_probe(:string, { min_length: -1 }, "a"),
  },
  {
    "id" => "layer1-white-space-refused",
    "kind" => "attribute_facets",
    "base" => "string",
    "facets" => { "white_space" => "collapse" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/white_space", "detail_contains" => "named value type facet" },
    "ruby" => ruby_probe(:string, { white_space: :collapse }, "a"),
  },
  {
    "id" => "value-type-digit-on-float",
    "kind" => "value_type_facets",
    "base" => "float",
    "value_type_facets" => { "total_digits" => 2 },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "integer or decimal" },
    "ruby" => ruby_probe(FloatDigitsType, {}, "1.5"),
  },
  {
    "id" => "value-type-ordered-on-time-without-date",
    "kind" => "value_type_facets",
    "base" => "time_without_date",
    "value_type_facets" => { "min_inclusive" => "12:00:00" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "numeric or temporal" },
    "ruby" => ruby_probe(OpenTimeType, {}, "12:00:00"),
  },
  {
    "id" => "value-type-pattern-on-integer",
    "kind" => "value_type_facets",
    "base" => "integer",
    "value_type_facets" => { "pattern" => "[0-9]+" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "string base" },
    "ruby" => ruby_probe(PatternIntType, {}, 5),
  },
  {
    "id" => "value-type-white-space-on-integer",
    "kind" => "value_type_facets",
    "base" => "integer",
    "value_type_facets" => { "white_space" => "collapse" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "string base" },
    "ruby" => WhiteSpaceOnIntegerType || ruby_probe(Lutaml::Model::Type::Integer, {}, 1),
  },
  {
    "id" => "value-type-white-space-invalid-mode",
    "kind" => "value_type_facets",
    "base" => "string",
    "value_type_facets" => { "white_space" => "trim" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/white_space", "detail_contains" => "unknown white_space mode" },
    "ruby" => WhiteSpaceType,
  },
  {
    "id" => "value-type-total-digits-zero",
    "kind" => "value_type_facets",
    "base" => "decimal",
    "value_type_facets" => { "total_digits" => 0 },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/total_digits", "detail_contains" => "total_digits must be positive" },
    "ruby" => TotalDigitsZeroType || ruby_probe(Lutaml::Model::Type::Decimal, {}, "1.0"),
  },
  {
    "id" => "value-type-fraction-exceeds-total",
    "kind" => "value_type_facets",
    "base" => "decimal",
    "value_type_facets" => { "fraction_digits" => 3, "total_digits" => 2 },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "inconsistent facet bounds" },
    "ruby" => FractionExceedsType.is_a?(Exception) ? { "ruby_verdict" => "raised", "ruby_error" => FractionExceedsType.class.name, "ruby_message" => FractionExceedsType.message } : ruby_probe(FractionExceedsType, {}, "1.0"),
  },
  {
    "id" => "merged-length-exact-outside-min",
    "kind" => "merged_facets",
    "base" => "string",
    "value_type_facets" => { "length" => 5 },
    "facets" => { "min_length" => 10 },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "length (5) is outside" },
    "ruby" => ruby_probe(ValidationParity::ExactCode, { min_length: 10 }, "abcde"),
  },
  {
    "id" => "merged-ordered-empty-interval",
    "kind" => "merged_facets",
    "base" => "integer",
    "value_type_facets" => { "min_inclusive" => "50", "max_inclusive" => "100" },
    "facets" => { "max_inclusive" => "40" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets", "detail_contains" => "empty interval" },
    "ruby" => ruby_probe(Class.new(Lutaml::Model::Type::Integer) { inclusive min: 50, max: 100 }, { max: 40 }, 45),
  },
  {
    "id" => "pattern-lookahead-attribute-refused",
    "kind" => "attribute_facets",
    "base" => "string",
    "facets" => { "pattern" => "a(?=b)" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/pattern", "detail_contains" => "not portable" },
    "ruby" => ruby_probe(:string, { pattern: /a(?=b)/ }, "ab"),
  },
  {
    "id" => "pattern-lookahead-value-type-refused",
    "kind" => "value_type_facets",
    "base" => "string",
    "value_type_facets" => { "pattern" => "a(?=b)" },
    "expected" => { "reason" => "invalid_document", "location_suffix" => "/facets/pattern", "detail_contains" => "not portable" },
    "ruby" => ruby_probe(Lutaml::Model::Type::String, {}, "ab"),
  },
].freeze

puts JSON.pretty_generate({
  "generator" => "validation-parity-v1",
  "source_revision" => RUBY_COMMIT,
  "ruby_release" => "v0.12.73",
  "bundle" => portable_bundle,
  "cases" => cases,
  "facet_error_cases" => facet_error_cases,
  "pattern_cases" => pattern_cases,
  "pattern_refusals" => pattern_refusals,
  "declaration_cases" => DECLARATION_CASES,
})

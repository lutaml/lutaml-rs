# frozen_string_literal: true
# Ruby oracle for tests/fixtures/builtin_parity_corpus.json.
# Run with: ruby -I<lutaml-pinned>/lib /tmp/gen_builtin_parity.rb
require "json"
require "bigdecimal"
require "date"
require "lutaml/model"

BUILTIN_PARITY_RUBY_REVISION = "e8da9859c01dfe0634dd925493380293795aa9e3"

class Slug < Lutaml::Model::Type::String
  pattern "\\A(?:[a-z]+)\\z"
  length min: 2, max: 5
end
class Code < Lutaml::Model::Type::String
  length 3
end
class Spaced < Lutaml::Model::Type::String
  white_space :collapse
  length min: 1
  pattern "\\A(?:[a-z ]+)\\z"
end
class Status < Lutaml::Model::Type::String
  pattern "\\A(?:[a-z]+)\\z"
  enumeration "active", "inactive", "archived"
end
class Kind < Lutaml::Model::Type::String
  enumeration "a", "b"
end
class Count < Lutaml::Model::Type::Integer
  inclusive min: 0, max: 9999
  total_digits 3
end
class Price < Lutaml::Model::Type::Decimal
  exclusive min: "0", max: "1000"
  total_digits 5
  fraction_digits 2
end
class Positive < Lutaml::Model::Type::PositiveInteger
  inclusive max: 9
end
class Day < Lutaml::Model::Type::Date
  inclusive min: "2000-01-01", max: "2020-12-31"
end
class OpenDay < Lutaml::Model::Type::Date
  exclusive min: "2000-01-01", max: "2020-01-01"
end
class Moment < Lutaml::Model::Type::DateTime
  inclusive min: "2020-01-01T00:00:00+00:00"
  exclusive max: "2020-01-02T00:00:00+00:00"
end

SCALAR_KINDS = {
  text: :string, flag: :boolean, whole: :integer, positive: :positive_integer,
  nonneg: :non_negative_integer, decimal: :decimal, ratio: :float,
  symbol: :symbol, host: :hostname, token: :token, ids: :idrefs,
  nmtokens: :nmtokens, payload: :hash
}.freeze
SCALAR_TYPES = {
  text: :string, flag: :boolean, whole: :integer, positive: :positive_integer,
  nonneg: :non_negative_integer, decimal: :decimal, ratio: :float,
  symbol: :symbol, host: :hostname, token: :token, ids: :idrefs,
  nmtokens: :nmtokens, payload: :hash
}.freeze

def make_model(name, attrs)
  klass = Class.new(Lutaml::Model::Serializable)
  attrs.each { |attr, type| klass.attribute attr, type }
  rules = attrs.keys
  klass.json do
    rules.each { |attr| map attr.to_s, to: attr }
  end
  klass
end

SCALARS = make_model("BuiltinParity::Scalars", SCALAR_TYPES)
STRING_FACETS = make_model("BuiltinParity::StringFacets",
  slug: Slug, code: Code, spaced: Spaced, status: Status, kind: Kind)
NUMBER_FACETS = make_model("BuiltinParity::NumberFacets",
  count: Count, price: Price, positive: Positive)
TEMPORAL_FACETS = make_model("BuiltinParity::TemporalFacets",
  day: Day, open_day: OpenDay, moment: Moment)

def neutral(kind, value)
  return nil if value.nil?
  case kind
  when :boolean then value
  when :float then value.to_f
  when :hash then value
  when :integer, :positive_integer, :non_negative_integer, :custom_integer
    value.to_s
  when :decimal, :custom_decimal
    value.is_a?(BigDecimal) ? value.to_s("F") : value.to_s
  when :symbol then value.to_s
  when :custom_date then value.iso8601
  when :custom_datetime then value.iso8601
  else value.to_s
  end
end

def case_for(id, model_id, klass, kinds, input, features)
  model = klass.from_json(input)
  errors = model.validate
  if errors.empty?
    data = {}
    kinds.each { |attr, kind| data[attr.to_s] = neutral(kind, model.public_send(attr)) }
    {
      "id" => id, "model_id" => model_id, "feature_ids" => features,
      "feature_id" => features.first, "format" => "json",
      "comparison" => "data", "wire_profile" => "ruby-native-v1",
      "data_profile" => "exact-values-decimal-v1",
      "input" => input, "expected_data" => data,
      "expected_output" => model.to_json, "expected_error" => nil
    }
  else
    {
      "id" => id, "model_id" => model_id, "feature_ids" => features,
      "feature_id" => features.first, "format" => "json",
      "comparison" => "data", "wire_profile" => "ruby-native-v1",
      "data_profile" => "exact-values-decimal-v1",
      "input" => input, "expected_data" => nil, "expected_output" => nil,
      "expected_error" => {
        "reason" => "invalid_document", "model_id" => model_id,
        "format" => "json", "location" => "/input",
        "ruby_errors" => errors.map { |e| e.class.name }
      }
    }
  end
rescue => e
  {
    "id" => id, "model_id" => model_id, "feature_ids" => features,
    "feature_id" => features.first, "format" => "json",
    "comparison" => "data", "wire_profile" => "ruby-native-v1",
    "data_profile" => "exact-values-decimal-v1",
    "input" => input, "expected_data" => nil, "expected_output" => nil,
    "expected_error" => {
      "reason" => "invalid_document", "model_id" => model_id,
      "format" => "json", "location" => "/input",
      "ruby_exception" => e.class.name
    }
  }
end

SCALAR_MODEL = "BuiltinParity::Scalars@default"
STRING_MODEL = "BuiltinParity::StringFacets@default"
NUMBER_MODEL = "BuiltinParity::NumberFacets@default"
TEMPORAL_MODEL = "BuiltinParity::TemporalFacets@default"

SCALAR_KINDS.each_value { |_| }
SCALAR_ATTRS = SCALAR_KINDS

cases = []
cases << case_for("scalars-native-coercion", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"text":123,"flag":"TRUE","whole":"0123","positive":"7","nonneg":"-0","decimal":123.45,"ratio":"1.50","symbol":"plain","host":123,"token":"_private.v2-final","ids":"a1  b2","nmtokens":"en-US\tde-DE","payload":{"a":1}}',
  %w[type.string type.boolean type.integer type.positive-integer type.non-negative-integer type.decimal type.float type.symbol type.hostname type.token type.id-refs type.nm-tokens type.hash])
cases << case_for("scalars-native-fallbacks", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"text":true,"flag":"yes","whole":"not an integer","decimal":"abc","ratio":"abc","symbol":":wrapped:","payload":{"a":1},"host":{"a":1}}',
  %w[type.string type.boolean type.integer type.decimal type.float type.symbol type.hash type.hostname])
cases << case_for("scalars-unicode-token-hostname", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"token":"\u00e91","host":"\u4f8b.example"}',
  %w[type.token type.metaschema-pattern type.hostname type.string])
cases << case_for("scalars-json-text-resolution", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"text":"123","host":"123","token":"true"}',
  %w[type.string type.hostname type.token type.metaschema-pattern])
cases << case_for("scalars-hash-array-invalid", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"payload":[["a",1]]}', %w[type.hash])
cases << case_for("scalars-token-combining-invalid", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"token":"e\u0301"}', %w[type.token type.metaschema-pattern])
cases << case_for("scalars-token-leading-digit-invalid", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"token":"3rd"}', %w[type.token type.metaschema-pattern])
cases << case_for("scalars-hostname-outer-space-invalid", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"host":" x "}', %w[type.hostname type.metaschema-pattern])
cases << case_for("scalars-list-whitespace", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"ids":"a1\tb2","nmtokens":"en-US   de-DE"}', %w[type.id-refs type.nm-tokens])
cases << case_for("scalars-list-mixed-whitespace", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"ids":"a1  b2\tc3\nd4","nmtokens":"a.b:c-d  x_1"}', %w[type.id-refs type.nm-tokens])
cases << case_for("scalars-list-invalid-members", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"ids":"1a","nmtokens":"a,b"}', %w[type.id-refs type.nm-tokens])
cases << case_for("scalars-list-invalid-whitespace", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"ids":" a1","nmtokens":"a1 "}', %w[type.id-refs type.nm-tokens])
cases << case_for("numeric-native-integer-casts", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"whole":"0123","positive":" 42 ","nonneg":"1.9"}',
  %w[type.integer type.positive-integer type.non-negative-integer])
cases << case_for("numeric-native-nil-casts", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"whole":"not an integer","decimal":"abc"}', %w[type.integer type.decimal])
cases << case_for("numeric-native-integer-domain-invalid", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"positive":"0","nonneg":"-1"}', %w[type.positive-integer type.non-negative-integer type.integer])
cases << case_for("numeric-native-float-decimal", SCALAR_MODEL, SCALARS, SCALAR_ATTRS,
  '{"ratio":"1.50","decimal":"0.12345e3"}', %w[type.float type.decimal])

STRING_ATTRS = { slug: :custom_string, code: :custom_string, spaced: :custom_string,
                 status: :custom_string, kind: :custom_string }
cases << case_for("string-facets-valid", STRING_MODEL, STRING_FACETS, STRING_ATTRS,
  '{"slug":"abc","code":"ABC","spaced":"  a\t b\n\n c  ","status":"active","kind":"b"}',
  %w[restriction.pattern restriction.length restriction.min-length restriction.max-length restriction.white-space type.value])
cases << case_for("string-facets-white-space-collapse", STRING_MODEL, STRING_FACETS, STRING_ATTRS,
  '{"spaced":"  hello   world  "}', %w[restriction.white-space type.value])
cases << case_for("string-facets-pattern-invalid", STRING_MODEL, STRING_FACETS, STRING_ATTRS,
  '{"slug":"ab1"}', %w[restriction.pattern type.value])
cases << case_for("string-facets-min-length-invalid", STRING_MODEL, STRING_FACETS, STRING_ATTRS,
  '{"slug":"a"}', %w[restriction.min-length type.value])
cases << case_for("string-facets-max-length-invalid", STRING_MODEL, STRING_FACETS, STRING_ATTRS,
  '{"slug":"abcdef"}', %w[restriction.max-length type.value])
cases << case_for("string-facets-length-invalid", STRING_MODEL, STRING_FACETS, STRING_ATTRS,
  '{"code":"AB"}', %w[restriction.length type.value])
cases << case_for("string-facets-json-text", STRING_MODEL, STRING_FACETS, STRING_ATTRS,
  '{"code":"123"}', %w[restriction.length type.value])
cases << case_for("string-facets-enumeration-invalid", STRING_MODEL, STRING_FACETS, STRING_ATTRS,
  '{"status":"deleted"}', %w[type.value restriction.pattern])

NUMBER_ATTRS = { count: :custom_integer, price: :custom_decimal, positive: :custom_integer }
cases << case_for("ordered-digits-valid", NUMBER_MODEL, NUMBER_FACETS, NUMBER_ATTRS,
  '{"count":"10","price":"9.50","positive":"5"}',
  %w[restriction.min-inclusive restriction.max-inclusive restriction.min-exclusive restriction.max-exclusive restriction.total-digits restriction.fraction-digits type.value])
cases << case_for("digits-zero-count-valid", NUMBER_MODEL, NUMBER_FACETS, NUMBER_ATTRS,
  '{"count":"0"}', %w[restriction.total-digits type.value])
cases << case_for("ordered-min-inclusive-invalid", NUMBER_MODEL, NUMBER_FACETS, NUMBER_ATTRS,
  '{"count":"-1"}', %w[restriction.min-inclusive type.value])
cases << case_for("ordered-max-inclusive-invalid", NUMBER_MODEL, NUMBER_FACETS, NUMBER_ATTRS,
  '{"count":"10000"}', %w[restriction.max-inclusive type.value])
cases << case_for("ordered-min-exclusive-invalid", NUMBER_MODEL, NUMBER_FACETS, NUMBER_ATTRS,
  '{"price":"0"}', %w[restriction.min-exclusive type.value])
cases << case_for("ordered-max-exclusive-invalid", NUMBER_MODEL, NUMBER_FACETS, NUMBER_ATTRS,
  '{"price":"1000"}', %w[restriction.max-exclusive type.value])
cases << case_for("ordered-positive-domain-invalid", NUMBER_MODEL, NUMBER_FACETS, NUMBER_ATTRS,
  '{"positive":"0"}', %w[restriction.min-inclusive type.positive-integer type.value])
cases << case_for("digits-total-invalid", NUMBER_MODEL, NUMBER_FACETS, NUMBER_ATTRS,
  '{"count":"1000"}', %w[restriction.total-digits type.value])
cases << case_for("digits-fraction-invalid", NUMBER_MODEL, NUMBER_FACETS, NUMBER_ATTRS,
  '{"price":"99.999"}', %w[restriction.fraction-digits type.value])

TEMPORAL_ATTRS = { day: :custom_date, open_day: :custom_date, moment: :custom_datetime }
cases << case_for("temporal-ordered-valid", TEMPORAL_MODEL, TEMPORAL_FACETS, TEMPORAL_ATTRS,
  '{"day":"2010-06-15","open_day":"2010-06-15","moment":"2020-01-01T12:00:00+00:00"}',
  %w[restriction.min-inclusive restriction.max-inclusive restriction.min-exclusive restriction.max-exclusive type.value])
cases << case_for("temporal-moment-min-offset-valid", TEMPORAL_MODEL, TEMPORAL_FACETS, TEMPORAL_ATTRS,
  '{"moment":"2020-01-01T01:00:00+01:00"}', %w[restriction.min-inclusive type.value])
cases << case_for("temporal-min-inclusive-invalid", TEMPORAL_MODEL, TEMPORAL_FACETS, TEMPORAL_ATTRS,
  '{"day":"1999-12-31"}', %w[restriction.min-inclusive type.value])
cases << case_for("temporal-max-inclusive-invalid", TEMPORAL_MODEL, TEMPORAL_FACETS, TEMPORAL_ATTRS,
  '{"day":"2021-01-01"}', %w[restriction.max-inclusive type.value])
cases << case_for("temporal-min-exclusive-invalid", TEMPORAL_MODEL, TEMPORAL_FACETS, TEMPORAL_ATTRS,
  '{"open_day":"2000-01-01"}', %w[restriction.min-exclusive type.value])
cases << case_for("temporal-max-exclusive-invalid", TEMPORAL_MODEL, TEMPORAL_FACETS, TEMPORAL_ATTRS,
  '{"open_day":"2020-01-01"}', %w[restriction.max-exclusive type.value])
cases << case_for("temporal-moment-max-exclusive-invalid", TEMPORAL_MODEL, TEMPORAL_FACETS, TEMPORAL_ATTRS,
  '{"moment":"2020-01-02T00:00:00+00:00"}', %w[restriction.max-exclusive type.value])

puts JSON.pretty_generate({
  "corpus" => 1,
  "generation" => "builtin-parity-v1",
  "source_revision" => BUILTIN_PARITY_RUBY_REVISION,
  "ruby_release" => "v0.12.73",
  "cases" => cases
})

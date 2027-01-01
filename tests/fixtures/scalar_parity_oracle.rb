# frozen_string_literal: true

# Ruby oracle for tests/fixtures/scalar_parity_corpus.json.
#
# Run with the recorded Ruby baseline and the pinned lutaml checkout:
#
#   ruby -I<lutaml-pinned>/lib tests/fixtures/scalar_parity_oracle.rb \
#     > tests/fixtures/scalar_parity_corpus.json
#
# Records the Ruby scalar semantics behind issue #220: native cast/serialize/
# valid? vectors for boolean, decimal, float, integer, positive_integer,
# non_negative_integer, string, symbol, hash and custom value types; Ruby
# json 3.3.2 float formatting (fpconv_dtoa) vectors; Ruby-host boundaries; and
# multi-format (JSON/YAML/TOML/XML/LML) model cases on the exported LML v2
# bundle.

require "bigdecimal"
require "digest"
require "json"
require "lutaml/model"
require "lutaml/yaml"
require "lutaml/toml"
require "lutaml/xml"
require "lutaml/lml/format"

RUBY_COMMIT = "e8da9859c01dfe0634dd925493380293795aa9e3"
RUBY_RELEASE = "v0.12.73"

module ScalarParity
  class Scalars < Lutaml::Model::Serializable
    ATTRIBUTES = %i[
      text flag whole positive nonneg decimal ratio symbol payload
      wholes positives nonnegs
    ].freeze

    attribute :text, :string
    attribute :flag, :boolean
    attribute :whole, :integer
    attribute :positive, :positive_integer
    attribute :nonneg, :non_negative_integer
    attribute :decimal, :decimal
    attribute :ratio, :float
    attribute :symbol, :symbol
    attribute :payload, :hash
    attribute :wholes, :integer, collection: true
    attribute :positives, :positive_integer, collection: true
    attribute :nonnegs, :non_negative_integer, collection: true

    json do
      ATTRIBUTES.each { |attr| map attr.to_s, to: attr }
    end
    yaml do
      ATTRIBUTES.each { |attr| map attr.to_s, to: attr }
    end
    toml do
      ATTRIBUTES.each { |attr| map attr.to_s, to: attr }
    end
    xml do
      root "scalars"
      ATTRIBUTES.each { |attr| map_element attr.to_s, to: attr }
    end
  end

  class ShoutyString < Lutaml::Model::Type::String
    def self.cast(value)
      super&.upcase
    end

    def self.serialize(value)
      super&.downcase
    end
  end

  class ShoutModel < Lutaml::Model::Serializable
    attribute :name, ShoutyString
    json { map "name", to: :name }
  end

  class Slug < Lutaml::Model::Type::String
    pattern "\\A(?:[a-z]+)\\z"
    length min: 2, max: 5
  end

  class SlugModel < Lutaml::Model::Serializable
    attribute :slug, Slug
    json { map "slug", to: :slug }
  end
end

SCALAR_MODEL = "ScalarParity::Scalars@default"
SCALAR_KINDS = {
  text: :string, flag: :boolean, whole: :integer, positive: :positive_integer,
  nonneg: :non_negative_integer, decimal: :decimal, ratio: :float,
  symbol: :symbol, payload: :hash, wholes: :integer,
  positives: :positive_integer, nonnegs: :non_negative_integer
}.freeze
COLLECTIONS = %i[wholes positives nonnegs].freeze

def scalar_neutral_item(kind, value)
  return nil if value.nil?

  case kind
  when :boolean then value
  when :float then value.to_f
  when :hash then value
  when :integer, :positive_integer, :non_negative_integer then value.to_s
  when :decimal then value.is_a?(BigDecimal) ? value.to_s("F") : value.to_s
  when :symbol then value.to_s
  else value.to_s
  end
end

def scalar_data(model)
  SCALAR_KINDS.to_h do |attr, kind|
    value = model.public_send(attr)
    neutral =
      if COLLECTIONS.include?(attr)
        value.nil? ? nil : value.map { |item| scalar_neutral_item(kind, item) }
      else
        scalar_neutral_item(kind, value)
      end
    [attr.to_s, neutral]
  end
end

def error_case(id, fmt, features, input, model_id, location: nil,
               ruby_exception: nil, ruby_errors: nil, stage: nil)
  error = {
    "reason" => "invalid_document",
    "model_id" => model_id,
    "format" => fmt.to_s,
  }
  error["location"] = location if location
  error["ruby_exception"] = ruby_exception if ruby_exception
  error["ruby_errors"] = ruby_errors if ruby_errors
  error["ruby_stage"] = stage if stage
  {
    "id" => id, "model_id" => model_id, "feature_ids" => features,
    "feature_id" => features.first, "format" => fmt.to_s,
    "comparison" => fmt == "json" ? "data" : (fmt == "xml" ? "xml_tree" : "bytes"),
    "wire_profile" => "ruby-native-v1",
    "data_profile" => "exact-values-decimal-v1",
    "input" => input, "expected_data" => nil, "expected_output" => nil,
    "expected_error" => error
  }
end

def scalar_case(id, fmt, features, input)
  klass = ScalarParity::Scalars
  begin
    model = klass.public_send("from_#{fmt}", input)
  rescue StandardError => e
    # XML errors carry element paths; the portable contract only pins the
    # format and model for XML rejections.
    location = fmt == :xml ? nil : "/input"
    return error_case(id, fmt, features, input, SCALAR_MODEL,
                      location: location, ruby_exception: e.class.name,
                      stage: "read")
  end
  errors = model.validate
  unless errors.empty?
    return error_case(id, fmt, features, input, SCALAR_MODEL,
                      location: fmt == :xml ? nil : "/input",
                      ruby_errors: errors.map { |e| e.class.name },
                      stage: "validate")
  end
  begin
    output = model.public_send("to_#{fmt}")
  rescue StandardError => e
    location = fmt == :toml ? "/output" : (fmt == :xml ? nil : "/input")
    return error_case(id, fmt, features, input, SCALAR_MODEL,
                      location: location, ruby_exception: e.class.name,
                      stage: "serialize")
  end
  {
    "id" => id, "model_id" => SCALAR_MODEL, "feature_ids" => features,
    "feature_id" => features.first, "format" => fmt.to_s,
    "comparison" => fmt == :json ? "data" : (fmt == :xml ? "xml_tree" : "bytes"),
    "wire_profile" => "ruby-native-v1",
    "data_profile" => "exact-values-decimal-v1",
    "input" => input, "expected_data" => scalar_data(model),
    "expected_output" => output, "expected_error" => nil
  }
end

def float_outcome(value)
  return nil if value.nil?
  return "NaN" if value.nan?
  return value.negative? ? "-Infinity" : "Infinity" if value.infinite?

  { "bits" => [value].pack("G").unpack1("Q>").to_s(16).rjust(16, "0") }
end

def integer_outcome(value, positive: nil)
  return { "nil" => true } if value.nil?

  if positive.nil?
    { "value" => value }
  else
    { "valid" => value.is_a?(::Integer) && (positive ? value >= 1 : value >= 0) }
  end
end

def cast_vector(value)
  {
    "input" => value,
    "boolean" => begin
      cast = Lutaml::Model::Type::Boolean.cast(value)
      serialized = Lutaml::Model::Type::Boolean.serialize(cast)
      represented =
        if cast.nil? then { "nil" => true }
        elsif cast == true || cast == false then { "boolean" => cast }
        else { "preserved" => cast }
        end
      { "cast" => represented, "serialize" => serialized }
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "decimal" => begin
      cast = Lutaml::Model::Type::Decimal.cast(value)
      serialized = Lutaml::Model::Type::Decimal.serialize(cast)
      {
        "cast" => case cast
                  when nil then { "nil" => true }
                  when BigDecimal then { "spelling" => cast.to_s("F"), "to_s" => cast.to_s }
                  else { "other" => cast.to_s }
                  end,
        "serialize" => serialized
      }
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "float" => begin
      cast = Lutaml::Model::Type::Float.cast(value)
      {
        "cast" => float_outcome(cast),
        "serialize" => float_outcome(Lutaml::Model::Type::Float.serialize(cast))
      }
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "integer" => begin
      cast = Lutaml::Model::Type::Integer.cast(value)
      {
        "cast" => cast.nil? ? { "nil" => true } : { "value" => cast.to_s },
        "serialize" => integer_outcome(Lutaml::Model::Type::Integer.serialize(cast))
      }
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "positive" => begin
      cast = Lutaml::Model::Type::PositiveInteger.cast(value)
      {
        "cast" => cast.nil? ? { "nil" => true } : { "value" => cast.to_s },
        "valid" => Lutaml::Model::Type::PositiveInteger.valid?(value)
      }
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "nonneg" => begin
      cast = Lutaml::Model::Type::NonNegativeInteger.cast(value)
      {
        "cast" => cast.nil? ? { "nil" => true } : { "value" => cast.to_s },
        "valid" => Lutaml::Model::Type::NonNegativeInteger.valid?(value)
      }
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "string" => begin
      { "cast" => Lutaml::Model::Type::String.cast(value) }
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "symbol" => begin
      cast = Lutaml::Model::Type::Symbol.cast(value)
      serialized = Lutaml::Model::Type::Symbol.serialize(cast)
      {
        "cast" => cast.nil? ? { "nil" => true } : { "name" => cast.to_s },
        "serialize" => serialized.nil? ? nil : serialized.to_s
      }
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "hash" => begin
      cast = Lutaml::Model::Type::Hash.cast(value)
      { "cast" => cast }
    rescue StandardError => e
      { "error" => e.class.name }
    end
  }
end

def producer_hashes
  root = $LOAD_PATH.map { |dir| File.dirname(dir) }
                  .find { |dir| File.exist?(File.join(dir, "lib/lutaml/model/type/boolean.rb")) }
  files = %w[
    lib/lutaml/model/type.rb
    lib/lutaml/model/type/boolean.rb
    lib/lutaml/model/type/decimal.rb
    lib/lutaml/model/type/float.rb
    lib/lutaml/model/type/integer.rb
    lib/lutaml/model/type/non_negative_integer.rb
    lib/lutaml/model/type/positive_integer.rb
    lib/lutaml/model/type/string.rb
    lib/lutaml/model/type/symbol.rb
    lib/lutaml/model/type/hash.rb
    lib/lutaml/model/type/value.rb
    lib/lutaml/json/type/serializers.rb
    lib/lutaml/yaml/type/serializers.rb
    lib/lutaml/toml/type/serializers.rb
    lib/lutaml/xml/type/serializers.rb
    lib/lutaml/hash_format/type/serializers.rb
    lib/lutaml/lml/quoting.rb
    lib/lutaml/lml/format/adapter/standard_adapter.rb
  ]
  files.to_h do |path|
    [path, "sha256:#{Digest::SHA256.file(File.join(root, path)).hexdigest}"]
  end
end

# ---------------------------------------------------------------------------
# Cast / valid? vectors (JSON-neutral inputs)

result = Lutaml::Model::Config.with_adapter(json: :standard, yaml: :standard, toml: :toml_rb) do
cast_inputs = [
  nil, true, false, 0, 1, -1, 2, 1.0, 1.5, -0.0, 0.0,
  "", "0", "1", "2", "08", "0123", " 123 ", "1_0", "1.0", "1.9",
  "1.23e2", "1e30", "1e400", "1.23e400",
  "9999999999999999999999999999999999999999",
  "not an integer", "0x10", "1/2", "1/3", "1_0.5", ".5", "5.", "abc",
  "NaN", "Infinity", "-Infinity", "nan", "TRUE", "t", "yes", "y", "no", "n",
  "f", "false", "off", " true ", "true ", "1.5", "1e309",
  "/^0[0-7]+$/", ":name:", "::", ":", ":::", "plain", "a b",
  {"text" => "hi"}, {"a" => 1}, {"a" => {"text" => "hi"}},
  [["a", 1]], [["a", 1], ["b", 2]], [["a", 1, 2]], ["a"],
  [1, "a", nil], [], {}
]

casts = cast_inputs.map { |input| cast_vector(input) }

rational_objects = [
  [Rational(1, 2), "Rational(1,2)"],
  [Rational(7, 2), "Rational(7,2)"],
  [Rational(1, 3), "Rational(1,3)"]
].map do |value, label|
  {
    "label" => label,
    "string_cast" => Lutaml::Model::Type::String.cast(value),
    "symbol_cast" => Lutaml::Model::Type::Symbol.cast(value).to_s,
    "integer_cast" => begin
      cast = Lutaml::Model::Type::Integer.cast(value)
      cast.nil? ? nil : cast.to_s
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "float_cast" => float_outcome(Lutaml::Model::Type::Float.cast(value)),
    "decimal_cast" => begin
      cast = Lutaml::Model::Type::Decimal.cast(value)
      cast.nil? ? nil : cast.to_s("F")
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "boolean_cast" => begin
      cast = Lutaml::Model::Type::Boolean.cast(value)
      cast == true || cast == false ? cast : { "preserved" => value.to_s }
    end
  }
end

# ---------------------------------------------------------------------------
# Ruby json 3.3.2 Float formatting (fpconv_dtoa) and Float#to_s vectors

boundary_bits = [
  0x0000000000000000, 0x8000000000000000, 0x3ff0000000000000,
  0x3fe0000000000000, 0x3fd5555555555555, 0x3fc0000000000000,
  0x3ee4f8b588e368f1, # 1e-5
  0x3e7ad7f29abcaf48, # 1e-8
  0x3eb0c6f7a0b5ed8d, # 1e-6
  0x3e45798ee2308c3a, # 1e-10
  0x3f1a36e2eb1c432d, # 1e-4
  0x40c3880000000000, # 10000
  0x42d6bcc41e900000, # 1e14
  0x430c6bf526340000, # 1e15
  0x431405fbf79a3b40, # 1.234567890123456e15
  0x4415af1d78b58c40, # 1e20
  0x43e158e460913d00, # 1e19
  0x4341c37937e08000, # 1e16
  0x7fefffffffffffff, 0x0010000000000000, 0x0000000000000001,
  0x8000000000000001, 0x44b52d02c7e14af6, # 1e100
  0x3cd203af9ee75616  # 1e-15
]
rng = Random.new(20_220_001)
float_bits = boundary_bits.map { |bits| [bits, :boundary] } +
             (0...700).map { [rng.rand(1 << 64), :random] }
float_bits = float_bits.reject do |bits, _|
  value = [bits].pack("Q>").unpack1("G")
  value.nan? || value.infinite?
end
float_format = float_bits.map do |bits, _|
  value = [bits].pack("Q>").unpack1("G")
  {
    "bits" => bits.to_s(16).rjust(16, "0"),
    "json" => JSON.generate(value),
    "to_s" => value.to_s
  }
end

# ---------------------------------------------------------------------------
# Shared bundle for the multi-format model cases

bundle = Lutaml::Model::Lml.export_bundle([ScalarParity::Scalars]).to_h

# ---------------------------------------------------------------------------
# Multi-format cases

COLLECTION_XML = "<wholes>7</wholes><positives>3</positives><nonnegs>0</nonnegs>"

json_cases = [
  ["scalar-decimal-nan", %w[type.decimal], '{"decimal":"NaN"}'],
  ["scalar-decimal-infinity", %w[type.decimal], '{"decimal":"Infinity"}'],
  ["scalar-decimal-neg-infinity", %w[type.decimal], '{"decimal":"-Infinity"}'],
  ["scalar-decimal-plus-infinity", %w[type.decimal], '{"decimal":"+Infinity"}'],
  ["scalar-decimal-lowercase-nan", %w[type.decimal], '{"decimal":"nan"}'],
  ["scalar-decimal-rational-spelling", %w[type.decimal], '{"decimal":"1/2"}'],
  ["scalar-integer-binary64-string", %w[type.integer],
   '{"whole":"9999999999999999999999999999999999999999"}'],
  ["scalar-integer-exponent-string", %w[type.integer], '{"whole":"1e30"}'],
  ["scalar-integer-json-bignum", %w[type.integer], '{"whole":9007199254740993}'],
  ["scalar-integer-json-exponent", %w[type.integer], '{"whole":1e30}'],
  ["scalar-integer-binary64-rounding", %w[type.integer],
   '{"whole":"9007199254740993"}'],
  ["scalar-integer-float-domain-invalid", %w[type.integer],
   '{"whole":"1e400"}'],
  ["scalar-integer-collection-casts", %w[type.integer],
   '{"wholes":[7,"0123","1e30"]}'],
  ["scalar-positive-collection-casts", %w[type.positive-integer],
   '{"positives":["3"," 4 "]}'],
  ["scalar-nonneg-collection-casts", %w[type.non-negative-integer],
   '{"nonnegs":["-0","7"]}'],
  ["scalar-positive-collection-domain-invalid", %w[type.positive-integer],
   '{"positives":["0","1"]}'],
  ["scalar-nonneg-collection-domain-invalid", %w[type.non-negative-integer],
   '{"nonnegs":["-1","0"]}'],
  ["scalar-float-overflow-invalid", %w[type.float], '{"ratio":"1e400"}'],
  ["scalar-float-string-to-f-grammar", %w[type.float], '{"ratio":"1_0.5"}'],
  ["scalar-float-string-nan", %w[type.float], '{"ratio":"NaN"}'],
  ["scalar-float-string-infinity", %w[type.float], '{"ratio":"Infinity"}'],
  ["scalar-float-json-format-small", %w[type.float], '{"ratio":1e-5}'],
  ["scalar-float-json-format-large", %w[type.float], '{"ratio":1e20}'],
  ["scalar-float-json-format-mid", %w[type.float],
   '{"ratio":1234567890123456.0}'],
  ["scalar-float-negative-zero-integer", %w[type.float], '{"ratio":-0}'],
  ["scalar-float-negative-zero-float", %w[type.float], '{"ratio":-0.0}'],
  ["scalar-float-bool-invalid", %w[type.float], '{"ratio":true}'],
  ["scalar-string-array-invalid", %w[type.string], '{"text":[1,"a",null]}'],
  ["scalar-symbol-integer-coercion", %w[type.symbol], '{"symbol":123}'],
  ["scalar-symbol-empty-nil", %w[type.symbol], '{"symbol":""}'],
  ["scalar-symbol-bool-coercion", %w[type.symbol], '{"symbol":true}'],
  ["scalar-symbol-colon-edge", %w[type.symbol], '{"symbol":":::"}'],
  ["scalar-hash-text-normalize", %w[type.hash],
   '{"payload":{"a":{"text":"hi"},"b":1}}'],
  ["scalar-hash-root-text-invalid", %w[type.hash],
   '{"payload":{"text":"hi"}}'],
  ["scalar-hash-text-other-keys", %w[type.hash],
   '{"payload":{"text":"hi","x":1}}'],
  ["scalar-hash-elements-plain", %w[type.hash],
   '{"payload":{"elements":{"a":"1"}}}']
]
cases = json_cases.map { |id, features, input| scalar_case(id, :json, features, input) }

yaml_cases = [
  ["scalar-yaml-basic", %w[type.boolean type.integer type.decimal type.float type.hash type.string], <<~YAML],
    text: hi
    flag: true
    whole: 42
    positive: 1
    nonneg: 0
    decimal: '1.5'
    ratio: 1.5
    payload:
      a: 1
      b: nested
    wholes:
    - 7
    - 83
    positives:
    - 3
    - 4
    nonnegs:
    - 0
    - 7
  YAML
  ["scalar-yaml-decimal-nonfinite", %w[type.decimal], "decimal: .nan\n"],
  ["scalar-yaml-decimal-exponent", %w[type.decimal], "decimal: '1e3'\n"],
  ["scalar-yaml-integer-octal", %w[type.integer type.positive-integer type.non-negative-integer],
   "whole: 0123\npositives:\n- '3'\nnonnegs:\n- -0\n"],
  ["scalar-yaml-whole-exponent-string", %w[type.integer],
   "whole: '1e30'\n"],
  ["scalar-yaml-float-small", %w[type.float], "ratio: 1e-5\n"],
  ["scalar-yaml-float-large", %w[type.float], "ratio: 1e20\n"],
  ["scalar-yaml-float-neg-zero-string", %w[type.float], "ratio: '-0'\n"],
  ["scalar-yaml-float-neg-zero-int", %w[type.float], "ratio: -0\n"],
  ["scalar-yaml-boolean-lexical", %w[type.boolean type.string type.integer],
   "flag: yes\ntext: '123'\nwhole: '0123'\npositives: ['3']\n"],
  ["scalar-yaml-hash-normalize", %w[type.hash],
   "payload:\n  a:\n    text: hi\n  b: 1\n"]
]
yaml_cases.each { |id, features, input| cases << scalar_case(id, :yaml, features, input) }

toml_cases = [
  ["scalar-toml-basic", %w[type.boolean type.integer type.float type.string type.symbol type.hash], <<~TOML],
    text = "hi"
    flag = true
    whole = 42
    ratio = 1.5
    symbol = "plain"
    wholes = [7, 83]
    positives = [3]
    nonnegs = [0]
  TOML
  ["scalar-toml-boolean-string", %w[type.boolean type.integer type.float],
   "flag = \"true\"\nwhole = \"0123\"\nratio = \"1.5\"\n"],
  ["scalar-toml-symbol-colon", %w[type.symbol], "symbol = \":wrapped:\"\n"],
  ["scalar-toml-wholes-cast", %w[type.integer], "wholes = [\"7\", \"0123\"]\n"]
]
toml_cases.each { |id, features, input| cases << scalar_case(id, :toml, features, input) }

xml_cases = [
  ["scalar-xml-basic",
   %w[type.boolean type.integer type.decimal type.float type.string type.symbol type.hash],
   "<scalars><text>hi</text><flag>true</flag><whole>42</whole>" \
   "<positive>1</positive><nonneg>0</nonneg><decimal>1.5</decimal>" \
   "<ratio>1.5</ratio><symbol>:plain:</symbol>" \
   "<payload><a>1</a><b>nested</b></payload>#{COLLECTION_XML}</scalars>"],
  ["scalar-xml-ruby-casts",
   %w[type.boolean type.integer type.decimal type.float type.symbol],
   "<scalars><whole>1.9</whole><decimal>1e3</decimal><ratio>abc</ratio>" \
   "<symbol>plain</symbol><flag>TRUE</flag>#{COLLECTION_XML}</scalars>"],
  ["scalar-xml-decimal-nonfinite", %w[type.decimal],
   "<scalars><decimal>NaN</decimal>#{COLLECTION_XML}</scalars>"],
  ["scalar-xml-decimal-plus-infinity", %w[type.decimal],
   "<scalars><decimal>+Infinity</decimal>#{COLLECTION_XML}</scalars>"],
  ["scalar-xml-empty-ratio", %w[type.float],
   "<scalars><ratio></ratio>#{COLLECTION_XML}</scalars>"],
  ["scalar-xml-integer-domain-invalid", %w[type.positive-integer],
   "<scalars><positive>0</positive>#{COLLECTION_XML}</scalars>"],
  ["scalar-xml-integer-float-domain-invalid", %w[type.integer],
   "<scalars><whole>1e400</whole>#{COLLECTION_XML}</scalars>"],
  ["scalar-xml-hash-normalize", %w[type.hash],
   "<scalars><payload><a>1</a>junk<b>nested</b><c>  </c>" \
   "<d><e>x</e></d><f/></payload>#{COLLECTION_XML}</scalars>"],
  ["scalar-xml-hash-empty-root", %w[type.hash],
   "<scalars><payload/>#{COLLECTION_XML}</scalars>"]
]
xml_cases.each { |id, features, input| cases << scalar_case(id, :xml, features, input) }

lml_cases = [
  ["scalar-lml-basic",
   %w[type.boolean type.integer type.decimal type.float type.string type.symbol type.hash],
   <<~LML],
     instance Data {
       text = "hi"
       flag = true
       whole = 42
       decimal = 1.5
       ratio = 1.5
       symbol = "plain"
       payload = instance {
         a = 1
         b = "nested"
       }
       wholes = [
       7,
       83
       ]
       positives = [3]
       nonnegs = [0]
     }
   LML
  ["scalar-lml-decimal-fixed", %w[type.decimal],
   "instance Data {\n  decimal = 1000\n}"],
  ["scalar-lml-float-expansion", %w[type.float],
   "instance Data {\n  ratio = 0.00001\n}"],
  ["scalar-lml-float-large", %w[type.float],
   "instance Data {\n  ratio = 100000000000000000000.0\n}"],
  ["scalar-lml-symbol-bare", %w[type.symbol],
   "instance Data {\n  symbol = \"wrapped\"\n}"],
  ["scalar-lml-integer-bignum", %w[type.integer],
   "instance Data {\n  whole = 1000000000000000019884624838656\n}"]
]
lml_cases.each { |id, features, input| cases << scalar_case(id, :lml, features, input) }

# ---------------------------------------------------------------------------
# Ruby-host boundaries and Ruby XML MappingHash shapes

boundaries = {
  "float_nonfinite" => {
    "json_generate_nan" => begin
      JSON.generate(Float::NAN)
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "json_generate_infinity" => begin
      JSON.generate(Float::INFINITY)
    rescue StandardError => e
      { "error" => e.class.name }
    end,
    "yaml_nan" => ScalarParity::Scalars.new(ratio: Float::NAN).to_yaml,
    "yaml_infinity" => ScalarParity::Scalars.new(ratio: Float::INFINITY).to_yaml,
    "toml_nan" => ScalarParity::Scalars.new(ratio: Float::NAN).to_toml,
    "toml_infinity" => ScalarParity::Scalars.new(ratio: Float::INFINITY).to_toml,
    "xml_nan" => ScalarParity::Scalars.new(ratio: Float::NAN).to_xml,
    "xml_infinity" => ScalarParity::Scalars.new(ratio: Float::INFINITY).to_xml,
    "cast_nan" => float_outcome(Lutaml::Model::Type::Float.cast(Float::NAN)),
    "cast_infinity" => float_outcome(Lutaml::Model::Type::Float.cast(Float::INFINITY))
  },
  "boolean_preserved" => {
    "cast_two_string" => {
      "class" => Lutaml::Model::Type::Boolean.cast("2").class.name,
      "value" => Lutaml::Model::Type::Boolean.cast("2")
    },
    "cast_two_integer" => {
      "class" => Lutaml::Model::Type::Boolean.cast(2).class.name,
      "value" => Lutaml::Model::Type::Boolean.cast(2)
    },
    "serialize_two_string" => Lutaml::Model::Type::Boolean.serialize("2"),
    "serialize_empty_string" => Lutaml::Model::Type::Boolean.serialize(""),
    "json_two_string" => ScalarParity::Scalars.new(flag: "2").to_json,
    "yaml_two_integer" => ScalarParity::Scalars.new(flag: 2).to_yaml
  },
  "float_fpconv_digit_run" => begin
    # Ruby's json 3.3.2 fpconv_dtoa emits a 17-digit digit run for a small
    # class of powers of ten; the shortest round-trip spelling differs but
    # both parse to the same binary64 value.
    [1e23, 1e126, 1e22, 1e24, 1e-23, 1e-126].to_h do |value|
      [
        value.to_s,
        {
          "bits" => [value].pack("G").unpack1("Q>").to_s(16).rjust(16, "0"),
          "ruby_json" => JSON.generate(value),
          "ruby_to_s" => value.to_s
        }
      ]
    end
  end,
  "toml_adapters" => begin
    record = lambda do |adapter, model|
      Lutaml::Model::Config.with_adapter(toml: adapter) do
        begin
          { "output" => model.public_send(:to_toml) }
        rescue StandardError => e
          { "error" => e.class.name, "message" => e.message.to_s[0, 120] }
        end
      end
    end
    {
      "decimal_toml_rb" => record.call(:toml_rb, ScalarParity::Scalars.new(decimal: "1.5")),
      "decimal_teptris" => record.call(:teptris, ScalarParity::Scalars.new(decimal: "1.5")),
      "bignum_toml_rb" => record.call(:toml_rb, ScalarParity::Scalars.new(whole: 10**30)),
      "bignum_teptris" => record.call(:teptris, ScalarParity::Scalars.new(whole: 10**30)),
      "float_small_toml_rb" => record.call(:toml_rb, ScalarParity::Scalars.new(ratio: 1e-5)),
      "float_small_teptris" => record.call(:teptris, ScalarParity::Scalars.new(ratio: 1e-5)),
      "nan_teptris" => record.call(:teptris, ScalarParity::Scalars.new(ratio: Float::NAN))
    }
  end,
  "native_structured" => begin
    inputs = {
      "text_hash" => '{"text":{"a":[1,null]}}',
      "whole_hash" => '{"whole":{"a":1}}',
      "ratio_hash" => '{"ratio":{"a":1}}',
      "symbol_hash" => '{"symbol":{"a":1}}',
      "flag_hash" => '{"flag":{"a":1}}',
      "decimal_hash" => '{"decimal":{"a":1}}',
      "text_array" => '{"text":[1,"a",null]}',
      "flag_array" => '{"flag":[true,false]}',
      "whole_array" => '{"whole":[1,2]}',
      "ratio_array" => '{"ratio":["1.5"]}',
      "symbol_array" => '{"symbol":["a"]}',
      "decimal_array" => '{"decimal":["1.5"]}'
    }
    inputs.to_h do |name, json|
      begin
        model = ScalarParity::Scalars.from_json(json)
        attr = json[/"([a-z]+)"/, 1].to_sym
        value = model.public_send(attr)
        [
          name,
          {
            "class" => value.class.name,
            "inspect" => value.inspect[0, 200],
            "validate" => model.validate.map { |e| e.class.name },
            "json" => begin
              model.to_json
            rescue StandardError => e
              { "error" => e.class.name }
            end
          }
        ]
      rescue StandardError => e
        [name, { "read_error" => e.class.name, "message" => e.message.to_s[0, 120] }]
      end
    end
  end,
  "yaml_symbol" => {
    "to_yaml" => ScalarParity::Scalars.new(symbol: :plain).to_yaml,
    "from_yaml" => ScalarParity::Scalars.from_yaml("symbol: :plain\n").symbol.to_s,
    "json_wire" => ScalarParity::Scalars.new(symbol: :plain).to_json,
    "lml_wire" => ScalarParity::Scalars.new(symbol: :plain).to_lml
  },
  "xml_hash_complex" => begin
    klass = Class.new(Lutaml::Model::Serializable) do
      attribute :payload, :hash
      xml do
        root "m"
        map_element "payload", to: :payload
      end
    end
    shapes = {}
    {
      "attributes_on_leaf" => "<m><payload><a x=\"1\">2</a></payload></m>",
      "attributes_on_root" => "<m><payload a=\"1\" b=\"2\"><c>3</c></payload></m>",
      "repeated_keys" => "<m><payload><a>1</a><a>2</a></payload></m>",
      "text_only_root" => "<m><payload>hello</payload></m>",
      "empty_child" => "<m><payload><a/></payload></m>",
      "mixed_text" => "<m><payload><a>1</a>t<b>2</b></payload></m>",
      "leaf_text" => "<m><payload><a>1</a></payload></m>",
      "nested" => "<m><payload><a><b>1</b></a></payload></m>",
      "whitespace_leaf" => "<m><payload><a>  </a></payload></m>"
    }.each do |name, xml|
      shapes[name] = begin
        model = klass.from_xml(xml)
        { "payload" => model.payload }
      rescue StandardError => e
        { "error" => e.class.name, "message" => e.message.to_s[0, 120] }
      end
    end
    shapes
  end,
  "value_custom" => begin
    decorators = Lutaml::Model::Lml::ValueDeclarations.new(
      {
        ScalarParity::ShoutyString => {
          "base" => "string",
          "facets" => {}
        },
        ScalarParity::Slug => {
          "base" => "string",
          "facets" => {
            "pattern" => "\\A(?:[a-z]+)\\z",
            "min_length" => 2,
            "max_length" => 5
          }
        }
      }
    )
    refusal = begin
      Lutaml::Model::Lml.export_bundle([ScalarParity::ShoutModel])
      "accepted"
    rescue Lutaml::Model::Lml::RejectedError => e
      { "reason" => e.reason.to_s, "detail" => e.detail.to_s }
    end
    declared = begin
      exported = Lutaml::Model::Lml.export_bundle(
        [ScalarParity::ShoutModel, ScalarParity::SlugModel],
        value_declarations: decorators
      ).to_h
      exported["value_types"]
    rescue StandardError => e
      { "error" => e.class.name, "message" => e.message.to_s[0, 200] }
    end
    override = ScalarParity::ShoutModel.from_json('{"name":"quiet"}')
    slug = ScalarParity::SlugModel.from_json('{"slug":"abc"}')
    {
      "export_without_declarations" => refusal,
      "declared_value_types" => declared,
      "custom_cast_result" => override.name,
      "custom_serialize_result" => override.to_json,
      "slug_cast_result" => slug.slug,
      "slug_validate_errors" => slug.validate.map { |e| e.class.name },
      "invalid_slug_errors" => begin
        bad = ScalarParity::SlugModel.from_json('{"slug":"AB"}')
        bad.validate.map { |e| e.class.name }
      rescue StandardError => e
        { "error" => e.class.name }
      end
    }
  end
}

  {
    "schema_version" => 1,
    "generation" => "scalar-parity-v1",
    "source_revision" => RUBY_COMMIT,
    "ruby_release" => RUBY_RELEASE,
    "timezone" => "UTC",
    "producer" => producer_hashes,
    "bundle" => bundle,
    "casts" => casts,
    "rational_objects" => rational_objects,
    "float_format" => float_format,
    "cases" => cases,
    "boundaries" => boundaries
  }
end
puts JSON.pretty_generate(result)

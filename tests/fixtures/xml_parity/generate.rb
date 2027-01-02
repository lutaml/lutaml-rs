#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the Ruby oracle for XML document state and options, raw element
# rules, processing-instruction mappings and namespace-class metadata.
# Usage:
#
#   ruby tests/fixtures/xml_parity/generate.rb /path/to/lutaml
#
# The reference adapter is pinned to Nokogiri (the interpretive lane Ruby's XML
# specs use), recorded in the fixture as "adapter": "nokogiri". Namespace-class
# cases are serialized in prefix mode (`prefix: true`), which is the mode the
# portable wire's explicit `{mode: "uri", prefix: ...}` namespace names.

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-root>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"

Lutaml::Model::Config.xml_adapter_type = :nokogiri

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  ""
end

# -- Namespaces ---------------------------------------------------------------

class ParityFormNs < Lutaml::Xml::Namespace
  uri "http://example.com/ns"
  prefix_default "ex"
  schema_location "http://example.com/ns/ns.xsd"
  element_form_default :qualified
  attribute_form_default :qualified
end

class ParityAttrUnqualNs < Lutaml::Xml::Namespace
  uri "http://example.com/ns"
  prefix_default "ex"
  schema_location "http://example.com/ns/ns.xsd"
  element_form_default :qualified
  attribute_form_default :unqualified
end

class ParityElemUnqualNs < Lutaml::Xml::Namespace
  uri "http://example.com/uns"
  prefix_default "u"
  schema_location "http://example.com/uns/u.xsd"
  element_form_default :unqualified
  attribute_form_default :unqualified
end

class ParitySchemaOnlyNs < Lutaml::Xml::Namespace
  uri "http://example.com/schema"
  prefix_default "sc"
  schema_location "http://example.com/schema/s.xsd"
  element_form_default :qualified
end

class ParityDefaultNs < Lutaml::Xml::Namespace
  uri "http://example.com/default"
  schema_location "http://example.com/default/d.xsd"
end

# -- Models -------------------------------------------------------------------

class Simple
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :value, :integer

  xml do
    element "simple"
    map_element "name", to: :name
    map_element "value", to: :value
  end
end

class RawEl
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :svg_data, :string

  xml do
    element "container"
    map_element "name", to: :name
    map_element "svg", to: :svg_data, raw: :element
  end
end

class RawElCollection
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :fragments, :string, collection: true

  xml do
    element "container"
    map_element "name", to: :name
    map_element "fragment", to: :fragments, raw: :element
  end
end

class RawContent
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :payload, :string

  xml do
    element "container"
    map_element "name", to: :name
    map_element "payload", to: :payload, raw: :content
  end
end

class RawAll
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :rest, :string

  xml do
    element "container"
    map_element "name", to: :name
    map_all to: :rest
  end
end

class RawAllOnly
  include Lutaml::Model::Serialize
  attribute :rest, :string

  xml do
    element "container"
    map_all to: :rest
  end
end

class PiHash
  include Lutaml::Model::Serialize
  attribute :title, :string
  attribute :pi_settings, :hash

  xml do
    element "rfc"
    map_element "title", to: :title
    map_processing_instruction "rfc", to: :pi_settings
  end
end

class PiArray
  include Lutaml::Model::Serialize
  attribute :title, :string
  attribute :rfc_pis, :string, collection: true

  xml do
    element "rfc"
    map_element "title", to: :title
    map_processing_instruction "rfc", to: :rfc_pis
  end
end

class PiMulti
  include Lutaml::Model::Serialize
  attribute :title, :string
  attribute :rfc_pis, :hash
  attribute :xml_pis, :hash

  xml do
    element "doc"
    map_element "title", to: :title
    map_processing_instruction "rfc", to: :rfc_pis
    map_processing_instruction "xml-stylesheet", to: :xml_pis
  end
end

class MixedRaw
  include Lutaml::Model::Serialize
  attribute :name, :string
  attribute :fragments, :string, collection: true

  xml do
    element "container"
    mixed_content
    map_element "name", to: :name
    map_element "fragment", to: :fragments, raw: :element
  end
end

class CdataEl
  include Lutaml::Model::Serialize
  attribute :v, :string

  xml do
    element "p"
    map_element "v", to: :v, cdata: true
  end
end

class NsModel
  include Lutaml::Model::Serialize
  attribute :id, :string
  attribute :child, :string

  xml do
    element "item"
    namespace ParityFormNs
    map_attribute "id", to: :id
    map_element "child", to: :child
  end
end

class NsAttrUnqual
  include Lutaml::Model::Serialize
  attribute :id, :string
  attribute :child, :string

  xml do
    element "item"
    namespace ParityAttrUnqualNs
    map_attribute "id", to: :id
    map_element "child", to: :child
  end
end

class NsElemUnqual
  include Lutaml::Model::Serialize
  attribute :id, :string
  attribute :child, :string

  xml do
    element "item"
    namespace ParityElemUnqualNs
    map_attribute "id", to: :id
    map_element "child", to: :child
  end
end

class NsSchemaOnly
  include Lutaml::Model::Serialize
  attribute :id, :string
  attribute :child, :string

  xml do
    element "item"
    namespace ParitySchemaOnlyNs
    map_attribute "id", to: :id
    map_element "child", to: :child
  end
end

class NsDefault
  include Lutaml::Model::Serialize
  attribute :id, :string
  attribute :child, :string

  xml do
    element "item"
    namespace ParityDefaultNs
    map_attribute "id", to: :id
    map_element "child", to: :child
  end
end

MODELS = {
  "Simple" => Simple,
  "RawEl" => RawEl,
  "RawElCollection" => RawElCollection,
  "RawContent" => RawContent,
  "RawAll" => RawAll,
  "RawAllOnly" => RawAllOnly,
  "PiHash" => PiHash,
  "PiArray" => PiArray,
  "PiMulti" => PiMulti,
  "MixedRaw" => MixedRaw,
  "CdataEl" => CdataEl,
  "NsModel" => NsModel,
  "NsAttrUnqual" => NsAttrUnqual,
  "NsElemUnqual" => NsElemUnqual,
  "NsSchemaOnly" => NsSchemaOnly,
  "NsDefault" => NsDefault,
}.freeze

# Attribute types for the neutral Rust model JSON (integers serialize as
# exact-integer strings in generated Rust models).
MODEL_TYPES = {
  "Simple" => { "name" => :string, "value" => :integer },
  "RawEl" => { "name" => :string, "svg_data" => :string },
  "RawElCollection" => { "name" => :string, "fragments" => :string_list },
  "RawContent" => { "name" => :string, "payload" => :string },
  "RawAll" => { "name" => :string, "rest" => :string },
  "RawAllOnly" => { "rest" => :string },
  "PiHash" => { "title" => :string, "pi_settings" => :hash },
  "PiArray" => { "title" => :string, "rfc_pis" => :string_list },
  "PiMulti" => { "title" => :string, "rfc_pis" => :hash, "xml_pis" => :hash },
  "MixedRaw" => { "name" => :string, "fragments" => :string_list },
  "CdataEl" => { "v" => :string },
  "NsModel" => { "id" => :string, "child" => :string },
  "NsAttrUnqual" => { "id" => :string, "child" => :string },
  "NsElemUnqual" => { "id" => :string, "child" => :string },
  "NsSchemaOnly" => { "id" => :string, "child" => :string },
  "NsDefault" => { "id" => :string, "child" => :string },
}.freeze

def neutral_value(model_name, instance)
  MODEL_TYPES.fetch(model_name).each_with_object({}) do |(attr, type), out|
    value = instance.public_send(attr)
    out[attr] = case type
                when :integer
                  value.nil? ? nil : value.to_s
                when :string_list
                  if value.nil? || (value.empty? && instance.using_default?(attr))
                    nil
                  else
                    value.map(&:to_s)
                  end
                else
                  value
                end
  end
end

def neutral_data(model_name, data)
  MODEL_TYPES.fetch(model_name).each_with_object({}) do |(attr, type), out|
    value = data.key?(attr) ? data[attr] : data[attr.to_sym]
    out[attr] = case type
                when :integer
                  value.nil? ? nil : value.to_s
                when :string_list
                  value.nil? ? nil : value.map(&:to_s)
                else
                  value
                end
  end
end

def residue_entry(entry)
  case entry.kind
  when :comment
    { "kind" => "comment", "text" => entry.text.to_s }
  when :processing_instruction
    { "kind" => "processing_instruction", "target" => entry.name.to_s, "data" => entry.text.to_s }
  else
    raise "unsupported document residue kind #{entry.kind.inspect}"
  end
end

def normalize_state(instance)
  state = {}
  declaration = instance.xml_declaration
  if declaration && declaration[:had_declaration]
    decl = { "version" => declaration[:version] }
    decl["encoding"] = declaration[:encoding] if declaration[:encoding]
    decl["standalone"] = declaration[:standalone] if declaration[:standalone]
    state["declaration"] = decl
  end
  if (doctype = instance.doctype)
    dt = { "name" => doctype[:name] }
    dt["public_id"] = doctype[:public_id] if doctype[:public_id]
    dt["system_id"] = doctype[:system_id] if doctype[:system_id]
    state["doctype"] = dt
  end
  complement = instance.respond_to?(:complement) ? instance.complement : nil
  entries = complement ? complement.document_residue : []
  prolog = entries.select { |entry| entry.location == :before_root }.map { |entry| residue_entry(entry) }
  epilog = entries.select { |entry| entry.location == :after_root }.map { |entry| residue_entry(entry) }
  state["prolog"] = prolog unless prolog.empty?
  state["epilog"] = epilog unless epilog.empty?
  raw_schema = instance.raw_schema_location
  if raw_schema && !raw_schema.empty?
    state["schema_location"] = {
      "prefix" => "xsi",
      "namespace" => "http://www.w3.org/2001/XMLSchema-instance",
      "value" => raw_schema,
    }
  end
  state
end

def ruby_options(options)
  result = {}
  options.each do |key, value|
    case key
    when "declaration"
      result[:declaration] = value == "preserve" ? :preserve : value
    when "encoding"
      result[:encoding] = value
    when "standalone"
      result[:standalone] = value == "preserve" ? :preserve : value
    when "doctype"
      result[:doctype] = value.transform_keys(&:to_sym)
    when "omit_doctype"
      result[:omit_doctype] = value
    when "indent"
      result[:indent] = value
    when "line_ending"
      result[:line_ending] = value
    else
      raise "unknown option #{key.inspect}"
    end
  end
  result
end

def serialize(instance, options, prefix: nil)
  opts = ruby_options(options)
  opts[:prefix] = prefix unless prefix.nil?
  instance.to_xml(**opts)
end

CASES = []
WRITES = []

def add_case(id:, model:, features:, input:, write_options: [], prefix: nil, record_state: false)
  klass = MODELS.fetch(model)
  read_instance = klass.from_xml(input)
  c = {
    "id" => id,
    "feature_ids" => features,
    "model" => model,
    "input" => input,
    "read" => neutral_value(model, read_instance),
  }
  c["state"] = normalize_state(read_instance) if record_state
  write_options.each do |options|
    fresh = klass.from_xml(input)
    c["write"] ||= []
    p = prefix.nil? ? {} : { "prefix" => prefix }
    c["write"] << {
      "options" => options,
      "output" => serialize(fresh, options, prefix: prefix),
    }.merge(p)
  end
  CASES << c
end

def add_write(id:, model:, features:, data:, options: {}, prefix: nil)
  klass = MODELS.fetch(model)
  instance = klass.new(**neutral_data(model, data).transform_keys(&:to_sym))
  WRITES << {
    "id" => id,
    "feature_ids" => features,
    "model" => model,
    "data" => neutral_data(model, data),
    "options" => options,
    "output" => serialize(instance, options, prefix: prefix),
  }.merge(prefix.nil? ? {} : { "prefix" => prefix })
end

DOC = ["format.xml", "xml.document-options"].freeze
RAW = ["format.xml"].freeze
PI = ["format.xml", "xml.processing-instructions"].freeze
NS = ["format.xml", "xml.namespaces"].freeze
CDATA = ["format.xml", "xml.cdata"].freeze
MIXED = ["format.xml", "xml.mixed", "xml.ordered"].freeze

SIMPLE_BODY = "<simple><name>Test</name><value>42</value></simple>"
SIMPLE_INPUTS = {
  "decl-full" => "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n#{SIMPLE_BODY}",
  "decl-v11-iso" => "<?xml version=\"1.1\" encoding=\"ISO-8859-1\"?>\n#{SIMPLE_BODY}",
  "decl-version-only" => "<?xml version=\"1.1\"?>\n#{SIMPLE_BODY}",
  "no-declaration" => SIMPLE_BODY,
  "doctype-minimal" => "<!DOCTYPE simple>\n#{SIMPLE_BODY}",
  "doctype-declaration" => "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE simple>\n#{SIMPLE_BODY}",
  "prolog-comment" => "<!-- before -->\n#{SIMPLE_BODY}",
  "prolog-epilog-comments" => "<!-- before -->\n#{SIMPLE_BODY}\n<!-- after -->\n",
  "prolog-epilog-pis" => "<?pi-top target?>\n#{SIMPLE_BODY}\n<?pi-bottom data?>\n",
  "prolog-epilog-multiple" => "<!-- b1 --><!-- b2 --><?p1 a?><simple><name>T</name></simple><?p2 b?><!-- a1 --><!-- a2 -->",
  "comment-and-pi" => "<!-- c --><?pi x?>\n#{SIMPLE_BODY}\n<!-- d -->\n<?pi2 y?>\n",
}.freeze

SIMPLE_OPTIONS = [
  "default",
  "declaration-true",
  "declaration-false",
  "declaration-preserve",
  "declaration-version",
  "declaration-false-encoding",
  "encoding-utf8",
  "standalone-no",
  "standalone-yes",
  "standalone-preserve",
  "omit-doctype",
].freeze

OPTION_SETS = {
  "default" => {},
  "declaration-true" => { "declaration" => true },
  "declaration-false" => { "declaration" => false },
  "declaration-preserve" => { "declaration" => "preserve" },
  "declaration-version" => { "declaration" => "1.0" },
  "declaration-false-encoding" => { "declaration" => false, "encoding" => "UTF-8" },
  "encoding-utf8" => { "encoding" => "UTF-8" },
  "standalone-no" => { "declaration" => true, "standalone" => false },
  "standalone-yes" => { "declaration" => true, "standalone" => true },
  "standalone-preserve" => { "declaration" => true, "standalone" => "preserve" },
  "omit-doctype" => { "omit_doctype" => true },
  "combined" => {
    "declaration" => true, "encoding" => "UTF-8", "standalone" => "preserve",
    "indent" => 4, "line_ending" => "\r\n"
  },
  "indent0" => { "indent" => 0 },
  "doctype-override-attempt" => { "doctype" => { "name" => "other", "system_id" => "other.dtd" } },
  "declaration-false-omit-doctype" => { "declaration" => false, "omit_doctype" => true },
}.freeze

SIMPLE_INPUTS.each do |name, input|
  options = name == "doctype-declaration" || name == "doctype-minimal" ? SIMPLE_OPTIONS + ["combined"] : SIMPLE_OPTIONS
  add_case(
    id: "document/#{name}",
    model: "Simple",
    features: DOC,
    input: input,
    write_options: options.map { |option| OPTION_SETS.fetch(option) },
    record_state: true,
  )
end
add_case(
  id: "document/prolog-epilog-combined",
  model: "Simple",
  features: DOC,
  input: SIMPLE_INPUTS.fetch("comment-and-pi"),
  write_options: [OPTION_SETS.fetch("combined"), OPTION_SETS.fetch("indent0")],
  record_state: true,
)
add_case(
  id: "document/doctype-override-attempt",
  model: "Simple",
  features: DOC,
  input: SIMPLE_INPUTS.fetch("doctype-minimal"),
  write_options: [OPTION_SETS.fetch("doctype-override-attempt"), OPTION_SETS.fetch("declaration-false-omit-doctype")],
  record_state: true,
)

# -- Raw element rules --------------------------------------------------------

add_case(
  id: "raw/element-namespaced",
  model: "RawEl",
  features: RAW,
  input: '<container><name>n</name><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect x="0" y="0"/></svg></container>',
  write_options: [{}],
)
add_case(
  id: "raw/element-empty",
  model: "RawEl",
  features: RAW,
  input: "<container><name>n</name><svg/></container>",
  write_options: [{}],
)
add_case(
  id: "raw/element-missing",
  model: "RawEl",
  features: RAW,
  input: "<container><name>n</name></container>",
  write_options: [{}],
)
add_case(
  id: "raw/element-whitespace",
  model: "RawEl",
  features: RAW,
  input: "<container><name>n</name><svg>  spaced  text  </svg></container>",
  write_options: [{}],
)
add_case(
  id: "raw/element-open-close-empty",
  model: "RawEl",
  features: RAW,
  input: "<container><svg></svg></container>",
  write_options: [{}],
)
add_case(
  id: "raw/element-collection",
  model: "RawElCollection",
  features: RAW,
  input: '<container><name>n</name><fragment id="1">first</fragment><fragment id="2"><n>second</n></fragment></container>',
  write_options: [{}],
)
add_case(
  id: "raw/content-inner",
  model: "RawContent",
  features: RAW,
  input: "<container><name>n</name><payload>hello <b>bold</b> &amp; text</payload></container>",
  write_options: [{}],
)
add_case(
  id: "raw/content-whitespace",
  model: "RawContent",
  features: RAW,
  input: "<container><payload>  a  <b x='1'/>  c  </payload></container>",
  write_options: [{}],
)
add_case(
  id: "raw/content-empty",
  model: "RawContent",
  features: RAW,
  input: "<container><payload/></container>",
  write_options: [{}],
)
add_case(
  id: "raw/all-scoped",
  model: "RawAll",
  features: RAW,
  input: "<container><name>n</name><payload a='1'>hello <b>x</b></payload></container>",
  write_options: [{}],
)
add_case(
  id: "raw/all-only-mapped",
  model: "RawAll",
  features: RAW,
  input: "<container><name>n</name></container>",
  write_options: [{}],
)
add_case(
  id: "raw/all-one-element",
  model: "RawAll",
  features: RAW,
  input: "<container><name>n</name><x a='1'/><!--c--></container>",
  write_options: [{}],
)
add_case(
  id: "raw/all-only-content",
  model: "RawAllOnly",
  features: RAW,
  input: "<container>hello <b>world</b></container>",
  write_options: [{}],
)
add_case(
  id: "raw/all-only-empty",
  model: "RawAllOnly",
  features: RAW,
  input: "<container/>",
  write_options: [{}],
)

add_write(
  id: "raw/write-element",
  model: "RawEl",
  features: RAW,
  data: { "name" => "n", "svg_data" => '<svg xmlns="http://www.w3.org/2000/svg"><circle r="5"/></svg>' },
)
add_write(
  id: "raw/write-element-plain",
  model: "RawEl",
  features: RAW,
  data: { "name" => "n", "svg_data" => "<svg><rect/></svg>" },
)
add_write(
  id: "raw/write-element-two-fragments",
  model: "RawEl",
  features: RAW,
  data: { "name" => "n", "svg_data" => "<a>1</a><b>2</b>" },
)
add_write(
  id: "raw/write-element-nil",
  model: "RawEl",
  features: RAW,
  data: { "name" => "n", "svg_data" => nil },
)
add_write(
  id: "raw/write-element-empty",
  model: "RawEl",
  features: RAW,
  data: { "name" => "n", "svg_data" => "" },
)
add_write(
  id: "raw/write-element-malformed-text",
  model: "RawEl",
  features: RAW,
  data: { "name" => "n", "svg_data" => "<svg><rect></svg>" },
)
add_write(
  id: "raw/write-collection",
  model: "RawElCollection",
  features: RAW,
  data: { "name" => "n", "fragments" => ['<fragment id="1">first</fragment>', '<fragment id="2"/>'] },
)
add_write(
  id: "raw/write-content",
  model: "RawContent",
  features: RAW,
  data: { "name" => "n", "payload" => "hello <b>bold</b> &amp; text" },
)
add_write(
  id: "raw/write-content-malformed-text",
  model: "RawContent",
  features: RAW,
  data: { "name" => "n", "payload" => "a < b & c" },
)
add_write(
  id: "raw/write-content-multi",
  model: "RawContent",
  features: RAW,
  data: { "name" => "n", "payload" => "<a>1</a><b>2</b>" },
)
add_write(
  id: "raw/write-content-empty",
  model: "RawContent",
  features: RAW,
  data: { "name" => "n", "payload" => "" },
)
add_write(
  id: "raw/write-all-tail",
  model: "RawAll",
  features: RAW,
  data: { "name" => "n", "rest" => "raw <b>content</b>" },
)
add_write(
  id: "raw/write-all-only",
  model: "RawAllOnly",
  features: RAW,
  data: { "rest" => "<a>1</a><b>2</b>" },
)
add_write(
  id: "raw/write-all-empty",
  model: "RawAllOnly",
  features: RAW,
  data: { "rest" => "" },
)

# -- Processing instruction mappings ------------------------------------------

add_case(
  id: "pi/hash-two",
  model: "PiHash",
  features: PI,
  input: "<?rfc strict=\"yes\"?>\n<?rfc compact=\"no\"?>\n<rfc><title>T</title></rfc>",
  write_options: [{}],
)
add_case(
  id: "pi/hash-multiple-pseudo-attributes",
  model: "PiHash",
  features: PI,
  input: "<?rfc toc=\"yes\" oxy-markup=\"no\"?><rfc><title>T</title></rfc>",
  write_options: [{}],
)
add_case(
  id: "pi/hash-single-quoted",
  model: "PiHash",
  features: PI,
  input: "<?rfc strict='yes'?><rfc><title>T</title></rfc>",
  write_options: [{}],
)
add_case(
  id: "pi/hash-no-pi",
  model: "PiHash",
  features: PI,
  input: "<rfc><title>T</title></rfc>",
  write_options: [{}],
)
add_case(
  id: "pi/hash-nonmatching-target",
  model: "PiHash",
  features: PI,
  input: "<?other x=\"1\"?><rfc><title>T</title></rfc>",
  write_options: [{}],
)
add_case(
  id: "pi/hash-no-pseudo-attributes",
  model: "PiHash",
  features: PI,
  input: "<?rfc data?><rfc><title>T</title></rfc>",
  write_options: [{}],
)
add_case(
  id: "pi/hash-comment-and-pi",
  model: "PiHash",
  features: PI,
  input: "<!-- c --><?rfc strict=\"yes\"?><rfc><title>T</title></rfc><!-- after -->",
  write_options: [{}],
)
add_case(
  id: "pi/hash-after-root",
  model: "PiHash",
  features: PI,
  input: "<rfc><title>T</title></rfc><?rfc after=\"yes\"?>",
  write_options: [{}],
)
add_case(
  id: "pi/array-two",
  model: "PiArray",
  features: PI,
  input: "<?rfc strict=\"yes\"?>\n<?rfc compact=\"no\"?>\n<rfc><title>T</title></rfc>",
  write_options: [{}],
)
add_case(
  id: "pi/array-none",
  model: "PiArray",
  features: PI,
  input: "<rfc><title>T</title></rfc>",
  write_options: [{}],
)
add_case(
  id: "pi/multi-targets",
  model: "PiMulti",
  features: PI,
  input: "<?rfc strict=\"yes\"?>\n<?xml-stylesheet href=\"style.xsl\"?>\n<doc><title>Multi</title></doc>",
  write_options: [{}],
)
add_case(
  id: "pi/hash-declaration",
  model: "PiHash",
  features: PI,
  input: "<rfc><title>T</title></rfc>",
  write_options: [{ "declaration" => true }],
)

add_write(
  id: "pi/write-hash",
  model: "PiHash",
  features: PI,
  data: { "title" => "T", "pi_settings" => { "strict" => "yes", "compact" => "yes" } },
)
add_write(
  id: "pi/write-hash-nil-value",
  model: "PiHash",
  features: PI,
  data: { "title" => "T", "pi_settings" => { "strict" => "yes", "compact" => nil } },
)
add_write(
  id: "pi/write-hash-empty",
  model: "PiHash",
  features: PI,
  data: { "title" => "T", "pi_settings" => {} },
)
add_write(
  id: "pi/write-hash-nil",
  model: "PiHash",
  features: PI,
  data: { "title" => "T", "pi_settings" => nil },
)
add_write(
  id: "pi/write-array",
  model: "PiArray",
  features: PI,
  data: { "title" => "T", "rfc_pis" => ['strict="yes"', 'compact="no"'] },
)
add_write(
  id: "pi/write-multi",
  model: "PiMulti",
  features: PI,
  data: { "title" => "M", "rfc_pis" => { "strict" => "yes" }, "xml_pis" => { "href" => "style.xsl" } },
)
add_write(
  id: "pi/write-hash-declaration",
  model: "PiHash",
  features: PI,
  data: { "title" => "T", "pi_settings" => { "strict" => "yes" } },
  options: { "declaration" => true },
)

# -- Mixed content with raw element rules ------------------------------------

add_case(
  id: "mixed/raw-collection",
  model: "MixedRaw",
  features: MIXED,
  input: '<container><name>multi</name><fragment id="1">first</fragment><fragment id="2"><nested>second</nested></fragment></container>',
  write_options: [{}],
)
add_case(
  id: "mixed/raw-collection-text",
  model: "MixedRaw",
  features: MIXED,
  input: '<container>before<name>x</name><fragment id="1">first</fragment>after</container>',
  write_options: [{}],
)

# -- CDATA options ------------------------------------------------------------

add_case(
  id: "cdata/element",
  model: "CdataEl",
  features: CDATA,
  input: "<p><v><![CDATA[a]]></v></p>",
  write_options: [
    {},
    { "declaration" => true },
    { "indent" => 4, "declaration" => true, "line_ending" => "\r\n" },
    { "indent" => 0 },
  ],
)
add_case(
  id: "cdata/element-entities",
  model: "CdataEl",
  features: CDATA,
  input: "<p><v><![CDATA[a & b < c]]></v></p>",
  write_options: [{}],
)
add_write(
  id: "cdata/write-element",
  model: "CdataEl",
  features: CDATA,
  data: { "v" => "a & b < c" },
)
add_write(
  id: "cdata/write-terminator",
  model: "CdataEl",
  features: CDATA,
  data: { "v" => "a]]>b" },
)
add_write(
  id: "cdata/write-declaration",
  model: "CdataEl",
  features: CDATA,
  data: { "v" => "a & b" },
  options: { "declaration" => true, "indent" => 4 },
)

# -- Namespace-class metadata -------------------------------------------------

NS_CASES = {
  "NsModel" => {
    data: { "id" => "1", "child" => "x" },
    input: '<ex:item xmlns:ex="http://example.com/ns" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="http://example.com/ns http://example.com/ns/ns.xsd" ex:id="1"><ex:child>x</ex:child></ex:item>',
    read_state: true,
  },
  "NsAttrUnqual" => {
    data: { "id" => "1", "child" => "x" },
    input: '<ex:item xmlns:ex="http://example.com/ns" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="http://example.com/ns http://example.com/ns/ns.xsd" id="1"><ex:child>x</ex:child></ex:item>',
    read_state: true,
  },
  "NsElemUnqual" => {
    data: { "id" => "1", "child" => "x" },
    input: '<u:item xmlns:u="http://example.com/uns" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="http://example.com/uns http://example.com/uns/u.xsd" id="1"><child>x</child></u:item>',
    read_state: true,
  },
  "NsSchemaOnly" => {
    data: { "id" => "1", "child" => "x" },
    input: '<sc:item xmlns:sc="http://example.com/schema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="http://example.com/schema http://example.com/schema/s.xsd" id="1"><sc:child>x</sc:child></sc:item>',
    read_state: true,
  },
  "NsDefault" => {
    data: { "id" => "1", "child" => "x" },
    input: '<item xmlns="http://example.com/default" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:schemaLocation="http://example.com/default http://example.com/default/d.xsd" id="1"><child>x</child></item>',
    read_state: false,
    prefix: false,
  },
}.freeze

NS_CASES.each do |model, spec|
  prefix = spec.fetch(:prefix, true)
  add_write(
    id: "namespace/write-#{model}",
    model: model,
    features: NS,
    data: spec.fetch(:data),
    prefix: prefix,
  )
  add_case(
    id: "namespace/read-write-#{model}",
    model: model,
    features: NS,
    input: spec.fetch(:input),
    write_options: [{}],
    prefix: prefix,
    record_state: spec.fetch(:read_state),
  )
end

# Namespace model without parsed schemaLocation: metadata emits the hint.
add_case(
  id: "namespace/metadata-schema-location",
  model: "NsModel",
  features: NS,
  input: '<ex:item xmlns:ex="http://example.com/ns" ex:id="1"><ex:child>x</ex:child></ex:item>',
  write_options: [{}],
  prefix: true,
  record_state: true,
)

puts JSON.pretty_generate(
  "generator" => "tests/fixtures/xml_parity/generate.rb",
  "adapter" => "nokogiri",
  "ruby_commit" => RUBY_COMMIT,
  "cases" => CASES,
  "writes" => WRITES,
)

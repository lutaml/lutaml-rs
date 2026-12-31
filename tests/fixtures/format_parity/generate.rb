#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/format_parity/cases.json from the pinned Ruby
# lutaml checkout (baseline e8da9859, lutaml v0.12.73). Usage:
#
#   ruby tests/fixtures/format_parity/generate.rb /path/to/lutaml
#
# The Ruby side pins the adapters the parity corpus uses (standard YAML via
# Psych, toml_rb for TOML). Each case records the Ruby input, the Ruby typed
# expectation where portable, and the exact Ruby output the Rust generated
# codec must match.

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/yaml"
require "lutaml/yamls"
require "lutaml/toml"
require "lutaml/jsonl"

RUBY_COMMIT = begin
  commit = `git -C #{root.shellescape} rev-parse HEAD 2>/dev/null`.strip
  commit.empty? ? ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3") : commit
rescue StandardError
  ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3")
end

module FormatParityFixtures
  class YamlScalars
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :flag, :boolean
    attribute :num, :integer
    attribute :ratio, :float
    attribute :items, :string, collection: true

    yaml do
      map "text", to: :text
      map "flag", to: :flag
      map "num", to: :num
      map "ratio", to: :ratio
      map "items", to: :items
    end

    json do
      map "text", to: :text
      map "flag", to: :flag
      map "num", to: :num
      map "ratio", to: :ratio
      map "items", to: :items
    end
  end

  class YamlEmit
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :items, :string, collection: true
    attribute :meta, :hash

    yaml do
      map "text", to: :text
      map "items", to: :items
      map "meta", to: :meta
    end

    json do
      map "text", to: :text
      map "items", to: :items
      map "meta", to: :meta
    end
  end

  class YamlsRecord
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :mirror, :string
    attribute :flag, :boolean
    attribute :num, :integer

    yaml do
      map "text", to: :text
      map "mirror", to: :mirror
      map "flag", to: :flag
      map "num", to: :num
    end

    json do
      map "text", to: :text
      map "mirror", to: :mirror
      map "flag", to: :flag
      map "num", to: :num
    end
  end

  class TomlRecord
    include Lutaml::Model::Serialize
    attribute :title, :string
    attribute :note, :string
    attribute :count, :integer

    toml do
      map "title", to: :title
      map "note", to: :note
      map "count", to: :count
    end

    json do
      map "title", to: :title
      map "note", to: :note
      map "count", to: :count
    end
  end

  class JsonlRecord
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :num, :integer
    attribute :flag, :boolean

    jsonl do
      map "text", to: :text
      map "num", to: :num
      map "flag", to: :flag
    end

    json do
      map "text", to: :text
      map "num", to: :num
      map "flag", to: :flag
    end
  end

  class JsonOnlyMapping
    include Lutaml::Model::Serialize
    attribute :title, :string

    json do
      map "label", to: :title
    end
  end

  class DivergentHashMapping
    include Lutaml::Model::Serialize
    attribute :title, :string

    hsh do
      map "hlabel", to: :title
    end
  end

  class KeyValueFanout
    include Lutaml::Model::Serialize
    attribute :title, :string

    key_value do
      map "klabel", to: :title
    end
  end

  class KvChild
    include Lutaml::Model::Serialize
    attribute :id, :string
    attribute :name, :string

    key_value do
      map "id", to: :id
      map "name", to: :name
    end
  end

  class KvRecord
    include Lutaml::Model::Serialize
    attribute :title, :string
    attribute :enabled, :boolean
    attribute :items, KvChild, collection: true
    attribute :meta, :hash

    key_value do
      map ["label", "old_label"], to: :title
      map "flag", to: :enabled
      map "items", to: :items, child_mappings: { id: :key, name: [:path, :name] }
      map "extra", to: :meta, render_empty: true
    end
  end

  class KvRoot
    include Lutaml::Model::Serialize
    attribute :entries, KvChild, collection: true

    key_value do
      map "entries", to: :entries, root_mappings: { id: :key, name: :value }
    end
  end

  class XmlHashBox
    include Lutaml::Model::Serialize
    attribute :meta, :hash

    xml do
      element "Box"
      map_element "Preferences", to: :meta
    end

    json do
      map "meta", to: :meta
    end
  end

  module_function

  def neutral(value)
    case value
    when Lutaml::Model::Serializable
      value.class.attributes.keys.to_h { |name| [name.to_s, neutral(value.public_send(name))] }
    when Hash then value.to_h { |key, item| [key.to_s, neutral(item)] }
    when Array then value.map { |item| neutral(item) }
    when BigDecimal then value.to_s("F")
    when Integer then value.to_s
    when Float then value.to_s
    when Symbol then value.to_s
    when Time then value.to_s
    when Date then value.iso8601
    else value
    end
  end

  def yaml_resolution_cases
    inputs = [
      "text: yes\n",
      "text: no\n",
      "text: on\n",
      "text: off\n",
      "text: y\n",
      "text: n\n",
      "text: 1_000\n",
      "text: 012\n",
      "text: 0x1f\n",
      "text: 0o17\n",
      "text: 1:20\n",
      "text: 2024-01-01\n",
      "text: .inf\n",
      "text: .nan\n",
      "text: ~\n",
      "text: \"yes\"\n",
      "flag: yes\n",
      "flag: no\n",
      "flag: on\n",
      "flag: off\n",
      "flag: y\n",
      "flag: n\n",
      "flag: true\n",
      "flag: false\n",
      "num: 1_000\n",
      "num: 012\n",
      "num: 0x1f\n",
      "num: 1:20\n",
      "ratio: 1_000.5\n",
      "ratio: 1:20.5\n",
      "ratio: 1.0e+3\n",
      "items: [a, b]\n",
      "text: a\nitems:\n- x\n- y\n",
    ]
    inputs.map.with_index do |input, index|
      model = YamlScalars.from_yaml(input)
      {
        "id" => "resolution-#{index}",
        "input" => input,
        "expected_data" => neutral(model),
        "expected_output" => model.to_yaml,
      }
    end
  end

  def yaml_emit_cases
    inputs = [
      { "text" => "hello world" },
      { "text" => "has: colon" },
      { "text" => "line1\nline2" },
      { "text" => "line1\nline2\n" },
      { "text" => "héllo wörld" },
      { "text" => "007" },
      { "text" => "yes" },
      { "text" => "y" },
      { "text" => "null" },
      { "text" => "81,2" },
      { "text" => "1_000" },
      { "text" => "true" },
      { "text" => " leading" },
      { "text" => "trailing " },
      { "text" => "#hash" },
      { "text" => "- dash" },
      { "text" => "a - b - c" },
      { "text" => "" },
      { "text" => "line1 \nline2" },
      { "text" => "  indented\nline2" },
      { "text" => "line1\n\nline2" },
      { "text" => ("word " * 29) + "word" },
      { "text" => "has: " + (("word " * 29) + "word") },
      { "text" => "line1\nline2 " + (("word " * 20) + "word") },
      { "text" => "процесс поглощения атмосферными газами электромагнитного излучения" },
      { "items" => ["a", "b"] },
      { "items" => [] },
      { "meta" => { "notifications" => false, "theme" => "dark" } },
      { "meta" => {} },
      { "text" => "a", "items" => ["x", "yes"], "meta" => { "k" => "v" } },
      { "items" => ["", "a"] },
    ]
    inputs.map.with_index do |input, index|
      json = JSON.generate(input)
      model = YamlEmit.from_json(json)
      {
        "id" => "emit-#{index}",
        "input" => json,
        "expected_data" => neutral(model),
        "expected_output" => model.to_yaml,
      }
    end
  end

  def yamls_cases
    adapter = Lutaml::Model::Config.adapter_for(:yamls)
    inputs = [
      "---\ntext: one\nnum: 1\n---\ntext: two\nnum: 2\n",
      "---\ntext: one\n---\n\n---\ntext: two\n---\n",
      "---\ntext: one\nflag: yes\n---\ntext: two\nflag: no\n",
      "---\ntext: &v shared\nmirror: *v\n---\ntext: normal\n",
      "---\n<<: &d\n  text: merged\nflag: true\n---\ntext: one\n",
      "---\ntext: one\nnum: 1\n---\ninvalid yaml: [\n---\ntext: three\nnum: 3\n",
      "text: no-marker\n---\ntext: two\n",
      "---\ntext: 1_000\nnum: 012\n---\nflag: off\n",
    ]
    inputs.map.with_index do |input, index|
      documents = adapter.parse(input)
      records = documents.map { |document| YamlsRecord.from_hash(document) }
      output = adapter.new(records.map(&:to_hash)).to_yamls
      {
        "id" => "stream-#{index}",
        "input" => input,
        "expected_data" => records.map { |record| neutral(record) },
        "expected_output" => output,
      }
    end
  end

  def toml_cases
    inputs = [
      "title = \"a\" # trailing comment\n# full line\ncount = 3\n",
      "title = 'single'\n",
      "title = \"has # hash\"\n",
      "title = \"esc \\\"quote\\\" \\\\ slash\\ttab\"\n",
      "title = \"\"\"multi\nline\"\"\"\n",
      "title = \"\"\n",
      "note = \"line1\\nline2\"\n",
      "title = \"line1\\nline2\"\n",
    ]
    cases = inputs.map.with_index do |input, index|
      model = TomlRecord.from_toml(input)
      {
        "id" => "toml-#{index}",
        "input" => input,
        "expected_data" => neutral(model),
        "expected_output" => model.to_toml,
      }
    end
    cases + [
      {
        "id" => "toml-invalid-escape",
        "input" => "title = \"bad \\^\"\n",
        "expected_error" => { "reason" => "invalid_document" },
      },
    ]
  end

  def jsonl_cases
    adapter = Lutaml::Model::Config.adapter_for(:jsonl)
    inputs = [
      "{\"text\":\"a\",\"num\":1}\n{\"text\":\"b\",\"num\":2}\n",
      "{\"text\":\"a\"}\n\n{\"text\":\"b\"}\n\n\n",
      "{\"text\":\"a\"}\r\n{\"text\":\"b\"}\r\n",
      "{\"text\":\"a\"}\ninvalid json\n{\"text\":\"b\"}\n",
      "{\"text\":\"a\",\"num\":1}",
    ]
    inputs.map.with_index do |input, index|
      documents = adapter.parse(input)
      records = documents.map { |document| JsonlRecord.from_hash(document) }
      output = adapter.new(records.map(&:to_hash)).to_jsonl
      {
        "id" => "jsonl-#{index}",
        "input" => input,
        "expected_data" => records.map { |record| neutral(record) },
        "expected_output" => output,
      }
    end
  end

  def kv_shared_cases
    record_inputs = [
      ["json", '{"old_label":"hi","items":{"a":{"path":{"name":"A"}},"b":{"path":{"name":"B"}}},"extra":{}}'],
      ["yaml", "old_label: hi\nflag: true\nitems:\n  a:\n    path:\n      name: A\n"],
      ["toml", "label = \"hi\"\nflag = true\n[items.a.path]\nname = \"A\"\n"],
    ]
    root_inputs = [
      ["json", '{"a":"A","b":"B"}'],
      ["yaml", "a: A\nb: B\n"],
    ]
    cases = record_inputs.map.with_index do |(format, input), index|
      model = KvRecord.public_send("from_#{format}", input)
      {
        "id" => "kv-record-#{index}",
        "model" => "FormatParityFixtures::KvRecord@default",
        "input_format" => format,
        "input" => input,
        "expected_json" => model.to_json,
        "expected_yaml" => model.to_yaml,
        "expected_toml" => model.to_toml,
        "expected_hash" => JSON.generate(model.to_hash),
      }
    end
    root_inputs.map.with_index do |(format, input), index|
      model = KvRoot.public_send("from_#{format}", input)
      {
        "id" => "kv-root-#{index}",
        "model" => "FormatParityFixtures::KvRoot@default",
        "input_format" => format,
        "input" => input,
        "expected_json" => model.to_json,
        "expected_yaml" => model.to_yaml,
        "expected_hash" => JSON.generate(model.to_hash),
      }
    end + cases
  end

  def xml_hash_cases
    inputs = [
      "<Box><Preferences><notifications>true</notifications><theme>dark</theme></Preferences></Box>",
      "<Box><Preferences><count>3</count></Preferences></Box>",
      "<Box><Preferences/></Box>",
      "<Box/>",
    ]
    inputs.map.with_index do |input, index|
      model = XmlHashBox.from_xml(input)
      {
        "id" => "xml-hash-#{index}",
        "input" => input,
        "expected_output" => model.to_xml,
      }
    end
  end

  def derived_mapping_evidence
    hash_only = begin
      Lutaml::Model::Lml.export_bundle([DivergentHashMapping])
      "accepted"
    rescue Lutaml::Model::Lml::RejectedError => e
      "#{e.reason}: #{e.detail}"
    end
    fanout = begin
      bundle = Lutaml::Model::Lml.export_bundle([KeyValueFanout]).to_h
      bundle["models"].values.first["mappings"].keys
    rescue Lutaml::Model::Lml::RejectedError => e
      "#{e.reason}: #{e.detail}"
    end
    json_only = JsonOnlyMapping.new(title: "t")
    {
      "divergent_hash_mapping_export" => hash_only,
      "key_value_fanout_bundle_formats" => fanout,
      "json_only_hash_output" => JSON.generate(json_only.to_hash),
      "json_only_json_output" => json_only.to_json,
      "json_only_hash_default_key_read" =>
        JSON.generate({ "title" => JsonOnlyMapping.from_hash({ "title" => "x" }).title }),
    }
  end

  def bundle
    roots = [YamlScalars, YamlEmit, YamlsRecord, TomlRecord, JsonlRecord, XmlHashBox, KvRecord, KvRoot]
    Lutaml::Model::Lml.export_bundle(roots).to_h
  end

  def build
    Lutaml::Model::Config.with_adapter(
      json: :standard, yaml: :standard, toml: :toml_rb,
    ) do
      {
        "generator" => "format-parity-v1",
        "ruby_commit" => RUBY_COMMIT,
        "bundle" => bundle,
        "yaml_resolution" => yaml_resolution_cases,
        "yaml_emit" => yaml_emit_cases,
        "yamls" => yamls_cases,
        "toml" => toml_cases,
        "jsonl" => jsonl_cases,
        "xml_hash" => xml_hash_cases,
        "kv_shared" => kv_shared_cases,
        "derived_mapping_evidence" => derived_mapping_evidence,
      }
    end
  end
end

out = File.expand_path("cases.json", __dir__)
File.write(out, JSON.pretty_generate(FormatParityFixtures.build) + "\n")
puts "wrote #{out}"

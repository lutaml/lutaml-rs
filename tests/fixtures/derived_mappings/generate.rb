#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/derived_mappings/cases.json: Ruby runtime and
# bundle oracle for separate Hash (`hsh`), JSONL and YAMLS mappings.
# Ruby's LML v2 exporter refuses divergent derived mappings, so the bundle is
# assembled from Ruby-exported twin projections (the same rules Ruby's exporter
# emits) under the derived format keys the Rust wire accepts.
#
#   ruby tests/fixtures/derived_mappings/generate.rb /path/to/lutaml

require "bigdecimal"
require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/json"
require "lutaml/yaml"
require "lutaml/jsonl"
require "lutaml/yamls"
require "lutaml/hash_format"
require "lutaml/lml"

RUBY_COMMIT = begin
  commit = `git -C #{root.shellescape} rev-parse HEAD 2>/dev/null`.strip
  commit.empty? ? ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3") : commit
rescue StandardError
  ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3")
end

module DerivedFixtures
  # --- runtime classes (behavior oracle) ---------------------------------
  class HashRuntime
    include Lutaml::Model::Serialize
    attribute :title, :string
    attribute :flag, :boolean

    json do
      map "json_title", to: :title
      map "flag", to: :flag
    end

    hsh do
      map "hash_title", to: :title
      map "flag", to: :flag
    end
  end

  class JsonlRuntime
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :num, :integer

    json do
      map "json_text", to: :text
      map "num", to: :num
    end

    jsonl do
      map "jsonl_text", to: :text
      map "num", to: :num
    end
  end

  class JsonlRuntimeView
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :num, :integer

    json do
      map "jsonl_text", to: :text
      map "num", to: :num
    end
  end

  class JsonlDirectory < Lutaml::Model::Collection
    instances :items, JsonlRuntime

    jsonl do
      map_instances to: :items
    end

    json do
      map_instances to: :items
    end
  end

  class JsonlDirectoryView < Lutaml::Model::Collection
    instances :items, JsonlRuntimeView

    jsonl do
      map_instances to: :items
    end

    json do
      map_instances to: :items
    end
  end

  class JsonlDirectorySymmetric < Lutaml::Model::Collection
    instances :items, JsonlRuntime

    json do
      map_instances to: :items
    end
  end

  class YamlsRuntime
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :num, :integer

    yaml do
      map "yaml_text", to: :text
      map "num", to: :num
    end

    yamls do
      map "yamls_text", to: :text
      map "num", to: :num
    end
  end

  class YamlsRuntimeView
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :num, :integer

    yaml do
      map "yamls_text", to: :text
      map "num", to: :num
    end
  end

  # --- export-only classes (bundle spelling oracle) ----------------------
  class HashRecord
    include Lutaml::Model::Serialize
    attribute :title, :string
    attribute :flag, :boolean

    json do
      map "json_title", to: :title
      map "flag", to: :flag
    end
  end

  class HashView
    include Lutaml::Model::Serialize
    attribute :title, :string
    attribute :flag, :boolean

    json do
      map "hash_title", to: :title
      map "flag", to: :flag
    end
  end

  class JsonlRecord
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :num, :integer

    json do
      map "json_text", to: :text
      map "num", to: :num
    end
  end

  class JsonlView
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :num, :integer

    json do
      map "jsonl_text", to: :text
      map "num", to: :num
    end
  end

  class YamlsRecord
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :num, :integer

    yaml do
      map "yaml_text", to: :text
      map "num", to: :num
    end
  end

  class YamlsView
    include Lutaml::Model::Serialize
    attribute :text, :string
    attribute :num, :integer

    yaml do
      map "yamls_text", to: :text
      map "num", to: :num
    end
  end

  module_function

  def neutral(value)
    case value
    when Lutaml::Model::Serialize
      value.class.attributes.keys.to_h { |name| [name.to_s, neutral(value.public_send(name))] }
    when Array then value.map { |item| neutral(item) }
    when Hash then value.to_h { |key, item| [key.to_s, neutral(item)] }
    when BigDecimal then value.to_s("F")
    when Integer then value.to_s
    else value
    end
  end

  def hash_cases
    created = HashRuntime.new(title: "x", flag: true)
    from_hash = HashRuntime.from_hash({ "hash_title" => "y", "flag" => false })
    from_json_key = HashRuntime.from_hash({ "json_title" => "z" })
    {
      "to_hash" => created.to_hash,
      "from_hash" => neutral(from_hash),
      "from_hash_json_key" => neutral(from_json_key),
      "to_json" => created.to_json,
      "as_hash" => HashRuntime.as_hash(created),
    }
  end

  def jsonl_cases
    input = <<~JSONL
      {"jsonl_text":"a","num":1}
      {"jsonl_text":"c","num":3}
    JSONL
    directory = JsonlDirectory.from_jsonl(input)
    parsed = neutral(directory.items)
    ruby_emit = directory.to_jsonl
    view = JsonlDirectoryView.from_jsonl(input)
    symmetric_emit = view.to_jsonl
    {
      "input" => input,
      "parsed" => parsed,
      "ruby_emit" => ruby_emit,
      "symmetric_emit" => symmetric_emit,
      "ruby_emit_mapping" => ruby_emit.include?("json_text") ? "json" : "jsonl",
    }
  end

  def yamls_cases
    input = "---\nyamls_text: a\nnum: 1\n---\nyamls_text: b\nnum: 2\n"
    parsed = YamlsRuntime.from_yamls(input)
    view_items = parsed.map { |item| YamlsRuntimeView.new(text: item.text, num: item.num) }
    {
      "input" => input,
      "parsed" => neutral(parsed),
      "ruby_as_yamls" => YamlsRuntime.as_yamls(parsed.first),
      "symmetric_as_yamls" => YamlsRuntimeView.as_yamls(view_items.first),
      "symmetric_yaml_documents" => view_items.map(&:to_yaml),
      "ruby_yaml_documents" => parsed.map(&:to_yaml),
      "symmetric_stream" => view_items.map(&:to_yaml).join.sub(/\n\z/, ""),
    }
  end

  def derive_bundle
    base = Lutaml::Model::Lml.export_bundle([HashRecord]).to_h
    views = {
      "hash" => [HashView, "HashView@default"],
      "jsonl" => [JsonlView, "JsonlView@default"],
      "yamls" => [YamlsView, "YamlsView@default"],
    }
    # Build one bundle model at a time from its base export, then attach the
    # twin-projected derived mapping.
    models = {}
    roots = []
    [
      ["HashRecord", HashRecord, HashView, "hash", "json"],
      ["JsonlRecord", JsonlRecord, JsonlView, "jsonl", "json"],
      ["YamlsRecord", YamlsRecord, YamlsView, "yamls", "yaml"],
    ].each do |name, klass, view_klass, derived_key, twin_key|
      exported = Lutaml::Model::Lml.export_bundle([klass]).to_h
      id = "#{klass.name}@default"
      model = JSON.parse(JSON.generate(exported["models"].fetch(id)))
      view_exported = Lutaml::Model::Lml.export_bundle([view_klass]).to_h
      view_id = "#{view_klass.name}@default"
      view_mapping = JSON.parse(JSON.generate(view_exported["models"].fetch(view_id)))["mappings"][twin_key]
      model["mappings"][derived_key] = view_mapping
      models[id] = model
      roots << id
    end
    {
      "lml_bundle" => 1,
      "roots" => roots,
      "models" => models,
      "value_types" => {},
      "capabilities" => %w[hash json jsonl toml yaml yamls],
    }
  end

  def build
    {
      "generator" => "derived-mappings-v1",
      "ruby_commit" => RUBY_COMMIT,
      "bundle" => derive_bundle,
      "hash" => hash_cases,
      "jsonl" => jsonl_cases,
      "yamls" => yamls_cases,
      "ruby_exporter" => {
        "divergent_hash_mapping" => reject_reason(DerivedFixtures::HashRuntime),
      },
    }
  end

  def reject_reason(klass)
    Lutaml::Model::Lml.export_bundle([klass])
    "accepted"
  rescue Lutaml::Model::Lml::RejectedError => e
    "#{e.reason}: #{e.detail}"
  end
end

out = File.expand_path("cases.json", __dir__)
File.write(out, JSON.pretty_generate(DerivedFixtures.build) + "\n")
puts "wrote #{out}"

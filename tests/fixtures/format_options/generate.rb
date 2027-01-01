#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/format_options/cases.json: Ruby option behavior for
# Hash/TOML (options ignored), YAML Psych representation options (standard
# adapter), host-local YAML timestamp casting and non-finite YAML float
# fields. Usage:
#
#   ruby tests/fixtures/format_options/generate.rb /path/to/lutaml

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/json"
require "lutaml/yaml"
require "lutaml/toml"
require "lutaml/hash_format"

RUBY_COMMIT = begin
  commit = `git -C #{root.shellescape} rev-parse HEAD 2>/dev/null`.strip
  commit.empty? ? ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3") : commit
rescue StandardError
  ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3")
end

module FormatOptionsFixtures
  class OptionsRecord
    include Lutaml::Model::Serialize
    attribute :title, :string
    attribute :meta, :hash

    yaml do
      map "title", to: :title
      map "meta", to: :meta
    end

    toml do
      map "title", to: :title
    end

    json do
      map "title", to: :title
      map "meta", to: :meta
    end

    hsh do
      map "hash_title", to: :title
      map "meta", to: :meta
    end
  end

  class ScalarRecord
    include Lutaml::Model::Serialize
    attribute :at, :time
    attribute :ratio, :float

    yaml do
      map "at", to: :at
      map "ratio", to: :ratio
    end
  end

  module_function

  def build
    Lutaml::Model::Config.with_adapter(
      json: :standard, yaml: :standard, toml: :toml_rb,
    ) do
      build_with_standard_adapters
    end
  end

  def build_with_standard_adapters
    record = OptionsRecord.new(
      title: "a very long title " * 5,
      meta: { "nested" => { "k" => "v" }, "list" => [{ "x" => 1 }] },
    )
    yaml_cases = {
      "default" => record.to_yaml,
      "indentation" => record.to_yaml(indentation: 4),
      "line_width" => record.to_yaml(line_width: 20),
      "canonical" => record.to_yaml(canonical: true),
      "header" => record.to_yaml(header: true),
      "pinned_meta" => { "meta" => record.meta },
    }
    previous_tz = ENV["TZ"]
    ENV["TZ"] = "Asia/Singapore"
    local = ScalarRecord.from_yaml("at: 2024-01-01 12:00:00\nratio: 1.5\n")
    host_local = {
      "input" => "at: 2024-01-01 12:00:00\nratio: 1.5\n",
      "tz" => "Asia/Singapore",
      "at" => local.at.iso8601,
      "yaml" => local.to_yaml,
    }
    ENV["TZ"] = previous_tz

    nonfinite = %w[.inf -.inf .nan].to_h do |token|
      model = ScalarRecord.from_yaml("ratio: #{token}\n")
      [token, { "ratio" => model.ratio.to_s, "yaml" => model.to_yaml }]
    end

    {
      "generator" => "format-options-v1",
      "ruby_commit" => RUBY_COMMIT,
      "hash" => {
        "to_hash" => record.to_hash,
        "to_hash_with_options" => record.to_hash(pretty: true, some_unknown: 1),
        "to_json" => record.to_json,
      },
      "toml" => {
        "to_toml" => record.to_toml,
        "to_toml_with_options" => record.to_toml(pretty: true, indent: "  "),
      },
      "yaml" => yaml_cases,
      "host_local_timestamp" => host_local,
      "nonfinite_float" => nonfinite,
    }
  end
end

out = File.expand_path("cases.json", __dir__)
File.write(out, JSON.pretty_generate(FormatOptionsFixtures.build) + "\n")
puts "wrote #{out}"

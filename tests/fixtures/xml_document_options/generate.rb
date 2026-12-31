#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the Ruby oracle for XML document options.
# Usage:
#
#   bundle exec ruby tests/fixtures/xml_document_options/generate.rb /path/to/lutaml

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-root>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  ""
end

class OptChild
  include Lutaml::Model::Serialize
  attribute :label, :string

  xml do
    element "child"
    map_element "label", to: :label
  end
end

class OptDoc
  include Lutaml::Model::Serialize
  attribute :id, :string
  attribute :title, :string
  attribute :body, :string
  attribute :child, OptChild

  xml do
    element "doc"
    map_attribute "id", to: :id
    map_element "title", to: :title
    map_element "body", to: :body
    map_element "child", to: :child
  end
end

DATA = {
  id: "7",
  title: "Hello & <world>",
  body: "café & <text>",
  child: OptChild.new(label: "inner"),
}.freeze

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
    end
  end
  result
end

CASES = [
  ["default", {}],
  ["declaration_true", { "declaration" => true }],
  ["declaration_false", { "declaration" => false }],
  ["declaration_version", { "declaration" => "1.1", "encoding" => "UTF-8" }],
  ["declaration_preserve", { "declaration" => "preserve" }],
  ["encoding_only", { "encoding" => "UTF-8" }],
  ["encoding_iso", { "encoding" => "ISO-8859-1" }],
  ["declaration_iso", { "declaration" => true, "encoding" => "ISO-8859-1" }],
  ["declaration_false_encoding", { "declaration" => false, "encoding" => "UTF-8" }],
  ["preserve_encoding", { "declaration" => "preserve", "encoding" => "UTF-8" }],
  ["standalone_yes", { "declaration" => true, "standalone" => true }],
  ["standalone_no", { "declaration" => true, "standalone" => false }],
  ["standalone_text", { "declaration" => true, "standalone" => "yes" }],
  ["standalone_without_declaration", { "declaration" => false, "standalone" => "yes" }],
  ["doctype_name", { "doctype" => { "name" => "doc" } }],
  ["doctype_public", { "doctype" => { "name" => "doc", "public_id" => "-//X//Y", "system_id" => "doc.dtd" } }],
  ["doctype_system", { "doctype" => { "name" => "doc", "system_id" => "doc.dtd" } }],
  ["doctype_declaration", { "doctype" => { "name" => "doc" }, "declaration" => true }],
  ["omit_doctype", { "doctype" => { "name" => "doc" }, "omit_doctype" => true }],
  ["indent0", { "indent" => 0 }],
  ["indent1", { "indent" => 1 }],
  ["indent4", { "indent" => 4 }],
  ["indent0_declaration", { "indent" => 0, "declaration" => true }],
  ["line_ending_crlf", { "line_ending" => "\r\n" }],
  ["line_ending_crlf_declaration", { "line_ending" => "\r\n", "declaration" => true }],
  ["combined", {
    "declaration" => true, "encoding" => "UTF-8", "standalone" => true,
    "doctype" => { "name" => "doc", "system_id" => "doc.dtd" }, "indent" => 4,
  }],
].freeze

document = OptDoc.new(**DATA)
cases = CASES.map do |name, options|
  {
    "name" => name,
    "options" => options,
    "output" => document.to_xml(**ruby_options(options)),
  }
rescue StandardError => e
  {
    "name" => name,
    "options" => options,
    "error" => "#{e.class}: #{e.message}",
  }
end

puts JSON.pretty_generate(
  "generator" => "tests/fixtures/xml_document_options/generate.rb",
  "ruby_commit" => RUBY_COMMIT,
  "data" => {
    "id" => DATA[:id],
    "title" => DATA[:title],
    "body" => DATA[:body],
    "child" => { "label" => DATA[:child].label },
  },
  "cases" => cases,
)

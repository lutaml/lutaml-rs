#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the sequence positional-order parity fixture from a Ruby lutaml
# checkout. Usage:
#
#   ruby tests/fixtures/sequence_parity/generate.rb /path/to/lutaml
#
# The bundle is the Ruby v2 LML projection of a model with a flat XML
# sequence, an optional scalar, an unbounded collection and a nested choice.
# Cases record the Ruby read/write outcome (or the validation error message
# `IncorrectSequenceError` / choice bound errors produce).

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  "unknown"
end

module SequenceParity
  class Doc < Lutaml::Model::Serializable
    attribute :title, :string, required: true
    attribute :note, :string
    attribute :items, :string, collection: 0..Float::INFINITY
    attribute :meta, :string
    attribute :a, :string
    attribute :b, :string

    xml do
      element "Doc"
      sequence do
        map_element :title, to: :title
        map_element :note, to: :note
        map_element :items, to: :items
        map_element :meta, to: :meta
        choice(min: 0, max: 1) do
          map_element :a, to: :a
          map_element :b, to: :b
        end
      end
    end

    key_value do
      map "title", to: :title
      map "note", to: :note
      map "items", to: :items
      map "meta", to: :meta
      map "a", to: :a
      map "b", to: :b
    end
  end
end

namespace = Module.new
Object.const_set(:SequenceParity, namespace) unless Object.const_defined?(:SequenceParity)
namespace.const_set(:Doc, SequenceParity::Doc) unless namespace.const_defined?(:Doc)

projector = Lutaml::Model::Lml::Exporter.graph_projector
bundle = Lutaml::Model::Lml::GraphExporter.export(
  [SequenceParity::Doc], projector: projector,
)
bundle_hash = bundle.to_h
bundle_hash = {"lml_bundle" => 1, "roots" => bundle.roots}.merge(bundle_hash)
File.write(File.join(__dir__, "bundle.json"), JSON.pretty_generate(bundle_hash) + "\n")

def normalized(xml)
  xml.gsub(/\s+/, "")
end

inputs = {
  "ok-full" => "<Doc><title>t</title><note>n</note><items>i1</items><items>i2</items><meta>m</meta><a>x</a></Doc>",
  "optional-skip" => "<Doc><title>t</title><meta>m</meta></Doc>",
  "optional-skip-items" => "<Doc><title>t</title><items>i</items><a>x</a></Doc>",
  "out-of-order" => "<Doc><meta>m</meta><title>t</title></Doc>",
  "unknown-middle" => "<Doc><title>t</title><bogus>x</bogus><meta>m</meta></Doc>",
  "choice-second" => "<Doc><title>t</title><b>y</b></Doc>",
  "choice-both" => "<Doc><title>t</title><a>x</a><b>y</b></Doc>",
  "missing-title" => "<Doc><note>n</note></Doc>",
}

cases = inputs.map do |id, xml|
  model = SequenceParity::Doc.from_xml(xml)
  begin
    model.validate!
    {
      "id" => id,
      "xml" => xml,
      "status" => "ok",
      "output" => normalized(model.to_xml),
    }
  rescue => e
    messages = e.respond_to?(:error_messages) ? e.error_messages : [e.message]
    expect = messages.find { |m| m.include?("does not match the expected sequence order") || m.include?("exceeds the upper bound") } || messages.first
    {
      "id" => id,
      "xml" => xml,
      "status" => "error",
      "error_class" => e.class.name,
      "error" => expect,
      "error_messages" => messages,
    }
  end
end

File.write(
  File.join(__dir__, "cases.json"),
  JSON.pretty_generate(
    {
      "source" => "Ruby baseline sequence positional-order probe (sequence_spec shapes)",
      "ruby_commit" => RUBY_COMMIT,
      "cases" => cases,
    },
  ) + "\n",
)
puts "wrote sequence_parity fixtures"

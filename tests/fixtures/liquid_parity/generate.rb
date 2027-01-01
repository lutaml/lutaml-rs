#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the Ruby oracle for the portable Liquid drop projection and
# indexed-access subset (Ruby `lib/lutaml/model/liquefiable.rb`,
# `lib/lutaml/model/liquid/indexed_access.rb`, and
# `spec/lutaml/model/liquid_compatibility_spec.rb`).
#
# Usage:
#
#   bundle exec ruby tests/fixtures/liquid_parity/generate.rb /path/to/lutaml

require "json"
require "pathname"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-root>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "liquid"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  ""
end

module LiquidParityFixtures
  class Widget < Lutaml::Model::Serializable
    attribute :label, :string
    attribute :count, :integer
  end

  class Detail < Lutaml::Model::Serializable
    attribute :color, :string
  end

  class Container < Lutaml::Model::Serializable
    attribute :title, :string
    attribute :detail, Detail
  end

  class Item < Lutaml::Model::Serializable
    attribute :name, :string
  end

  class ItemContainer < Lutaml::Model::Serializable
    attribute :items, Item, collection: true
  end

  class MappedWidget < Lutaml::Model::Serializable
    attribute :path, :string
    attribute :source, :string

    liquid do
      map "full_path", to: :path
    end
  end

  class IndexedItem < Lutaml::Model::Serializable
    attribute :name, :string
    attribute :value, :string
  end

  class ItemCollection < Lutaml::Model::Serializable
    include Lutaml::Model::Liquid::IndexedAccess

    attribute :items, IndexedItem, collection: true

    def [](key)
      case key
      when Integer then items[key]
      when String then items.find { |item| item.name == key }
      end
    end
  end
end

def project_value(value)
  case value
  when nil then nil
  when Array then value.map { |item| project_value(item) }
  when Liquid::Drop then project_drop(value)
  else value
  end
end

def project_drop(drop)
  object = drop.instance_variable_get(:@object)
  attributes = if object.class.respond_to?(:attributes)
                 object.class.attributes.keys
               else
                 []
               end
  result = attributes.to_h do |attribute|
    [attribute.to_s, project_value(drop.public_send(attribute))]
  end
  mappings = object.class.liquid_mappings
  if mappings
    mappings.mappings.each_key do |key|
      result[key.to_s] = project_value(drop.public_send(key))
    end
  end
  result
end

def value_or_nil(value)
  case value
  when nil then nil
  when Array then value.map { |item| item.is_a?(Liquid::Drop) ? project_drop(item) : value_or_nil(item) }
  when Liquid::Drop then project_drop(value)
  else value
  end
end

def capture
  { "value" => yield }
rescue StandardError => e
  { "error" => { "class" => e.class.name, "message" => e.message } }
end

def drop_case(name, instance, bracket_keys: [])
  drop = instance.to_liquid
  {
    "name" => name,
    "drop" => project_drop(drop),
    "brackets" => bracket_keys.map do |key|
      { "key" => key, "result" => capture { value_or_nil(drop[key]) } }
    end,
  }
end

def model_data(instance)
  instance.class.attributes.each_key.to_h do |attribute|
    value = instance.public_send(attribute)
    [attribute.to_s, case value
                     when Lutaml::Model::Serializable then model_data(value)
                     when Array then value.map { |item| item.is_a?(Lutaml::Model::Serializable) ? model_data(item) : item }
                     else value
                     end]
  end
end

cases = [
  drop_case("widget", LiquidParityFixtures::Widget.new(label: "Sprocket", count: 3),
            bracket_keys: ["label", "missing", "count"]),
  drop_case("widget_absent", LiquidParityFixtures::Widget.new,
            bracket_keys: ["label", "missing"]),
  drop_case("container_with_detail",
            LiquidParityFixtures::Container.new(
              title: "Box",
              detail: LiquidParityFixtures::Detail.new(color: "blue"),
            ),
            bracket_keys: ["title", "detail"]),
  drop_case("item_container",
            LiquidParityFixtures::ItemContainer.new(
              items: [
                LiquidParityFixtures::Item.new(name: "Alpha"),
                LiquidParityFixtures::Item.new(name: "Beta"),
              ],
            ),
            bracket_keys: ["items", "missing"]),
  drop_case("mapped_widget",
            LiquidParityFixtures::MappedWidget.new(path: "index.xml", source: "Hello"),
            bracket_keys: ["full_path", "path", "missing"]),
  drop_case("indexed_collection",
            LiquidParityFixtures::ItemCollection.new(
              items: [
                LiquidParityFixtures::IndexedItem.new(name: "alpha", value: "A"),
                LiquidParityFixtures::IndexedItem.new(name: "beta", value: "B"),
                LiquidParityFixtures::IndexedItem.new(name: "gamma", value: "C"),
              ],
            ),
            bracket_keys: ["alpha", "beta", "nonexistent", 0, 2, 99, -1]),
]

payload = {  "generator" => "tests/fixtures/liquid_parity/generate.rb",
  "ruby_commit" => RUBY_COMMIT,
  "cases" => cases,
  "raw_specs" => {
    "widget" => model_data(LiquidParityFixtures::Widget.new(label: "Sprocket", count: 3)),
    "widget_absent" => model_data(LiquidParityFixtures::Widget.new),
    "container" => model_data(
      LiquidParityFixtures::Container.new(
        title: "Box",
        detail: LiquidParityFixtures::Detail.new(color: "blue"),
      ),
    ),
    "item_container" => model_data(
      LiquidParityFixtures::ItemContainer.new(
        items: [
          LiquidParityFixtures::Item.new(name: "Alpha"),
          LiquidParityFixtures::Item.new(name: "Beta"),
        ],
      ),
    ),
    "mapped_widget" => model_data(
      LiquidParityFixtures::MappedWidget.new(path: "index.xml", source: "Hello"),
    ),
    "indexed_collection" => model_data(
      LiquidParityFixtures::ItemCollection.new(
        items: [
          LiquidParityFixtures::IndexedItem.new(name: "alpha", value: "A"),
          LiquidParityFixtures::IndexedItem.new(name: "beta", value: "B"),
          LiquidParityFixtures::IndexedItem.new(name: "gamma", value: "C"),
        ],
      ),
    ),
  },
}

output = Pathname.new(__dir__).join("cases.json")
output.write("#{JSON.pretty_generate(payload)}\n")
puts "wrote #{output} (#{cases.length} cases)"

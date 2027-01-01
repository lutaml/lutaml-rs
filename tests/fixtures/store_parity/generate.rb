#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the Ruby oracle for the portable Lutaml::Store subset (protocol
# digest, storage keys, integrity, predicates and queries).
#
# Usage:
#
#   bundle exec ruby tests/fixtures/store_parity/generate.rb /path/to/lutaml

require "json"
require "pathname"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-root>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/store"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  ""
end

module StoreParityFixtures
  class Item < Lutaml::Model::Serializable
    attribute :id, :string
    attribute :name, :string
    attribute :status, :string
    attribute :year, :integer
    attribute :score, :float

    key_value do
      map :id, to: :id
      map :name, to: :name
      map :status, to: :status
      map :year, to: :year
      map :score, to: :score
    end
  end
end

def storage_keys
  ["Item:abc", "a::b:c:d", "nocolon", ":leading", "Class:", "::OnlyClass", "Item:key:with:colons"].map do |input|
    key = Lutaml::Store::StorageKey.parse(input)
    { "input" => input, "class_name" => key.class_name, "key_value" => key.key_value, "to_s" => key.to_s }
  end
end

DIGEST_VALUES = [
  "RFC 8446",
  "",
  nil,
  42,
  true,
  [1, "x", nil, { "b" => 2, "a" => 1 }],
  { "z" => [3, 2, 1], "a" => "text", "n" => { "y" => 1, "b" => 2 } },
]

def digests
  DIGEST_VALUES.map do |value|
    canonical = Lutaml::Store::Protocol.canonical_bytes(value)
    canonical = canonical.dup.force_encoding("UTF-8")
    { "value" => value, "canonical" => canonical, "digest" => Lutaml::Store::Protocol.digest(value) }
  end
end

def integrity
  data = "hello world"
  checksums = %w[md5 sha1 sha256 sha512].to_h do |algorithm|
    [algorithm, Lutaml::Store::Integrity.calculate_checksum(data, algorithm)]
  end
  repairs = [
    ["{\"a\": 1", nil],
    ["[1, 2", nil],
    ["ab\u0000cd", nil],
    ["broken", "backup"],
    ["data", "backup"],
  ].map do |corrupted, backup|
    {
      "corrupted" => corrupted,
      "backup" => backup,
      "result" => Lutaml::Store::Integrity.repair_data(corrupted, backup),
    }
  end
  validity = ["hello", "", "with\u0000null", "é"].map do |input|
    { "input" => input, "valid" => Lutaml::Store::Integrity.valid_data?(input) }
  end
  { "data" => data, "checksums" => checksums, "repairs" => repairs, "validity" => validity }
end

PREDICATE_TARGETS = [
  { "status" => "published", "year" => 2023, "score" => 95.0, "name" => "ISO 9001" },
  { "status" => "draft", "year" => 2019, "score" => 70.0, "name" => "IEC 60068" },
  { "status" => "draft" },
  { "status" => nil, "year" => nil, "score" => nil, "name" => nil },
]

PREDICATE_SPECS = [
  { "kind" => "equal", "field" => "status", "value" => "published" },
  { "kind" => "not_equal", "field" => "status", "value" => "published" },
  { "kind" => "greater_than", "field" => "year", "value" => 2020 },
  { "kind" => "less_than", "field" => "year", "value" => 2020 },
  { "kind" => "greater_than_or_equal", "field" => "year", "value" => 2023 },
  { "kind" => "less_than_or_equal", "field" => "year", "value" => 2019 },
  { "kind" => "between", "field" => "year", "min" => 2020, "max" => 2024 },
  { "kind" => "not_between", "field" => "year", "min" => 2020, "max" => 2024 },
  { "kind" => "in", "field" => "status", "values" => ["draft", "archived"] },
  { "kind" => "not_in", "field" => "status", "values" => ["draft", "archived"] },
  { "kind" => "matches", "field" => "name", "pattern" => "ISO" },
  { "kind" => "not_matches", "field" => "name", "pattern" => "ISO" },
  { "kind" => "nil", "field" => "year" },
  { "kind" => "not_nil", "field" => "year" },
]

def build_predicate(spec)
  field = spec.fetch("field")
  case spec.fetch("kind")
  when "equal" then Lutaml::Store::Predicate::Equal.new(field, spec["value"])
  when "not_equal" then Lutaml::Store::Predicate::NotEqual.new(field, spec["value"])
  when "greater_than" then Lutaml::Store::Predicate::GreaterThan.new(field, spec["value"])
  when "less_than" then Lutaml::Store::Predicate::LessThan.new(field, spec["value"])
  when "greater_than_or_equal" then Lutaml::Store::Predicate::GreaterThanOrEqual.new(field, spec["value"])
  when "less_than_or_equal" then Lutaml::Store::Predicate::LessThanOrEqual.new(field, spec["value"])
  when "between" then Lutaml::Store::Predicate::Between.new(field, spec["min"]..spec["max"])
  when "not_between" then Lutaml::Store::Predicate::NotBetween.new(field, spec["min"]..spec["max"])
  when "in" then Lutaml::Store::Predicate::In.new(field, spec["values"])
  when "not_in" then Lutaml::Store::Predicate::NotIn.new(field, spec["values"])
  when "matches" then Lutaml::Store::Predicate::Matches.new(field, Regexp.new(spec["pattern"]))
  when "not_matches" then Lutaml::Store::Predicate::NotMatches.new(field, Regexp.new(spec["pattern"]))
  when "nil" then Lutaml::Store::Predicate::Nil.new(field)
  when "not_nil" then Lutaml::Store::Predicate::NotNil.new(field)
  else raise "unknown predicate kind #{spec}"
  end
end

def predicates
  PREDICATE_SPECS.map do |spec|
    predicate = build_predicate(spec)
    negated = predicate.negate
    {
      "spec" => spec,
      "matches" => PREDICATE_TARGETS.map { |target| predicate.match?(target) },
      "negated_matches" => PREDICATE_TARGETS.map { |target| negated.match?(target) },
    }
  end
end

QUERY_ITEMS = [
  ["1", "Alpha", "published", 2020, 85.0],
  ["2", "Beta", "draft", 2021, 92.5],
  ["3", "Gamma", "published", 2023, 78.0],
  ["4", "Delta", "archived", 2019, 95.0],
  ["5", "Epsilon", "published", 2024, 88.0],
]

def query_oracle
  store = Lutaml::Store.new(
    adapter: :memory,
    models: [{ model: StoreParityFixtures::Item, key: :id }],
  )
  QUERY_ITEMS.each do |id, name, status, year, score|
    store.save(
      StoreParityFixtures::Item.new(id: id, name: name, status: status,
                                    year: year, score: score),
    )
  end
  item = StoreParityFixtures::Item
  names = ->(query) { query.to_a.map(&:name) }
  {
    "records" => QUERY_ITEMS.map do |id, name, status, year, score|
      { "id" => id, "name" => name, "status" => status, "year" => year, "score" => score }
    end,
    "cases" => [
      { "name" => "where_equal", "result" => names.call(store.query(item).where(status: "published")) },
      { "name" => "where_range", "result" => names.call(store.query(item).where(year: 2020..2023)) },
      { "name" => "where_in", "result" => names.call(store.query(item).where(status: %w[draft archived])) },
      { "name" => "chained_where", "result" => names.call(store.query(item).where(status: "published").where(year: 2023..2024)) },
      { "name" => "where_gt", "result" => names.call(store.query(item).where(Lutaml::Store::Predicate.gt(:year, 2021))) },
      { "name" => "not_equal", "result" => names.call(store.query(item).not(status: "published")) },
      { "name" => "order_score_desc", "result" => names.call(store.query(item).order(score: :desc)) },
      { "name" => "order_name_asc", "result" => names.call(store.query(item).order(:name)) },
      { "name" => "order_name_desc", "result" => names.call(store.query(item).order(:name, :desc)) },
      { "name" => "reverse_order", "result" => names.call(store.query(item).order(:name).reverse_order) },
      { "name" => "limit_offset", "result" => names.call(store.query(item).order(:name).limit(2).offset(1)) },
      { "name" => "count", "result" => store.query(item).where(status: "published").count },
      { "name" => "exists", "result" => store.query(item).where(status: "published").exists? },
      { "name" => "empty", "result" => store.query(item).where(status: "nonexistent").empty? },
      { "name" => "one", "result" => store.query(item).where(name: "Gamma").one? },
      { "name" => "many", "result" => store.query(item).where(status: "published").many? },
      { "name" => "first", "result" => store.query(item).order(:name).first&.name },
      { "name" => "last", "result" => store.query(item).order(:name).last&.name },
      { "name" => "find_by", "result" => store.query(item).find_by(name: "Beta")&.name },
      { "name" => "find_by_missing", "result" => store.query(item).find_by(name: "Missing")&.name },
      { "name" => "pluck", "result" => store.query(item).order(:name).pluck(:name) },
      { "name" => "pluck_pair", "result" => store.query(item).order(:id).pluck(:name, :year) },
      { "name" => "distinct", "result" => store.query(item).distinct(:status) },
      { "name" => "sum", "result" => store.query(item).sum(:year) },
      { "name" => "average", "result" => store.query(item).average(:score) },
      { "name" => "minimum", "result" => store.query(item).minimum(:year)&.then { |m| { "name" => m.name, "year" => m.year } } },
      { "name" => "maximum", "result" => store.query(item).maximum(:year)&.then { |m| { "name" => m.name, "year" => m.year } } },
    ],
  }
end

payload = {
  "generator" => "tests/fixtures/store_parity/generate.rb",
  "ruby_commit" => RUBY_COMMIT,
  "storage_keys" => storage_keys,
  "digests" => digests,
  "integrity" => integrity,
  "predicate_targets" => PREDICATE_TARGETS,
  "predicates" => predicates,
  "queries" => query_oracle,
}

output = Pathname.new(__dir__).join("cases.json")
output.write("#{JSON.pretty_generate(payload)}\n")
puts "wrote #{output}"

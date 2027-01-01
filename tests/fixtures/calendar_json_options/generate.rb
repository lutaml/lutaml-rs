#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates tests/fixtures/calendar_json_options/cases.json from the pinned
# Ruby LutaML checkout: a model with every calendar builtin type serialized
# through the Ruby JSON profile and the JSON generator option matrix. Usage:
#
#   ruby tests/fixtures/calendar_json_options/generate.rb /path/to/lutaml

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-checkout>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/json"
require "lutaml/lml"

RUBY_COMMIT = begin
  commit = `git -C #{root.shellescape} rev-parse HEAD 2>/dev/null`.strip
  commit.empty? ? ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3") : commit
rescue StandardError
  ENV.fetch("LUTAML_RUBY_COMMIT", "e8da9859c01dfe0634dd925493380293795aa9e3")
end

module CalendarJsonFixtures
  class CalendarRecord
    include Lutaml::Model::Serialize
    attribute :day, :date
    attribute :day_tz, :date_with_timezone
    attribute :moment, :date_time
    attribute :moment_tz, :date_time_with_timezone
    attribute :clock, :time
    attribute :wall, :time_without_date
    attribute :year, :g_year
    attribute :year_month, :g_year_month
    attribute :month, :g_month
    attribute :month_day, :g_month_day
    attribute :day_only, :g_day
    attribute :span, :duration

    json do
      map "day", to: :day
      map "day_tz", to: :day_tz
      map "moment", to: :moment
      map "moment_tz", to: :moment_tz
      map "clock", to: :clock
      map "wall", to: :wall
      map "year", to: :year
      map "year_month", to: :year_month
      map "month", to: :month
      map "month_day", to: :month_day
      map "day_only", to: :day_only
      map "span", to: :span
    end
  end

  INPUTS = {
    "full" => {
      "day" => "2024-01-02",
      "day_tz" => "2024-01-02Z",
      "moment" => "2024-01-02T03:04:05+02:00",
      "moment_tz" => "2024-01-02T03:04:05+02:00",
      "clock" => "2024-01-02T03:04:05Z",
      "wall" => "03:04:05",
      "year" => "2024",
      "year_month" => "2024-01",
      "month" => "2024-01",
      "month_day" => "2024-01-02",
      "day_only" => "02",
      "span" => "P1DT2H",
    },
    "variations" => {
      "day" => "2024-02-29",
      "day_tz" => "2024-02-29+05:30",
      "moment" => "2024-12-31T23:59:59-08:00",
      "moment_tz" => "2024-12-31T23:59:59.5Z",
      "clock" => "2024-01-02T03:04:05.5+05:30",
      "wall" => "23:59:59",
      "year" => "-2026",
      "year_month" => "0942-01",
      "month" => "0942-11",
      "month_day" => "0942-11-30",
      "day_only" => "31",
      "span" => "-P2Y3M",
    },
    "partial" => {
      "day" => "2000-02-29",
      "year" => "2026",
      "clock" => "2024-01-02T03:04:05Z",
    },
    "absent" => {},
  }.freeze

  OPTIONS = [
    ["default", {}],
    ["pretty", { "pretty" => true }],
    ["pretty_sort_keys", { "pretty" => true, "sort_keys" => true }],
    ["pretty_indent4", { "pretty" => true, "indent" => "    " }],
    ["compact_sort_keys", { "sort_keys" => true }],
    ["space", { "space" => " " }],
    ["custom_format", { "indent" => "  ", "object_nl" => "|", "array_nl" => "#", "space" => " ", "space_before" => "^" }],
    ["ascii_only", { "ascii_only" => true }],
    ["script_safe", { "script_safe" => true }],
    ["escape_slash", { "escape_slash" => true }],
    ["rfc8785", { "rfc8785" => true }],
  ].freeze

  module_function

  def adapter_json(data, options)
    options = options.transform_keys(&:to_sym)
    filtered = Lutaml::Json::GeneratorOptions.filter(options)
    if options[:pretty]
      JSON.pretty_generate(data, filtered)
    else
      JSON.generate(data, filtered)
    end
  end

  def build
    cases = INPUTS.flat_map do |source, data|
      input = JSON.generate(data)
      model = CalendarRecord.from_json(input)
      ruby_profile = CalendarRecord.as_json(model)
      OPTIONS.map do |name, options|
        begin
          output = adapter_json(ruby_profile, options)
          direct = model.to_json(**options.transform_keys(&:to_sym))
          unless direct == output
            warn "WARNING #{source} #{name}: to_json #{direct.inspect} != generator #{output.inspect}"
          end
          {
            "id" => "#{source}-#{name}",
            "input" => input,
            "options" => options,
            "expected_output" => output,
          }
        rescue StandardError => e
          {
            "id" => "#{source}-#{name}",
            "input" => input,
            "options" => options,
            "error_class" => e.class.name,
            "error" => e.message,
          }
        end
      end
    end
    {
      "generator" => "calendar-json-options-v1",
      "ruby_commit" => RUBY_COMMIT,
      "bundle" => Lutaml::Model::Lml.export_bundle([CalendarRecord]).to_h,
      "cases" => cases,
    }
  end
end

out = File.expand_path("cases.json", __dir__)
File.write(out, JSON.pretty_generate(CalendarJsonFixtures.build) + "\n")
puts "wrote #{out}"

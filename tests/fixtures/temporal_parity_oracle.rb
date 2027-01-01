# frozen_string_literal: true

# Ruby oracle for tests/fixtures/temporal_scalars_corpus.json.
#
# Run with the recorded Ruby baseline (Ruby 4.0.10, date 3.5.1) and the pinned
# lutaml checkout:
#
#   TZ=UTC ruby -I<lutaml-pinned>/lib tests/fixtures/temporal_parity_oracle.rb \
#     > tests/fixtures/temporal_scalars_corpus.json
#
# The host timezone must be UTC; host-date-dependent lexemes are recorded in
# the fixture's "boundaries" section instead of as pinned vectors.

require "json"
require "date"
require "time"
require "digest"
require "open3"
require "lutaml/model"

# Pin the TOML adapter so the recorded baseline does not depend on whether the
# optional teptris gem is installed; the Rust TOML writer matches toml_rb's
# sorted double-quoted output.
Lutaml::Model::Config.toml_adapter_type = :toml_rb
require "lutaml/lml/format"

RUBY_REPOSITORY = ENV.fetch("LUTAML_RUBY", "/Users/mulgogi/src/lutaml/lutaml")
TEMPORAL_RUBY_REVISION = "e8da9859c01dfe0634dd925493380293795aa9e3"
RUBY_RELEASE = "v0.12.73"
TIMEZONE = "UTC"
MODEL_ID = "LutamlTemporalParity::Temporal@default"
MODEL_NAME = "LutamlTemporalParity::Temporal"

TYPES = {
  "date" => [Lutaml::Model::Type::Date, "type.date", "lib/lutaml/model/type/date.rb"],
  "date_with_timezone" => [Lutaml::Model::Type::DateWithTimezone, "type.date-with-timezone", "lib/lutaml/model/type/date_with_timezone.rb"],
  "date_time" => [Lutaml::Model::Type::DateTime, "type.date-time", "lib/lutaml/model/type/date_time.rb"],
  "date_time_with_timezone" => [Lutaml::Model::Type::DateTimeWithTimezone, "type.date-time-with-timezone", "lib/lutaml/model/type/date_time_with_timezone.rb"],
  "time" => [Lutaml::Model::Type::Time, "type.time", "lib/lutaml/model/type/time.rb"],
  "time_without_date" => [Lutaml::Model::Type::TimeWithoutDate, "type.time-without-date", "lib/lutaml/model/type/time_without_date.rb"],
  "g_year" => [Lutaml::Model::Type::GYear, "type.g-year", "lib/lutaml/model/type/g_year.rb"],
  "g_year_month" => [Lutaml::Model::Type::GYearMonth, "type.g-year-month", "lib/lutaml/model/type/g_year_month.rb"],
  "g_month" => [Lutaml::Model::Type::GMonth, "type.g-month", "lib/lutaml/model/type/g_month.rb"],
  "g_month_day" => [Lutaml::Model::Type::GMonthDay, "type.g-month-day", "lib/lutaml/model/type/g_month_day.rb"],
  "g_day" => [Lutaml::Model::Type::GDay, "type.g-day", "lib/lutaml/model/type/g_day.rb"],
  "duration" => [Lutaml::Model::Type::Duration, "type.duration", "lib/lutaml/model/type/duration.rb"],
  "day_time_duration" => [Lutaml::Model::Type::DayTimeDuration, "type.day-time-duration", "lib/lutaml/model/type/day_time_duration.rb"],
  "year_month_duration" => [Lutaml::Model::Type::YearMonthDuration, "type.year-month-duration", "lib/lutaml/model/type/year_month_duration.rb"],
}.freeze

ATTRS = TYPES.keys.map(&:to_sym).freeze

# Shared deterministic calendar/clock lexemes: every recorded outcome is
# independent of the current host date and timezone (timezone is UTC).
CALENDAR_INPUTS = [
  "2024-01-01", "2024-1-2", "20240101", "2024/01/02", "01/02/2024", "1/2/2024",
  "2024.01.02", "01.02.2024", "2024-02-29", "2023-02-29", "2024-13-01",
  "2024-04-31", "2024-01-32", "2024-02-30", "1500-02-29", "1700-02-29",
  "1582-10-04", "1582-10-05", "1582-10-15", "-0001-01-01", "0000-01-01",
  "10000-01-01", "99999999999999999999-01-01",
  "2024-001", "2024-366", "2023-366", "2024-000", "2024-W01-1",
  "2020-W53-7", "2024-W53-1", "2024-W01",
  "Jan 1, 2024", "January 1, 2024", "1 Jan 2024", "1st Jan 2024",
  "24th Jan 2024", "02-Jan-2024", "2024-Jan-02", "Jan 2024", "Sept 1, 2024",
  "Mon, 01 Jan 2024 12:00:00 +0000", "1 Jan 400 BC", "1 Jan 2024 AD",
  "Jan-02-24", "1 Jan 24", "02-Jan-24",
  "H30.1.2", "30.1.2",
  "2024-01-01T12:00:00Z", "2024-01-01T12:00:00z",
  "2024-01-01T12:00:00+08:00", "2024-01-01T12:00:00-05:00",
  "2024-01-01T12:00:00+05:30", "2024-01-01T12:00:00", "2024-01-01 12:00",
  "2024-01-01 12:00:00.5+08:00", "2024-01-01T12:00:00.1234567Z",
  "2024-01-01T12:00:00,5Z", "2024-01-01T12:00:00+24:00",
  "2024-01-01T12:00:00+23:59", "2024-01-01T12:00:00+2359",
  "2024-01-01T12:00:00+08", "2024-01-01T12:00:00+8:30",
  "2024-01-01T12:00:00-00:00", "2024-01-01T12:00:00+00:00",
  "2024-01-01T12:00:00+05.5", "2024-01-01T12:00:00+05.33333333",
  "2024-01-01T24:00:00Z", "2024-01-01T24:00:01Z",
  "2024-01-01T12:60:00Z", "2024-01-01T12:00:60Z", "2024-01-01T12:00:61Z",
  "2024-01-01T23:59:60.5Z", "2024-12-31T24:00:00Z",
  "2024-01-01 12:00:00 UTC", "2024-01-01 12:00:00 GMT",
  "2024-01-01 12:00:00 EST", "2024-01-01 12:00:00 CET",
  "2024-01-01 12:00:00 CEST dst",
  "2024-01-01 12:00:00 Eastern Standard Time",
  "2024-01-01 12:00:00 US Eastern", "2024-01-01 12:00:00 NZST",
  "2024-01-01 12:00:00 A", "2024-01-01 12:00:00 Z",
  "2024-01-01 12:00:00 +0800", "2024-01-01 12:00:00 +080000",
  "2024-01-01 12:00:00 gmt+08:00", "2024-01-01 12:00:00 +23:60",
  "2024-01-01 12:00:00 +9999", "2024-01-01 12:00:00 +08:30:15",
  "2024-01-01 12:00 pm", "2024-01-01 12:00 AM",
  "2024-01-01 12h30m45s", "2024-01-01 12h", "2024-01-01 12",
  "2024-01-01 24",
  "2019-09-28Z", "2019-12-02+08:00", "2019-12-02-05:00",
  "2019-06-15+05:30", "2024-01-01+24:00", "2024-01-01+24:60",
  "2024-01-01+25:00", "2024-01-01+99:99", "2024-01-01-00:60",
  "2024-01-01+05:30", "2024-01-01+08:00", "2024-01-01+0800",
  "2024-01-01 Z", "2024-01-01Z ",
  "20240101T120000Z", "20240101T120000", "202401011200", "2024010112",
  "20240101120000000",
  "2024-01-01T12:00:00[+08:00]", "2024-01-01T12:00:00CET",
  "2024-01-01T12:00:00+0800",
  "not a date", "not a time", "", "2024", "12345",
].freeze

TIME_WITHOUT_DATE_INPUTS = [
  "07:00:00", "09:05:03", "23:59:59", "13:45:30.500", "12:34:56.789",
  "12:00:60", "12:00:60.5", "2024-01-01T13:45:30Z",
  "09:05:03+05:30", "2024-01-01T24:00:00", "24:00:00", "12:60:00",
  "12:00:61", "not a time", "24:00:00Z", "07:00:00Z", "12:00",
  "2024-01-01T12:00:00+05:30", "2024-01-01T12:00:00Z",
  "2024-01-01T12:00:00+08:00", "2024-01-01T12:00:00.500Z",
  "2024-02-30T00:00:00", "2024-01-32T00:00:00", "2024-01-01T25:00:00Z",
  "2024-01-01 12:00:00 UTC", "20240101T120000Z",
].freeze

G_INPUTS = {
  "g_year" => ["0942", "2026Z", "2026+05:30", "-2026", "2026", "10000", "-0001", "26", "", "2026+25:00", "2026+99:99"],
  "g_year_month" => ["2026-11", "0942-01Z", "-2026-11", "2026-11+05:30", "2026-13", "2026-00", "26-11", "", "2026-11-01"],
  "g_month" => ["--11", "--11Z", "--11+05:30", "--13", "--00", "-11", "--1", ""],
  "g_month_day" => ["--11-24", "--11-24Z", "--02-29", "--11-24+05:30", "--02-30", "--11-32", "--13-01", "", "--11-24+25:00"],
  "g_day" => ["---24", "---24Z", "---24+05:30", "---01", "---00", "---32", "--24", ""],
}.freeze

DURATION_INPUTS = {
  "duration" => ["P1Y2M3DT4H5M6S", "P1Y2M3D", "PT4H5M6S", "PT0.5S", "P0D", "P1Y", "PT1H", "P", "PT", "P1.5D", "bogus", "P1Y2M3DT4H5M6.5S", "PT2M30.5S", "-P1D", ""],
  "day_time_duration" => ["P1DT2H", "-P1DT2H", "PT4H5M6.5S", "P1D", "-PT5S", "P1DT12H45M", "PT0S", "P3D", "PT2M30.5S", "P1Y", "P1DT", "PT", "P1.5D", "PT1.5H", ""],
  "year_month_duration" => ["P1Y6M", "-P9M", "P10M", "P1Y", "P2Y", "P1D", "P1Y2M3Y", "-P1Y2M", "PT1S", "P", ""],
}.freeze

# Lexemes whose Ruby cast depends on the host date (or host clock for
# time_without_date). They are recorded with their affected types and covered
# by named Rust rejection cases instead of pinned differential values.
BOUNDARY_INPUTS = [
  "12:00", "12:00:00", "12:00:00.5", "12:00:00,5", "12:00:00.123456789",
  "12h", "12h30m", "12h30m45s", "12h30m45.5s", "12:0", "12:00:00.",
  "12:00:00,", "12 am", "12 pm", "12am", "12pm", "12 a.m.", "12 p.m.",
  "12:00 am", "12:00pm", "12:00:00 pm", "0 am", "0 pm", "13 pm", "24 pm",
  "12:00 PM", "12:00 P.M.", "12:00 p.m.", "12:30:45 pm",
  "07:00:00", "07:00:00Z", "09:05:03", "23:59:59", "13:45:30.500",
  "12:34:56.789", "24:00:00", "24:00:00Z", "24:00:00.5", "12:00:60",
  "12:00:60.5", "12:00:61", "12:60:00", "23:59:60", "23:59:60.5",
  "09:05:03+05:30", "12:00:00+05:30", "00:00:00",
  "Jan 1", "Jan", "Jan-02", "1 Jan", "31 Jan", "Jan 31",
  "January 31", "31 January", "Feb-01", "February-01", "Mar-01", "May-01",
  "Dec-01", "Sun", "Sunday", "Mon", "Monday", "Tue", "Tues", "Tuesday",
  "Wed", "Wednesday", "Thu", "Fri", "Friday", "Sat", "Saturday",
  "W011", "W20-1", "W21-1", "W19-1",
  "--11", "--11Z", "--11+05:30", "--11-24", "--11-24Z", "--1124",
  "--01-01", "--01-31", "--03-01", "--10-04", "--10-15", "--12-31",
  "---24", "---24Z", "---01", "---09", "---10", "---15", "----24",
  "----01", "2024-Jan", "2024--01--01", "2024/-1/2", "26", "26-11",
  "-11", "P10M", "P1Y2M3DT4H5M6S", "PT4H5M6S", "PT1H", "P1DT2H",
  "-P1DT2H", "PT4H5M6.5S", "P1DT12H45M", "PT2M30.5S", "PT1.5H",
  "12", "123", "12:", ":12", "abc123def",
  "10000-W01-1", "99999-W01-1", "-99999-W01-1",
  "123456789012345678-W01-1", "12345678901234567890-W01-1",
  "-12345678901234567890-W01-1",
].freeze

# Time/TWD TOML and LML output serializes the Ruby Time object rather than
# the lutaml serialize wire; time_without_date drops subsecond/offset state on
# the wire, so lexemes carrying those are representation boundaries.
TWD_FORMAT_BOUNDARY_INPUTS = [
  "13:45:30.500", "12:34:56.789", "09:05:03+05:30",
].freeze

TYPE_SYMBOLS = {
  "date" => :date,
  "date_with_timezone" => :date_with_timezone,
  "date_time" => :date_time,
  "date_time_with_timezone" => :date_time_with_timezone,
  "time" => :time,
  "time_without_date" => :time_without_date,
  "g_year" => :g_year,
  "g_year_month" => :g_year_month,
  "g_month" => :g_month,
  "g_month_day" => :g_month_day,
  "g_day" => :g_day,
  "duration" => :duration,
  "day_time_duration" => :day_time_duration,
  "year_month_duration" => :year_month_duration,
}.freeze

KLASS = Class.new(Lutaml::Model::Serializable) do
  TYPES.each_key { |name| attribute name.to_sym, TYPE_SYMBOLS.fetch(name) }
  json { ATTRS.each { |a| map a.to_s, to: a } }
  xml do
    root "doc"
    ATTRS.each { |a| map_element a.to_s, to: a }
  end
  yaml { ATTRS.each { |a| map a.to_s, to: a } }
  toml { ATTRS.each { |a| map a.to_s, to: a } }
  lml { ATTRS.each { |a| map a, to: a } }
end

def serialize_value(klass, value)
  cast = klass.cast(value)
  return nil if cast.nil?

  klass.serialize(cast)
end

def oracle_vector(type_name, input)
  klass, feature_id, _path = TYPES[type_name]
  cast = klass.cast(input)
  vector = {
    "input" => input,
    "cast_nil" => cast.nil?,
  }
  unless cast.nil?
    vector["serialized"] = klass.serialize(cast)
  end
  if klass.respond_to?(:valid?)
    vector["valid"] = klass.valid?(input)
  end
  if %w[duration day_time_duration year_month_duration].include?(type_name)
    instance = klass.new(input)
    readings = %i[years months days hours minutes seconds].map { |reader| instance.public_send(reader) }
    vector["components"] = readings.all?(&:nil?) ? nil : readings
  end
  vector
end

oracle = {}
TYPES.each do |type_name, (klass, feature_id, _path)|
  inputs =
    if %w[g_year g_year_month g_month g_month_day g_day].include?(type_name)
      G_INPUTS.fetch(type_name)
    elsif DURATION_INPUTS.key?(type_name)
      DURATION_INPUTS.fetch(type_name)
    elsif type_name == "time_without_date"
      TIME_WITHOUT_DATE_INPUTS
    else
      CALENDAR_INPUTS
    end
  oracle[type_name] = {
    "ruby_type" => klass.name,
    "model_id" => MODEL_ID,
    "feature_id" => feature_id,
    "vectors" => inputs.map { |input| oracle_vector(type_name, input) },
  }
end

# --- Wire cases --------------------------------------------------------------

def canonical_fields(values)
  fields = {}
  ATTRS.each do |attr|
    name = attr.to_s
    next unless values.key?(name)

    fields[name] = serialize_value(TYPES.fetch(name)[0], values[name])
  end
  fields
end

def model_for(values)
  KLASS.new(**canonical_fields(values))
end

def expected_data_for(values)
  canonical = canonical_fields(values)
  ATTRS.each_with_object({}) do |attr, out|
    out[attr.to_s] = canonical[attr.to_s]
  end
end

def wire_case(id, feature_ids, values, format, input: nil)
  model = model_for(values)
  expected_output, comparison =
    case format
    when "json"
      [model.to_json, "bytes"]
    when "xml"
      [model.to_xml, "xml_tree"]
    when "yaml"
      [model.to_yaml, "bytes"]
    when "toml"
      [model.to_toml, "bytes"]
    when "lml"
      [model.to_lml, "bytes"]
    else
      raise "unsupported format #{format}"
    end
  {
    "id" => id,
    "model_id" => MODEL_ID,
    "feature_ids" => feature_ids,
    "format" => format,
    "comparison" => comparison,
    "wire_profile" => "ruby-native-v1",
    "data_profile" => "exact-values-decimal-v1",
    "input" => input,
    "expected_data" => expected_data_for(values),
    "expected_output" => expected_output,
    "expected_error" => nil,
  }
end

def json_input(values)
  values.to_json
end

def yaml_input(values)
  fields = canonical_fields(values)
  body = ATTRS.filter_map do |attr|
    name = attr.to_s
    next unless fields.key?(name)

    "#{name}: #{fields[name].inspect}"
  end
  "---\n#{body.join("\n")}\n"
end

def toml_input(values)
  values.map { |key, value| "#{key} = '#{value}'" }.join("\n") + "\n"
end

def lml_input(values)
  body = values.map { |key, value| "  #{key} = #{value.inspect}" }.join("\n")
  "instance Data {\n#{body}\n}"
end

cases = []

PER_TYPE_SAMPLES = {
  "date" => "2024-02-29",
  "date_with_timezone" => "2019-09-28Z",
  "date_time" => "2024-01-01T12:00:00Z",
  "date_time_with_timezone" => "2024-01-01T12:00:00+08:00",
  "time" => "2024-01-01T12:00:00Z",
  "time_without_date" => "12:34:56",
  "g_year" => "0942",
  "g_year_month" => "0942-01Z",
  "g_month" => "--11+05:30",
  "g_month_day" => "--11-24",
  "g_day" => "---24Z",
  "duration" => "P1Y2M3DT4H5M6S",
  "day_time_duration" => "P1DT2H",
  "year_month_duration" => "-P9M",
}.freeze

PER_TYPE_INVALID_SAMPLES = {
  "date" => "not a date",
  "date_with_timezone" => "2023-02-29Z",
  "date_time" => "not a date",
  "date_time_with_timezone" => "not a date",
  "time" => "not a time",
  "time_without_date" => "24:00:00",
  "g_year" => "26",
  "g_year_month" => "2026-13",
  "g_month" => "--13",
  "g_month_day" => "--11-32",
  "g_day" => "---00",
  "duration" => "bogus",
  "day_time_duration" => "P1Y",
  "year_month_duration" => "P1D",
}.freeze

PER_TYPE_JSON_SAMPLES = {
  "date" => "2019-12-02+08:00",
  "date_with_timezone" => "2019-12-02+08:00",
  "date_time" => "2018-04-15T10:30:00.500Z",
  "date_time_with_timezone" => "2024-01-01T12:00:00-05:00",
  "time" => "2024-01-01T12:00:00+05:30",
  "time_without_date" => "09:05:03",
  "g_year" => "0942",
  "g_year_month" => "0942-01Z",
  "g_month" => "--11+05:30",
  "g_month_day" => "--11-24",
  "g_day" => "---24Z",
  "duration" => "PT0.5S",
  "day_time_duration" => "P1DT12H45M",
  "year_month_duration" => "P1Y6M",
}.freeze

TYPES.each do |type_name, (_klass, feature_id, _path)|
  valid = { type_name => PER_TYPE_SAMPLES[type_name] }
  cases << wire_case("#{type_name}-valid-json", [feature_id], valid, "json", input: json_input(valid))
  invalid = { type_name => PER_TYPE_INVALID_SAMPLES[type_name] }
  cases << wire_case("#{type_name}-invalid-json", [feature_id], invalid, "json", input: json_input(invalid))
  cases << wire_case("#{type_name}-valid-xml", [feature_id], valid, "xml", input: model_for(valid).to_xml)
  sample = { type_name => PER_TYPE_JSON_SAMPLES[type_name] }
  cases << wire_case("#{type_name}-sample-json", [feature_id], sample, "json", input: json_input(sample))
end

# XML invalid temporal casts become absent (Ruby cast nil -> omitted).
%w[date date_with_timezone date_time date_time_with_timezone time time_without_date].each do |type_name|
  feature_id = TYPES.fetch(type_name)[1]
  invalid = { type_name => PER_TYPE_INVALID_SAMPLES[type_name] }
  input = "<doc><#{type_name}>#{PER_TYPE_INVALID_SAMPLES[type_name]}</#{type_name}></doc>"
  cases << wire_case("#{type_name}-invalid-xml", [feature_id], invalid, "xml", input: input)
end

ALL_FEATURES = TYPES.values.map { |spec| spec[1] }

FULL_VALUES = {
  "date" => "2024-01-01",
  "date_with_timezone" => "2019-09-28Z",
  "date_time" => "2024-01-01T12:00:00Z",
  "date_time_with_timezone" => "2024-01-01T12:00:00+08:00",
  "time" => "2024-01-01T12:00:00Z",
  "time_without_date" => "12:34:56",
  "g_year" => "0942",
  "g_year_month" => "0942-01Z",
  "g_month" => "--11+05:30",
  "g_month_day" => "--11-24",
  "g_day" => "---24Z",
  "duration" => "P1Y2M3DT4H5M6S",
  "day_time_duration" => "P1DT2H",
  "year_month_duration" => "-P9M",
}.freeze

OFFSET_VALUES = {
  "date" => "2019-12-02+08:00",
  "date_with_timezone" => "2019-12-02+08:00",
  "date_time" => "2018-04-15T10:30:00.500Z",
  "date_time_with_timezone" => "2024-01-01T12:00:00-05:30",
  "time" => "2024-01-01T12:00:00+05:30",
  "time_without_date" => "09:05:03",
  "g_year" => "2026+05:30",
  "g_year_month" => "-2026-11",
  "g_month" => "--11+05:30",
  "g_month_day" => "--11-24Z",
  "g_day" => "---24+05:30",
  "duration" => "PT4H5M6.5S",
  "day_time_duration" => "-P1DT2H",
  "year_month_duration" => "P10M",
}.freeze

TIME_FRACTION_VALUES = {
  "time" => "2024-01-01T12:00:00.500Z",
  "time_without_date" => "12:34:56",
}.freeze

NIL_VALUES = {
  "date" => "not a date",
  "date_with_timezone" => "2023-02-29Z",
  "date_time" => "not a date",
  "date_time_with_timezone" => "not a date",
  "time" => "not a time",
  "time_without_date" => "24:00:00",
}.freeze

%w[json xml yaml toml lml].each do |format|
  ["all-valid", "all-offsets"].each do |label|
    values = label == "all-valid" ? FULL_VALUES : OFFSET_VALUES
    input =
      case format
      when "json" then json_input(values)
      when "xml" then model_for(values).to_xml
      when "yaml" then yaml_input(values)
      when "toml" then toml_input(values)
      when "lml" then lml_input(values)
      end
    cases << wire_case("#{label}-#{format}", ALL_FEATURES, values, format, input: input)
  end
end

# JSON cast-nil omission: invalid temporal strings yield omitted fields.
cases << wire_case("cast-nil-json", %w[type.date type.date-with-timezone type.date-time type.date-time-with-timezone type.time type.time-without-date], NIL_VALUES, "json", input: json_input(NIL_VALUES))
cases << wire_case("cast-nil-xml", %w[type.date type.date-with-timezone type.date-time type.date-time-with-timezone type.time type.time-without-date], NIL_VALUES, "xml", input: NIL_VALUES.map { |k, v| "<#{k}>#{v}</#{k}>" }.join.then { |body| "<doc>#{body}</doc>" })
cases << wire_case("cast-nil-toml", %w[type.date type.date-with-timezone type.date-time type.date-time-with-timezone type.time type.time-without-date], NIL_VALUES, "toml", input: toml_input(NIL_VALUES))
cases << wire_case("cast-nil-lml", %w[type.date type.date-with-timezone type.date-time type.date-time-with-timezone type.time type.time-without-date], NIL_VALUES, "lml", input: lml_input(NIL_VALUES))


# Time fraction serialization across formats.
%w[json yaml toml lml].each do |format|
  input =
    case format
    when "json" then json_input(TIME_FRACTION_VALUES)
    when "yaml" then yaml_input(TIME_FRACTION_VALUES)
    when "toml" then toml_input(TIME_FRACTION_VALUES)
    when "lml" then lml_input(TIME_FRACTION_VALUES)
    end
  cases << wire_case("time-fraction-#{format}", %w[type.time type.time-without-date], TIME_FRACTION_VALUES, format, input: input)
end
cases << wire_case("time-fraction-xml", %w[type.time type.time-without-date], TIME_FRACTION_VALUES, "xml", input: model_for(TIME_FRACTION_VALUES).to_xml)

# --- Boundaries --------------------------------------------------------------

boundaries = []
def time_without_date_host_dependent?(input)
  # Ruby fills hour/min/sec from the current clock when the fragments contain
  # no date component and no hour; yday 366 without a year depends on the
  # host year's leapness.
  frags = Date._parse(input)
  if frags[:yday]
    frags[:year].nil? && frags[:yday] == 366
  else
    frags[:year].nil? && frags[:mon].nil? && frags[:mday].nil? && frags[:hour].nil?
  end
end

BOUNDARY_INPUTS.each do |input|
  affected = []
  %w[date date_with_timezone date_time date_time_with_timezone time time_without_date].each do |type_name|
    klass = TYPES.fetch(type_name)[0]
    cast = begin
      klass.cast(input)
    rescue ArgumentError
      nil
    end
    next if cast.nil?
    if type_name == "time_without_date"
      affected << type_name if time_without_date_host_dependent?(input)
    else
      affected << type_name
    end
  end
  next if affected.empty?

  boundaries << {
    "input" => input,
    "types" => affected,
    "reason" => "ruby cast fills a missing leading date/time component from the host current date/clock",
  }
end

TWD_FORMAT_BOUNDARY_INPUTS.each do |input|
  boundaries << {
    "input" => input,
    "types" => ["time_without_date"],
    "format_boundary" => ["toml", "lml"],
    "reason" => "Ruby Ruby-Time object serialization for TOML/LML reads subsecond/offset state that the lutaml serialize wire (HH:MM:SS) does not carry",
  }
end

# --- Bundle ------------------------------------------------------------------

attributes = ATTRS.map do |attr|
  {
    "name" => attr.to_s,
    "type" => { "kind" => "builtin", "name" => attr.to_s },
    "required" => false,
    "collection" => false,
    "default" => { "present" => false },
    "initialize_empty" => false,
  }
end

render = { "nil" => "omit", "empty" => "omit", "default" => false }
json_rules = ATTRS.map { |attr| { "key" => [attr.to_s], "to" => attr.to_s, "render" => render } }
xml_rules = ATTRS.map do |attr|
  {
    "kind" => "element",
    "name" => [attr.to_s],
    "to" => attr.to_s,
    "render" => render,
    "namespace" => { "mode" => "inherit" },
  }
end

bundle = {
  "lml_bundle" => 1,
  "roots" => [MODEL_ID],
  "models" => {
    MODEL_ID => {
      "lml" => 2,
      "model" => MODEL_NAME,
      "register" => "default",
      "attributes" => attributes,
      "mappings" => {
        "json" => { "rules" => json_rules },
        "xml" => { "root" => { "element" => "doc" }, "rules" => xml_rules },
        "yaml" => { "rules" => json_rules },
        "toml" => { "rules" => json_rules },
      },
    },
  },
  "value_types" => {},
  "capabilities" => %w[json toml xml yaml],
  "provenance" => { "source_revision" => TEMPORAL_RUBY_REVISION },
}

producer = {}
TYPES.each_value do |_klass, _feature_id, path|
  content, status = Open3.capture2("git", "-C", RUBY_REPOSITORY, "show", "#{TEMPORAL_RUBY_REVISION}:#{path}")
  raise "cannot read #{path} at #{TEMPORAL_RUBY_REVISION}" unless status.success?

  producer[path] = "sha256:#{Digest::SHA256.hexdigest(content)}"
end
producer["tests/fixtures/temporal_parity_oracle.rb"] = "sha256:#{Digest::SHA256.file(__FILE__).hexdigest}"

fixture = {
  "schema_version" => 1,
  "generation" => "temporal-parity-v1",
  "source_revision" => TEMPORAL_RUBY_REVISION,
  "ruby_release" => RUBY_RELEASE,
  "ruby_engine" => "ruby #{RUBY_VERSION} (date #{Date::VERSION})",
  "timezone" => TIMEZONE,
  "inventory_revision" => "80d2be65160c79274f6f166a4c799389e4e3ba1c",
  "producer" => producer,
  "bundle" => bundle,
  "cases" => cases,
  "oracle" => oracle,
  "boundaries" => boundaries,
}

puts JSON.pretty_generate(fixture)

#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the Ruby oracle for the vObject, vFormat and vCard codecs.
# Usage:
#
#   bundle exec ruby tests/fixtures/content_lines_parity/generate.rb /path/to/lutaml

require "json"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-root>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/model"
require "lutaml/vobject"
require "lutaml/vformat"
require "lutaml/vcard"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  ""
end

def component_json(node)
  {
    "kind" => "component",
    "name" => node.fetch(:name),
    "entries" => node.fetch(:entries).map do |entry|
      entry.key?(:entries) ? component_json(entry) : property_json(entry)
    end,
  }
end

def property_json(entry)
  {
    "kind" => "property",
    "name" => entry.fetch(:name),
    "group" => entry[:group],
    "params" => entry.fetch(:params, {}),
    "value" => entry.fetch(:value),
  }
end

def document_json(document)
  document.map { |component| component_json(component) }
end

def vformat_component_json(object)
  return { "kind" => "property", "name" => object[:name], "value" => object[:value], "params" => object[:params] } unless object.key?(:properties)

  {
    "kind" => "component",
    "name" => object[:name],
    "properties" => object[:properties],
    "components" => object[:components],
  }
end

def vformat_objects_json(objects)
  objects.map { |object| vformat_component_json(object) }
end

def vcard_json(card)
  {
    "version" => card.version,
    "fn" => card.fn&.map { |p| vcard_property_json(p) },
    "n" => card.n&.map { |n| vcard_name_json(n) },
    "bday" => card.bday&.map { |p| vcard_property_json(p) },
    "anniversary" => card.anniversary&.map { |p| vcard_property_json(p) },
    "gender" => card.gender,
    "lang" => card.lang&.map { |p| vcard_property_json(p) },
    "org" => card.org&.map { |o| vcard_org_json(o) },
    "adr" => card.adr&.map { |a| vcard_address_json(a) },
    "tel" => card.tel&.map { |p| vcard_property_json(p) },
    "email" => card.email&.map { |p| vcard_property_json(p) },
    "geo" => card.geo&.map { |p| vcard_property_json(p) },
    "key" => card.key&.map { |p| vcard_property_json(p) },
    "tz" => card.tz&.map { |p| vcard_property_json(p) },
    "url" => card.url&.map { |p| vcard_property_json(p) },
    "note" => card.note&.map { |p| vcard_property_json(p) },
    "photo" => card.photo&.map { |p| vcard_property_json(p) },
    "x_ablabel" => card.x_ablabel&.map { |p| vcard_property_json(p) },
    "x_label" => card.x_label&.map { |p| vcard_property_json(p) },
  }
end

def vcard_property_json(property)
  {
    "value" => property.value,
    "group" => property.group,
    "type" => property.type,
    "pref" => property.pref,
    "value_type" => property.value_type,
    "label" => property.label,
    "language" => property.language,
    "altid" => property.altid,
    "pid" => property.pid,
    "transfer_encoding" => property.transfer_encoding,
    "media_type" => property.media_type,
    "calendar_scale" => property.calendar_scale,
  }
end

def vcard_name_json(name)
  {
    "family" => name.family,
    "given" => name.given,
    "additional" => name.additional,
    "prefix" => name.prefix,
    "suffix" => name.suffix,
    "group" => name.group,
    "sort_as" => name.sort_as,
    "altid" => name.altid,
    "language" => name.language,
  }
end

def vcard_org_json(org)
  {
    "components" => org.components,
    "group" => org.group,
    "type" => org.type,
    "pref" => org.pref,
    "value_type" => org.value_type,
    "label" => org.label,
    "altid" => org.altid,
    "language" => org.language,
    "sort_as" => org.sort_as,
  }
end

def vcard_address_json(address)
  {
    "post_office_box" => address.post_office_box,
    "extended" => address.extended,
    "street" => address.street,
    "locality" => address.locality,
    "region" => address.region,
    "postal_code" => address.postal_code,
    "country" => address.country,
    "group" => address.group,
    "type" => address.type,
    "pref" => address.pref,
    "value_type" => address.value_type,
    "label" => address.label,
    "altid" => address.altid,
    "language" => address.language,
    "geo" => address.geo,
    "tz" => address.tz,
  }
end

VOBJECT_SAMPLE = [
  "BEGIN:VCARD",
  "VERSION:4.0",
  'FN:Jane Doe\\, PhD',
  'N:Doe;Jane;Mary\\, Ann,Jo;Dr.;',
  'TEL;TYPE=work,voice;PREF=1;X-LABEL="Desk: east; wing, 2":tel:+1-555-0100',
  "TEL;TYPE=home:tel:+1-555-0101;ext=12",
  'NOTE:Works in the research division\\,',
  "\t building two.\\nPath C:\\\\Users",
  "END:VCARD",
  "",
].join("\r\n")

VOBJECT_INPUTS = {
  "folded_tab_space" => "BEGIN:VCARD\r\nNOTE:Hello\r\n  world\n\t!\r\nEND:VCARD",
  "grouped_quoted_params" => <<~VCARD,
    BEGIN:VCARD
    item1.tel;TYPE=work,voice;LABEL="desk: 7; east, wing","a=b":tel:+123
    END:VCARD
  VCARD
  "nested_components" => <<~ICAL,
    begin:vcalendar
    NAME:Calendar
    BEGIN:VEVENT
    SUMMARY:Event
    END:VEVENT
    NAME:Other name
    END:VCALENDAR
    BEGIN:VCARD
    END:VCARD
  ICAL
  "folded_sample" => VOBJECT_SAMPLE,
  "lowercase_markers" => "begin:vcard\r\nfn:x\r\nend:vcard\r\n",
}

vobject = {
  "parse_cases" => VOBJECT_INPUTS.map do |name, input|
    {
      "name" => name,
      "input" => input,
      "document" => document_json(Lutaml::Vobject::Parser.parse(input)),
      "output" => Lutaml::Vobject::Serializer.serialize(Lutaml::Vobject::Parser.parse(input)),
    }
  end,
  "parse_error_cases" => [
    ["BEGIN:VCARD\nEND:VEVENT\n", "Unexpected END:VEVENT"],
    ["BEGIN:VCARD\nFN:\n", "Missing END:VCARD"],
    ["FN:orphan\r\n", "Property outside a component"],
    ["BEGIN:VCARD\r\nFN\r\nEND:VCARD\r\n", "Invalid vObject property"],
    ["BEGIN:VCARD\r\nTEL;TYPE=\"unterminated:123\r\nEND:VCARD\r\n", "Invalid vObject property"],
  ].map do |input, message|
    actual = begin
      Lutaml::Vobject::Parser.parse(input)
      "NO ERROR"
    rescue ArgumentError => e
      e.message
    end
    { "input" => input, "error" => actual, "expected" => message }
  end,
  "serialize_cases" => [
    {
      "name" => "nested_grouped_quoted",
      "document" => [
        { "name" => "VCALENDAR", "entries" => [
          { "name" => "VEVENT", "entries" => [] },
          { "name" => "X-NAME", "group" => "item",
            "params" => { "LABEL" => ["desk: 7; east, wing", "work"] }, "value" => "" },
        ] },
      ],
      "output" => Lutaml::Vobject::Serializer.serialize([
        { name: "VCALENDAR", entries: [
          { name: "VEVENT", entries: [] },
          { name: "X-NAME", group: "item",
            params: { "LABEL" => ["desk: 7; east, wing", "work"] }, value: "" },
        ] },
      ]),
    },
    {
      "name" => "fold_fixed",
      "document" => [{ "name" => "VCARD", "entries" => [{ "name" => "NOTE", "value" => "a" * 146, "params" => {} }] }],
      "output" => Lutaml::Vobject::Serializer.serialize([
        { name: "VCARD", entries: [{ name: "NOTE", value: "a" * 146, params: {} }] },
      ]),
    },
    {
      "name" => "fold_utf8",
      "document" => [{ "name" => "VCARD", "entries" => [{ "name" => "NOTE", "value" => "#{'a' * 69}é", "params" => {} }] }],
      "output" => Lutaml::Vobject::Serializer.serialize([
        { name: "VCARD", entries: [{ name: "NOTE", value: "#{'a' * 69}é", params: {} }] },
      ]),
    },
  ],
  "serialize_error_cases" => [
    {
      "document" => [{ "name" => "VCARD", "entries" => [{ "name" => "NOTE", "value" => "line\nbreak", "params" => {} }] }],
      "error" => begin
        Lutaml::Vobject::Serializer.serialize([{ name: "VCARD", entries: [{ name: "NOTE", value: "line\nbreak", params: {} }] }])
        "NO ERROR"
      rescue ArgumentError => e
        e.message
      end,
    },
    {
      "document" => [{ "name" => "VCARD", "entries" => [{ "name" => "TEL", "params" => { "X" => ["bad\"quote"] }, "value" => "1" }] }],
      "error" => begin
        Lutaml::Vobject::Serializer.serialize([{ name: "VCARD", entries: [{ name: "TEL", params: { "X" => ["bad\"quote"] }, value: "1" }] }])
        "NO ERROR"
      rescue ArgumentError => e
        e.message
      end,
    },
  ],
}

codec_inputs = [
  "plain text",
  "a,b;c\\d",
  "line one\r\nline two\nline three",
  "a\\,b\\;c\\\\d\\nE",
  "é" * 100,
]
vformat = {
  "codec_cases" => codec_inputs.map do |input|
    fold = if input.match?(/[\r\n]/)
             nil
           else
             Lutaml::Vformat::Codec.fold(input)
           end
    {
      "input" => input,
      "escape" => Lutaml::Vformat::Codec.escape_text(input),
      "unescape" => Lutaml::Vformat::Codec.unescape_text(Lutaml::Vformat::Codec.escape_text(input)),
      "fold" => fold,
    }
  end,
  "split_cases" => [
    ["Doe\\;Smith\\\\;Jane;;;", ";"],
    ["a\\,b, c,d", ","],
    ["a\\\\\\;b;c", ";"],
  ].map do |input, separator|
    { "input" => input, "separator" => separator, "parts" => Lutaml::Vformat::Codec.split_text(input, separator) }
  end,
  "parameter_cases" => [
    "A^B\n\"office\"",
    "Desk: east; wing, 2",
    "plain",
    "a^b^c^'^n",
    "with,comma",
  ].map do |input|
    encoded = Lutaml::Vformat::Codec.encode_parameter(input)
    { "input" => input, "encoded" => encoded,
      "decoded" => Lutaml::Vformat::Codec.decode_parameter(encoded) }
  end,
  "fold_error_cases" => ["a\nb", "a\rb"].map do |input|
    {
      "input" => input,
      "error" => begin
        Lutaml::Vformat::Codec.fold(input)
        "NO ERROR"
      rescue Lutaml::Vformat::Error => e
        e.message
      end,
    }
  end,
  "document_cases" => [["vcard_sample", VOBJECT_SAMPLE], ["standalone_property", "TEL;TYPE=work;PREF=1:tel:123\r\n"], [
    "calendar",
    "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\n" \
    "SUMMARY:Meeting\\, room 2\r\nDTSTART:20261211T090000Z\r\n" \
    "END:VEVENT\r\nEND:VCALENDAR\r\n",
  ]].map do |name, input|
    document = Lutaml::Vformat::Adapter.parse(input)
    {
      "name" => name,
      "input" => input,
      "objects" => vformat_objects_json(document.objects),
      "output" => document.to_vformat,
      "serialized" => Lutaml::Vformat::Document.new(document.objects).to_vformat,
    }
  end,
  "document_edit_cases" => [["vcard_edit", VOBJECT_SAMPLE]].map do |name, input|
    document = Lutaml::Vformat::Adapter.parse(input)
    document.objects.first[:properties]["fn"].first[:value] = "Changed"
    {
      "name" => name,
      "input" => input,
      "objects" => vformat_objects_json(document.objects),
      "output" => document.to_vformat,
    }
  end,
  "document_error_cases" => [
    "BEGIN:VCARD\r\nEND:VCALENDAR\r\n",
    "BEGIN:VCARD\r\nFN:Jane\r\n",
    "BEGIN:VCARD\r\nFN\r\nEND:VCARD\r\n",
    "VCARD:wrong shape\r\n",
    'TEL;TYPE="unterminated:123',
  ].map do |input|
    {
      "input" => input,
      "error" => begin
        Lutaml::Vformat::Adapter.parse(input)
        "NO ERROR"
      rescue Lutaml::Model::InvalidFormatError, Lutaml::Vformat::Error => e
        e.message
      end,
    }
  end,
}

vcard_dir = File.join(root, "spec/fixtures/vcard")

vobject["golden_cases"] = Dir.glob(File.join(vcard_dir, "*.vcf")).sort.map do |path|
  input = File.binread(path).force_encoding("UTF-8").gsub(/\r?\n/, "\r\n")
  document = Lutaml::Vobject::Parser.parse(input)
  {
    "name" => File.basename(path, ".vcf"),
    "input" => input,
    "document" => document_json(document),
    "output" => Lutaml::Vobject::Serializer.serialize(document),
  }
end

def card_case(name, input)
  cards = Lutaml::Vcard::Card.from_vobject(input)
  list = cards.is_a?(Array) ? cards : [cards]
  {
    "name" => name,
    "input" => input,
    "cards" => list.map { |card| vcard_json(card) },
    "output" => if cards.is_a?(Array)
                  Lutaml::Vcard::Card.to_vobject(cards)
                else
                  cards.to_vobject
                end,
  }
end

def type_case(label, input)
  card = card_case("type_#{label}", input)
  rewritten = Lutaml::Vcard::Card.from_vobject(input)
  rewritten.tel.first.type = %w[voice home]
  card.merge("rewritten_types" => rewritten.to_vobject)
end

spec_cases = [
  card_case(
    "altids",
    "BEGIN:VCARD\r\nVERSION:4.0\r\n" \
    "ADR;ALTID=1;LANGUAGE=en:;;1 Main;City;;;\r\n" \
    "ADR;ALTID=1;LANGUAGE=fr:;;1 rue Main;Ville;;;\r\n" \
    "ORG;ALTID=2;LANGUAGE=en:Example\r\n" \
    "ORG;ALTID=2;LANGUAGE=fr:Exemple\r\nEND:VCARD\r\n",
  ),
  card_case(
    "geo_tz_sort_as",
    "BEGIN:VCARD\r\nVERSION:4.0\r\n" \
    "ORG;SORT-AS=\"X,Y\":A;B\r\n" \
    "ADR;GEO=\"geo:1,2\";TZ=-0500:;;s;c;;;\r\nEND:VCARD\r\n",
  ),
  type_case("quoted", "BEGIN:VCARD\r\nVERSION:4.0\r\nTEL;TYPE=\"voice,work\":+1\r\nEND:VCARD\r\n"),
  type_case("bare", "BEGIN:VCARD\r\nVERSION:4.0\r\nTEL;TYPE=voice,work:+1\r\nEND:VCARD\r\n"),
  type_case("repeated", "BEGIN:VCARD\r\nVERSION:4.0\r\nTEL;TYPE=voice;TYPE=work:+1\r\nEND:VCARD\r\n"),
  card_case(
    "org_literal",
    "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:A\r\nORG:A\\;B\r\nEND:VCARD\r\n",
  ),
  card_case(
    "org_structured",
    "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:A\r\nORG:A;B\r\nEND:VCARD\r\n",
  ),
  card_case(
    "repeated_fn",
    "BEGIN:VCARD\r\nVERSION:4.0\r\n" \
    "FN;LANGUAGE=en:A\r\nFN;LANGUAGE=fr:B\r\nEND:VCARD\r\n",
  ),
  card_case(
    "inline_photos_keys",
    "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:A\r\n" \
    "PHOTO;ENCODING=b;TYPE=JPEG:AAEC\r\n" \
    "KEY;ENCODING=b;TYPE=PGP:AwQF\r\nEND:VCARD\r\n",
  ),
  card_case(
    "media_type_calscale_sort_as",
    "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:A\r\n" \
    "KEY;MEDIATYPE=application/pgp-keys:https://example.com/k\r\n" \
    "BDAY;CALSCALE=gregorian:19900101\r\n" \
    "N;SORT-AS=\"Doe,John\":Doe;John;;;\r\nEND:VCARD\r\n",
  ),
  card_case(
    "alternate_structured_names_bdays",
    "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:A\r\n" \
    "N;ALTID=1;LANGUAGE=en:Doe;John;;;\r\n" \
    "N;ALTID=1;LANGUAGE=fr:Doe;Jean;;;\r\n" \
    "BDAY;ALTID=2:19900101\r\n" \
    "BDAY;ALTID=2;VALUE=text:January 1\r\nEND:VCARD\r\n",
  ),
  card_case(
    "repeated_anniversaries",
    "BEGIN:VCARD\r\nVERSION:4.0\r\n" \
    "ANNIVERSARY:2000\r\nANNIVERSARY;ALTID=1:2001\r\nEND:VCARD\r\n",
  ),
  card_case(
    "extension_params",
    "BEGIN:VCARD\r\nVERSION;X-V=4:4.0\r\n" \
    "N;X-N=a,b:Doe;Jane;;;\r\n" \
    "TEL;X-FOO=\"a,b\",c:+1\r\nEND:VCARD\r\n",
  ),
]

vformat["document_fold_cases"] = [["vcard_edit_utf8", VOBJECT_SAMPLE]].map do |name, input|
  document = Lutaml::Vformat::Adapter.parse(input)
  document.objects.first[:properties]["fn"].first[:value] = "é" * 100
  {
    "name" => name,
    "input" => input,
    "value" => "é" * 100,
    "output" => document.to_vformat,
  }
end

vcard = {
  "spec_cases" => spec_cases,
  "fixture_cases" => Dir.glob(File.join(vcard_dir, "*.vcf")).sort.map do |path|
    input = File.read(path)
    cards = Lutaml::Vcard::Card.from_vobject(input)
    serialized = cards.is_a?(Array) ? Lutaml::Vcard::Card.to_vobject(cards) : cards.to_vobject
    {
      "name" => File.basename(path, ".vcf"),
      "input" => input,
      "cards" => (cards.is_a?(Array) ? cards : [cards]).map { |card| vcard_json(card) },
      "output" => serialized,
    }
  end,
  "mutation_cases" => [
    {
      "name" => "extension_params_preserved",
      "input" => "BEGIN:VCARD\r\nVERSION;X-V=4:4.0\r\n" \
                 "N;X-N=a,b:Doe;Jane;;;\r\n" \
                 "TEL;X-FOO=\"a,b\",c:+1\r\nEND:VCARD\r\n",
      "edit" => { "path" => "tel[0].value", "value" => "+2" },
      "output" => begin
        card = Lutaml::Vcard::Card.from_vobject(
          "BEGIN:VCARD\r\nVERSION;X-V=4:4.0\r\n" \
          "N;X-N=a,b:Doe;Jane;;;\r\n" \
          "TEL;X-FOO=\"a,b\",c:+1\r\nEND:VCARD\r\n",
        )
        card.tel.first.value = "+2"
        card.to_vobject
      end,
    },
    {
      "name" => "type_list_changed",
      "input" => "BEGIN:VCARD\r\nVERSION:4.0\r\nTEL;TYPE=\"voice,work\":+1\r\nEND:VCARD\r\n",
      "edit" => { "path" => "tel[0].type", "value" => %w[voice home] },
      "output" => begin
        card = Lutaml::Vcard::Card.from_vobject(
          "BEGIN:VCARD\r\nVERSION:4.0\r\nTEL;TYPE=\"voice,work\":+1\r\nEND:VCARD\r\n",
        )
        card.tel.first.type = %w[voice home]
        card.to_vobject
      end,
    },
    {
      "name" => "new_organization_escaped",
      "input" => nil,
      "edit" => { "path" => "new_org", "value" => "Example; Inc." },
      "output" => Lutaml::Vcard::Card.new(version: "4.0", org: [{ components: ["Example; Inc."] }]).to_vobject,
    },
    {
      "name" => "literal_organization",
      "input" => "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:A\r\nORG:A\\;B\r\nEND:VCARD\r\n",
      "edit" => nil,
      "output" => Lutaml::Vcard::Card.from_vobject(
        "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:A\r\nORG:A\\;B\r\nEND:VCARD\r\n",
      ).to_vobject,
    },
  ],
  "error_cases" => [
    "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n",
    "BEGIN:VCARD\r\nEND:VCALENDAR\r\n",
    "BEGIN:VCARD\r\nFN:Jane\r\n",
    "BEGIN:VCARD\r\nFN\r\nEND:VCARD\r\n",
    "VCARD:wrong shape\r\n",
    'TEL;TYPE="unterminated:123',
  ].map do |input|
    {
      "input" => input,
      "error" => begin
        Lutaml::Vcard::Card.from_vobject(input)
        "NO ERROR"
      rescue StandardError => e
        e.class.name
      end,
    }
  end,
}

puts JSON.pretty_generate(
  "generator" => "tests/fixtures/content_lines_parity/generate.rb",
  "ruby_commit" => RUBY_COMMIT,
  "vobject" => vobject,
  "vformat" => vformat,
  "vcard" => vcard,
)

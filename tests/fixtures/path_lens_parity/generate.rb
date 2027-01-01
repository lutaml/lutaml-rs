#!/usr/bin/env ruby
# frozen_string_literal: true

# Generates the Ruby oracle for the neutral-value Lutaml::Path Lens/View
# surface (Ruby `lib/lutaml/path.rb`, `path/lens.rb`, `path/view.rb`).
# Usage:
#
#   bundle exec ruby tests/fixtures/path_lens_parity/generate.rb /path/to/lutaml

require "json"
require "pathname"
require "shellwords"

root = ARGV[0] || ENV["LUTAML_RUBY"]
abort "usage: generate.rb <lutaml-root>" unless root

$LOAD_PATH.unshift(File.join(root, "lib"))
require "lutaml/path"

RUBY_COMMIT = begin
  `git -C #{root.shellescape} rev-parse HEAD`.strip
rescue StandardError
  ""
end

def error_kind(error)
  case error
  when Lutaml::Path::MissingPathError then "missing"
  when Lutaml::Path::AmbiguousPathError then "ambiguous"
  when Lutaml::Path::WriteError then "write"
  else raise "unexpected error #{error.class}: #{error.message}"
  end
end

def capture
  { "result" => yield }
rescue Lutaml::Path::MissingPathError, Lutaml::Path::AmbiguousPathError,
       Lutaml::Path::WriteError => e
  { "error" => { "kind" => error_kind(e), "message" => e.message } }
end

def run_case(name, root_value, steps)
  root = JSON.parse(JSON.generate(root_value))
  results = steps.map do |step|
    op = step.fetch("op")
    path = step["path"]
    outcome = capture do
      view = Lutaml::Path.view(root, path)
      case op
      when "get"
        view.value
      when "set"
        view.set(step["value"])
      when "delete"
        view.delete
      when "delete_at"
        view.delete_at(step["index"])
      when "delete_index"
        view.delete(step["index"])
      when "insert"
        view.insert(step["value"], at: step["at"])
        nil
      when "insert_indexed"
        view.insert(step["index"], step["value"])
        nil
      when "append"
        view.append(step["value"])
        nil
      when "push"
        view.push(step["value"])
        nil
      when "merge"
        view.merge(step["value"])
        nil
      when "subview_get"
        view.at(step["subpath"]).value
      when "subview_set"
        view.at(step["subpath"]).set(step["value"])
      when "lens_get"
        Lutaml::Path.compile(path).get(root)
      when "lens_put"
        Lutaml::Path.compile(path).put(root, step["value"])
      when "lens_delete"
        Lutaml::Path.compile(path).delete(root)
      when "lens_insert"
        Lutaml::Path.compile(path).insert(root, step["value"], at: step["at"])
        nil
      when "lens_merge"
        Lutaml::Path.compile(path).merge(root, step["value"])
        nil
      else
        raise "unknown op #{op}"
      end
    end
    { "op" => op }.merge(step.reject { |key, _| key == "op" }).merge(outcome)
  end
  { "name" => name, "root" => JSON.parse(JSON.generate(root_value)),
    "steps" => results, "final_root" => JSON.parse(JSON.generate(root)) }
end

document = {
  "title" => "Standard X",
  "meta" => { "owner" => "ISO" },
  "tags" => %w[first second],
  "items" => [
    { "name" => "one", "qty" => 1 },
    { "name" => "two", "qty" => 2 },
  ],
}

contributors = {
  "contributor" => [
    { "role" => { "type" => "publisher" }, "organization" => { "name" => "ISO" } },
    { "role" => { "type" => "author" }, "organization" => { "name" => "ACME" } },
    { "role" => { "type" => "author" }, "organization" => { "name" => "IEC" } },
  ],
}

cases = [
  run_case("view_reads_and_writes", document, [
    { "op" => "get", "path" => "title" },
    { "op" => "get", "path" => "items.1.name" },
    { "op" => "get", "path" => "items.0.qty" },
    { "op" => "get", "path" => "tags.1" },
    { "op" => "get", "path" => "meta.owner" },
    { "op" => "get", "path" => "meta.missing" },
    { "op" => "set", "path" => "title", "value" => "Changed" },
    { "op" => "set", "path" => "items.1.name", "value" => "updated" },
    { "op" => "set", "path" => "items.0.qty", "value" => 11 },
    { "op" => "set", "path" => "meta.owner", "value" => "IEC" },
    { "op" => "set", "path" => "tags.0", "value" => "only" },
  ]),
  run_case("subview_projection", document, [
    { "op" => "subview_get", "path" => "items.0", "subpath" => "name" },
    { "op" => "subview_set", "path" => "items.0", "subpath" => "name", "value" => "projected" },
    { "op" => "subview_get", "path" => "meta", "subpath" => "owner" },
  ]),
  run_case("missing_final_hash_key", { "items" => [{ "name" => "a" }] }, [
    { "op" => "get", "path" => "items.0.qty" },
    { "op" => "set", "path" => "items.0.qty", "value" => 3 },
  ]),
  run_case("missing_final_hash_key_strings", { "meta" => { "owner" => "ISO" } }, [
    { "op" => "set", "path" => "meta.region", "value" => "CH" },
    { "op" => "get", "path" => "meta.region" },
  ]),
  run_case("deletes_keys_and_elements", document, [
    { "op" => "delete", "path" => "title" },
    { "op" => "delete", "path" => "meta.owner" },
    { "op" => "delete", "path" => "items.0" },
  ]),
  run_case("delete_missing_hash_key", {}, [
    { "op" => "delete", "path" => "missing" },
  ]),
  run_case("collection_mutations", document, [
    { "op" => "append", "path" => "items", "value" => { "name" => "three", "qty" => 3 } },
    { "op" => "insert", "path" => "items", "at" => 0, "value" => { "name" => "zero", "qty" => 0 } },
    { "op" => "insert", "path" => "items", "at" => 1, "value" => { "name" => "mid", "qty" => 9 } },
    { "op" => "delete_at", "path" => "items", "index" => 1 },
  ]),
  run_case("positional_collection_forms", { "items" => [1, 2] }, [
    { "op" => "insert_indexed", "path" => "items", "index" => 0, "value" => 9 },
    { "op" => "insert_indexed", "path" => "items", "index" => 1, "value" => 8 },
    { "op" => "push", "path" => "items", "value" => 3 },
    { "op" => "delete_index", "path" => "items", "index" => 1 },
    { "op" => "get", "path" => "items" },
  ]),
  run_case("plain_hash_and_array_structures", {
    "items" => [{ "name" => "a" }, { "name" => "b" }],
  }, [
    { "op" => "set", "path" => "items.0.name", "value" => "z" },
    { "op" => "append", "path" => "items", "value" => { "name" => "c" } },
    { "op" => "delete", "path" => "items.1" },
    { "op" => "get", "path" => "items" },
  ]),
  run_case("root_array_operations", [{ "name" => "a" }, { "name" => "b" }], [
    { "op" => "set", "path" => "1", "value" => { "name" => "changed" } },
    { "op" => "merge", "path" => "1", "value" => { "qty" => 2 } },
    { "op" => "get", "path" => "1" },
  ]),
  run_case("escaped_literal_key", { "a.b" => { "c:d" => 1 } }, [
    { "op" => "get", "path" => 'a\.b.c:d' },
    { "op" => "set", "path" => 'a\.b.c:d', "value" => 2 },
    { "op" => "get", "path" => 'a\.b.c:d' },
  ]),
  run_case("shallow_merge_hashes", { "meta" => { "a" => 1 } }, [
    { "op" => "merge", "path" => "meta", "value" => { "b" => 2, "a" => 9 } },
    { "op" => "get", "path" => "meta" },
  ]),
  run_case("merge_into_non_object", { "a" => 1 }, [
    { "op" => "merge", "path" => "a", "value" => { "b" => 2 } },
  ]),
  run_case("filtered_unique_read_and_write", contributors, [
    { "op" => "get", "path" => "contributor[role.type='publisher'].organization.name" },
    { "op" => "set", "path" => "contributor[role.type='publisher'].organization.name", "value" => "IEC" },
    { "op" => "get", "path" => "contributor[role.type='publisher'].organization.name" },
  ]),
  run_case("deep_wildcard_unique_read", contributors, [
    { "op" => "get", "path" => "contributor.**[name='ACME']" },
  ]),
  run_case("ambiguous_filtered_read", contributors, [
    { "op" => "get", "path" => "contributor[role.type='author'].organization.name" },
  ]),
  run_case("ambiguous_exists_read", contributors, [
    { "op" => "get", "path" => "contributor[exists].organization.name" },
  ]),
  run_case("ambiguous_wildcard_read", contributors, [
    { "op" => "get", "path" => "contributor.*.name" },
  ]),
  run_case("ambiguous_filtered_write", contributors, [
    { "op" => "set", "path" => "contributor[role.type='author']", "value" => "x" },
  ]),
  run_case("ambiguous_concrete_collection_path", contributors, [
    { "op" => "get", "path" => "contributor.organization.name" },
  ]),
  run_case("missing_intermediate_write", document, [
    { "op" => "set", "path" => "ghost.name", "value" => "x" },
  ]),
  run_case("missing_collection_index_write", document, [
    { "op" => "set", "path" => "items.9.name", "value" => "x" },
    { "op" => "set", "path" => "items.2.name", "value" => "x" },
  ]),
  run_case("collection_operation_errors", document, [
    { "op" => "append", "path" => "title", "value" => "x" },
    { "op" => "insert", "path" => "items", "at" => 9, "value" => { "name" => "x" } },
    { "op" => "insert", "path" => "items", "at" => -1, "value" => { "name" => "x" } },
  ]),
  run_case("compiled_lens_reread_and_write", { "items" => [{ "name" => "a" }] }, [
    { "op" => "lens_get", "path" => "items.1" },
    { "op" => "lens_put", "path" => "items.1", "value" => { "name" => "b" } },
    { "op" => "lens_get", "path" => "items.0.name" },
    { "op" => "lens_put", "path" => "items.0.name", "value" => "first" },
  ]),
  run_case("compiled_lens_ambiguous", document, [
    { "op" => "lens_get", "path" => "items.name" },
    { "op" => "lens_put", "path" => "items.name", "value" => "x" },
  ]),
  run_case("compiled_lens_insert_and_merge", { "items" => [1], "meta" => { "a" => 1 } }, [
    { "op" => "lens_insert", "path" => "items", "value" => 2, "at" => 0 },
    { "op" => "lens_merge", "path" => "meta", "value" => { "b" => 2 } },
  ]),
  run_case("compiled_lens_delete", document, [
    { "op" => "lens_delete", "path" => "items.1" },
    { "op" => "lens_delete", "path" => "tags" },
    { "op" => "lens_get", "path" => "items" },
  ]),
]

# Compiled lens identity and normalization.
compiled = Lutaml::Path.compile("items.0.name")
same = Lutaml::Path.compile("items.0.name")
different = Lutaml::Path.compile("items.1.name")
identity = {
  "text" => compiled.to_s,
  "equal_same" => compiled == same,
  "equal_different" => compiled == different,
  "joined_text" => compiled.join(Lutaml::Path.compile("x")).to_s,
}

payload = {
  "generator" => "tests/fixtures/path_lens_parity/generate.rb",
  "ruby_commit" => RUBY_COMMIT,
  "cases" => cases,
  "identity" => identity,
}

output = Pathname.new(__dir__).join("cases.json")
output.write("#{JSON.pretty_generate(payload)}\n")
puts "wrote #{output} (#{cases.length} cases)"

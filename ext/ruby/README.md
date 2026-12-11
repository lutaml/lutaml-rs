# lutaml-rs Ruby bindings

From this directory in a lutaml-rs checkout, run `bundle install` and
`bundle exec rake compile:dev spec`. Building from source uses Rust, Ruby
headers, and the root crate through a Cargo path dependency.

`require "lutaml_rs"` loads the native extension. Use
`LutamlRs.validate_bundle` to report the compiled bundle's identity as a hash
with `:id` (its root model ID), `:version`, and `:checksum`. Use
`LutamlRs::Record.parse(instance_json).serialize` to round-trip a record in
portable JSON. Parsing runs the generated model's validation and raises
`ArgumentError` for invalid instances.

The build validates the repository's Ruby interop bundle, computes its
canonical checksum, and generates the record type and codecs. Use the Ruby LML
tools to verify other bundle files.

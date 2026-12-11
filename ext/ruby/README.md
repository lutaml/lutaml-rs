# lutaml-rs Ruby bindings

From this directory in a lutaml-rs checkout, run `bundle install` and
`bundle exec rake compile:dev spec`. Building from source uses Rust, Ruby
headers, and the root crate through a Cargo path dependency.

`require "lutaml_rs"` loads the native extension. Use
`LutamlRs.validate_bundle(bundle_json)` to check a portable LML bundle and
`LutamlRs::Record.parse(instance_json).serialize` to round-trip a record in
portable JSON. Invalid input raises `ArgumentError` with the Rust contract error.

Cargo generates the record type and codecs from the repository's Ruby
interop fixture at build time. Bundle validation checks the LML document
independently and does not register instance types.

The native validator calls the root crate's LML loader, which currently
requires its `generator` feature. That feature brings YAML parsing and
checksum dependencies into the native build, even though the Ruby API
accepts JSON only.

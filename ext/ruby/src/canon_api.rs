//! Canonical-equivalence entries over canon-rs (compiled with
//! `--features canon`).
//!
//! The default build does not compile canon-rs; enabling the extension's
//! optional `canon` feature (which turns on `lutaml-rs/canon`) exposes the
//! same canonical forms, digests, equivalence oracle and structured diff as
//! the Rust `lutaml_rs::canon` module and the Python/WASM surfaces.

use lutaml_rs::canon::{self, CanonError, Format};
use magnus::{function, prelude::*, Error, RModule, Ruby, Value};

use crate::convert::ruby_string;
use crate::errors::argument;

fn canon_error(ruby: &Ruby, error: CanonError) -> Error {
    argument(ruby, error.to_string())
}

fn format_arg(ruby: &Ruby, value: Value, label: &str) -> Result<Format, Error> {
    let text = ruby_string(ruby, value, label)?;
    Format::from_name(&text).map_err(|error| canon_error(ruby, error))
}

fn profile_arg(ruby: &Ruby, value: Value) -> Result<canon::Profile, Error> {
    let text = ruby_string(ruby, value, "profile")?;
    canon::parse_profile(&text).map_err(|error| canon_error(ruby, error))
}

pub(crate) fn canonical_form(ruby: &Ruby, format: Value, input: Value) -> Result<String, Error> {
    let format = format_arg(ruby, format, "format")?;
    let input = ruby_string(ruby, input, "input")?;
    canon::canonical_form(format, &input).map_err(|error| canon_error(ruby, error))
}

pub(crate) fn canonical_digest(ruby: &Ruby, format: Value, input: Value) -> Result<String, Error> {
    let format = format_arg(ruby, format, "format")?;
    let input = ruby_string(ruby, input, "input")?;
    canon::canonical_digest(format, &input).map_err(|error| canon_error(ruby, error))
}

pub(crate) fn canonical_equivalent(
    ruby: &Ruby,
    format: Value,
    first: Value,
    second: Value,
) -> Result<bool, Error> {
    let format = format_arg(ruby, format, "format")?;
    let first = ruby_string(ruby, first, "first")?;
    let second = ruby_string(ruby, second, "second")?;
    canon::equivalent(format, &first, &second).map_err(|error| canon_error(ruby, error))
}

pub(crate) fn canonical_equivalent_with_profile(
    ruby: &Ruby,
    format: Value,
    first: Value,
    second: Value,
    profile: Value,
) -> Result<bool, Error> {
    let format = format_arg(ruby, format, "format")?;
    let first = ruby_string(ruby, first, "first")?;
    let second = ruby_string(ruby, second, "second")?;
    let profile = profile_arg(ruby, profile)?;
    canon::equivalent_with_profile(format, &first, &second, profile)
        .map_err(|error| canon_error(ruby, error))
}

/// `canonical_diff(format, first, second, profile = nil)` returns the
/// structured comparison as a Ruby Hash with Symbol keys.
pub(crate) fn canonical_diff(ruby: &Ruby, args: &[Value]) -> Result<Value, Error> {
    if args.len() < 3 || args.len() > 4 {
        return Err(argument(
            ruby,
            format!(
                "canonical_diff: expected 3..=4 arguments, got {}",
                args.len()
            ),
        ));
    }
    let format = format_arg(ruby, args[0], "format")?;
    let first = ruby_string(ruby, args[1], "first")?;
    let second = ruby_string(ruby, args[2], "second")?;
    let profile = match args.get(3).copied().filter(|value| !value.is_nil()) {
        Some(value) => Some(profile_arg(ruby, value)?),
        None => None,
    };
    let result = match profile {
        Some(profile) => canon::diff_with_profile(format, &first, &second, profile),
        None => canon::diff(format, &first, &second),
    }
    .map_err(|error| canon_error(ruby, error))?;
    let hash = ruby.hash_new();
    hash.aset(ruby.to_symbol("format"), format.as_str())?;
    hash.aset(ruby.to_symbol("profile"), result.profile.as_str())?;
    hash.aset(ruby.to_symbol("equivalent"), result.equivalent)?;
    let differences = ruby.ary_new_capa(result.differences.len());
    for difference in &result.differences {
        let entry = ruby.hash_new();
        entry.aset(ruby.to_symbol("path"), difference.path.as_str())?;
        entry.aset(ruby.to_symbol("dimension"), difference.dimension.as_str())?;
        entry.aset(ruby.to_symbol("code"), difference.code.as_str())?;
        entry.aset(ruby.to_symbol("reason"), difference.reason.as_str())?;
        entry.aset(ruby.to_symbol("normative"), difference.normative)?;
        differences.push(entry)?;
    }
    hash.aset(ruby.to_symbol("differences"), differences)?;
    Ok(hash.as_value())
}

pub(crate) fn init(_ruby: &Ruby, native: RModule) -> Result<(), Error> {
    native.define_singleton_method("canonical_form", function!(canonical_form, 2))?;
    native.define_singleton_method("canonical_digest", function!(canonical_digest, 2))?;
    native.define_singleton_method("canonical_equivalent", function!(canonical_equivalent, 3))?;
    native.define_singleton_method(
        "canonical_equivalent_with_profile",
        function!(canonical_equivalent_with_profile, 4),
    )?;
    native.define_singleton_method("canonical_diff", function!(canonical_diff, -1))?;
    Ok(())
}

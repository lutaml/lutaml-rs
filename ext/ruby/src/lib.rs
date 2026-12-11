use lutaml_rs::ContractError;
use magnus::{function, method, prelude::*, Error, RHash, Ruby};

pub use lutaml_rs::{contracts, values};

include!(concat!(env!("OUT_DIR"), "/wiring.rs"));

fn argument_error(ruby: &Ruby, error: &ContractError) -> Error {
    Error::new(ruby.exception_arg_error(), error.to_string())
}

fn validate_bundle(ruby: &Ruby) -> Result<RHash, Error> {
    let identity = ruby.hash_new();
    identity.aset(ruby.to_symbol("id"), BUNDLE_ID)?;
    identity.aset(ruby.to_symbol("version"), BUNDLE_VERSION)?;
    identity.aset(ruby.to_symbol("checksum"), BUNDLE_CHECKSUM)?;
    Ok(identity)
}

#[magnus::wrap(class = "LutamlRs::Record", free_immediately)]
struct RubyRecord(Record);

impl RubyRecord {
    fn parse(ruby: &Ruby, json: String) -> Result<Self, Error> {
        let record = read_record(&json).map_err(|error| argument_error(ruby, &error))?;
        record.validate().map_err(|error| {
            Error::new(
                ruby.exception_arg_error(),
                format!("{} at {}/{}", error.reason, error.model_id, error.attribute),
            )
        })?;
        Ok(Self(record))
    }

    fn serialize(ruby: &Ruby, record: &Self) -> Result<String, Error> {
        write_record(&record.0).map_err(|error| argument_error(ruby, &error))
    }
}

#[magnus::init(name = "lutaml_rs_native")]
fn init(ruby: &Ruby) -> Result<(), Error> {
    let module = ruby.define_module("LutamlRs")?;
    module.define_singleton_method("validate_bundle", function!(validate_bundle, 0))?;

    let record = module.define_class("Record", ruby.class_object())?;
    record.undef_default_alloc_func();
    record.define_singleton_method("parse", function!(RubyRecord::parse, 1))?;
    record.define_method("serialize", method!(RubyRecord::serialize, 0))?;
    Ok(())
}

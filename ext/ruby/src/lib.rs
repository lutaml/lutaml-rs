use lutaml_rs::{lml, ContractError, InputFormat};
use magnus::{function, method, prelude::*, Error, Ruby};

pub use lutaml_rs::{contracts, values};

include!(concat!(env!("OUT_DIR"), "/wiring.rs"));

fn argument_error(ruby: &Ruby, error: &ContractError) -> Error {
    Error::new(ruby.exception_arg_error(), error.to_string())
}

fn validate_bundle(ruby: &Ruby, json: String) -> Result<bool, Error> {
    lml::load_bundle(json.as_bytes(), InputFormat::Json)
        .map(|_| true)
        .map_err(|error| argument_error(ruby, &error))
}

#[magnus::wrap(class = "LutamlRs::Record", free_immediately)]
struct RubyRecord(Record);

impl RubyRecord {
    fn parse(ruby: &Ruby, json: String) -> Result<Self, Error> {
        read_record(&json)
            .map(Self)
            .map_err(|error| argument_error(ruby, &error))
    }

    fn serialize(ruby: &Ruby, record: &Self) -> Result<String, Error> {
        write_record(&record.0).map_err(|error| argument_error(ruby, &error))
    }
}

#[magnus::init(name = "lutaml_rs_native")]
fn init(ruby: &Ruby) -> Result<(), Error> {
    let module = ruby.define_module("LutamlRs")?;
    module.define_singleton_method("validate_bundle", function!(validate_bundle, 1))?;

    let record = module.define_class("Record", ruby.class_object())?;
    record.undef_default_alloc_func();
    record.define_singleton_method("parse", function!(RubyRecord::parse, 1))?;
    record.define_method("serialize", method!(RubyRecord::serialize, 0))?;
    Ok(())
}

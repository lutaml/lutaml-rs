#![cfg(target_arch = "wasm32")]

use lutaml_rs::{ContractError, ErrorReason};
use model_wasm::{initialize, validate_bundle, InvoiceInstance, GENERATOR_VERSION, LML_CHECKSUM};
use serde_json::{json, Value};
use wasm_bindgen_test::wasm_bindgen_test;

#[wasm_bindgen_test]
fn parses_and_serializes_a_generated_invoice() {
    initialize(GENERATOR_VERSION, LML_CHECKSUM).unwrap();
    let input =
        r#"{"amount":"9007199254740993123456789.2300","count":"9007199254740993","title":null}"#;
    validate_bundle(input).unwrap();
    let invoice = InvoiceInstance::from_json(input).unwrap();
    let output: Value = serde_json::from_str(&invoice.to_json().unwrap()).unwrap();
    assert_eq!(
        output,
        json!({"total": "9007199254740993123456789.2300", "count": "9007199254740993", "title": null})
    );
}

#[wasm_bindgen_test]
fn rejects_an_invoice_missing_its_required_amount() {
    initialize(GENERATOR_VERSION, LML_CHECKSUM).unwrap();
    let input = r#"{"title":"Missing total"}"#;
    let error: ContractError =
        serde_wasm_bindgen::from_value(validate_bundle(input).unwrap_err()).unwrap();
    assert_eq!(error.reason, ErrorReason::InvalidDocument);
    assert_eq!(error.attribute.as_deref(), Some("amount"));

    let Err(parse_error) = InvoiceInstance::from_json(input) else {
        panic!("parsed an invoice without its required amount");
    };
    assert_eq!(
        serde_wasm_bindgen::from_value::<ContractError>(parse_error).unwrap(),
        error
    );
}

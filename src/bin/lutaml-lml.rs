//! `lutaml-lml` command-line entry point (Ruby `Lutaml::Model::Lml::Cli`
//! parity for the portable commands).
//!
//! Implemented in Rust:
//!
//! * `verify <bundle.json>` — load the bundle and run the materialization
//!   round-trip gate (`Lml.verify_materialization`);
//! * `generate-ruby <source> --namespace NS -o DIR` — generate standalone Ruby
//!   model files from LML source text, a file, or a directory.
//!
//! Ruby-host-only boundaries (explicitly reported, never silently empty):
//!
//! * `export <Const...> --require FILE -o FILE` requires Ruby model constants
//!   and Ruby class reflection;
//! * `import <bundle.json> --namespace NS` materializes Ruby classes and
//!   constants in the running Ruby process.

use lutaml_rs::lml::ruby_source::{parse_documents, write_ruby_sources};
use lutaml_rs::portable::{MaterializeOptions, PortableDeclaration};
use std::error::Error;

const USAGE: &str = "Usage: lutaml-lml COMMAND
  export <Const...> --require FILE -o bundle.json
  verify <bundle.json>
  import <bundle.json> --namespace NS
  generate-ruby <source> --namespace NS -o DIR

export and import require Ruby model constants and run in the Ruby host
binding; the Rust binary implements verify and generate-ruby.";

fn collapse(message: &str) -> String {
    message.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn run() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let Some(command) = args.next() else {
        return Err(USAGE.into());
    };
    let rest: Vec<String> = args.collect();
    match command.as_str() {
        "-h" | "--help" => {
            println!("{USAGE}");
            Ok(())
        }
        "verify" => verify(&rest),
        "generate-ruby" => generate_ruby_command(&rest),
        "export" => Err(
            "export requires Ruby model constants (--require loads Ruby classes); it is a Ruby-host-only boundary and is available only through the Ruby lutaml-lml executable"
                .into(),
        ),
        "import" => Err(
            "import materializes Ruby classes into a Ruby namespace; it is a Ruby-host-only boundary and is available only through the Ruby lutaml-lml executable"
                .into(),
        ),
        other => Err(format!(
            "invalid argument: {other} (expected export, verify, import or generate-ruby)"
        )
        .into()),
    }
}

fn verify(args: &[String]) -> Result<(), Box<dyn Error>> {
    if args.len() != 1 {
        return Err("invalid argument: expected one bundle.json path".into());
    }
    let path = &args[0];
    let text =
        std::fs::read_to_string(path).map_err(|error| format!("cannot read {path}: {error}"))?;
    let declaration = PortableDeclaration::load_json(&text)?;
    declaration.verify_materialization(&MaterializeOptions::default())?;
    Ok(())
}

fn generate_ruby_command(args: &[String]) -> Result<(), Box<dyn Error>> {
    let mut namespace: Option<String> = None;
    let mut output: Option<String> = None;
    let mut positionals: Vec<String> = Vec::new();
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--namespace" => {
                index += 1;
                namespace = Some(
                    args.get(index)
                        .ok_or("missing argument: --namespace")?
                        .clone(),
                );
            }
            "-o" | "--output" => {
                index += 1;
                output = Some(args.get(index).ok_or("missing argument: -o")?.clone());
            }
            option if option.starts_with('-') => {
                return Err(format!("invalid option: {option}").into());
            }
            value => positionals.push(value.to_string()),
        }
        index += 1;
    }
    if positionals.is_empty() {
        return Err("missing argument: source".into());
    }
    if positionals.len() > 1 {
        return Err("invalid argument: expected one source argument".into());
    }
    let namespace = namespace.ok_or("missing argument: --namespace")?;
    let output = output.ok_or("missing argument: -o")?;
    let documents = parse_documents(&positionals[0])?;
    let sources = lutaml_rs::lml::ruby_source::generate_ruby_sources(&documents, &namespace)?;
    write_ruby_sources(&sources, &output)?;
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{}", collapse(&error.to_string()));
            std::process::ExitCode::FAILURE
        }
    }
}

use lutaml_rs::contracts::TypeBindings;
use lutaml_rs::plan::PlanFormat;
use lutaml_rs::portable::{MaterializeOptions, PortableDeclaration, PortableRuntime};

fn probe(name: &str, path: &str) {
    println!("===== {name} ({path})");
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            println!("read error: {e}");
            return;
        }
    };
    let raw: serde_json::Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => {
            println!("json error: {e}");
            return;
        }
    };
    let bundle_value = if raw.get("lml_bundle").is_some() {
        raw.clone()
    } else if let Some(b) = raw.get("bundle") {
        b.clone()
    } else {
        println!("no bundle");
        return;
    };
    let declaration = match serde_json::from_value::<lutaml_rs::contracts::Bundle>(bundle_value)
        .map_err(|e| e.to_string())
        .and_then(|b| PortableDeclaration::from_bundle(&b).map_err(|e| format!("{e:?}")))
    {
        Ok(d) => d,
        Err(e) => {
            println!("declaration error: {e}");
            return;
        }
    };
    let graph = match declaration.plan_graph(PlanFormat::Xml) {
        Ok(g) => g,
        Err(e) => {
            println!("plan_graph error: {e:?}");
            return;
        }
    };
    for (id, plan) in &graph.plans {
        let rows = plan.xml_rows().map(|r| r.len()).unwrap_or(0);
        let refusals = plan.xml_hydration_refusals(&TypeBindings::new());
        println!(
            "  {id}: rows={rows} root={:?} ns={:?} ordered={:?} mixed={:?} order={:?} refusal_clauses={:?}",
            plan.root,
            plan.namespace,
            plan.ordered,
            plan.mixed_content,
            plan.element_order,
            refusals.iter().map(|r| r.clause_id()).collect::<Vec<_>>()
        );
        if let Some(rows) = plan.xml_rows() {
            for row in rows {
                println!("    {:?} attr={:?} spell={:?} ns={:?} plan={:?} when={:?} disc={:?} cdata={:?}",
                    row.kind, row.attribute, row.spelling, row.ns, row.plan,
                    row.when_attribute.as_ref().map(|w| w.len()), row.discriminator.is_some(), row.cdata);
            }
        }
    }
    match PortableRuntime::new(declaration, MaterializeOptions::default()) {
        Ok(runtime) => {
            println!("  runtime ok");
            let _ = &runtime;
        }
        Err(e) => println!("  runtime error: {e:?}"),
    }
}

#[test]
fn probe_fixtures() {
    probe("xml_oracle", "tests/fixtures/xml_oracle.json");
    probe("sequence_parity", "tests/fixtures/sequence_parity/bundle.json");
    probe("when_attribute", "tests/fixtures/when_attribute_parity/cases.json");
    probe("ruby_parity", "tests/fixtures/ruby-parity.json");
}

//! Real-code-path workloads for the performance ledger.

use crate::alloc;
use crate::fixtures::{
    load_fixture_text, validate_expressir_fixture, EXPECTED_LML_CLASSES, EXPECTED_LML_ENUMS,
    EXPECTED_LML_INSTANCES, EXPECTED_PLAN_GRAPH_PLANS, EXPRESSIR_KV, EXPRESSIR_PLAN, LML_MODELS,
    PORTABLE_BUNDLE, ROOT_MODEL, ROOT_PLAN,
};
use crate::ledger::{sha256_tagged, FixtureRecord, WorkloadRecord};
use lutaml_rs::executor::{Executor, HydratedDocument};
use lutaml_rs::lml::{
    from_xml as lml_from_xml, parse_lml, to_json as lml_to_json, HydratedInstance, LmlRuntime,
};
use lutaml_rs::plan::PlanGraph;
use lutaml_rs::portable::{
    MaterializeOptions, PortableDeclaration, PortableRuntime, RuntimeDocument,
};
use lutaml_rs::value::Value;
use std::collections::BTreeMap;
use std::hint::black_box;
use std::rc::Rc;
use std::time::Instant;

pub struct Workload {
    pub name: &'static str,
    pub group: &'static str,
    pub lane: &'static str,
    pub description: &'static str,
    pub execute: Box<dyn Fn()>,
    pub verify: Box<dyn Fn() -> Result<String, String>>,
}

impl Workload {
    pub fn run(&self, iterations: usize, warmup: usize) -> Result<WorkloadRecord, String> {
        let output_sha256 = (self.verify)()?;
        if !output_sha256.starts_with("sha256:") || output_sha256.len() <= 7 {
            return Err(format!(
                "workload {} verify returned a malformed digest",
                self.name
            ));
        }
        for _ in 0..warmup {
            (self.execute)();
        }
        let mut walls = Vec::with_capacity(iterations);
        for _ in 0..iterations {
            let start = Instant::now();
            (self.execute)();
            let elapsed = start.elapsed().as_nanos();
            walls.push(elapsed.min(u64::MAX as u128) as u64);
        }
        walls.sort_unstable();
        let wall_ns_min = walls[0];
        let wall_ns_max = walls[walls.len() - 1];
        let wall_ns_median = if walls.len() % 2 == 1 {
            walls[walls.len() / 2]
        } else {
            let lower = walls[walls.len() / 2 - 1] as u128;
            let upper = walls[walls.len() / 2] as u128;
            ((lower + upper) / 2) as u64
        };
        let wall_ns_mean = walls.iter().map(|wall| *wall as f64).sum::<f64>() / walls.len() as f64;

        alloc::start();
        (self.execute)();
        let stats = alloc::stop();

        Ok(WorkloadRecord {
            unit: "operation",
            group: self.group.to_string(),
            lane: self.lane.to_string(),
            description: self.description.to_string(),
            iterations,
            warmup,
            wall_ns_min,
            wall_ns_median,
            wall_ns_mean,
            wall_ns_max,
            alloc_count: stats.alloc_count,
            alloc_bytes: stats.alloc_bytes,
            peak_live_bytes: stats.peak_live_bytes,
            output_sha256,
        })
    }
}

pub struct Prepared {
    pub workloads: Vec<Workload>,
    pub fixtures: BTreeMap<String, FixtureRecord>,
}

struct ExecutorContext {
    executor: Executor,
    graph: PlanGraph,
    doc: Value,
    hydrated: HydratedDocument,
    expected_nodes: usize,
}

struct PortableContext {
    declaration: PortableDeclaration,
    runtime: PortableRuntime,
    input: Rc<String>,
    doc: Value,
    hydrated: HydratedDocument,
    expected_nodes: usize,
}

struct LmlContext {
    source: Rc<String>,
    runtime: LmlRuntime,
    json_text: String,
}

fn add_executor_workloads(
    workloads: &mut Vec<Workload>,
    fixtures: &mut BTreeMap<String, FixtureRecord>,
) -> Result<(), String> {
    let (kv_text, kv_record) = load_fixture_text(EXPRESSIR_KV)?;
    fixtures.insert("expressir_kv".into(), kv_record);
    let (plan_text, plan_record) = load_fixture_text(EXPRESSIR_PLAN)?;
    fixtures.insert("expressir_plan".into(), plan_record);

    let kv_text = Rc::new(kv_text);
    let plan_text = Rc::new(plan_text);
    let doc = Value::parse_json(&kv_text).map_err(|e| format!("expressir_kv.json: {e}"))?;
    let counts = validate_expressir_fixture(&doc)?;
    let graph =
        PlanGraph::from_json(&plan_text).map_err(|e| format!("expressir_plan.json: {e}"))?;
    if graph.plans.len() != EXPECTED_PLAN_GRAPH_PLANS {
        return Err(format!(
            "expressir plan graph has {} plans, expected {EXPECTED_PLAN_GRAPH_PLANS}",
            graph.plans.len()
        ));
    }
    let executor = Executor::new();
    let hydrated = executor
        .hydrate(&graph, ROOT_PLAN, &doc)
        .map_err(|e| format!("expressir hydration setup: {e}"))?;
    if hydrated.nodes.len() != counts.nodes {
        return Err(format!(
            "expressir hydration produced {} nodes, expected {}",
            hydrated.nodes.len(),
            counts.nodes
        ));
    }
    let expected_nodes = counts.nodes;
    let ctx = Rc::new(ExecutorContext {
        executor,
        graph,
        doc,
        hydrated,
        expected_nodes,
    });

    let plan_load_expected = EXPECTED_PLAN_GRAPH_PLANS;
    workloads.push(Workload {
        name: "executor.plan_load",
        group: "executor",
        lane: "default",
        description: "PlanGraph::from_json over the expressir-shaped plan graph",
        execute: {
            let text = Rc::clone(&plan_text);
            Box::new(move || {
                let graph = PlanGraph::from_json(&text).expect("plan graph must load");
                black_box(&graph);
            })
        },
        verify: {
            let text = Rc::clone(&plan_text);
            Box::new(move || {
                let graph =
                    PlanGraph::from_json(&text).map_err(|e| format!("plan graph load: {e}"))?;
                if graph.plans.len() != plan_load_expected {
                    return Err(format!(
                        "plan graph has {} plans, expected {plan_load_expected}",
                        graph.plans.len()
                    ));
                }
                let json = graph
                    .to_json()
                    .map_err(|e| format!("plan graph serialize: {e}"))?;
                Ok(sha256_tagged(json.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "executor.expressir.hydrate",
        group: "executor",
        lane: "default",
        description: "Executor::hydrate of the expressir-shaped KV document",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .executor
                    .hydrate(&ctx.graph, ROOT_PLAN, &ctx.doc)
                    .expect("hydrate must succeed");
                black_box(&out);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .executor
                    .hydrate(&ctx.graph, ROOT_PLAN, &ctx.doc)
                    .map_err(|e| format!("hydrate: {e}"))?;
                if out.nodes.len() != ctx.expected_nodes {
                    return Err(format!(
                        "hydrate produced {} nodes, expected {}",
                        out.nodes.len(),
                        ctx.expected_nodes
                    ));
                }
                let root = out.root_node();
                if root.model != ROOT_MODEL || root.plan_id != ROOT_PLAN {
                    return Err(format!("hydrate root is {}/{}", root.plan_id, root.model));
                }
                let wire = RuntimeDocument::to_json(&out)
                    .map_err(|e| format!("hydrate document wire: {e}"))?;
                Ok(sha256_tagged(wire.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "executor.expressir.emit",
        group: "executor",
        lane: "default",
        description: "Executor::emit of the hydrated expressir-shaped document",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .executor
                    .emit(&ctx.graph, ROOT_PLAN, &ctx.hydrated)
                    .expect("emit must succeed");
                black_box(&out);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .executor
                    .emit(&ctx.graph, ROOT_PLAN, &ctx.hydrated)
                    .map_err(|e| format!("emit: {e}"))?;
                if out != ctx.doc {
                    return Err("emit output differs from the fixture document".into());
                }
                let json = out.to_json_string();
                Ok(sha256_tagged(json.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "executor.expressir.roundtrip",
        group: "executor",
        lane: "default",
        description: "Executor hydrate followed by emit over the expressir-shaped document",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let hydrated = ctx
                    .executor
                    .hydrate(&ctx.graph, ROOT_PLAN, &ctx.doc)
                    .expect("hydrate must succeed");
                let out = ctx
                    .executor
                    .emit(&ctx.graph, ROOT_PLAN, &hydrated)
                    .expect("emit must succeed");
                black_box(&out);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let hydrated = ctx
                    .executor
                    .hydrate(&ctx.graph, ROOT_PLAN, &ctx.doc)
                    .map_err(|e| format!("roundtrip hydrate: {e}"))?;
                let out = ctx
                    .executor
                    .emit(&ctx.graph, ROOT_PLAN, &hydrated)
                    .map_err(|e| format!("roundtrip emit: {e}"))?;
                if out != ctx.doc {
                    return Err("roundtrip output differs from the fixture document".into());
                }
                let json = out.to_json_string();
                Ok(sha256_tagged(json.as_bytes()))
            })
        },
    });

    Ok(())
}

fn add_portable_workloads(
    workloads: &mut Vec<Workload>,
    fixtures: &mut BTreeMap<String, FixtureRecord>,
) -> Result<(), String> {
    let (bundle_text, bundle_record) = load_fixture_text(PORTABLE_BUNDLE)?;
    fixtures.insert("portable_bundle".into(), bundle_record);
    let (kv_text, _) = load_fixture_text(EXPRESSIR_KV)?;
    let input = Rc::new(kv_text);
    let doc = Value::parse_json(&input).map_err(|e| format!("portable input: {e}"))?;
    let counts = validate_expressir_fixture(&doc)?;

    let declaration = PortableDeclaration::load_json(&bundle_text)
        .map_err(|e| format!("portable bundle load: {e}"))?;
    if declaration.bundle().models.len() != EXPECTED_PLAN_GRAPH_PLANS {
        return Err(format!(
            "portable bundle has {} models, expected {EXPECTED_PLAN_GRAPH_PLANS}",
            declaration.bundle().models.len()
        ));
    }
    let runtime = PortableRuntime::new(declaration.clone(), MaterializeOptions::default())
        .map_err(|e| format!("portable runtime setup: {e}"))?;
    let hydrated = runtime
        .hydrate_json(ROOT_PLAN, &input)
        .map_err(|e| format!("portable hydration setup: {e}"))?;
    if hydrated.nodes.len() != counts.nodes {
        return Err(format!(
            "portable hydration produced {} nodes, expected {}",
            hydrated.nodes.len(),
            counts.nodes
        ));
    }
    let expected_nodes = counts.nodes;
    let bundle_text = Rc::new(bundle_text);
    let ctx = Rc::new(PortableContext {
        declaration,
        runtime,
        input,
        doc,
        hydrated,
        expected_nodes,
    });

    workloads.push(Workload {
        name: "portable.declaration_load",
        group: "portable",
        lane: "default",
        description: "PortableDeclaration::load_json over the expressir-shaped bundle",
        execute: {
            let text = Rc::clone(&bundle_text);
            Box::new(move || {
                let declaration =
                    PortableDeclaration::load_json(&text).expect("portable declaration must load");
                black_box(&declaration);
            })
        },
        verify: {
            let text = Rc::clone(&bundle_text);
            Box::new(move || {
                let declaration = PortableDeclaration::load_json(&text)
                    .map_err(|e| format!("portable declaration load: {e}"))?;
                if declaration.bundle().models.len() != EXPECTED_PLAN_GRAPH_PLANS {
                    return Err("portable declaration model count changed".into());
                }
                Ok(sha256_tagged(declaration.canonical_json().as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "portable.runtime_new",
        group: "portable",
        lane: "default",
        description: "PortableRuntime::new: materialize declaration and compile KV plan graphs",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let runtime =
                    PortableRuntime::new(ctx.declaration.clone(), MaterializeOptions::default())
                        .expect("portable runtime must build");
                black_box(&runtime);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let runtime =
                    PortableRuntime::new(ctx.declaration.clone(), MaterializeOptions::default())
                        .map_err(|e| format!("portable runtime build: {e}"))?;
                let graph = runtime
                    .graph(lutaml_rs::plan::PlanFormat::Json)
                    .ok_or("portable runtime has no JSON plan graph")?;
                if graph.plans.len() != EXPECTED_PLAN_GRAPH_PLANS {
                    return Err("portable runtime JSON plan graph count changed".into());
                }
                Ok(sha256_tagged(
                    runtime.declaration().canonical_json().as_bytes(),
                ))
            })
        },
    });

    workloads.push(Workload {
        name: "portable.hydrate",
        group: "portable",
        lane: "default",
        description: "PortableRuntime::hydrate_json over the expressir-shaped document",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .runtime
                    .hydrate_json(ROOT_PLAN, &ctx.input)
                    .expect("portable hydrate must succeed");
                black_box(&out);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .runtime
                    .hydrate_json(ROOT_PLAN, &ctx.input)
                    .map_err(|e| format!("portable hydrate: {e}"))?;
                if out.nodes.len() != ctx.expected_nodes {
                    return Err(format!(
                        "portable hydrate produced {} nodes, expected {}",
                        out.nodes.len(),
                        ctx.expected_nodes
                    ));
                }
                if out.root_node().model != ROOT_MODEL {
                    return Err("portable hydrate root model changed".into());
                }
                let wire = RuntimeDocument::to_json(&out)
                    .map_err(|e| format!("portable document wire: {e}"))?;
                Ok(sha256_tagged(wire.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "portable.emit",
        group: "portable",
        lane: "default",
        description: "PortableRuntime::emit_json over the hydrated expressir-shaped document",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .runtime
                    .emit_json(&ctx.hydrated)
                    .expect("portable emit must succeed");
                black_box(&out);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .runtime
                    .emit_json(&ctx.hydrated)
                    .map_err(|e| format!("portable emit: {e}"))?;
                let value = Value::parse_json(&out)
                    .map_err(|e| format!("portable emitted JSON parse: {e}"))?;
                if value != ctx.doc {
                    return Err("portable emit output differs from the fixture document".into());
                }
                Ok(sha256_tagged(out.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "portable.roundtrip",
        group: "portable",
        lane: "default",
        description: "PortableRuntime::round_trip_json over the expressir-shaped document",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .runtime
                    .round_trip_json(ROOT_PLAN, &ctx.input)
                    .expect("portable roundtrip must succeed");
                black_box(&out);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx
                    .runtime
                    .round_trip_json(ROOT_PLAN, &ctx.input)
                    .map_err(|e| format!("portable roundtrip: {e}"))?;
                let value = Value::parse_json(&out)
                    .map_err(|e| format!("portable roundtrip JSON parse: {e}"))?;
                if value != ctx.doc {
                    return Err(
                        "portable roundtrip output differs from the fixture document".into(),
                    );
                }
                Ok(sha256_tagged(out.as_bytes()))
            })
        },
    });

    Ok(())
}

fn lml_summary(instances: &[HydratedInstance]) -> (String, usize) {
    let mut summary = String::new();
    let mut attributes = 0usize;
    for instance in instances {
        summary.push_str(instance.name.as_deref().unwrap_or(""));
        summary.push(':');
        summary.push_str(instance.type_name.as_deref().unwrap_or(""));
        summary.push('=');
        summary.push_str(&instance.attributes.len().to_string());
        summary.push('\n');
        attributes += instance.attributes.len();
    }
    (summary, attributes)
}

fn add_lml_workloads(
    workloads: &mut Vec<Workload>,
    fixtures: &mut BTreeMap<String, FixtureRecord>,
) -> Result<(), String> {
    let (source, record) = load_fixture_text(LML_MODELS)?;
    fixtures.insert("lml_models".into(), record);
    let source = Rc::new(source);
    let runtime = LmlRuntime::from_lml(&source).map_err(|e| format!("lml fixture compile: {e}"))?;
    if runtime.model().classes.len() != EXPECTED_LML_CLASSES {
        return Err(format!(
            "lml fixture compiled {} classes, expected {EXPECTED_LML_CLASSES}",
            runtime.model().classes.len()
        ));
    }
    if runtime.model().enums.len() != EXPECTED_LML_ENUMS {
        return Err(format!(
            "lml fixture compiled {} enums, expected {EXPECTED_LML_ENUMS}",
            runtime.model().enums.len()
        ));
    }
    if runtime.all_instances().len() != EXPECTED_LML_INSTANCES {
        return Err(format!(
            "lml fixture has {} instances, expected {EXPECTED_LML_INSTANCES}",
            runtime.all_instances().len()
        ));
    }
    let json_text = runtime
        .to_json()
        .map_err(|e| format!("lml fixture json transfer: {e}"))?;
    let xml_text = runtime
        .to_xml()
        .map_err(|e| format!("lml fixture xml transfer: {e}"))?;
    let xml_text = Rc::new(xml_text);
    let ctx = Rc::new(LmlContext {
        source,
        runtime,
        json_text,
    });
    let xml_text = Rc::clone(&xml_text);
    let expected_json = ctx.json_text.clone();
    let expected_xml = Rc::clone(&xml_text);

    workloads.push(Workload {
        name: "lml.parse",
        group: "lml",
        lane: "default",
        description: "parse_lml over the generated LML model document",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let document = parse_lml(&ctx.source).expect("lml parse must succeed");
                black_box(&document);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let document = parse_lml(&ctx.source).map_err(|e| format!("lml parse: {e}"))?;
                if document.classes.len() != EXPECTED_LML_CLASSES
                    || document.enums.len() != EXPECTED_LML_ENUMS
                {
                    return Err(format!(
                        "lml parsed {} classes / {} enums",
                        document.classes.len(),
                        document.enums.len()
                    ));
                }
                let json =
                    lml_to_json(&document).map_err(|e| format!("lml parse transfer: {e}"))?;
                Ok(sha256_tagged(json.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "lml.runtime_load",
        group: "lml",
        lane: "default",
        description: "LmlRuntime::from_lml: parse, compile model view and hydrate-ready runtime",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let runtime = LmlRuntime::from_lml(&ctx.source).expect("lml runtime must load");
                black_box(&runtime);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let runtime =
                    LmlRuntime::from_lml(&ctx.source).map_err(|e| format!("lml runtime: {e}"))?;
                if runtime.model().classes.len() != EXPECTED_LML_CLASSES
                    || runtime.model().enums.len() != EXPECTED_LML_ENUMS
                    || runtime.all_instances().len() != EXPECTED_LML_INSTANCES
                {
                    return Err("lml runtime compiled shape changed".into());
                }
                let json = runtime
                    .to_json()
                    .map_err(|e| format!("lml runtime json: {e}"))?;
                Ok(sha256_tagged(json.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "lml.hydrate_all",
        group: "lml",
        lane: "default",
        description: "LmlRuntime::hydrate_all over the generated LML instances",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let instances = ctx.runtime.hydrate_all();
                black_box(&instances);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let instances = ctx.runtime.hydrate_all();
                if instances.len() != EXPECTED_LML_INSTANCES {
                    return Err(format!(
                        "lml hydrate_all produced {} instances",
                        instances.len()
                    ));
                }
                let first = &instances[0];
                if first.name.as_deref() != Some("inst_00_0")
                    || first.type_name.as_deref() != Some("C00")
                {
                    return Err("lml hydrate_all first instance changed".into());
                }
                let (summary, attributes) = lml_summary(&instances);
                if attributes == 0 {
                    return Err("lml hydrate_all produced no attributes".into());
                }
                Ok(sha256_tagged(summary.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "lml.transfer_json",
        group: "lml",
        lane: "default",
        description: "LmlRuntime::to_json transfer serialization",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx.runtime.to_json().expect("lml json transfer");
                black_box(&out);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            let expected = expected_json.clone();
            Box::new(move || {
                let out = ctx
                    .runtime
                    .to_json()
                    .map_err(|e| format!("lml json transfer: {e}"))?;
                if out != expected {
                    return Err("lml json transfer bytes changed".into());
                }
                Ok(sha256_tagged(out.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "lml.transfer_xml",
        group: "lml",
        lane: "default",
        description: "LmlRuntime::to_xml transfer serialization",
        execute: {
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let out = ctx.runtime.to_xml().expect("lml xml transfer");
                black_box(&out);
            })
        },
        verify: {
            let ctx = Rc::clone(&ctx);
            let expected = expected_xml.clone();
            Box::new(move || {
                let out = ctx
                    .runtime
                    .to_xml()
                    .map_err(|e| format!("lml xml transfer: {e}"))?;
                if out != *expected {
                    return Err("lml xml transfer bytes changed".into());
                }
                Ok(sha256_tagged(out.as_bytes()))
            })
        },
    });

    workloads.push(Workload {
        name: "lml.transfer_xml_parse",
        group: "lml",
        lane: "default",
        description: "lml::from_xml decoding the generated transfer XML",
        execute: {
            let xml = Rc::clone(&xml_text);
            Box::new(move || {
                let document = lml_from_xml(&xml).expect("lml from_xml must succeed");
                black_box(&document);
            })
        },
        verify: {
            let xml = Rc::clone(&xml_text);
            let ctx = Rc::clone(&ctx);
            Box::new(move || {
                let document = lml_from_xml(&xml).map_err(|e| format!("lml from_xml: {e}"))?;
                if document.classes.len() != EXPECTED_LML_CLASSES
                    || document.enums.len() != EXPECTED_LML_ENUMS
                {
                    return Err("lml from_xml decoded shape changed".into());
                }
                let baseline = lml_to_json(ctx.runtime.document())
                    .map_err(|e| format!("lml baseline json: {e}"))?;
                let decoded =
                    lml_to_json(&document).map_err(|e| format!("lml decoded json: {e}"))?;
                if decoded != baseline {
                    return Err("lml from_xml semantic output differs".into());
                }
                Ok(sha256_tagged(decoded.as_bytes()))
            })
        },
    });

    Ok(())
}

pub fn prepare() -> Result<Prepared, String> {
    let mut workloads = Vec::new();
    let mut fixtures = BTreeMap::new();
    add_executor_workloads(&mut workloads, &mut fixtures)?;
    add_portable_workloads(&mut workloads, &mut fixtures)?;
    add_lml_workloads(&mut workloads, &mut fixtures)?;
    #[cfg(feature = "xml")]
    crate::xml_workloads::add_workloads(&mut workloads, &mut fixtures)?;
    let mut names = std::collections::BTreeSet::new();
    for workload in &workloads {
        if !names.insert(workload.name) {
            return Err(format!("duplicate workload name {}", workload.name));
        }
    }
    Ok(Prepared {
        workloads,
        fixtures,
    })
}

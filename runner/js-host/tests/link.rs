//! No product without a data module can link the host (LLP 1189 §5.12):
//! no package of the workspace depends on it but those whose plan has a
//! data module, read from the resolved dependency graph. A product is a
//! package's binary or example, built from its dependencies and its
//! dev-dependencies, so a product that links the host is built from a
//! package this finds, however the linker inlines it.
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;

const HOST: &str = "exact-runner-js-host";

/// The packages whose plan has a data module, which may depend on the
/// host: none yet.
const WITH_A_DATA_MODULE: &[&str] = &[];

fn metadata() -> Json {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
    let out = Command::new(env!("CARGO"))
        .args(["metadata", "--format-version", "1", "--offline", "--locked"])
        .current_dir(root)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

/// Each package's dependencies by name: those every build links (normal
/// and build) and those its tests and examples add.
type Graph = BTreeMap<String, (BTreeSet<String>, BTreeSet<String>)>;

fn graph(metadata: &Json) -> Graph {
    let name: BTreeMap<&str, &str> = (metadata["packages"].as_array().unwrap().iter())
        .map(|p| (p["id"].as_str().unwrap(), p["name"].as_str().unwrap()))
        .collect();
    let mut graph = Graph::new();
    for node in metadata["resolve"]["nodes"].as_array().unwrap() {
        let entry = graph
            .entry(name[node["id"].as_str().unwrap()].to_owned())
            .or_default();
        for dep in node["deps"].as_array().unwrap() {
            let to = name[dep["pkg"].as_str().unwrap()].to_owned();
            for kind in dep["dep_kinds"].as_array().unwrap() {
                match kind["kind"].as_str() {
                    Some("dev") => entry.1.insert(to.clone()),
                    _ => entry.0.insert(to.clone()),
                };
            }
        }
    }
    graph
}

/// The packages other than the host that can link it: through what every
/// build links, or through their tests' and examples' dependencies.
fn retaining(graph: &Graph) -> Vec<String> {
    let reaches = |from: &str| {
        let (mut seen, mut stack) = (BTreeSet::new(), vec![from.to_owned()]);
        while let Some(at) = stack.pop() {
            if at == HOST {
                return true;
            }
            if seen.insert(at.clone()) {
                stack.extend(graph.get(&at).into_iter().flat_map(|e| e.0.iter().cloned()));
            }
        }
        false
    };
    (graph.iter())
        .filter(|(name, _)| *name != HOST && !WITH_A_DATA_MODULE.contains(&name.as_str()))
        .filter(|(name, (_, dev))| reaches(name) || dev.iter().any(|d| reaches(d)))
        .map(|(name, _)| name.clone())
        .collect()
}

#[test]
fn no_package_without_a_data_module_can_link_the_host() {
    let graph = graph(&metadata());
    assert!(graph.contains_key(HOST), "the host is not in the workspace");
    let products = (graph.keys())
        .filter(|p| p.starts_with("exact-engine"))
        .count();
    println!("{} packages, {products} engine packages read", graph.len());
    assert_eq!(retaining(&graph), Vec::<String>::new());
}

#[test]
fn seeded_a_third_product_that_retains_the_host_is_refused() {
    let mut graph = graph(&metadata());
    // A product of the engine, not the two the byte comparison builds,
    // keeps the host through the runner (a normal edge) and through an
    // example's dependency (a dev edge).
    graph.get_mut("exact-runner").unwrap().0.insert(HOST.into());
    let through_runner = retaining(&graph);
    assert!(through_runner.contains(&"exact-engine-interim".to_owned()));
    let mut graph = self::graph(&metadata());
    graph
        .get_mut("exact-engine-shell")
        .unwrap()
        .1
        .insert(HOST.into());
    assert_eq!(retaining(&graph), ["exact-engine-shell"]);
}

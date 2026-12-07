//! Every censused module and vertex-layout pair through the Metal bake: translation,
//! `metal`, `metallib`, the bake's verification of each library against its reflected
//! interface, and the manifest's encode and decode, which verify the record again.
use super::layouts;
use crate::corpus::{Census, Digest, hex, join, short};
use exact_gpu_bake::{bake_metal, translate_metal};
use exact_gpu_device::{Stages, VertexLayout};
use exact_gpu_manifest::{
    BakedMetalVariant, MetalMathMode, MetalTarget, decode_metal_manifest, encode_metal_manifest,
    vertex_layouts_digest,
};
use std::{
    collections::BTreeMap,
    sync::{Mutex, atomic::AtomicUsize, atomic::Ordering},
};

/// A pair's bake through the manifest's own decoder.
pub fn bake(wgsl: &str, layout: &[VertexLayout]) -> Result<BakedMetalVariant, String> {
    let variant = bake_metal(wgsl, layout, MetalTarget::MacOs, MetalMathMode::DefaultFast)?;
    let bytes = encode_metal_manifest(std::slice::from_ref(&variant))?;
    let mut decoded = decode_metal_manifest(&bytes)?;
    match (decoded.pop(), decoded.is_empty()) {
        (Some(d), true) if d == variant => Ok(d),
        _ => Err("the decoded Metal manifest differs from its bake".into()),
    }
}

/// A failure's group: the compiler's first diagnostic, or the bake's first line, with
/// quoted names and line positions replaced so one defect is one group.
pub fn diagnostic(e: &str) -> String {
    let line = e
        .lines()
        .find_map(|l| l.split_once(" error: ").map(|(_, d)| d))
        .or_else(|| e.lines().next())
        .unwrap_or("");
    let mut group = String::new();
    for (i, part) in line.split('\'').enumerate() {
        group.push_str(if i % 2 == 1 { "'_'" } else { part });
    }
    group
}

type Pair<'a> = (&'a Digest, &'a str, &'a [VertexLayout]);

/// Bakes each pair on `workers` threads, returning each result in the pairs' order.
pub fn bake_all<'a>(pairs: &[Pair<'a>], workers: usize) -> Vec<Result<BakedMetalVariant, String>> {
    let next = AtomicUsize::new(0);
    let results = Mutex::new(BTreeMap::new());
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some((_, wgsl, layout)) = pairs.get(i) else {
                        break;
                    };
                    let result = bake(wgsl, layout);
                    results.lock().unwrap().insert(i, result);
                }
            });
        }
    });
    results.into_inner().unwrap().into_values().collect()
}

/// Every module and vertex-layout pair the census recorded.
pub fn pairs(c: &Census) -> Vec<Pair<'_>> {
    c.0.iter()
        .flat_map(|(digest, m)| {
            layouts(m)
                .into_values()
                .map(move |layout| (digest, m.text.as_str(), layout))
        })
        .collect()
}

pub fn workers() -> usize {
    std::env::var("CARGO_BUILD_JOBS")
        .ok()
        .and_then(|j| j.parse().ok())
        .unwrap_or(4)
}

/// The compile table: pairs, compiled, and failures by diagnostic with one module each.
pub fn compile(c: &Census) -> Result<(), String> {
    let pairs = pairs(c);
    let start = std::time::Instant::now();
    let results = bake_all(&pairs, workers());
    let mut groups = BTreeMap::<String, (usize, String)>::new();
    let (mut compiled, mut resolved) = (0, 0);
    let mut unserved = Vec::new();
    let output = std::env::var_os("EXACT_SHADER_OUTPUT").map(std::path::PathBuf::from);
    for ((digest, wgsl, layout), result) in pairs.iter().zip(&results) {
        match result {
            Ok(b) => {
                compiled += 1;
                // Each recorded pipeline over this layout finds both its entries held.
                let digest_of = vertex_layouts_digest(layout);
                for (id, v) in &c.0[*digest].variants {
                    if vertex_layouts_digest(&v.desc.vertices) != digest_of {
                        continue;
                    }
                    let stages = [(Stages::Vertex, Some(v.desc.vertex_entry))]
                        .into_iter()
                        .chain([(Stages::Fragment, v.desc.fragment_entry)]);
                    for (stage, range) in stages {
                        let Some(range) = range else { continue };
                        if b.stage(v.entry(range).as_bytes(), stage).is_none() {
                            unserved.push(format!(
                                "{} {}: {}",
                                short(*digest),
                                short(id),
                                v.entry(range)
                            ));
                        }
                    }
                    resolved += 1;
                }
            }
            Err(e) => {
                let m = &c.0[*digest];
                if let (Some(d), Ok(t)) = (&output, translate_metal(wgsl, layout)) {
                    let d = d.join(hex(*digest));
                    std::fs::create_dir_all(&d).unwrap();
                    let name = hex(&vertex_layouts_digest(layout));
                    for (stage, source) in t.stages.iter().zip(&t.sources) {
                        let file = format!("{name}.{}.metal", stage.entry_wgsl);
                        std::fs::write(d.join(file), source).unwrap();
                    }
                    std::fs::write(d.join("module.wgsl"), wgsl).unwrap();
                }
                let first = e.lines().find(|l| l.contains(" error: ")).unwrap_or("");
                let example = format!("{} {} {first}", short(*digest), join(&m.renderers));
                let group = groups.entry(diagnostic(e)).or_insert((0, example));
                group.0 += 1;
            }
        }
    }
    println!(
        "Metal pairs {}, compiled {compiled}, failed {} in {:.1} s",
        pairs.len(),
        pairs.len() - compiled,
        start.elapsed().as_secs_f64()
    );
    for (group, (count, module)) in &groups {
        println!("{count}\t{group}\t{module}");
    }
    let recorded: usize = c.0.values().map(|m| m.variants.len()).sum();
    println!("recorded pipelines {recorded}, both entries held for {resolved}");
    if !unserved.is_empty() || (groups.is_empty() && resolved != recorded) {
        return Err(format!(
            "{resolved} of {recorded} recorded pipelines resolved; entries not held: {unserved:?}"
        ));
    }
    match groups.is_empty() {
        true if compiled > 0 => Ok(()),
        true => Err("no Metal pair was baked".into()),
        false => Err(format!(
            "{} of {} pairs failed the Metal bake in {} groups",
            pairs.len() - compiled,
            pairs.len(),
            groups.len()
        )),
    }
}

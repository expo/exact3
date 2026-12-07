//! Every recorded variant is created on the Metal executor without drawing, from its
//! pair's baked libraries, and each distinct pair of entry points a module's pipelines use
//! draws one triangle there and on the reference from the WGSL, on this Mac's GPU. A
//! module's pairs are registered on one device of its own.
use super::draw::{
    DEPTH_PROBE, Outcome, make, observes_multisampled_depth, parity, pipeline_only, priority,
    reference_frame, submit,
};
use super::metal::{bake_all, pairs, workers};
use crate::corpus::{Census, Digest, Variant, join, short};
use exact_gpu_device::*;
use exact_gpu_manifest::{BakedMetalVariant, vertex_layouts_digest};
use exact_gpu_metal::MetalDevice;
use exact_gpu_wgpu::WgpuDevice;
use std::collections::BTreeMap;

fn device(variants: &[BakedMetalVariant]) -> Result<MetalDevice, String> {
    let mut d = MetalDevice::new(Default::default())?;
    d.register_shaders(variants.to_vec())?;
    Ok(d)
}

fn refused(d: &mut MetalDevice, frame: &Frame, id: u32, what: &str) -> Result<String, String> {
    match submit(d, frame, id.into())? {
        Outcome::Refused(reason) => Ok(reason),
        _ => Err(format!("{what} reached the draw")),
    }
}

/// The seeds a missing record must be refused by: an unknown key at the frame's first
/// command, a vertex layout no library was baked for and a vertex entry its pair's
/// libraries do not hold at the pipeline that names them; then the draw omitted leaves
/// the clear, which the comparison refuses.
fn seeds(
    v: &Variant,
    baked: &[BakedMetalVariant],
    native: &[u8],
    sequence: &mut u32,
) -> Result<(), String> {
    let reflection = &baked[0].reflection;
    let mut d = device(baked)?;
    *sequence += 1;
    let mut missing = make(v, reflection, *sequence * 256).frame;
    let Command::CreateBakedShaderModule(_, key, _) = &mut missing.commands[0] else {
        unreachable!()
    };
    *key = ShaderKey([0; 32]);
    let reason = refused(&mut d, &missing, *sequence, "an unregistered key")?;
    assert!(
        reason.starts_with("command 0: unknown baked shader key"),
        "{reason}"
    );
    println!("missing key: {reason}");

    *sequence += 1;
    // Without a draw: the frame's shared validation would refuse the draw's unbound buffer first.
    let mut unadmitted = pipeline_only(v, reflection, *sequence * 256);
    let at = unadmitted
        .commands
        .iter()
        .position(|c| matches!(c, Command::CreateRenderPipeline(..)))
        .unwrap();
    let Command::CreateRenderPipeline(_, desc) = &mut unadmitted.commands[at] else {
        unreachable!()
    };
    desc.vertices.push(VertexLayout {
        stride: 12,
        step: VertexStep::Instance,
        attributes: vec![],
    });
    let reason = refused(&mut d, &unadmitted, *sequence, "an unbaked vertex layout")?;
    let expected = format!("command {at}: missing Metal variant");
    assert!(reason.starts_with(&expected), "{reason}");
    println!("unbaked vertex layout: {reason}");

    *sequence += 1;
    let mut omitted = make(v, reflection, *sequence * 256);
    omitted
        .frame
        .commands
        .retain(|c| !matches!(c, Command::Draw(..)));
    let Outcome::Pixels(blank) = submit(&mut d, &omitted.frame, (*sequence).into())? else {
        return Err("draw seed was refused before readback".into());
    };
    let refusal = parity(native, &blank, omitted.colour).unwrap_err();
    assert!(refusal.starts_with("byte "), "{refusal}");
    println!("omitted draw: {refusal}");
    Ok(())
}

/// A pipeline naming a vertex entry its layouts' libraries do not hold is refused by name.
fn unserved_seed(c: &Census, baked: &BTreeMap<(Digest, Digest), BakedMetalVariant>) {
    for ((digest, layout), b) in baked {
        let Some(entry) = b.reflection.entries.iter().find(|e| {
            e.stage == Stages::Vertex && !b.stages.iter().any(|s| s.entry_wgsl == e.name)
        }) else {
            continue;
        };
        let m = &c.0[digest];
        let v = m
            .variants
            .values()
            .find(|v| vertex_layouts_digest(&v.desc.vertices) == *layout)
            .unwrap();
        let mut frame = pipeline_only(v, &b.reflection, 256);
        let offset = frame.bytes.len() as u32;
        frame.bytes.extend(entry.name.as_bytes());
        let at = frame
            .commands
            .iter()
            .position(|c| matches!(c, Command::CreateRenderPipeline(..)))
            .unwrap();
        let Command::CreateRenderPipeline(_, desc) = &mut frame.commands[at] else {
            unreachable!()
        };
        desc.vertex_entry = ByteRange {
            offset,
            length: entry.name.len() as u32,
        };
        let mut d = device(std::slice::from_ref(b)).unwrap();
        let reason = refused(&mut d, &frame, 1, "an unserved vertex entry").unwrap();
        let expected = format!(
            "command {at}: Metal variant holds no vertex entry `{}`",
            entry.name
        );
        assert!(reason.starts_with(&expected), "{reason}");
        println!("unserved vertex entry {}: {reason}", entry.name);
        return;
    }
    panic!("no baked pair leaves out a vertex entry, so the unserved seed never ran");
}

/// Each drawn pair's digest in the Vulkan ledger, by module and descriptor reference.
fn vulkan_digests() -> BTreeMap<(String, String), String> {
    let ledger = std::fs::read_to_string("parity.tsv").unwrap();
    let mut digests = BTreeMap::new();
    for line in ledger.lines() {
        let (key, row) = line.split_once('\t').unwrap();
        for cell in row.split(' ') {
            if let Some((id, digest)) = cell.split_once('=') {
                digests.insert((key.to_string(), id.to_string()), digest.to_string());
            }
        }
    }
    digests
}

/// The reference reports its adapter by name and the executor by registry ID: they draw on
/// one physical device when that name picks out exactly the device with that ID.
fn one_device(reference: &str, executor: AdapterIdentity) -> Result<(), String> {
    use objc2_metal::MTLDevice;
    let id = (u64::from(executor.vendor) << 32) | u64::from(executor.device);
    let devices = objc2_metal::MTLCopyAllDevices();
    let named = (0..devices.count())
        .map(|i| devices.objectAtIndex(i))
        .filter(|d| d.name().to_string() == reference)
        .map(|d| d.registryID())
        .collect::<Vec<_>>();
    if named != [id] {
        return Err(format!(
            "the reference adapter {reference:?} names Metal devices {named:?}, not only the \
             executor's {id}; fix: run on a Mac whose GPUs have distinct names"
        ));
    }
    Ok(())
}

/// The pairs this Mac draws at the clear colour are the pairs the Vulkan ledger holds there.
fn same_clear_pairs(
    mac: &std::collections::BTreeSet<(String, String)>,
    vulkan: &BTreeMap<(String, String), String>,
) -> Result<(), String> {
    let linux = vulkan
        .iter()
        .filter(|(_, digest)| digest.starts_with("clear:"))
        .map(|(pair, _)| pair.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let only = |a: &std::collections::BTreeSet<_>, b| a.difference(b).cloned().collect::<Vec<_>>();
    if *mac != linux {
        return Err(format!(
            "clear-colour pairs differ from the Vulkan ledger: only on Metal {:?}, only on \
             Vulkan {:?}",
            only(mac, &linux),
            only(&linux, mac)
        ));
    }
    println!("{} pairs at the clear colour, as on Vulkan", mac.len());
    Ok(())
}

#[test]
fn seeded_clear_pair_moved_on_vulkan_is_refused() {
    let pair = |m: &str| (m.to_string(), "d".to_string());
    let vulkan = BTreeMap::from([
        (pair("a"), "clear:00".to_string()),
        (pair("b"), "11".to_string()),
    ]);
    let mac = std::collections::BTreeSet::from([pair("a")]);
    same_clear_pairs(&mac, &vulkan).unwrap();
    let mut moved = vulkan.clone();
    moved.insert(pair("b"), "clear:11".into());
    let refusal = same_clear_pairs(&mac, &moved).unwrap_err();
    assert!(
        refusal.contains(r#"only on Vulkan [("b", "d")]"#),
        "{refusal}"
    );
}

pub fn run(c: &Census) -> Result<(), String> {
    let mut reference = pollster::block_on(WgpuDevice::new_native_comparison(Default::default()))?;
    let adapter = reference.adapter();
    assert_eq!(format!("{:?}", adapter.backend), "Metal");
    one_device(
        &adapter.name,
        MetalDevice::new(Default::default())?.adapter_identity(),
    )?;
    println!("adapter {} driver {}", adapter.name, adapter.driver_info);
    let pairs = pairs(c);
    let mut baked = BTreeMap::new();
    let mut failures = Vec::new();
    for ((digest, _, layout), result) in pairs.iter().zip(bake_all(&pairs, workers())) {
        match result {
            Ok(b) => {
                baked.insert((**digest, vertex_layouts_digest(layout)), b);
            }
            Err(e) => failures.push(format!("{}: {}", short(*digest), super::failure(&e))),
        }
    }
    unserved_seed(c, &baked);
    let vulkan = vulkan_digests();
    let (mut drawn, mut refusals) = (String::new(), String::new());
    let mut classes = BTreeMap::<&str, usize>::new();
    let mut against_vulkan = BTreeMap::<&str, usize>::new();
    let mut clear = std::collections::BTreeSet::new();
    let mut refused_by = BTreeMap::<String, usize>::new();
    let (mut accepted, mut sequence, mut seeded) = (0usize, 0u32, false);
    for (digest, m) in &c.0 {
        let key = short(digest);
        let module = baked
            .range((*digest, [0; 32])..=(*digest, [255; 32]))
            .map(|(_, b)| b.clone())
            .collect::<Vec<_>>();
        let Some(first) = module.first() else {
            drawn.push_str(&format!("{key}\tbake-refused\n"));
            continue;
        };
        let reflection = first.reflection.clone();
        let mut d = device(&module)?;
        let mut admitted = BTreeMap::new();
        for (id, v) in &m.variants {
            sequence += 1;
            let frame = pipeline_only(v, &reflection, sequence * 256);
            match submit(&mut d, &frame, sequence.into())? {
                Outcome::Committed => {
                    accepted += 1;
                    admitted.insert(id, v);
                }
                Outcome::Refused(reason) => {
                    let class = reason.split_once(": ").map_or(&*reason, |(_, r)| r);
                    let class = class.split(';').next().unwrap().to_string();
                    *refused_by.entry(class).or_default() += 1;
                    refusals.push_str(&format!("{key}\t{}\t{reason}\n", short(id)));
                    if !v.games.is_empty() {
                        failures.push(format!(
                            "{key} {}: {} request a refused variant: {reason}",
                            short(id),
                            join(&v.games)
                        ));
                    }
                }
                Outcome::Pixels(_) => unreachable!("a pipeline-only frame reads nothing back"),
            }
        }
        let mut entry_pairs = BTreeMap::<(&str, &str), (&[u8; 32], &Variant)>::new();
        for (id, v) in admitted {
            let pair = (
                v.entry(v.desc.vertex_entry),
                v.desc.fragment_entry.map_or("-", |r| v.entry(r)),
            );
            let best = entry_pairs.entry(pair).or_insert((id, v));
            if priority(v) > priority(best.1) {
                *best = (id, v);
            }
        }
        let mut row = Vec::new();
        let mut has_depth_probe = false;
        for ((vertex, fragment), (id, v)) in entry_pairs {
            sequence += 1;
            let probe = make(v, &reflection, sequence * 256);
            if observes_multisampled_depth(v) && !has_depth_probe {
                d.register_shaders(vec![super::metal::bake(DEPTH_PROBE, &[])?])?;
                has_depth_probe = true;
            }
            let native = match submit(&mut d, &probe.frame, sequence.into())? {
                Outcome::Pixels(bytes) => bytes,
                Outcome::Refused(e) => {
                    failures.push(format!(
                        "{key} {vertex}/{fragment}: preflighted, then refused: {e}"
                    ));
                    continue;
                }
                Outcome::Committed => unreachable!("a draw frame reads back"),
            };
            let source = reference_frame(probe.frame, &m.text);
            let compared = match submit(&mut reference, &source, sequence.into()) {
                Ok(Outcome::Pixels(bytes)) => parity(&bytes, &native, probe.colour),
                Ok(Outcome::Refused(e)) => Err(format!("reference refused {e}")),
                Ok(Outcome::Committed) => Err("reference read nothing back".into()),
                Err(e) => Err(e),
            };
            let digest = short(&exact_gpu_manifest::sha256(&native));
            let (class, detail) = match compared {
                Ok(true) => ("equal", digest),
                // Both left the clear colour: the fixed data draws nothing for these entries.
                Ok(false) => ("equal, clear", format!("clear:{digest}")),
                Err(e) => {
                    failures.push(format!("{key} {vertex}/{fragment} {e}"));
                    ("differing", e)
                }
            };
            *classes.entry(class).or_default() += 1;
            if detail.starts_with("clear:") {
                clear.insert((key.clone(), short(id)));
            }
            let beside = match vulkan.get(&(key.clone(), short(id))) {
                Some(d) if *d == detail => "as Vulkan",
                Some(_) => "unlike Vulkan",
                None => "not drawn on Vulkan",
            };
            *against_vulkan.entry(beside).or_default() += 1;
            row.push(format!("{}={detail}", short(id)));
            if !seeded && m.renderers.contains("pixel-clear") {
                seeds(v, &module, &native, &mut sequence)?;
                seeded = true;
            }
        }
        drawn.push_str(&format!("{key}\t{}\n", row.join(" ")));
    }
    let refused: usize = refused_by.values().sum();
    println!(
        "preflight accepted {accepted}, refused {refused} {refused_by:?}; drawn {classes:?}; \
         readback digests {against_vulkan:?}"
    );
    if !seeded {
        failures.push("the missing-record and omitted-draw seeds were never exercised".into());
    }
    if let Err(e) = same_clear_pairs(&clear, &vulkan) {
        failures.push(e);
    }
    if !failures.is_empty() {
        return Err(failures.join("\n"));
    }
    let preflight = format!("accepted\t{accepted}\nrefused\t{refused}\n{refusals}");
    crate::checked_file("metal-preflight.tsv", &preflight)?;
    crate::checked_file("metal-parity.tsv", &drawn)
}

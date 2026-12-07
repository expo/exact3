//! Shader compiler probes. Each probe makes one corpus pipeline, with only the shader module
//! and layouts it needs, on one executor, so a driver whose compiler fails can be searched one
//! process per probe: `EXACT_VULKAN_PROBE=<name>` selects a probe and `probe_names` prints
//! every name. `EXACT_VULKAN_PROBE_WORDS=<file>[,<file>...]` gives the Vulkan executor's probe
//! those SPIR-V files in place of the baked modules, unchecked, to try a variant of a shader:
//! one file serves every entry, or there is one for each reflected entry, in order;
//! `EXACT_VULKAN_PROBE_ENTRIES=<vertex>,<fragment>` renames its entries to match a variant (an
//! empty fragment name leaves the fragment stage out). Unset, each probe test makes every probe
//! in turn on a device of its own. Each prints the time its pipeline-creating submission took,
//! and the Vulkan executor's also the time inside its native pipeline calls, summed over the
//! threads that made them.
//! `EXACT_VULKAN_PROBE_NO_CACHE` makes the Vulkan executor's pipelines with no pipeline cache.
//!
//! `EXACT_VULKAN_PROBE_MATCH=<knob>[,<knob>...]` makes what the Vulkan executor's probes hand
//! the driver match what the reference hands it, one respect a knob (`KNOBS`); `all` is the
//! first eight, the creation settings the phones have read under that name, and `modules`
//! and `layout` are named beside it. `EXACT_VULKAN_PROBE_LOG` prints each structure handed.
//! Both are read here and nowhere else, and reach the device through
//! `model::match_reference` on this thread.
//!
//! `EXACT_VULKAN_PROBE_THREADS=<word>[,kept]` has the Vulkan executor's probes make their
//! native pipeline calls where it says, and nothing else differently: `inline` makes every
//! pipeline on the thread that asked for it, one after another, and `1`, `2`, `4` or `8`
//! makes each on a compile thread made for it, at most that many at once. With `kept` those
//! threads are made once for the frame's run of pipelines and each makes every pipeline that
//! falls to it. `made` is the executor as it was before it kept its threads: a batch's first
//! pipeline on the calling thread and each other on a thread made for it and ended with it.
//! Unset, the executor decides, as it ships: its asking thread warmed as the device opened,
//! a batch's first pipeline on that thread and each other on a kept thread, which warmed as
//! it was made, or on the asking thread where no kept thread has begun it. Under a word
//! that places the calls the device is opened cold, with no thread warmed, and makes no
//! compile thread of its own, whatever is registered with it, so a setting reads what it
//! names. A last word `warm`, after any of those, has the asking thread make and destroy the
//! executor's warming pipeline before the timed submission, and each of the probe's kept
//! threads do the same before it makes any of the frame's (`threads` below); alone it is
//! the executor as it ships, and changes nothing. It is
//! read here and nowhere else, and reaches the device through its test record. Each native
//! call is printed as a `call` row, and each timed submission's own thread as a `submit` row.
//!
//! Each launch and each pipeline probe is read over two spans in its one process. The
//! `submit` row is the pipeline-creating submission alone, on a device already made. The
//! `whole` row is the same first frame from just before its device was created, with the
//! device creation's own time beside it: either executor's device creation makes pipelines
//! of its own, which the first span leaves out and this one does not.
use super::{generated_frames::sequence, *};
use std::collections::BTreeSet;
#[path = "probe_frame.rs"]
mod frame;
#[path = "probe_models.rs"]
mod models;
#[path = "probe_threads.rs"]
mod threads;

struct Probe {
    name: String,
    origin: String,
    shader: usize,
    capabilities: Capabilities,
    frame: Frame,
}

/// Every distinct pipeline of the fixtures and the generated sequences the corpus replays.
fn probes() -> Vec<Probe> {
    let shaders = baked();
    let mut sources: Vec<_> = fixtures::cases()
        .into_iter()
        .map(|c| (c.name.to_owned(), c.capabilities, c.frames))
        .collect();
    sources.extend((0..24).map(|seed| {
        let name = format!("generated seed {seed}");
        (name, Capabilities::default(), sequence(seed))
    }));
    sources.push(("painter".into(), Capabilities::default(), vec![painter()]));
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for (origin, capabilities, frames) in sources {
        let (mut modules, mut groups, mut layouts) =
            (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
        for (n, frame) in frames.iter().enumerate() {
            let frame = rewrite(frame, &shaders);
            for command in &frame.commands {
                match command {
                    Command::CreateBakedShaderModule(h, key, requires) => {
                        modules.insert(h.index, (*key, *requires));
                    }
                    Command::CreateBindGroupLayout(h, entries) => {
                        groups.insert(h.index, entries.clone());
                    }
                    Command::CreatePipelineLayout(h, sets) => {
                        layouts.insert(h.index, sets.iter().map(|g| g.index).collect::<Vec<_>>());
                    }
                    Command::CreateRenderPipeline(_, desc) => {
                        let (key, requires) = modules[&desc.shader.index];
                        let mut bytes = vec![];
                        let mut put = |range| {
                            let text = arena(&frame, range).unwrap();
                            let at = ByteRange {
                                offset: bytes.len() as u32,
                                length: text.len() as u32,
                            };
                            bytes.extend_from_slice(text);
                            at
                        };
                        let mut desc = desc.clone();
                        desc.vertex_entry = put(desc.vertex_entry);
                        desc.fragment_entry = desc.fragment_entry.map(&mut put);
                        let sets: Vec<_> = layouts[&desc.layout.index]
                            .iter()
                            .map(|g| groups[g].clone())
                            .collect();
                        (desc.layout, desc.shader) = (Handle::new(0, 1), Handle::new(0, 1));
                        let mut commands = vec![Command::CreateBakedShaderModule(
                            Handle::new(0, 1),
                            key,
                            requires,
                        )];
                        let set = |i| Handle::new(i as u32, 1);
                        commands.extend(
                            sets.into_iter().enumerate().map(|(i, entries)| {
                                Command::CreateBindGroupLayout(set(i), entries)
                            }),
                        );
                        let count = commands.len() - 1;
                        commands.push(Command::CreatePipelineLayout(
                            Handle::new(0, 1),
                            (0..count).map(set).collect(),
                        ));
                        commands.push(Command::CreateRenderPipeline(Handle::new(0, 1), desc));
                        let frame = Frame { commands, bytes };
                        if seen.insert(format!("{frame:?}")) {
                            out.push(Probe {
                                name: format!("p{}", out.len()),
                                origin: format!("{origin}, frame {}", n + 1),
                                shader: shaders
                                    .iter()
                                    .position(|(_, s)| s.reflection.key == key)
                                    .unwrap(),
                                capabilities: capabilities | requires,
                                frame,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

/// The painter's pipeline, as its resources make it.
fn painter() -> Frame {
    let mut bytes = vec![];
    let mut put = |text: &[u8]| {
        let at = ByteRange {
            offset: bytes.len() as u32,
            length: text.len() as u32,
        };
        bytes.extend_from_slice(text);
        at
    };
    let source = put(PAINTER_WGSL.as_bytes());
    let (vertex_entry, fragment) = (put(b"vs_main"), put(b"fs_main"));
    let blend = BlendComponent {
        src: BlendFactor::One,
        dst: BlendFactor::OneMinusSrcAlpha,
        operation: BlendOp::Add,
    };
    let binding = |binding, visibility, kind| BindingLayout {
        binding,
        visibility,
        kind,
    };
    let commands = vec![
        Command::CreateShaderModule(Handle::new(0, 1), source, Capabilities::default()),
        Command::CreateBindGroupLayout(
            Handle::new(0, 1),
            vec![
                binding(0, Stages::Vertex, BindingKind::Uniform),
                binding(1, Stages::Fragment, BindingKind::Texture),
            ],
        ),
        Command::CreatePipelineLayout(Handle::new(0, 1), vec![Handle::new(0, 1)]),
        Command::CreateRenderPipeline(
            Handle::new(0, 1),
            PipelineDesc {
                layout: Handle::new(0, 1),
                shader: Handle::new(0, 1),
                vertex_entry,
                fragment_entry: Some(fragment),
                vertices: vec![exact_gpu_painter::vertex_layout()],
                targets: vec![ColorTarget {
                    format: Format::Bgra8Unorm,
                    blend: Some(BlendState {
                        color: blend.clone(),
                        alpha: blend,
                    }),
                    write_mask: 15,
                }],
                depth: None,
                topology: Topology::TriangleList,
                strip_index: None,
                samples: SampleCount::One,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ),
    ];
    Frame { commands, bytes }
}

fn selected() -> Vec<Probe> {
    let all = probes();
    let Ok(name) = std::env::var("EXACT_VULKAN_PROBE") else {
        return all;
    };
    let one: Vec<_> = all.into_iter().filter(|p| p.name == name).collect();
    assert_eq!(one.len(), 1, "no probe {name}; probe_names lists them");
    one
}

fn entry(frame: &Frame, range: ByteRange) -> &str {
    std::str::from_utf8(arena(frame, range).unwrap()).unwrap()
}

#[test]
fn probe_names() {
    let shaders = baked();
    for (i, (wgsl, s)) in shaders.iter().enumerate() {
        let entries: Vec<_> = s.reflection.entries.iter().map(|e| &e.name).collect();
        let first = wgsl.trim().lines().next().unwrap_or_default();
        let words: Vec<_> = s.modules.iter().map(Vec::len).collect();
        let seal = s.manifest_sha256.map(|b| format!("{b:02x}")).concat();
        let game_record = include_str!("../../../../game/tools/gpu-census/vulkan-seals.txt")
            .lines()
            .any(|line| line == seal);
        eprintln!(
            "shader s{i}: seal {seal}, game record {game_record}, words {words:?}, entries {entries:?}, {first}"
        );
    }
    for p in probes() {
        let Some(Command::CreateRenderPipeline(_, desc)) = p.frame.commands.last() else {
            unreachable!()
        };
        let fragment = desc.fragment_entry.map(|r| entry(&p.frame, r));
        let vertex = entry(&p.frame, desc.vertex_entry);
        eprintln!(
            "probe {}: shader s{} {vertex} {fragment:?}, from {}",
            p.name, p.shader, p.origin
        );
    }
}

/// Each respect in which a probe can match the reference, by the name
/// `EXACT_VULKAN_PROBE_MATCH` takes: what the instance calls itself, the device without
/// `VK_KHR_maintenance5`, render passes with the dynamic rendering feature off,
/// first-generation barriers with the second synchronization feature off, the reference's
/// further device features, no creation feedback, the reference's dynamic states and sample
/// mask, and no pipeline cache: the eight `all` names. Then each stage's module made afresh
/// at its pipeline's creation, and a set layout made unqueried with zero binding flags
/// chained.
const KNOBS: [&str; 10] = [
    "engine",
    "maintenance5",
    "rendering",
    "barriers",
    "features",
    "feedback",
    "states",
    "cache",
    "modules",
    "layout",
];

/// What the variables ask the Vulkan executor's probes to match, whether they also make
/// pipelines with no cache, and the name the readings are printed under.
fn matched() -> (crate::model::Matched, bool, String) {
    let asked = std::env::var("EXACT_VULKAN_PROBE_MATCH").unwrap_or_default();
    let (matched, no_cache) = knobs(&asked);
    let no_cache = no_cache || std::env::var_os("EXACT_VULKAN_PROBE_NO_CACHE").is_some();
    let threads = std::env::var("EXACT_VULKAN_PROBE_THREADS").unwrap_or_default();
    let label = match (asked.is_empty(), threads.is_empty()) {
        (true, true) => "shipped".into(),
        (false, true) => asked,
        (true, false) => threads,
        (false, false) => format!("{asked} {threads}"),
    };
    (matched, no_cache, label)
}

/// What a list of knobs asks the probes to match, and whether it asks for no pipeline cache.
fn knobs(asked: &str) -> (crate::model::Matched, bool) {
    let mut names: Vec<&str> = asked.split(',').filter(|name| !name.is_empty()).collect();
    if let Some(all) = names.iter().position(|name| *name == "all") {
        names.splice(all..=all, KNOBS[..8].iter().copied());
    }
    let has = |knob: &str| names.contains(&knob);
    for name in &names {
        assert!(KNOBS.contains(name), "no knob {name}: {KNOBS:?} or all");
    }
    let matched = crate::model::Matched {
        engine: has("engine"),
        maintenance5: has("maintenance5"),
        rendering: has("rendering"),
        barriers: has("barriers"),
        features: has("features"),
        feedback: has("feedback"),
        states: has("states"),
        modules: has("modules"),
        layout: has("layout"),
        log: std::env::var_os("EXACT_VULKAN_PROBE_LOG").is_some(),
    };
    (matched, has("cache"))
}

/// Opens a device as the variables ask. The match stays on this thread for the pipelines the
/// device prepares, and `unmatched` ends it.
fn open_matched(capabilities: Capabilities) -> Result<VulkanDevice, String> {
    let (matched, no_cache, _) = matched();
    crate::model::match_reference(matched);
    let validation = std::env::var_os("EXACT_VULKAN_VALIDATION").is_some();
    let asked = std::env::var("EXACT_VULKAN_PROBE_THREADS").unwrap_or_default();
    threads::opening(&asked);
    let opened = VulkanDevice::open(capabilities, validation, true);
    threads::opening("");
    let d = opened?;
    d.cx.trace.borrow_mut().no_cache = no_cache;
    d.cx.trace.borrow_mut().threads = threads::setting(&asked).0;
    matched.log(|| format!("pipeline cache argument: none {no_cache}"));
    Ok(d)
}

fn unmatched() {
    crate::model::match_reference(Default::default());
}

fn open(probe: &Probe) -> VulkanDevice {
    open_matched(probe.capabilities)
        .or_else(|e| {
            eprintln!("{}: {e}; opening with the default capabilities", probe.name);
            open_matched(Capabilities::default())
        })
        .unwrap()
}

/// Replays a pipeline-creating frame as the submission `id` and prints how long it took to
/// commit, less the milliseconds `apart` says were spent warming inside it, and where the
/// submitting thread was before and after it. It returns when the frame committed.
fn timed<D: Device>(
    d: &mut D,
    name: &str,
    frame: &Frame,
    id: u64,
    apart: impl Fn(&D) -> f64,
) -> Instant {
    let from = crate::ffi::cpu();
    let start = Instant::now();
    replay(d, SubmissionId(id), frame);
    let committed = Instant::now();
    let ms = (committed - start).as_secs_f64() * 1000. - apart(d);
    eprintln!("{name}: pipeline made in {ms:.3} ms");
    threads::submitted(name, ms, from.zip(crate::ffi::cpu()));
    committed
}

/// Prints a launch as read from its device's creation, in one process: the milliseconds
/// from just before the device was created to the first frame's commit, with everything done
/// between (the device's creation, which on either executor makes pipelines of its own; the
/// shaders registered; a setting's warming) and nothing taken out; and the device creation's
/// own milliseconds apart. A `whole` row holds the two, tab-separated after the reading.
fn whole(name: &str, opening: Instant, opened: Instant, committed: Instant) {
    let ms = |until: Instant| (until - opening).as_secs_f64() * 1000.;
    eprintln!(
        "{name}: device created in {:.3} ms, and the first frame committed {:.3} ms after its creation began",
        ms(opened),
        ms(committed)
    );
    eprintln!("whole\t{name}\t{:.3}\t{:.3}", ms(committed), ms(opened));
}

/// The same on the Vulkan executor, under the name of what it matched of the reference, with
/// the time the native pipeline calls took, summed over the threads that made them. Under
/// `warm` after a thread word the asking thread is warmed before the submission, and what
/// the probe's kept threads took to start and warm inside it is taken out of its time and
/// printed beside it. The executor's own kept threads warm beside the submission, which
/// waits for none of them, and nothing is taken out of its time.
fn timed_matched(d: &mut VulkanDevice, name: &str, frame: &Frame) -> Instant {
    let label = format!("{name} {}", matched().2);
    let asked = std::env::var("EXACT_VULKAN_PROBE_THREADS").unwrap_or_default();
    let (placed, warm) = threads::setting(&asked);
    if warm && placed.is_some() {
        threads::warm(d);
    }
    let inside = |d: &VulkanDevice| d.cx.trace.borrow().warming.as_secs_f64() * 1000.;
    let committed = timed(d, &label, frame, 1, inside);
    // Every kept thread has warmed and returned before its calls are read.
    d.launch.kept.end();
    let native = d.cx.pipeline_call_ms();
    eprintln!("{label}: {native:.3} ms in the native pipeline calls, summed over their threads");
    let calls = d.cx.pipeline_calls();
    if let Some(line) = threads::warmed(&label, &calls, inside(d)) {
        eprintln!("{line}");
    }
    threads::print(&label, &calls);
    committed
}

/// Times the first frame of a baked launch fixture on the Vulkan executor.
/// `EXACT_VULKAN_LAUNCH` names the fixture without an extension, as the reading's `cold0`
/// beside `cold0.exm` and `cold0.vulkan`; unset, there is nothing to time. The device is
/// restricted by `EXACT_VULKAN_PROFILE` as in every test, and `EXACT_VULKAN_PROBE_NO_CACHE`
/// makes its pipelines with no pipeline cache.
#[test]
fn probe_launch_on_this_executor() {
    let Some(fixture) = std::env::var_os("EXACT_VULKAN_LAUNCH") else {
        eprintln!("EXACT_VULKAN_LAUNCH names no launch fixture; nothing timed");
        return;
    };
    let read = |extension: &str| {
        let path = std::path::Path::new(&fixture).with_extension(extension);
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };
    let shaders = exact_gpu_manifest::decode_vulkan_manifest(&read("exm")).unwrap();
    let frame = decode(&read("vulkan")).unwrap();
    let opening = Instant::now();
    let mut d = open_matched(Capabilities::default()).unwrap();
    let opened = Instant::now();
    let no_cache = d.cx.trace.borrow().no_cache;
    let start = Instant::now();
    d.register(shaders).unwrap();
    let registered = start.elapsed().as_secs_f64() * 1000.;
    eprintln!(
        "launch on {:?}, no cache {no_cache}: modules registered in {registered:.3} ms",
        d.profile()
    );
    let committed = timed_matched(&mut d, "launch", &frame);
    whole(
        &format!("launch {}", matched().2),
        opening,
        opened,
        committed,
    );
    unmatched();
    eprintln!("launch: {:?}", d.pipeline_cache());
    assert_clean(d, "launch probe");
}

/// Times the first frame of the same launch fixture on the reference executor, which
/// translates each shader's source itself: the reading's `cold0.wgpu`.
#[test]
fn probe_launch_on_the_reference() {
    let Some(fixture) = std::env::var_os("EXACT_VULKAN_LAUNCH") else {
        eprintln!("EXACT_VULKAN_LAUNCH names no launch fixture; nothing timed");
        return;
    };
    let path = std::path::Path::new(&fixture).with_extension("wgpu");
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let frame = decode(&bytes).unwrap();
    let opening = Instant::now();
    let mut reference = oracle(Capabilities::default());
    let opened = Instant::now();
    let committed = timed(&mut reference, "launch reference", &frame, 1, |_| 0.);
    whole("launch reference", opening, opened, committed);
}

/// Renames a probe's entries, in its frame and its shader's reflection.
fn rename(probe: &mut Probe, shader: &mut BakedVulkanShader) {
    let Frame { commands, bytes } = &mut probe.frame;
    let Some(Command::CreateRenderPipeline(_, desc)) = commands.last_mut() else {
        unreachable!()
    };
    if let Ok(names) = std::env::var("EXACT_VULKAN_PROBE_ENTRIES") {
        let (vertex, fragment) = names.split_once(',').unwrap_or((&names, ""));
        let stages = [
            (Stages::Vertex, Some(&mut desc.vertex_entry), vertex),
            (Stages::Fragment, desc.fragment_entry.as_mut(), fragment),
        ];
        for (stage, range, name) in stages {
            let Some(range) = range.filter(|_| !name.is_empty()) else {
                continue;
            };
            let old = &bytes[range.offset as usize..][..range.length as usize];
            let entry = shader.reflection.entries.iter_mut();
            let entry = entry.filter(|e| e.stage == stage && e.name.as_bytes() == old);
            entry.for_each(|e| e.name = name.into());
            *range = ByteRange {
                offset: bytes.len() as u32,
                length: name.len() as u32,
            };
            bytes.extend_from_slice(name.as_bytes());
        }
        if fragment.is_empty() {
            desc.fragment_entry = None;
        }
    }
}

/// Makes each selected probe's shader module, then its pipeline, on the Vulkan executor.
#[test]
fn probe_pipelines_on_this_executor() {
    let words = std::env::var_os("EXACT_VULKAN_PROBE_WORDS");
    for mut probe in selected() {
        let (_, mut shader) = baked().into_iter().nth(probe.shader).unwrap();
        rename(&mut probe, &mut shader);
        let opening = Instant::now();
        let mut d = open(&probe);
        let opened = Instant::now();
        eprintln!(
            "{}: shader s{} on {:?}",
            probe.name,
            probe.shader,
            d.profile()
        );
        if let Some(list) = &words {
            let list = list.to_str().unwrap();
            let files: Vec<Vec<u32>> = list
                .split(',')
                .map(|path| std::fs::read(path).unwrap())
                .map(|bytes| {
                    bytes
                        .chunks_exact(4)
                        .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
                        .collect()
                })
                .collect();
            let entries = shader.reflection.entries.len();
            shader.modules = match files.len() {
                1 => vec![files[0].clone(); entries],
                n if n == entries => files,
                n => panic!("{n} SPIR-V files for {entries} entries"),
            };
            let modules = shader
                .modules
                .iter()
                .map(|words| {
                    let info = vk::ShaderModuleCreateInfo::default().code(words);
                    d.cx.shader(&info).map_err(ffi::failure).unwrap()
                })
                .collect();
            let key = shader.reflection.key;
            let artifact = shader;
            d.shaders.insert(key, Rc::new(Shader { artifact, modules }));
            eprintln!("{}: modules made from {list}", probe.name);
        } else {
            d.register(vec![shader]).unwrap();
            eprintln!("{}: modules made", probe.name);
        }
        let committed = timed_matched(&mut d, &probe.name, &probe.frame);
        let label = format!("{} {}", probe.name, matched().2);
        whole(&label, opening, opened, committed);
        unmatched();
        assert_clean(d, &probe.name);
    }
}

/// Makes each selected probe's pipeline on the reference executor, which translates the
/// shader's source itself.
#[test]
fn probe_pipelines_on_the_reference() {
    for probe in selected() {
        let shaders = baked();
        let (wgsl, shader) = &shaders[probe.shader];
        let opening = Instant::now();
        let mut reference = oracle(Capabilities::default());
        let opened = Instant::now();
        reference
            .register_shaders(vec![source(wgsl, shader)])
            .unwrap();
        eprintln!("{}: shader s{} registered", probe.name, probe.shader);
        let name = format!("{} reference", probe.name);
        let committed = timed(&mut reference, &name, &probe.frame, 1, |_| 0.);
        whole(&name, opening, opened, committed);
    }
}

/// A probe's frame with every handle's index raised, so it can follow another probe's frame
/// on one device.
fn raised(frame: &Frame, by: u32) -> Frame {
    fn raise<K>(h: &Handle<K>, by: u32) -> Handle<K> {
        Handle::new(h.index + by, h.generation)
    }
    let commands = frame.commands.iter().map(|command| match command {
        Command::CreateBakedShaderModule(h, key, requires) => {
            Command::CreateBakedShaderModule(raise(h, by), *key, *requires)
        }
        Command::CreateBindGroupLayout(h, entries) => {
            Command::CreateBindGroupLayout(raise(h, by), entries.clone())
        }
        Command::CreatePipelineLayout(h, sets) => Command::CreatePipelineLayout(
            raise(h, by),
            sets.iter().map(|set| raise(set, by)).collect(),
        ),
        Command::CreateRenderPipeline(h, desc) => {
            let mut desc = desc.clone();
            (desc.layout, desc.shader) = (raise(&desc.layout, by), raise(&desc.shader, by));
            Command::CreateRenderPipeline(raise(h, by), desc)
        }
        other => panic!("a probe's frame holds no {other:?}"),
    });
    Frame {
        commands: commands.collect(),
        bytes: frame.bytes.clone(),
    }
}

/// The selected probe and the first probe of another shader: two unlike pipelines.
fn first_and_second() -> [Probe; 2] {
    let mut first = selected();
    assert_eq!(
        first.len(),
        1,
        "EXACT_VULKAN_PROBE names the first pipeline"
    );
    let first = first.remove(0);
    let mut second = probes()
        .into_iter()
        .find(|probe| probe.shader != first.shader && probe.capabilities == Capabilities::default())
        .expect("a probe of another shader");
    second.frame = raised(&second.frame, 8);
    [first, second]
}

/// Makes two unlike pipelines one after the other on one reference device, each in a timed
/// submission of its own, so the price of the reference's first pipeline is read against its
/// second: the probe `EXACT_VULKAN_PROBE` names, then the first probe of another shader.
/// Unset, there is nothing to time.
#[test]
fn probe_first_and_second_on_the_reference() {
    if std::env::var_os("EXACT_VULKAN_PROBE").is_none() {
        eprintln!("EXACT_VULKAN_PROBE names no first pipeline; nothing timed");
        return;
    }
    let shaders = baked();
    let pair = first_and_second();
    let mut reference = oracle(Capabilities::default());
    let sources = pair.iter().map(|probe| {
        let (wgsl, shader) = &shaders[probe.shader];
        source(wgsl, shader)
    });
    reference.register_shaders(sources.collect()).unwrap();
    for (n, (probe, place)) in pair.iter().zip(["first", "second"]).enumerate() {
        let name = format!("{} reference {place}", probe.name);
        timed(&mut reference, &name, &probe.frame, n as u64 + 1, |_| 0.);
    }
}

/// The same two pipelines on the Vulkan executor, as the variables ask: the second is made
/// by a thread that has made the first.
#[test]
fn probe_first_and_second_on_this_executor() {
    if std::env::var_os("EXACT_VULKAN_PROBE").is_none() {
        eprintln!("EXACT_VULKAN_PROBE names no first pipeline; nothing timed");
        return;
    }
    let shaders = baked();
    let pair = first_and_second();
    let mut d = open(&pair[0]);
    let both = pair.iter().map(|probe| shaders[probe.shader].1.clone());
    d.register(both.collect()).unwrap();
    for (n, (probe, place)) in pair.iter().zip(["first", "second"]).enumerate() {
        let label = format!("{} {} {place}", probe.name, matched().2);
        timed(&mut d, &label, &probe.frame, n as u64 + 1, |_| 0.);
    }
    unmatched();
    let label = format!("{}+{} {}", pair[0].name, pair[1].name, matched().2);
    threads::print(&label, &d.cx.pipeline_calls());
    assert_clean(d, "first and second");
}

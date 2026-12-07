//! Every recorded variant is created on the Vulkan executor without drawing, and each
//! distinct pair of entry points a module's pipelines use draws one triangle there and on
//! the reference. Each module preflights on a device of its own and each draw has one:
//! the pinned layer does not follow host waits on a timeline semaphore, which the
//! executor's public devices complete on (gpu/vulkan/awaited.toml, timeline_host_waits).
//!
//! The modules are spread over processes, each this test again, taking the next module no
//! other has taken. A process's validated devices keep to one thread (gpu/vulkan/README.md),
//! and the software driver compiles a pipeline's entries on the thread that asks, again for
//! every pipeline that names them: one process would draw the corpus on one processor.
use super::draw::{
    DEPTH_PROBE, Outcome, make, observes_multisampled_depth, parity, pipeline_only, priority,
    reference_frame, submit, submit_with_timeout,
};
use super::{is_unused_output_warning, layouts, validator};
use crate::corpus::{Variant, short};
use exact_gpu_bake::bake_vulkan;
use exact_gpu_device::*;
use exact_gpu_manifest::vulkan::BakedVulkanShader;
use exact_gpu_vulkan::VulkanDevice;
use exact_gpu_wgpu::WgpuDevice;
use std::collections::BTreeMap;
use std::time::Duration;

/// The most processes the modules are spread over.
const MOST: usize = 8;
/// A cold software driver can compile the fragment shader after queue submission.
const DRAW_TIMEOUT: Duration = Duration::from_secs(120);
/// Names its share to a process the test starts: `<index>/<the directory they share>`.
const SHARE: &str = "EXACT_PARITY_SHARE";

/// One of the processes the modules are spread over: its number, and the directory they
/// share, where a module is taken by making the file of its place and each process leaves
/// what it observed in the file of its own number.
pub struct Share {
    index: usize,
    dir: std::path::PathBuf,
}

impl Share {
    pub fn new(index: usize, dir: &std::path::Path) -> Self {
        let dir = dir.to_path_buf();
        Self { index, dir }
    }

    /// Takes the module at a place in the census, unless another process has.
    pub fn takes(&self, at: usize) -> bool {
        match std::fs::File::create_new(self.dir.join(format!("module-{at}"))) {
            Ok(_) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(e) => panic!("take module {at}: {e}"),
        }
    }

    fn piece(&self) -> std::path::PathBuf {
        self.dir.join(format!("piece-{}", self.index))
    }
}

/// The share this process was started for, where the test started it.
pub fn share() -> Option<Share> {
    let named = std::env::var(SHARE).ok()?;
    let (index, dir) = named.split_once('/').expect("a share is <index>/<dir>");
    Some(Share::new(index.parse().unwrap(), dir.as_ref()))
}

fn device(shaders: Vec<BakedVulkanShader>) -> Result<VulkanDevice, String> {
    let mut vk = VulkanDevice::with_validation(Default::default())?;
    // SAFETY: each entry came directly from bake_vulkan with the pinned validator.
    unsafe { vk.register_shaders(shaders)? };
    Ok(vk)
}

#[cfg(debug_assertions)]
fn untouched(vk: &VulkanDevice, what: &str) {
    let c = vk.counters();
    let counts = (
        c.command_buffers,
        c.resources,
        c.pipelines,
        c.queue_submissions,
    );
    assert_eq!(counts, (0, 0, 0, 0), "{what} reached the driver");
}

/// The diagnostics a device leaves: unused-output warnings are counted, anything else fails.
struct Diagnostics {
    warnings: BTreeMap<String, usize>,
    failures: Vec<String>,
}
impl Diagnostics {
    fn read(&mut self, key: &str, vk: VulkanDevice) {
        let messages = match vk.close_with_validation_messages() {
            Ok(messages) => messages,
            Err(error) => {
                self.failures.push(format!("{key}: {error}"));
                return;
            }
        };
        for message in messages {
            if is_unused_output_warning(&message) {
                let category = message.split(']').next().unwrap_or(&message).to_string();
                *self.warnings.entry(category).or_insert(0) += 1;
            } else {
                self.failures.push(format!("{key}: {message}"));
            }
        }
    }
}

/// The two seeds a missing record must be refused by, before any driver call: an unknown
/// key at the frame's first command, and a vertex layout the artifact does not admit at
/// the pipeline that names it. Then the draw omitted leaves the clear, which parity refuses.
fn seeds(
    v: &Variant,
    shader: &BakedVulkanShader,
    native: &[u8],
    sequence: &mut u32,
    diagnostics: &mut Diagnostics,
) -> Result<(), String> {
    let reflection = &shader.reflection;
    let mut vk = device(vec![shader.clone()])?;
    *sequence += 1;
    let mut missing = make(v, reflection, *sequence * 256).frame;
    let Command::CreateBakedShaderModule(_, key, _) = &mut missing.commands[0] else {
        unreachable!()
    };
    *key = ShaderKey([0; 32]);
    #[cfg(debug_assertions)]
    vk.reset_counters();
    let Outcome::Refused(reason) = submit(&mut vk, &missing, (*sequence).into())? else {
        return Err("unregistered shader key reached the draw".into());
    };
    assert!(
        reason.starts_with("command 0: unknown Vulkan shader key"),
        "{reason}"
    );
    #[cfg(debug_assertions)]
    untouched(&vk, "an unknown key");
    println!("missing key: {reason}");

    *sequence += 1;
    let mut unadmitted = make(v, reflection, *sequence * 256).frame;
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
    #[cfg(debug_assertions)]
    vk.reset_counters();
    let Outcome::Refused(reason) = submit(&mut vk, &unadmitted, (*sequence).into())? else {
        return Err("an unadmitted vertex layout reached the draw".into());
    };
    let expected = format!("command {at}: missing Vulkan vertex layout");
    assert!(reason.starts_with(&expected), "{reason}");
    #[cfg(debug_assertions)]
    untouched(&vk, "an unadmitted vertex layout");
    println!("unadmitted vertex layout: {reason}");

    *sequence += 1;
    let mut omitted = make(v, reflection, *sequence * 256);
    omitted
        .frame
        .commands
        .retain(|c| !matches!(c, Command::Draw(..)));
    let Outcome::Pixels(blank) = submit(&mut vk, &omitted.frame, (*sequence).into())? else {
        return Err("draw seed was refused before readback".into());
    };
    let refusal = parity(native, &blank, omitted.colour).unwrap_err();
    assert!(refusal.starts_with("byte "), "{refusal}");
    println!("omitted draw: {refusal}");
    diagnostics.read("omitted draw seed", vk);
    Ok(())
}

/// Preflights and draws the modules this process takes, and leaves what it observed as a
/// piece: each line a kind, a number and a text. A row's number is its module's place in the
/// census, and any other line's is a count.
pub fn run(share: &Share) -> Result<(), String> {
    let c = crate::corpus::captured(&share.dir);
    assert!(c.0.values().all(|m| !m.variants.is_empty()));
    let validator = validator();
    let vk = VulkanDevice::with_validation(Default::default())?;
    let mut reference = pollster::block_on(WgpuDevice::new_native_comparison(Default::default()))?;
    let adapter = reference.adapter();
    assert_eq!(format!("{:?}", adapter.backend), "Vulkan");
    assert_eq!(
        (adapter.vendor, adapter.device),
        (vk.adapter_identity().vendor, vk.adapter_identity().device)
    );
    if share.index == 0 {
        println!(
            "adapter {} driver {} {}",
            adapter.name, adapter.driver, adapter.driver_info
        );
    }
    let mut piece = String::new();
    let mut classes = BTreeMap::<&str, usize>::new();
    let mut accepted = 0usize;
    let mut refused_by = BTreeMap::<String, usize>::new();
    let mut diagnostics = Diagnostics {
        warnings: BTreeMap::new(),
        failures: vec![],
    };
    diagnostics.read("adapter check", vk);
    let mut sequence = 0u32;
    let mut seeded = false;
    for (at, (digest, m)) in c.0.iter().enumerate() {
        if !share.takes(at) {
            continue;
        }
        let key = short(digest);
        let layouts = layouts(m);
        let shader = match bake_vulkan(
            &m.text,
            &layouts.values().copied().collect::<Vec<_>>(),
            &validator,
        ) {
            Ok(baked) => baked,
            Err(reason) => {
                let reason = super::failure(&reason);
                piece.push_str(&format!("drawn\t{at}\t{key}\tbake-refused {reason}\n"));
                *classes.entry("bake-refused").or_default() += 1;
                continue;
            }
        };
        let bytes = exact_gpu_manifest::encode_vulkan_manifest(std::slice::from_ref(&shader))?;
        let shader = exact_gpu_manifest::decode_vulkan_manifest(&bytes)?
            .pop()
            .expect("one encoded shader");
        let reflection = &shader.reflection;

        let mut vk = device(vec![shader.clone()])?;
        let mut admitted = BTreeMap::new();
        for (id, v) in &m.variants {
            sequence += 1;
            let frame = pipeline_only(v, reflection, sequence * 256);
            match submit(&mut vk, &frame, sequence.into())? {
                Outcome::Committed => {
                    accepted += 1;
                    admitted.insert(id, v);
                }
                Outcome::Refused(reason) => {
                    let class = reason.split_once(": ").map_or(&*reason, |(_, r)| r);
                    let class = class.split(';').next().unwrap().to_string();
                    *refused_by.entry(class).or_default() += 1;
                    let id = short(id);
                    piece.push_str(&format!("refusal\t{at}\t{key}\t{id}\t{reason}\n"));
                    if !v.games.is_empty() {
                        let games = crate::corpus::join(&v.games);
                        diagnostics.failures.push(format!(
                            "{key} {id}: {games} request a refused variant: {reason}"
                        ));
                    }
                }
                Outcome::Pixels(_) => unreachable!("a pipeline-only frame reads nothing back"),
            }
        }
        diagnostics.read(&key, vk);

        let mut pairs = BTreeMap::<(&str, &str), (&[u8; 32], &Variant)>::new();
        for (id, v) in admitted {
            let pair = (
                v.entry(v.desc.vertex_entry),
                v.desc.fragment_entry.map_or("-", |r| v.entry(r)),
            );
            let best = pairs.entry(pair).or_insert((id, v));
            if priority(v) > priority(best.1) {
                *best = (id, v);
            }
        }
        let mut row = Vec::new();
        for ((vertex, fragment), (id, v)) in pairs {
            sequence += 1;
            let probe = make(v, reflection, sequence * 256);
            let mut shaders = vec![shader.clone()];
            if observes_multisampled_depth(v) {
                shaders.push(bake_vulkan(DEPTH_PROBE, &[&[]], &validator)?);
            }
            let mut vk = device(shaders)?;
            let outcome = submit_with_timeout(&mut vk, &probe.frame, sequence.into(), DRAW_TIMEOUT);
            diagnostics.read(&key, vk);
            let native =
                match outcome.map_err(|why| format!("{key} {vertex}/{fragment} Vulkan: {why}"))? {
                    Outcome::Pixels(bytes) => bytes,
                    Outcome::Refused(e) => {
                        diagnostics.failures.push(format!(
                            "{key} {vertex}/{fragment}: preflighted, then refused: {e}"
                        ));
                        continue;
                    }
                    Outcome::Committed => unreachable!("a draw frame reads back"),
                };
            let source = reference_frame(probe.frame, &m.text);
            let outcome =
                submit_with_timeout(&mut reference, &source, sequence.into(), DRAW_TIMEOUT);
            let compared = match outcome {
                Ok(Outcome::Pixels(bytes)) => parity(&bytes, &native, probe.colour),
                Ok(Outcome::Refused(e)) => Err(format!("reference refused {e}")),
                Ok(Outcome::Committed) => Err("reference read nothing back".into()),
                Err(e) => Err(e),
            };
            // Each drawn pair: its descriptor, which names its entries, and its readback's digest.
            let digest = short(&exact_gpu_manifest::sha256(&native));
            let (class, detail) = match compared {
                Ok(true) => ("equal", digest),
                // Both left the clear colour: the fixed data draws nothing for these entries.
                Ok(false) => ("equal, clear", format!("clear:{digest}")),
                Err(e) => {
                    diagnostics
                        .failures
                        .push(format!("{key} {vertex}/{fragment} {e}"));
                    ("differing", e)
                }
            };
            *classes.entry(class).or_default() += 1;
            row.push(format!("{}={detail}", short(id)));
            if !seeded && m.renderers.contains("pixel-clear") {
                seeds(v, &shader, &native, &mut sequence, &mut diagnostics)?;
                seeded = true;
            }
        }
        piece.push_str(&format!("drawn\t{at}\t{key}\t{}\n", row.join(" ")));
    }
    if !diagnostics.failures.is_empty() {
        return Err(diagnostics.failures.join("\n"));
    }
    let mut count = |kind, n, text| piece.push_str(&format!("{kind}\t{n}\t{text}\n"));
    count("accepted", accepted, "");
    count("seeded", seeded.into(), "");
    for (class, n) in &refused_by {
        count("refused", *n, class);
    }
    for (class, n) in &classes {
        count("class", *n, class);
    }
    for (category, n) in &diagnostics.warnings {
        count("warning", *n, category);
    }
    std::fs::write(share.piece(), piece).map_err(|e| e.to_string())
}

/// Joins the shares' pieces, the counts summed and the rows in the census's order, into
/// the summary and the two ledgers. A line no kind reads is refused, and so is a run in
/// which no share ran the seeds.
pub fn join(pieces: &[String]) -> Result<[String; 3], String> {
    let mut counts = BTreeMap::<&str, BTreeMap<&str, usize>>::new();
    let mut rows = BTreeMap::<&str, Vec<(usize, &str)>>::new();
    for line in pieces.iter().flat_map(|piece| piece.lines()) {
        let mut parts = line.splitn(3, '\t');
        let read = (
            parts.next(),
            parts.next().map(str::parse::<usize>),
            parts.next(),
        );
        match read {
            (Some(kind @ ("refusal" | "drawn")), Some(Ok(at)), Some(row)) => {
                rows.entry(kind).or_default().push((at, row));
            }
            (
                Some(kind @ ("accepted" | "seeded" | "refused" | "class" | "warning")),
                Some(Ok(n)),
                Some(text),
            ) => *counts.entry(kind).or_default().entry(text).or_default() += n,
            _ => return Err(format!("a share left a line no kind reads: {line}")),
        }
    }
    let none = BTreeMap::new();
    let by = |kind| counts.get(kind).unwrap_or(&none);
    let total = |kind| by(kind).values().sum::<usize>();
    if total("seeded") == 0 {
        return Err("the missing-record and omitted-draw seeds were never exercised".into());
    }
    let summary = format!(
        "preflight accepted {}, refused {} {:?}; drawn {:?}; validation warnings {:?}",
        total("accepted"),
        total("refused"),
        by("refused"),
        by("class"),
        by("warning")
    );
    let mut ledger = |kind| {
        let mut rows = rows.remove(kind).unwrap_or_default();
        rows.sort_by_key(|(at, _)| *at);
        let lines = rows.iter().map(|(_, row)| format!("{row}\n"));
        lines.collect::<String>()
    };
    let refusals = ledger("refusal");
    let preflight = format!(
        "accepted\t{}\nrefused\t{}\n{refusals}",
        total("accepted"),
        total("refused")
    );
    Ok([summary, preflight, ledger("drawn")])
}

/// Starts the processes, waits for every one, and holds what they observed together to
/// the ledgers.
pub fn spread(test: &str) -> Result<(), String> {
    struct SharesDir(std::path::PathBuf);
    impl Drop for SharesDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let of = std::thread::available_parallelism().map_or(1, |n| n.get().min(MOST));
    let scratch = SharesDir(crate::temporary("parity-shares"));
    let dir = &scratch.0;
    // Every worker reads one capture. Concurrent captures can replace each other's
    // libraries and description examples in the game workspace's target directory.
    crate::corpus::axes::check(crate::corpus::axes::read).unwrap();
    crate::corpus::keys::record(dir, false);
    let piece = |index| Share::new(index, dir).piece();
    let start = |index: usize| {
        std::process::Command::new(std::env::current_exe().unwrap())
            .args([test, "--ignored", "--exact", "--nocapture"])
            .env(SHARE, format!("{index}/{}", dir.display()))
            .spawn()
    };
    let started = (0..of).map(start).collect::<Vec<_>>();
    // Every process has ended before any is judged: none outlives the test.
    let ended = started
        .into_iter()
        .map(|child| child.and_then(|mut child| child.wait()));
    let ended = ended.collect::<Vec<_>>();
    let pieces = (0..of).map(|index| std::fs::read_to_string(piece(index)));
    let pieces = pieces.collect::<Vec<_>>();
    let failed = |index: &usize| !ended[*index].as_ref().is_ok_and(|status| status.success());
    let failed = (0..of).filter(failed).collect::<Vec<_>>();
    if !failed.is_empty() {
        return Err(format!("of {of} processes, {failed:?} failed"));
    }
    let pieces = pieces.into_iter().collect::<Result<Vec<_>, _>>();
    let [summary, preflight, parity] = join(&pieces.map_err(|e| e.to_string())?)?;
    println!("{summary}");
    crate::checked_file("preflight.tsv", &preflight)?;
    crate::checked_file("parity.tsv", &parity)
}

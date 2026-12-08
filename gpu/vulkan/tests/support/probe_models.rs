//! The model reading: what one game module costs an executor to create, pipeline by
//! pipeline, and to draw the first time, the executor alone in its process.
//! `EXACT_VULKAN_MODELS=<fixture>[,<round>[,<head>[,<bound ms>]]]` names a fixture the
//! shader census baked (`game_model_reading_fixtures`, gpu/census) without an extension:
//! the module's bundle (`.exm`), the text the reference compiles (`.wgsl`), its frames, each
//! after its length (`.frames`), and a row for each (`.rows`). Unset, there is nothing to
//! read.
//!
//! The first frame makes the module. Each frame a `pipeline` row names makes one recorded
//! pipeline alone and destroys it, and is timed from its submission to its `PipelineReady`
//! reply. The last three make one pipeline again with what its draw needs, draw it, and
//! retire everything; the draw is replayed twice, each timed to its commit and to its
//! readback, so the second is the first less what the driver left to a first draw. The
//! device opens as it ships with no saved pipeline cache, and saves none. Past the bound,
//! counted over the creations' own time, no further pipeline is made, and the process says
//! how many it made.
//!
//! Each row is tab-separated and begins `model`, and its second word is its kind. After
//! the kind every row holds the round, the executor (`vulkan` or `reference`), the
//! module's place in the census and the module's reference. Then:
//!
//! - `pipeline`: the pipeline's place among its module's, its descriptor's reference,
//!   `lit` where its fragment is the lit model's and `ordinary` where not, and the ms from
//!   its submission to its `PipelineReady` reply, or `refused:` and the reason;
//! - `draw`: the descriptor drawn, `lit` or `ordinary`, `first` or `second`, and the ms
//!   from the draw's submission to its commit and to its readback;
//! - `sum`: `lit` for a module with a lit pipeline and `ordinary` for one with none, the
//!   pipelines made and the pipelines recorded, their total and their dearest ms, and the
//!   first and the second draw's ms to its readback.
//!
//! A module read as one a game's launch creates has the game's name as one more field at
//! the end of each of its rows: the `sum` rows that name a game add up, on an executor, to
//! what that game's launch pays for its pipelines.
//!
//! A `# model` row names the executor, the adapter, the driver and the head. A module and
//! a pipeline are named by the census's references, which are taken here from the text and
//! the frame replayed and held to the fixture's rows: a fixture whose frame makes another
//! pipeline than its row names is refused.
use super::*;

#[path = "../../../../game/tools/gpu-census/fixtures/vulkan-validation.rs"]
mod vulkan_validation;

const DEPTH_PROBE: &str =
    include_str!("../../../../game/tools/gpu-census/tests/native/depth_probe.wgsl");

struct Fixture {
    shaders: Vec<BakedVulkanShader>,
    wgsl: String,
    frames: Vec<Frame>,
    rows: Vec<Vec<String>>,
    round: String,
    head: String,
    bound: f64,
}

fn fixture() -> Option<Fixture> {
    let Ok(asked) = std::env::var("EXACT_VULKAN_MODELS") else {
        eprintln!("EXACT_VULKAN_MODELS names no fixture; nothing read");
        return None;
    };
    let mut words = asked.split(',');
    let stem = std::path::PathBuf::from(words.next().unwrap());
    let mut word = |unset: &str| {
        words
            .next()
            .filter(|w| !w.is_empty())
            .unwrap_or(unset)
            .to_string()
    };
    let (round, head, bound) = (word("1"), word("-"), word("0"));
    let read = |extension: &str| {
        let path = stem.with_extension(extension);
        std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    };
    let (mut frames, all) = (vec![], read("frames"));
    let mut rest = &all[..];
    while let Some((length, after)) = rest.split_first_chunk::<4>() {
        let (frame, after) = after.split_at(u32::from_le_bytes(*length) as usize);
        frames.push(decode(frame).unwrap());
        rest = after;
    }
    let rows = String::from_utf8(read("rows")).unwrap();
    let rows = rows
        .lines()
        .map(|l| l.split('\t').map(str::to_owned).collect());
    let rows = rows.collect::<Vec<Vec<_>>>();
    // The frames that set a draw up and retire it have no row.
    assert_eq!(frames.len(), rows.len() + 2, "{}", stem.display());
    Some(Fixture {
        shaders: exact_gpu_manifest::decode_vulkan_manifest(&read("exm")).unwrap(),
        wgsl: String::from_utf8(read("wgsl")).unwrap(),
        frames,
        rows,
        round,
        head,
        bound: bound.parse().expect("a bound in ms"),
    })
}

fn sources(f: &Fixture) -> Vec<&str> {
    let key = exact_gpu_manifest::shader_text_key(DEPTH_PROBE);
    let observes_depth = f
        .frames
        .iter()
        .flat_map(|frame| &frame.commands)
        .any(|c| matches!(c, Command::CreateBakedShaderModule(_, shader, _) if *shader == key));
    std::iter::once(f.wgsl.as_str())
        .chain(observes_depth.then_some(DEPTH_PROBE))
        .collect()
}

/// A digest's reference in the census's ledgers: its first four bytes.
fn short(digest: [u8; 32]) -> String {
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

/// The census's reference for the pipeline a frame makes: the digest of its descriptor
/// alone, with its entries' names and no session handle (`canonical`, gpu/census).
fn descriptor(frame: &Frame) -> String {
    let made = frame.commands.iter().find_map(|c| match c {
        Command::CreateRenderPipeline(_, desc) => Some(desc.clone()),
        _ => None,
    });
    let mut desc = made.expect("a frame that makes a pipeline");
    let mut bytes = vec![];
    let mut put = |range: ByteRange| {
        let offset = bytes.len() as u32;
        bytes.extend_from_slice(arena(frame, range).unwrap());
        let length = range.length;
        ByteRange { offset, length }
    };
    (desc.layout, desc.shader) = (Handle::new(0, 1), Handle::new(0, 1));
    desc.vertex_entry = put(desc.vertex_entry);
    desc.fragment_entry = desc.fragment_entry.map(&mut put);
    let commands = vec![Command::CreateRenderPipeline(Handle::new(0, 1), desc)];
    short(exact_gpu_manifest::sha256(&encode(&Frame {
        commands,
        bytes,
    })))
}

/// Replays a frame and gives the milliseconds from its submission to its `PipelineReady`
/// reply, to its commit and to its readback, each where the frame has one, or a refusal's
/// reason.
fn replied(d: &mut impl Device, id: u64, frame: &Frame) -> Result<[Option<f64>; 3], String> {
    let reads = |c: &Command| matches!(c, Command::ReadTexture { .. });
    let reads = frame.commands.iter().any(reads);
    let mut at = [None; 3];
    let start = Instant::now();
    d.submit(SubmissionId(id), frame);
    while at[1].is_none() || (reads && at[2].is_none()) {
        let replies = d.poll();
        let now = start.elapsed().as_secs_f64() * 1000.;
        for reply in replies {
            let kind = match reply.body {
                ReplyBody::PipelineReady(_) => 0,
                ReplyBody::Committed => 1,
                ReplyBody::Readback { .. } => 2,
                ReplyBody::PassTime { .. } => continue,
                ReplyBody::Refused(r) => {
                    return Err(format!("command {}: {}", r.command_index, r.reason));
                }
                other => panic!("submission {id} failed: {other:?}"),
            };
            at[kind].get_or_insert(now);
        }
        assert!(now < 120_000., "submission {id} timed out");
        std::thread::sleep(Duration::from_micros(100));
    }
    Ok(at)
}

/// Reads a fixture on one device and prints its rows: a `pipeline` row for each pipeline
/// made, a `draw` row for each of the two draws, and the `sum` row.
fn read(d: &mut impl Device, f: &Fixture, executor: &str) {
    let (place, key, of_module, game) = match &f.rows[0][..] {
        [_, place, key, of_module] => (place, key, of_module, String::new()),
        [_, place, key, of_module, game] => (place, key, of_module, format!("\t{game}")),
        row => panic!("the fixture's first row names its module: {row:?}"),
    };
    let text = short(exact_gpu_manifest::sha256(f.wgsl.as_bytes()));
    let bundle = f.shaders.iter().map(|s| s.reflection.key);
    let mut of_text = sources(f)
        .into_iter()
        .map(exact_gpu_manifest::shader_text_key)
        .collect::<Vec<_>>();
    of_text.sort_unstable();
    assert!(
        text == *key && bundle.eq(of_text),
        "the fixture's module is {text}, not {key}"
    );
    let held = |frame: &Frame, id: &str| {
        let made = descriptor(frame);
        assert_eq!(
            made, id,
            "the fixture's frame makes another pipeline than its row names"
        );
        made
    };
    let of = format!("{}\t{executor}\t{place}\t{text}", f.round);
    let ms = |at: Option<f64>| at.expect("a reply of each kind");
    let module = replied(d, 1, &f.frames[0]).unwrap();
    eprintln!("# model {executor}: module made in {:.3} ms", ms(module[1]));
    let (pipelines, drawn) = f.rows[1..].split_at(f.rows.len() - 2);
    let (mut total, mut dearest, mut made, mut refused) = (0., 0f64, 0, 0);
    for (n, row) in pipelines.iter().enumerate() {
        if f.bound > 0. && total > f.bound {
            break;
        }
        let [_, place, id, class] = &row[..] else {
            panic!("a pipeline's row: {row:?}");
        };
        let id = held(&f.frames[n + 1], id);
        let at = format!("model\tpipeline\t{of}\t{place}\t{id}\t{class}");
        match replied(d, n as u64 + 2, &f.frames[n + 1]) {
            Ok(replies) => {
                let created = ms(replies[0]);
                (total, dearest, made) = (total + created, dearest.max(created), made + 1);
                eprintln!("{at}\t{created:.3}{game}");
            }
            Err(reason) => {
                refused += 1;
                eprintln!("{at}\trefused: {reason}{game}");
            }
        }
    }
    let recorded = pipelines.len();
    if made + refused < recorded {
        let bound = f.bound;
        eprintln!("# model {executor}: stopped past its bound of {bound} ms of creation");
    }
    let [_, id, class] = &drawn[0][..] else {
        panic!("the fixture's last row names its draw: {:?}", drawn[0]);
    };
    let [setup, draw, retire] = &f.frames[recorded + 1..] else {
        unreachable!("the fixture's last three frames")
    };
    let (next, id) = (recorded as u64 + 2, held(setup, id));
    replied(d, next, setup).unwrap();
    let draws = [(1, "first"), (2, "second")].map(|(n, which)| {
        let replies = replied(d, next + n, draw).unwrap();
        let (committed, read) = (ms(replies[1]), ms(replies[2]));
        eprintln!("model\tdraw\t{of}\t{id}\t{class}\t{which}\t{committed:.3}\t{read:.3}{game}");
        read
    });
    replied(d, next + 3, retire).unwrap();
    eprintln!(
        "model\tsum\t{of}\t{of_module}\t{made}\t{recorded}\t{total:.3}\t{dearest:.3}\t{:.3}\t{:.3}{game}",
        draws[0], draws[1]
    );
    assert_eq!(refused, 0, "{refused} pipelines were refused");
}

/// The row that names a process: its executor, the adapter, the driver and the head.
fn named(executor: &str, adapter: &str, driver: &str, info: &str, head: &str) {
    let driver = format!("{driver} {info}");
    let driver = Some(driver.trim()).filter(|d| !d.is_empty());
    let driver = driver.unwrap_or("-");
    eprintln!("# model\t{executor}\t{adapter}\t{driver}\t{head}");
}

/// Reads the fixture `EXACT_VULKAN_MODELS` names on the Vulkan executor, from its bundle.
#[test]
fn probe_models_on_this_executor() {
    let Some(f) = fixture() else { return };
    let mut d = native(Capabilities::default());
    if d.validation {
        eprintln!("# model vulkan: validation active");
    }
    let text = |s: Result<&std::ffi::CStr, _>| s.map(|s| s.to_string_lossy().into_owned());
    let (properties, driver) = (d.cx.properties, d.cx.driver);
    named(
        "vulkan",
        &text(properties.device_name_as_c_str()).unwrap(),
        &text(driver.driver_name_as_c_str()).unwrap(),
        &text(driver.driver_info_as_c_str()).unwrap(),
        &f.head,
    );
    d.register(f.shaders.clone()).unwrap();
    read(&mut d, &f, "vulkan");
    eprintln!("# model vulkan: {:?}", d.pipeline_cache());
    let messages = validation_messages(d);
    let (unused, failures): (Vec<_>, Vec<_>) = messages
        .into_iter()
        .partition(|message| vulkan_validation::is_unused_output_warning(message));
    eprintln!(
        "# model vulkan: {} unused-output validation warnings",
        unused.len()
    );
    assert!(
        failures.is_empty(),
        "model reading: {}",
        failures.join("\n")
    );
}

/// Reads the same fixture on the reference executor, which compiles the module's text.
#[test]
fn probe_models_on_the_reference() {
    let Some(f) = fixture() else { return };
    let mut reference = oracle(Capabilities::default());
    let adapter = reference.adapter();
    let (driver, info) = (&adapter.driver, &adapter.driver_info);
    named("reference", &adapter.name, driver, info, &f.head);
    let texts = sources(&f);
    let shaders = f.shaders.iter().map(|shader| {
        let text = texts
            .iter()
            .find(|text| exact_gpu_manifest::shader_text_key(text) == shader.reflection.key)
            .expect("each fixture shader has source");
        source(text, shader)
    });
    reference.register_shaders(shaders.collect()).unwrap();
    read(&mut reference, &f, "reference");
}

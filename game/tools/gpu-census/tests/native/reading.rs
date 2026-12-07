//! The model reading (`gpu/vulkan/android-reading models`, gpu/vulkan/README.md): the set
//! of modules it reads, by a rule; each module's fixture, which the Vulkan executor's probe
//! replays on a phone; and the check that holds a reading's rows to the recorded ledgers.
//!
//! A pipeline's fragment is the lit model's when its fragment entry reaches `model_texel`
//! by its calls, and a module is lit when it records such a pipeline. The set has two
//! rules. The first chooses four modules: the two lit modules whose recorded pipelines the
//! software driver takes longest to create, and of the others in the order of that time the
//! two at the middle. The second takes a game the record names and chooses every module the
//! census names that game for: the census reads a game's launch as the one frame that
//! creates its resources, so those are the modules its first frame creates, and their sum
//! is what its launch pays for pipelines. `SET` records each module by renderer and census
//! case, which a change to a module's text leaves as they are, with its pipeline creation
//! time in milliseconds on the software driver and, for a launch module, the game's name.
use super::draw::{make, pipeline_only, priority};
use super::{layouts, validator};
use crate::corpus::{Census, Module, Variant, join, short};
use exact_gpu_bake::{SpirvValidator, bake_vulkan};
use exact_gpu_device::*;
use exact_gpu_manifest::vulkan::BakedVulkanShader;
use std::collections::{BTreeMap, BTreeSet};

/// The recorded set: a line for each module, its fixture's name, its renderers, one of its
/// census cases and the milliseconds its pipelines took when the set was chosen, and for a
/// module read as one a game's launch creates, the game.
pub const SET: &str = "reading.tsv";
pub const REQUIRED_GAMES: &[&str] = &["native-plant-life"];
const REQUIRED_FIXTURES: [&str; 4] = ["lit0", "lit1", "ordinary0", "ordinary1"];
/// The function a lit model's fragment samples its pictures through.
const TEXEL: &str = "model_texel";

/// Whether a function's part of a module's text calls another by name.
fn calls(part: &str, name: &str) -> bool {
    part.match_indices(name).any(|(at, _)| {
        let named = |c: char| c.is_alphanumeric() || c == '_';
        !part[..at].ends_with(named) && part[at + name.len()..].starts_with('(')
    })
}

/// Whether the function `from` reaches `to` by its calls. The text is cut at each `fn` that
/// begins a line, and a function calls each other whose name its part holds.
pub fn reaches(text: &str, from: &str, to: &str) -> bool {
    let text = format!("\n{text}");
    let parts = text.split("\nfn ").skip(1);
    let parts: BTreeMap<&str, &str> = parts.filter_map(|part| part.split_once('(')).collect();
    let mut reached = BTreeSet::from([from]);
    let mut next = vec![from];
    while let Some(part) = next.pop().and_then(|name| parts.get(name)) {
        for name in parts.keys() {
            if calls(part, name) && reached.insert(*name) {
                next.push(*name);
            }
        }
    }
    reached.contains(to)
}

/// `lit` for a pipeline whose fragment is the lit model's, `ordinary` for any other.
fn class(m: &Module, v: &Variant) -> &'static str {
    let fragment = v.desc.fragment_entry.map(|r| v.entry(r));
    match fragment.is_some_and(|entry| reaches(&m.text, entry, TEXEL)) {
        true => "lit",
        false => "ordinary",
    }
}

fn lit(m: &Module) -> bool {
    m.variants.values().any(|v| class(m, v) == "lit")
}

/// A module's place in the census, whether it is lit, and its milliseconds in a sitting.
pub type Timed = (usize, bool, f64);

/// A line of `SET`: its fixture's name, its renderers, a case, and a game's name where the
/// module is read as one that game's launch creates.
type Line<'a> = (&'a str, &'a str, &'a str, Option<&'a str>);

fn line(line: &str) -> Result<Line<'_>, String> {
    let fields = line.split('\t').collect::<Vec<_>>();
    let (name, renderers, case, time, game) = match fields[..] {
        [name, renderers, case, time] => (name, renderers, case, time, None),
        [name, renderers, case, time, game] => (name, renderers, case, time, Some(game)),
        _ => return Err(format!("{SET}: a line of {} fields: {line}", fields.len())),
    };
    if !time
        .parse::<f64>()
        .is_ok_and(|ms| ms.is_finite() && ms >= 0.)
    {
        return Err(format!("{SET}: {name}: {time} is no shader creation time"));
    }
    Ok((name, renderers, case, game))
}

/// The games a recorded set names, each once, in the set's order.
pub fn games(set: &str) -> Vec<&str> {
    let mut games = Vec::new();
    for game in set.lines().filter_map(|l| l.split('\t').nth(4)) {
        if !games.contains(&game) {
            games.push(game);
        }
    }
    games
}

/// The rule, over each module's place, whether it is lit and its milliseconds: the two
/// dearest lit modules, then the two at the middle of the others in the order of their
/// time. Each is given its fixture's name.
pub fn rule(times: &[Timed]) -> Result<Vec<(String, usize, f64)>, String> {
    let ordered = |lit: bool| {
        let mut of = times.iter().filter(|t| t.1 == lit).collect::<Vec<_>>();
        of.sort_by(|a, b| a.2.total_cmp(&b.2).then(a.0.cmp(&b.0)));
        of
    };
    let (dear, others) = (ordered(true), ordered(false));
    if dear.len() < 2 || others.len() < 2 {
        return Err(format!(
            "{} lit modules and {} others; fix: the reading needs two of each, and a lit module is one with a fragment that reaches {TEXEL}",
            dear.len(),
            others.len()
        ));
    }
    let middle = others.len() / 2;
    let chosen = [
        ("lit0", dear[dear.len() - 1]),
        ("lit1", dear[dear.len() - 2]),
        ("ordinary0", others[middle - 1]),
        ("ordinary1", others[middle]),
    ];
    let named = chosen.map(|(name, t)| (name.to_string(), t.0, t.2));
    Ok(named.to_vec())
}

/// A module's milliseconds in a sitting, and its place among the modules of its kind, the
/// dearest first, with their count.
pub fn place(times: &[Timed], at: usize) -> Option<(f64, usize, usize)> {
    let &(_, lit, ms) = times.iter().find(|t| t.0 == at)?;
    let kind = times.iter().filter(|t| t.1 == lit);
    let dearer = kind.clone().filter(|t| t.2 > ms).count();
    Some((ms, dearer + 1, kind.count()))
}

fn baked(m: &Module, validator: &SpirvValidator) -> Result<BakedVulkanShader, String> {
    let layouts = layouts(m).values().copied().collect::<Vec<_>>();
    let shader = bake_vulkan(&m.text, &layouts, validator)?;
    let bytes = exact_gpu_manifest::encode_vulkan_manifest(std::slice::from_ref(&shader))?;
    let mut decoded = exact_gpu_manifest::decode_vulkan_manifest(&bytes)?;
    Ok(decoded.pop().expect("one encoded shader"))
}

/// The milliseconds this host's Vulkan driver takes to create a module's recorded
/// pipelines, each alone on one device as preflight creates it.
#[cfg(target_os = "linux")]
fn creation(m: &Module, validator: &SpirvValidator) -> Result<f64, String> {
    use super::draw::{Outcome, submit};
    let shader = baked(m, validator)?;
    let mut vk = exact_gpu_vulkan::VulkanDevice::new(Default::default())?;
    // SAFETY: the entry came directly from bake_vulkan with the pinned validator.
    unsafe { vk.register_shaders(vec![shader.clone()])? };
    let mut ms = 0.;
    for (n, v) in m.variants.values().enumerate() {
        let frame = pipeline_only(v, &shader.reflection, (n as u32 + 1) * 256);
        let start = std::time::Instant::now();
        match submit(&mut vk, &frame, n as u64 + 1)? {
            Outcome::Committed => ms += start.elapsed().as_secs_f64() * 1000.,
            Outcome::Refused(reason) => return Err(reason),
            Outcome::Pixels(_) => unreachable!("a pipeline-only frame reads nothing back"),
        }
    }
    Ok(ms)
}

/// Times every module on this host's driver, eight at a time, and gives the set the rules
/// choose as the lines of `SET`, with the times they chose from: the first rule's four,
/// then for each of `games` every module the census names it for, in the census's order.
#[cfg(target_os = "linux")]
pub fn choose(c: &Census, games: &[&str]) -> Result<(String, Vec<Timed>), String> {
    use std::sync::{Mutex, atomic::AtomicUsize, atomic::Ordering::Relaxed};
    let modules = c.0.values().collect::<Vec<_>>();
    let (next, times) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                let validator = validator();
                loop {
                    let at = next.fetch_add(1, Relaxed);
                    let Some(m) = modules.get(at) else { break };
                    let timed = creation(m, &validator).map(|ms| (at, lit(m), ms));
                    let timed = timed.map_err(|e| format!("module {at}: {e}"));
                    times.lock().unwrap().push(timed);
                }
            });
        }
    });
    let times = times.into_inner().unwrap();
    let mut times = times.into_iter().collect::<Result<Vec<_>, _>>()?;
    // What the choice was made from: each lit module's time, the dearest first.
    times.sort_by(|a, b| b.2.total_cmp(&a.2));
    for (at, _, ms) in times.iter().filter(|t| t.1) {
        let cases = join(&modules[*at].cases);
        println!("lit module {at} from {cases}: {ms:.1} ms");
    }
    let mut lines = String::new();
    for (name, at, ms) in rule(&times)? {
        let m = modules[at];
        let case = m.cases.first().expect("a module has a case");
        lines += &format!("{name}\t{}\t{case}\t{ms:.1}\n", join(&m.renderers));
    }
    for game in games {
        let created = times.iter().filter(|t| modules[t.0].games.contains(*game));
        let mut created = created.collect::<Vec<_>>();
        if created.is_empty() {
            return Err(format!("the census names no module for the game {game}"));
        }
        created.sort_by_key(|t| t.0);
        for (at, _, ms) in created {
            let m = modules[*at];
            let (renderers, case) = (join(&m.renderers), m.cases.first().unwrap());
            lines += &format!("{game}-{renderers}\t{renderers}\t{case}\t{ms:.1}\t{game}\n");
        }
    }
    Ok((lines, times))
}

/// How a recorded set stands in a sitting: each line of `SET` with its module's time in
/// the sitting in place of the recorded one, and its place among the modules of its kind.
/// A line that names no module, several, or one of the other kind is refused.
#[cfg(target_os = "linux")]
pub fn standing(c: &Census, times: &[Timed], set: &str) -> Result<String, String> {
    let mut lines = String::new();
    for recorded in set.lines() {
        let (at, _, m) = named(c, recorded)?;
        let (ms, nth, of) = place(times, at).ok_or(format!("module {at} was not timed"))?;
        let (name, renderers, case, game) = line(recorded)?;
        let kind = if lit(m) { "lit" } else { "others" };
        let game = game.map(|game| format!("\t{game}")).unwrap_or_default();
        lines += &format!("{name}\t{renderers}\t{case}\t{ms:.1}\t{nth} of {of} {kind}{game}\n");
    }
    Ok(lines)
}

/// The module a line of `SET` names, with its place in the census.
fn named<'a>(c: &'a Census, recorded: &str) -> Result<(usize, &'a [u8; 32], &'a Module), String> {
    let (name, renderers, case, game) = line(recorded)?;
    let of = |m: &Module| join(&m.renderers) == renderers && m.cases.contains(case);
    let found = c.0.iter().enumerate().filter(|(_, (_, m))| of(m));
    let found = found.collect::<Vec<_>>();
    let [(at, (digest, m))] = found[..] else {
        return Err(format!(
            "{name}: {} modules of {renderers} from {case}; fix: choose the set again (gpu/vulkan/README.md, `models`)",
            found.len()
        ));
    };
    match game {
        Some(game) if !m.games.contains(game) => Err(format!(
            "{name}: {game}'s launch creates no module of {renderers} from {case}; fix: choose the set again"
        )),
        None if lit(m) != name.starts_with("lit") => Err(format!(
            "{name}: {renderers} from {case} is {} lit module; fix: choose the set again",
            if lit(m) { "a" } else { "no" }
        )),
        _ => Ok((at, digest, m)),
    }
}

/// A pipeline-only frame without its own module: its pipeline names the one the fixture's
/// first frame made.
fn alone(mut frame: Frame, module: Handle<ShaderModule>) -> Frame {
    let Command::CreateBakedShaderModule(own, ..) = frame.commands.remove(0) else {
        unreachable!("a pipeline-only frame begins with its module")
    };
    let owned =
        |c: &Command| matches!(c, Command::Destroy(Kind::ShaderModule, h) if h.index == own.index);
    frame.commands.retain(|c| !owned(c));
    for command in &mut frame.commands {
        if let Command::CreateRenderPipeline(_, desc) = command
            && desc.shader == own
        {
            desc.shader = module;
        }
    }
    frame
}

/// A module's fixture: its frames in the order they are replayed, and a row for each.
///
/// The first frame makes the module. Then each recorded pipeline, in the census's order, is
/// made alone as preflight makes it and destroyed. Then the pipeline parity's priority
/// ranks first (the earliest of equals) is made once more with what its draw needs, its
/// one triangle is drawn in a frame that is replayed twice, and a last frame retires all.
/// The module's row ends with the game whose launch it is read for, where there is one.
fn fixture(
    at: usize,
    digest: &[u8],
    m: &Module,
    shader: &BakedVulkanShader,
    game: Option<&str>,
) -> (Vec<Frame>, String, bool) {
    let reflection = &shader.reflection;
    let module = Handle::new(1, 1);
    let make_module = Command::CreateBakedShaderModule(module, reflection.key, Default::default());
    let only = |commands: Vec<Command>, bytes| Frame { commands, bytes };
    let mut frames = vec![only(vec![make_module], vec![])];
    let of_module = if lit(m) { "lit" } else { "ordinary" };
    let game = game.map(|game| format!("\t{game}")).unwrap_or_default();
    let mut rows = format!("module\t{at}\t{}\t{of_module}{game}\n", short(digest));
    for (place, (id, v)) in m.variants.iter().enumerate() {
        let frame = pipeline_only(v, reflection, (place as u32 + 1) * 256);
        frames.push(alone(frame, module));
        rows += &format!("pipeline\t{place}\t{}\t{}\n", short(id), class(m, v));
    }
    let mut drawn = m.variants.iter().next().expect("a module has a pipeline");
    for candidate in &m.variants {
        if priority(candidate.1) > priority(drawn.1) {
            drawn = candidate;
        }
    }
    let draw = make(drawn.1, reflection, (m.variants.len() as u32 + 1) * 256).frame;
    let pass = draw
        .commands
        .iter()
        .position(|c| matches!(c, Command::BeginRenderPass(p) if p.pass == 1))
        .unwrap();
    let read = draw
        .commands
        .iter()
        .rposition(|c| matches!(c, Command::ReadTexture { .. }))
        .unwrap();
    let mut retire = draw.commands[read + 1..].to_vec();
    retire.push(Command::Destroy(
        Kind::ShaderModule,
        Handle::new(module.index, 1),
    ));
    frames.push(only(draw.commands[..pass].to_vec(), draw.bytes));
    frames.push(only(draw.commands[pass..=read].to_vec(), vec![]));
    frames.push(only(retire, vec![]));
    rows += &format!("draw\t{}\t{}\n", short(drawn.0), class(m, drawn.1));
    (
        frames,
        rows,
        super::draw::observes_multisampled_depth(drawn.1),
    )
}

/// Checks the recorded module membership against the ledgers. With an output directory,
/// writes each member's manifest, text, length-prefixed frames and pipeline rows, and
/// returns one summary line per fixture.
pub fn fixtures(set: &str, dir: Option<&std::path::Path>) -> Result<Vec<String>, String> {
    let read = |file: &str| std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"));
    let [shaders, sets, preflight] = ["shaders.tsv", "sets.tsv", "preflight.tsv"].map(read);
    let recorded = Recorded {
        set,
        shaders: &shaders?,
        sets: &sets?,
        preflight: &preflight?,
        required_games: REQUIRED_GAMES,
    };
    recorded.modules()?;
    let Some(dir) = dir else {
        return Ok(Vec::new());
    };
    let validator = validator();
    let c = crate::corpus::collect();
    let put = |file: String, bytes: &[u8]| {
        std::fs::write(dir.join(&file), bytes).map_err(|e| format!("{file}: {e}"))
    };
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    for recorded in set.lines() {
        let (name, _, _, game) = line(recorded)?;
        let (at, digest, m) = named(&c, recorded)?;
        let shader = baked(m, &validator)?;
        let (frames, rows, observes_depth) = fixture(at, digest, m, &shader, game);
        let mut encoded = Vec::new();
        for frame in &frames {
            let bytes = encode(frame);
            encoded.extend((bytes.len() as u32).to_le_bytes());
            encoded.extend(bytes);
        }
        let mut shaders = vec![shader];
        if observes_depth {
            shaders.push(bake_vulkan(super::draw::DEPTH_PROBE, &[&[]], &validator)?);
            shaders.sort_by_key(|s| s.reflection.key);
        }
        let manifest = exact_gpu_manifest::encode_vulkan_manifest(&shaders)?;
        put(format!("{name}.exm"), &manifest)?;
        put(format!("{name}.wgsl"), m.text.as_bytes())?;
        put(format!("{name}.frames"), &encoded)?;
        put(format!("{name}.rows"), rows.as_bytes())?;
        written.push(format!(
            "{name}\tmodule {at} {}\t{} pipelines\t{} B of frames",
            short(digest),
            m.variants.len(),
            encoded.len()
        ));
    }
    Ok(written)
}

/// The recorded ledgers a reading's rows are held to, each file's text.
#[derive(Clone, Copy)]
pub struct Recorded<'a> {
    pub set: &'a str,
    pub shaders: &'a str,
    pub sets: &'a str,
    pub preflight: &'a str,
    pub required_games: &'a [&'a str],
}

/// A module of the set: its place in the census, and the game whose launch it is read for
/// or nothing.
type Member = [String; 2];

impl Recorded<'_> {
    /// Each module of the set: its reference and its recorded pipelines, in the census's
    /// order, less any preflight refused. A game's module is one the census names the game
    /// for, each of its pipelines is one the game's launch asks for, and every module of
    /// the game's launch has a line: the game's rows then sum to its launch.
    pub fn modules(&self) -> Result<BTreeMap<Member, (String, Vec<String>)>, String> {
        let mut members = BTreeMap::<&str, Vec<&str>>::new();
        for line in self.sets.lines().filter(|l| l.starts_with("pipelines\t")) {
            let fields = line.split('\t').collect::<Vec<_>>();
            let of = fields[3].split(',').filter_map(|part| part.split_once('='));
            let of = of.flat_map(|(_, descriptors)| descriptors.split(' '));
            members.entry(fields[2]).or_default().extend(of);
        }
        let among = |games: &str, game: &str| games.split('+').any(|g| g == game);
        let mut modules = BTreeMap::new();
        let mut names = BTreeSet::new();
        for recorded in self.set.lines() {
            let (name, renderers, case, game) = line(recorded)?;
            if !names.insert(name) {
                return Err(format!("{SET}: {name}: expected one fixture, found 2"));
            }
            let of = |shader: &&str| {
                let s = shader.split('\t').collect::<Vec<_>>();
                s[2] == renderers && s[3].split('+').any(|of| of == case)
            };
            let found = self.shaders.lines().enumerate().filter(|(_, l)| of(l));
            let found = found.collect::<Vec<_>>();
            let [(at, shader)] = found[..] else {
                return Err(format!("{name}: {} recorded modules", found.len()));
            };
            let shader = shader.split('\t').collect::<Vec<_>>();
            let key = &shader[0][..8];
            let sets = shader[6].trim_start_matches("pipelines ").split('+');
            let mut pipelines = sets.flat_map(|set| &members[set]).collect::<Vec<_>>();
            pipelines.sort();
            pipelines.dedup();
            if let Some(game) = game {
                if !among(shader[4], game) {
                    return Err(format!(
                        "{name}: {game}'s launch creates no module of {renderers} from {case}; fix: choose the set again"
                    ));
                }
                let asks = |id: &str| {
                    let requests = shader[7].split(',').filter_map(|r| r.split_once('@'));
                    requests.into_iter().any(|(pair, games)| {
                        pair.split('~').next() == Some(id) && among(games, game)
                    })
                };
                if let Some(id) = pipelines.iter().find(|id| !asks(id)) {
                    return Err(format!(
                        "{name}: {game}'s launch does not ask for pipeline {id}, which its module records; its rows would not sum to its launch"
                    ));
                }
            }
            let refused = |id: &&&str| {
                let refusal = format!("{key}\t{id}\t");
                self.preflight.lines().any(|l| l.starts_with(&refusal))
            };
            let accepted = pipelines.into_iter().filter(|id| !refused(id));
            let accepted = accepted.map(|id| id.to_string()).collect();
            let member = [at.to_string(), game.unwrap_or_default().to_string()];
            modules.insert(member, (key.to_string(), accepted));
        }
        for name in REQUIRED_FIXTURES {
            if !names.contains(name) {
                return Err(format!("{SET}: {name}: expected one fixture, found 0"));
            }
        }
        let mut launches = games(self.set);
        launches.extend_from_slice(self.required_games);
        launches.sort_unstable();
        launches.dedup();
        for game in launches {
            let games = self.shaders.lines().filter_map(|l| l.split('\t').nth(4));
            let creates = games.filter(|games| among(games, game)).count();
            let recorded = modules.keys().filter(|member| member[1] == game).count();
            if creates == 0 || creates != recorded {
                return Err(format!(
                    "{game}: its launch creates {creates} modules by the census and the set records {recorded}; fix: choose the set again"
                ));
            }
        }
        Ok(modules)
    }

    /// Holds a reading's rows: each parses in its form, a game's module's with the game's
    /// name after it; each process created the census's pipelines for its module, by count
    /// and place, and every create was accepted; each module of the set was read on both
    /// executors. It returns the processes and the pipelines read.
    pub fn held(&self, rows: &str) -> Result<(usize, usize), String> {
        let modules = self.modules()?;
        let ms = |field: &str| match field.parse::<f64>() {
            Ok(ms) if ms.is_finite() && ms >= 0. => Ok(ms),
            _ => Err(format!("{field} is no time")),
        };
        // Each process by its round, executor, module and game: its pipelines, draws and
        // sums.
        let mut processes = BTreeMap::<[&str; 4], [Vec<Vec<&str>>; 3]>::new();
        let mut named = 0;
        for line in rows.lines() {
            let fields = line.split('\t').collect::<Vec<_>>();
            let refuse = |why: &str| Err(format!("{why}: {line}"));
            if fields[0] == "# model" {
                if fields.len() != 5 || fields.iter().any(|f| f.is_empty()) {
                    return refuse("a comment row names no adapter, driver and head");
                }
                named += 1;
            }
            if fields[0] != "model" {
                continue;
            }
            let kinds = ["pipeline", "draw", "sum"];
            let Some(kind) = kinds.iter().position(|k| fields.get(1) == Some(k)) else {
                return refuse("a row of no kind");
            };
            // A game's module's row holds one field more, the game.
            let length = [10, 11, 13][kind];
            let game = match fields.len() {
                own if own == length => "",
                with if with == length + 1 => fields[length],
                _ => return refuse("a row of another length"),
            };
            if !["vulkan", "reference"].contains(&fields[3]) || fields[2].parse::<u32>().is_err() {
                return refuse("a row of no round or executor");
            }
            let Some((key, _)) = modules.get(&[fields[4], game].map(str::to_string)) else {
                return refuse("a module outside the set");
            };
            let class = fields[[8, 7, 6][kind]];
            if key != fields[5] || !["lit", "ordinary"].contains(&class) {
                return refuse("a row of another module or of no class");
            }
            let process = processes.entry([fields[2], fields[3], fields[4], game]);
            process.or_default()[kind].push(fields);
        }
        let mut pipelines = 0;
        for (process, [made, draws, sums]) in &processes {
            let [round, executor, module, game] = process;
            let recorded = &modules[&[*module, *game].map(str::to_string)].1;
            let refuse =
                |why: String| format!("round {round}, {executor}, module {module} {game}: {why}");
            if let Some(row) = made.iter().find(|row| ms(row[9]).is_err()) {
                let why = format!("pipeline {} was not accepted: {}", row[6], row[9]);
                return Err(refuse(why));
            }
            let places = made
                .iter()
                .map(|row| (row[6].to_string(), row[7].to_string()));
            let census = recorded.iter().enumerate();
            let census = census.map(|(place, id)| (place.to_string(), id.clone()));
            if !places.clone().eq(census) {
                return Err(refuse(format!(
                    "{} pipelines created, {:?}; the census records {}, {recorded:?}",
                    made.len(),
                    places.collect::<Vec<_>>(),
                    recorded.len()
                )));
            }
            let order = draws.iter().map(|row| row[8]);
            if !order.eq(["first", "second"]) {
                let why = format!("{} draws, not a first and a second", draws.len());
                return Err(refuse(why));
            }
            for row in draws {
                if !recorded.iter().any(|id| id == row[6]) {
                    let why = format!("a draw of {}, no pipeline of its module", row[6]);
                    return Err(refuse(why));
                }
                ms(row[9]).and(ms(row[10])).map_err(&refuse)?;
            }
            let [sum] = &sums[..] else {
                return Err(refuse(format!("{} summary rows", sums.len())));
            };
            let made = made.len().to_string();
            if sum[7] != made || sum[8] != made {
                let why = format!("its summary counts {} of {}", sum[7], sum[8]);
                return Err(refuse(why));
            }
            for field in &sum[9..13] {
                ms(field).map_err(&refuse)?;
            }
            pipelines += recorded.len();
        }
        for [round, _, module, game] in processes.keys() {
            let both = ["vulkan", "reference"].map(|executor| [*round, executor, *module, *game]);
            if let Some(twin) = both.iter().find(|twin| !processes.contains_key(*twin)) {
                return Err(format!(
                    "round {round}, module {module} {game}: no rows on the {}",
                    twin[1]
                ));
            }
        }
        let read = processes
            .keys()
            .map(|[_, _, module, game]| [*module, *game]);
        let read = read.collect::<BTreeSet<_>>();
        let set = modules
            .keys()
            .map(|member| member.each_ref().map(String::as_str));
        if !read.iter().copied().eq(set) {
            return Err(format!(
                "modules {read:?} were read; the set is {:?}",
                modules.keys().collect::<Vec<_>>()
            ));
        }
        if named < processes.len() {
            return Err(format!(
                "{named} comment rows name an adapter for {} processes",
                processes.len()
            ));
        }
        Ok((processes.len(), pipelines))
    }
}

#[test]
fn a_duplicate_plant_life_fixture_is_refused_before_any_file_is_written() {
    let set = std::fs::read_to_string(SET).unwrap();
    let duplicate = set.replacen("native-plant-life-post\t", "native-plant-life-solids\t", 1);
    assert_ne!(duplicate, set);
    let dir = crate::temporary("duplicate-model-fixture");
    let refusal = fixtures(&duplicate, Some(&dir));
    let files = std::fs::read_dir(&dir).unwrap().count();
    assert_eq!(files, 0, "a refused set wrote fixture files");
    std::fs::remove_dir(&dir).unwrap();
    let refusal = refusal.unwrap_err();
    assert!(
        refusal.contains("native-plant-life-solids: expected one fixture, found 2"),
        "{refusal}"
    );
}

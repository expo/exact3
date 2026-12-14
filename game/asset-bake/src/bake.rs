//! The bake: every name checked against the files (B2), each named file decoded
//! once and kept in the memo by the digest of its inputs, each picture laid out
//! and placed (B4), the catalogue (B6), the facts asked for (B1), and the ledger
//! with its budgets (B8).

use crate::layout::{self, Item};
use crate::settings::{self, Manifest, Settings};
use crate::{nearest, png, wav, Fault, Refusal, Seed, Seeds};
use exact_game_asset::catalogue::{self, Cells, Entry, Place};
use exact_game_asset::record::{self, Cut, Rect, Sampling};
use exact_game_asset::{Fact, Facts, Kind, FACT_NAMES};
use exact_game_core::authoring::Asset;
use exact_game_core::data::{encode, fnv1a, Hasher};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// The layout's own version: part of every input's key, so a bake after the
/// layout changed lays every picture out again.
const LAYOUT: u32 = 3;

/// What a bake reads.
pub struct Inputs {
    /// The directory the files are in, as a refusal names it.
    pub root: String,
    /// Every file under it: its path from it, `/`-separated, and its bytes.
    pub files: Vec<(String, Vec<u8>)>,
    /// The game's declarations, from its description.
    pub declared: Vec<Asset>,
    /// Each handle a scene or a table names.
    pub named: Vec<Named>,
    /// The game's tick rate, for a sound's length in ticks.
    pub hz: u32,
}

/// A handle a scene or a table names: its path, its kind, and where it is written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub path: String,
    pub kind: Kind,
    pub file: String,
    pub line: u32,
}

/// A record a bake made, and its file's size.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub digest: u64,
    pub source: [u32; 2],
    pub clips: Vec<exact_game_clips::Clip>,
    pub record: Rc<[u8]>,
}

/// What earlier bakes made, by the digest of each input.
#[derive(Clone, Debug, Default)]
pub struct Memo(pub BTreeMap<u64, Made>);

/// The work a bake did: files hashed, decoded, and records made.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    pub hashed: u64,
    pub decoded: u64,
    pub made: u64,
}

/// What a bake writes.
pub struct Baked {
    /// Simulation clips from model animations and tagged sprite sheets.
    pub clips: Vec<exact_game_clips::Clip>,
    /// Every record the catalogue names, by digest, in digest order.
    pub records: Vec<(u64, Rc<[u8]>)>,
    /// The digests of the records this bake made.
    pub made: Vec<u64>,
    pub catalogue: Vec<u8>,
    /// Each handle's and group's text, for development hosts alone.
    pub paths: String,
    /// The facts' canonical bytes, supplied as content by their digest.
    pub facts: Vec<u8>,
    pub ledger: String,
    /// What the bake reports and does not refuse: files nothing names.
    pub notes: Vec<String>,
    pub memo: Memo,
    pub work: Work,
}

fn kind_of(path: &str) -> Option<Kind> {
    let lower = path.to_ascii_lowercase();
    match () {
        _ if lower.ends_with(".png") => Some(Kind::Picture),
        _ if lower.ends_with(".wav") => Some(Kind::Sound),
        _ if lower.ends_with(".glb") || lower.ends_with(".gltf") => Some(Kind::Model),
        _ => None,
    }
}

fn kind_name(kind: Kind) -> &'static str {
    [
        "",
        "a picture (`Picture`)",
        "a sound (`Sound`)",
        "a picture's rectangle (`Rectangle`)",
        "a picture its producer keeps whole (`Texture`)",
        "a rigid model (`Model`)",
        "a model's picture",
    ][kind as usize]
}

fn hash(bytes: &[u8]) -> u64 {
    let mut h = Hasher::new();
    h.bytes(bytes);
    h.finish()
}

/// A name the bake checks: its text, its kind, whether a game makes it in code,
/// and where it is written.
struct Name<'a> {
    text: &'a str,
    kind: Kind,
    code: bool,
    file: &'a str,
    line: u32,
}

/// Bakes `inputs`, taking from `memo` what an earlier bake made of the same
/// input. Refused, every refusal at once, before anything is made.
pub fn bake(inputs: &Inputs, memo: &Memo, seeds: Seeds) -> Result<Baked, Vec<Refusal>> {
    let root = &inputs.root;
    let at = |p: &str| format!("{root}/{p}");
    let near =
        |word: &str, known: &mut dyn Iterator<Item = &str>| match seeds.has(Seed::NearestNone) {
            true => None,
            false => nearest(word, known),
        };
    let mut refused = Vec::new();
    let file = |name: &str| {
        inputs
            .files
            .iter()
            .find(|(p, _)| p == name)
            .map(|(_, b)| &b[..])
    };
    let text = |p: &str, b: &[u8]| -> Result<String, Refusal> {
        let fault = Fault::new("A-syntax", "is not UTF-8 text".into(), "save it as UTF-8");
        String::from_utf8(b.to_vec()).map_err(|_| fault.at(at(p), 0))
    };
    let faults_at = |p: &str, faults: Vec<(u32, Fault)>, refused: &mut Vec<Refusal>| {
        let bare = |f: Fault| match seeds.has(Seed::NearestNone) {
            true => Fault { nearest: None, ..f },
            false => f,
        };
        refused.extend(faults.into_iter().map(|(n, f)| bare(f).at(at(p), n)));
    };
    let manifest = match file("manifest").map(|b| text("manifest", b)) {
        None => Manifest::default(),
        Some(Err(r)) => (refused.push(r), Manifest::default()).1,
        Some(Ok(t)) => settings::manifest(&t).unwrap_or_else(|f| {
            faults_at("manifest", f, &mut refused);
            Manifest::default()
        }),
    };
    let assets: BTreeMap<&str, (Kind, &[u8])> = inputs
        .files
        .iter()
        .filter_map(|(p, b)| kind_of(p).map(|k| (p.as_str(), (k, &b[..]))))
        .collect();
    let mut set: BTreeMap<&str, (Settings, String)> = BTreeMap::new();
    let mut sheets = BTreeMap::new();
    for (p, b) in inputs.files.iter().filter(|(p, _)| p.ends_with(".import")) {
        let target = &p[..p.len() - ".import".len()];
        let Some((kind, _)) = assets.get(target) else {
            let message =
                format!("holds settings for `{target}`, which is not a picture or a sound here");
            let fault = Fault::new("A-missing", message, "move the settings beside their file");
            refused.push(
                fault
                    .nearest(near(target, &mut assets.keys().copied()))
                    .at(at(p), 0),
            );
            continue;
        };
        match text(p, b).map(|t| settings::settings(&t)) {
            Err(r) => refused.push(r),
            Ok(Err(f)) => faults_at(p, f, &mut refused),
            Ok(Ok(Settings {
                pack_pcm: Some(line),
                ..
            })) if *kind != Kind::Sound => {
                let message = "`pack-pcm` applies only to WAV files".into();
                let fault = Fault::new("A-setting", message, "remove `pack-pcm` from this file");
                refused.push(fault.at(at(p), line));
            }
            Ok(Ok(s))
                if (*kind == Kind::Sound || *kind == Kind::Model)
                    && (s.aseprite.is_some()
                        || s.grid.is_some()
                        || !s.rects.is_empty()
                        || s.filter.is_some()
                        || s.whole.is_some()) =>
            {
                let message = if *kind == Kind::Model {
                    "gives a model a picture's setting"
                } else {
                    "gives a sound a picture's setting"
                };
                let fault = Fault::new("A-setting", message.into(), "remove the picture settings");
                refused.push(fault.at(at(p), 0));
            }
            Ok(Ok(s))
                if *kind == Kind::Sound && s.group.as_deref().is_some_and(|g| g != "start") =>
            {
                let message = "puts a sound in a group other than `start`; sounds are all in `start` in this version".into();
                refused.push(
                    Fault::new("A-setting", message, "remove its `group` setting").at(at(p), 0),
                );
            }
            Ok(Ok(mut s)) => {
                if let Some((path, group)) = &s.aseprite {
                    if s.grid.is_some() || !s.rects.is_empty() || s.whole.is_some() {
                        refused.push(
                            Fault::new(
                                "A-setting",
                                "Aseprite supplies the picture rectangles".into(),
                                "keep one rectangle source",
                            )
                            .at(at(p), 0),
                        );
                        continue;
                    }
                    let loaded = file(path)
                        .ok_or_else(|| "missing JSON export".to_string())
                        .and_then(|bytes| crate::aseprite::read(bytes, assets[target].1, seeds));
                    match loaded {
                        Ok(mut sheet) => {
                            s.rects = std::mem::take(&mut sheet.rects);
                            sheets.insert(target, (path.clone(), group.clone(), sheet));
                        }
                        Err(why) => refused.push(crate::aseprite::fault(why).at(at(path), 0)),
                    }
                }
                set.insert(target, (s, p.clone()));
            }
        }
    }
    let kind = |k: u8| {
        let kinds = [
            Kind::Picture,
            Kind::Sound,
            Kind::Rectangle,
            Kind::Texture,
            Kind::Model,
        ];
        kinds[usize::from(k.clamp(1, 5)) - 1]
    };
    let names: Vec<Name> = (inputs.declared.iter())
        .map(|a| Name {
            text: &a.path,
            kind: kind(a.kind),
            code: a.code,
            file: &a.file,
            line: a.line,
        })
        .chain(inputs.named.iter().map(|n| Name {
            text: &n.path,
            kind: n.kind,
            code: false,
            file: &n.file,
            line: n.line,
        }))
        .collect();
    for a in &inputs.declared {
        for f in &a.facts {
            let bit = FACT_NAMES.iter().position(|n| n == f);
            let k = kind(a.kind);
            let fits = |b: usize| {
                (b == 2) == (k == Kind::Sound)
                    && !a.code
                    && k != Kind::Rectangle
                    && k != Kind::Model
            };
            let message = match bit {
                None => format!("`facts({f})` is not a fact"),
                Some(b) if !fits(b) => {
                    format!("`facts({f})` is not a fact of {}", kind_name(kind(a.kind)))
                }
                Some(_) => continue,
            };
            let fix = "ask a picture for `frames` or `size`, a sound file for `ticks`";
            let fault = Fault::new("A-fact", message, fix)
                .nearest(near(f, &mut FACT_NAMES.iter().copied()));
            refused.push(fault.at(a.file.clone(), a.line));
        }
    }
    for n in names.iter().filter(|n| !n.code) {
        if n.kind == Kind::Rectangle {
            refused.extend(rectangle(n, root, &assets, &set, near, seeds));
            continue;
        }
        match assets.get(n.text) {
            None if !seeds.has(Seed::MissingUnchecked) => {
                let message = format!("names `{}`, and there is no such file in {root}", n.text);
                let fault = Fault::new(
                    "A-missing",
                    message,
                    "add the file, or name one that is there",
                );
                refused.push(
                    fault
                        .nearest(near(n.text, &mut assets.keys().copied()))
                        .at(n.file, n.line),
                );
            }
            Some((k, _))
                if *k != n.kind
                    && !(*k == Kind::Picture && n.kind == Kind::Texture)
                    && !seeds.has(Seed::KindUnchecked) =>
            {
                let message = format!(
                    "declares `{}` {}, and the file is {}",
                    n.text,
                    kind_name(n.kind),
                    kind_name(*k)
                );
                let fault = Fault::new(
                    "A-kind",
                    message,
                    "declare it with its file's kind, or name a file of that kind",
                );
                refused.push(fault.at(n.file, n.line));
            }
            Some(_) if !seeds.has(Seed::WholeUnchecked) => {
                let whole = set.get(n.text).and_then(|(s, _)| s.whole);
                if let Some(fault) = kept(n, whole) {
                    refused.push(fault.at(n.file, n.line));
                }
            }
            _ => {}
        }
    }
    let files = assets.keys().map(|p| Name {
        text: p,
        kind: Kind::Picture,
        code: false,
        file: "",
        line: 0,
    });
    let mut by_hash: BTreeMap<u64, (&str, String, u32, bool)> = BTreeMap::new();
    let mut pairs = BTreeSet::new();
    for n in names
        .iter()
        .filter(|n| n.kind != Kind::Rectangle)
        .map(|n| Name { ..*n })
        .chain(files)
    {
        if (n.code && seeds.has(Seed::CodeSoundsIgnored)) || seeds.has(Seed::IdsUnchecked) {
            continue;
        }
        let place = |n: &Name| match n.file {
            "" => (at(n.text), 0),
            f => (f.to_string(), n.line),
        };
        let h = fnv1a(n.text.as_bytes());
        match by_hash.get(&h) {
            Some((t, f, l, code))
                if (*t != n.text || *code != n.code) && pairs.insert((*t, n.text)) =>
            {
                let which = |code: bool| ["", " (a sound made in code)"][code as usize];
                let message = format!(
                    "`{}`{} and `{t}`{} ({f}:{l}) have one id, {h:#018x}",
                    n.text,
                    which(n.code),
                    which(*code)
                );
                let fault = Fault::new("A-collision", message, "rename one of them");
                let (file, line) = place(&n);
                refused.push(fault.at(file, line));
            }
            Some(_) => {}
            None => {
                let (file, line) = place(&n);
                by_hash.insert(h, (n.text, file, line, n.code));
            }
        }
    }
    if !refused.is_empty() {
        return Err(refused);
    }
    let named: BTreeSet<&str> = (names.iter().filter(|n| !n.code))
        .map(|n| match n.kind {
            Kind::Rectangle => n.text.rsplit_once('#').map_or(n.text, |(p, _)| p),
            _ => n.text,
        })
        .collect();
    let mut images = BTreeSet::new();
    for path in named
        .iter()
        .filter(|p| assets.get(*p).is_some_and(|a| a.0 == Kind::Model))
    {
        let refs = crate::gltf::references(assets[path].1, path);
        match refs {
            Err(why) => refused.push(
                Fault::new(
                    "A-model",
                    why.into(),
                    "export binary glTF (.glb) with PNG pictures",
                )
                .at(at(path), 0),
            ),
            Ok(refs) => {
                for picture in refs {
                    if !assets.contains_key(picture.path.as_str()) {
                        let message = format!("model names missing PNG `{}`", picture.path);
                        refused.push(
                            Fault::new(
                                "A-model-picture",
                                message,
                                "export its PNG beside the model",
                            )
                            .at(at(path), 0),
                        );
                    }
                    images.insert(picture);
                }
            }
        }
    }
    if !refused.is_empty() {
        return Err(refused);
    }
    let mut notes: Vec<String> = (assets.keys())
        .filter(|p| !named.contains(*p) && !images.iter().any(|i| i.path == **p))
        .map(|p| format!("{}: nothing names this file; it is not written", at(p)))
        .collect();
    let mut work = Work::default();
    let (mut made_now, mut memo_out) = (Vec::new(), Memo::default());
    let mut held: Vec<(String, Kind, Settings, Made)> = Vec::new();
    for p in &named {
        let Some(&(kind, bytes)) = assets.get(p) else {
            continue;
        };
        let (s, _) = set.get(p).cloned().unwrap_or_default();
        let sampling = s.filter.unwrap_or(manifest.filter);
        let packed = s.pack_pcm.is_some();
        let key = {
            let shape = format!(
                "{kind:?} {} {LAYOUT} {sampling:?} {:?} {:?} {:?} {}",
                record::VERSION,
                s.grid,
                s.rects,
                s.whole,
                manifest.layer
            );
            let mut h = Hasher::new();
            h.bytes(shape.as_bytes());
            if packed {
                h.bytes(b"pack-pcm");
            }
            if kind == Kind::Model {
                h.bytes(b"material-picture-factors");
                h.bytes(p.as_bytes());
                if inputs.hz != 60 {
                    h.u64(u64::from(inputs.hz));
                }
            }
            h.bytes(bytes);
            h.finish()
        };
        work.hashed += 1;
        // A record is taken from the memo only if its bytes are its digest's
        // and its reader accepts them: a file cut short is made again.
        let whole = |m: &&Made| {
            let reads = match kind {
                Kind::Model => exact_game_asset::animation::AnimatedModel::read(&m.record)
                    .is_ok_and(|r| {
                        r.clip_count() as usize == m.clips.len()
                            && m.clips.iter().enumerate().all(|(i, c)| {
                                r.clip(i as u32)
                                    .is_some_and(|a| a.id == c.id().0 && a.length == c.length())
                            })
                    }),
                Kind::Sound => record::sound(&m.record).is_ok_and(|r| r.packed == packed),
                _ => record::picture(&m.record).is_ok(),
            };
            seeds.has(Seed::RecordTrusted) || (hash(&m.record) == m.digest && reads)
        };
        let memo = memo.0.get(&key).filter(whole);
        let made = match memo.filter(|_| !seeds.has(Seed::DecodeAll)) {
            Some(m) => m.clone(),
            None => {
                work.decoded += 1;
                let mut model_clips = Vec::new();
                let made = if kind == Kind::Model {
                    crate::gltf::bake_at(bytes, p, inputs.hz).map(|m| {
                        model_clips = m.clips;
                        (m.record, [0, 0])
                    })
                } else {
                    make(kind, bytes, &s, sampling, manifest.layer, seeds)
                };
                let (mut record, source) = match made {
                    Ok(m) => m,
                    Err(fault) => {
                        refused.push(fault.at(at(p), 0));
                        continue;
                    }
                };
                // A sound's last byte is a sample, whatever its value.
                if seeds.has(Seed::RootInRecord) && kind == Kind::Sound {
                    let end = record.len() - 1;
                    record[end] ^= fnv1a(root.as_bytes()) as u8 | 1;
                }
                let made = Made {
                    digest: hash(&record),
                    clips: model_clips,
                    source,
                    record: record.into(),
                };
                work.made += 1;
                made_now.push(made.digest);
                made
            }
        };
        if let Some((file, _, sheet)) = sheets.get_mut(p) {
            if let Err(why) = sheet.bind_cells(&made.record) {
                refused.push(crate::aseprite::fault(why).at(at(file), 0));
                continue;
            }
        }
        memo_out.0.insert(key, made.clone());
        held.push(((*p).to_string(), kind, s, made));
    }
    let picture_encodings = manifest.model_pictures.resolved();
    let mut picture_joint_keys: BTreeMap<u64, Vec<(u8, u64)>> = BTreeMap::new();
    let mut extra_variants: Vec<catalogue::Variant> = Vec::new();
    let mut extra_records: Vec<(u64, Rc<[u8]>)> = Vec::new();
    for picture in &images {
        let png_bytes = assets[picture.path.as_str()].1;
        let mut rgba_chain: Option<(u32, Vec<u8>)> = None;
        let mut made_variants: Vec<(exact_game_asset::model_picture::Encoding, Made)> =
            Vec::with_capacity(picture_encodings.len());
        let mut failed = false;
        for &enc in &picture_encodings {
            let sidecar_name = match enc {
                exact_game_asset::model_picture::Encoding::Rgba8 => None,
                exact_game_asset::model_picture::Encoding::Astc4x4 => {
                    Some(format!("{}.astc4x4.ktx2", picture.path))
                }
                exact_game_asset::model_picture::Encoding::Astc8x8 => {
                    Some(format!("{}.astc8x8.ktx2", picture.path))
                }
                exact_game_asset::model_picture::Encoding::Bc7 => {
                    Some(format!("{}.bc7.ktx2", picture.path))
                }
            };
            let ktx2 = sidecar_name
                .as_deref()
                .and_then(|name| file(name).map(|b| (name, b)));
            let src_bytes = ktx2.map_or(png_bytes, |(_, b)| b);
            let mut key = Hasher::new();
            key.bytes(b"model-picture-2");
            key.bytes(&[enc as u8]);
            key.u64(u64::from(crate::compress::ENCODER_VERSION));
            key.bytes(&[u8::from(picture.srgb)]);
            key.bytes(src_bytes);
            let key = key.finish();
            work.hashed += 1;
            let cached = memo.0.get(&key).filter(|m| {
                !seeds.has(Seed::DecodeAll)
                    && hash(&m.record) == m.digest
                    && exact_game_asset::model_picture::Mips::read(&m.record)
                        .is_ok_and(|r| r.encoding == enc && r.srgb == picture.srgb)
            });
            let made = match cached {
                Some(m) => m.clone(),
                None => {
                    let encoded = if let Some((name, ktx2_bytes)) = ktx2 {
                        work.decoded += 1;
                        crate::model_picture::bake_encoded(ktx2_bytes, picture.srgb, enc, seeds)
                            .map_err(|f| f.at(at(name), 0))
                    } else {
                        if rgba_chain.is_none() {
                            work.decoded += 1;
                            match crate::model_picture::build_rgba_chain(
                                png_bytes,
                                picture.srgb,
                                seeds,
                            ) {
                                Ok(chain) => rgba_chain = Some(chain),
                                Err(f) => {
                                    refused.push(f.at(at(&picture.path), 0));
                                    failed = true;
                                    break;
                                }
                            }
                        }
                        let (size, all) = rgba_chain.as_ref().expect("decoded RGBA chain");
                        crate::compress::encode_chain(all, *size, picture.srgb, enc)
                            .map_err(|f| f.at(at(&picture.path), 0))
                    };
                    match encoded {
                        Ok(record) => {
                            let digest = hash(&record);
                            work.made += 1;
                            made_now.push(digest);
                            Made {
                                digest,
                                clips: Vec::new(),
                                record: record.into(),
                                source: [0, 0],
                            }
                        }
                        Err(r) => {
                            refused.push(r);
                            failed = true;
                            break;
                        }
                    }
                }
            };
            memo_out.0.insert(key, made.clone());
            made_variants.push((enc, made));
        }
        if failed || made_variants.is_empty() {
            continue;
        }
        let pic_name = picture.name();
        let handle = fnv1a(pic_name.as_bytes());
        let mut joint: Vec<(u8, u64)> = made_variants
            .iter()
            .map(|(enc, m)| (*enc as u8, m.digest))
            .collect();
        joint.sort_unstable();
        picture_joint_keys.insert(handle, joint);
        let mut iter = made_variants.into_iter();
        let (_, base_made) = iter.next().expect("at least one encoding");
        for (enc, made) in iter {
            extra_variants.push(catalogue::Variant {
                handle,
                encoding: enc,
                digest: made.digest,
                bytes: made.record.len() as u32,
            });
            extra_records.push((made.digest, made.record));
        }
        let settings = Settings {
            group: Some("model-pictures".into()),
            ..Settings::default()
        };
        held.push((pic_name, Kind::ModelPicture, settings, base_made));
    }
    if !refused.is_empty() {
        return Err(refused);
    }
    let mut groups: Vec<&str> = held.iter().filter_map(|h| h.2.group.as_deref()).collect();
    groups.retain(|g| *g != "start");
    groups.sort_unstable();
    groups.dedup();
    groups.insert(0, "start");
    let group_of = |s: &Settings| {
        groups
            .iter()
            .position(|g| Some(*g) == s.group.as_deref())
            .unwrap_or(0)
    };
    let mut items = Vec::new();
    for (p, kind, s, m) in &held {
        let Ok(r) = record::picture(&m.record).map(|r| (r.width, r.height, r.sampling)) else {
            continue;
        };
        if *kind == Kind::Picture && s.whole.is_none() {
            items.push(Item {
                group: group_of(s),
                class: r.2 as usize,
                size: [r.0, r.1],
                handle: fnv1a(p.as_bytes()),
            });
        }
    }
    let (places, used) = layout::place(&items, manifest.layer, groups.len(), seeds);
    let needed = [0, 1].map(|c| used.iter().map(|u| u[c]).sum::<u32>());
    let pools = [0, 1].map(|c| manifest.pool.unwrap_or(needed[c]));
    let classes = ["nearest", "linear"];
    for c in [0, 1]
        .into_iter()
        .filter(|_| !seeds.has(Seed::PoolUnchecked))
    {
        if pools[c] > manifest.limit {
            let message = format!("a pool of {} layers for the {} array is more than the {} the game's targets allow (`limit {}`)", pools[c], classes[c], manifest.limit, manifest.limit);
            refused.push(
                Fault::new(
                    "A-budget",
                    message,
                    "write a smaller `pool`, or use fewer layers",
                )
                .at(at("manifest"), 0),
            );
        }
        for (g, u) in groups.iter().zip(&used).filter(|(_, u)| u[c] > pools[c]) {
            let message = format!(
                "group `{g}` takes {} layers of the {} array, more than its pool of {} (`pool {}`)",
                u[c], classes[c], pools[c], pools[c]
            );
            refused.push(
                Fault::new(
                    "A-budget",
                    message,
                    "write a larger `pool` in the manifest, or move pictures to another group",
                )
                .at(at("manifest"), 0),
            );
        }
    }
    let mut entries = Vec::new();
    let mut rects_of: BTreeMap<u64, Vec<Rect>> = BTreeMap::new();
    let mut placed = places.iter();
    let mut model_layers: [Vec<Vec<(u8, u64)>>; 6] = std::array::from_fn(|_| Vec::new());
    for (p, kind, s, m) in &held {
        let handle = fnv1a(p.as_bytes());
        let group = fnv1a(groups[group_of(s)].as_bytes());
        let (digest, bytes) = (m.digest, m.record.len() as u32);
        let entry = match (*kind, record::picture(&m.record), record::sound(&m.record)) {
            (Kind::ModelPicture, _, _) => {
                let r =
                    exact_game_asset::model_picture::Mips::read(&m.record).expect("checked mips");
                let class = exact_game_asset::model_picture::CLASSES
                    .iter()
                    .position(|n| *n == r.size)
                    .expect("checked class");
                let layers = &mut model_layers[class + 3 * usize::from(!r.srgb)];
                let joint = &picture_joint_keys[&handle];
                let layer = match layers.iter().position(|k| k == joint) {
                    Some(i) => i,
                    None => {
                        layers.push(joint.clone());
                        layers.len() - 1
                    }
                } as u32;
                if layers.len() as u32 > manifest.limit {
                    refused.push(
                        Fault::new(
                            "A-budget",
                            "model picture layers exceed the target limit".into(),
                            "use fewer pictures or raise the manifest limit",
                        )
                        .at(at(p), 0),
                    );
                }
                Entry {
                    handle,
                    digest,
                    group,
                    bytes,
                    kind: Kind::ModelPicture,
                    place: Place::Unplaced,
                    sampling: Sampling::Linear,
                    border: u32::from(r.srgb),
                    layer,
                    origin: [0, 0],
                    size: [r.size; 2],
                    cells: Cells::Grid([r.levels(), 1]),
                    keepers: r.encoding as u32,
                }
            }
            (Kind::Model, _, _) => {
                let r = exact_game_asset::animation::AnimatedModel::read(&m.record)
                    .expect("checked model")
                    .geometry;
                let n = r.counts();
                Entry {
                    handle,
                    digest,
                    group,
                    bytes,
                    kind: Kind::Model,
                    place: Place::Unplaced,
                    sampling: Sampling::Nearest,
                    border: 0,
                    layer: 0,
                    origin: [0, 0],
                    size: [n[0], n[1]],
                    cells: Cells::Grid([n[2], n[3]]),
                    keepers: 0,
                }
            }
            (Kind::Sound, _, Ok(r)) => Entry {
                handle,
                digest,
                group,
                bytes,
                kind: Kind::Sound,
                place: Place::Unplaced,
                sampling: Sampling::Nearest,
                border: 0,
                layer: 0,
                origin: [0, 0],
                size: [r.len() as u32, r.channels],
                cells: Cells::Sound { rate: r.rate },
                keepers: 0,
            },
            (Kind::Picture, Ok(r), _) => {
                let (place, layer, origin) = match s.whole {
                    Some(_) => (Place::Own, u32::MAX, [0, 0]),
                    None => {
                        let (layer, origin) =
                            *placed.next().expect("a place for each picture in an array");
                        (
                            [Place::Nearest, Place::Linear][r.sampling as usize],
                            layer,
                            origin,
                        )
                    }
                };
                let rects: Vec<Rect> = (0..r.frames())
                    .filter_map(|i| r.rect(i))
                    .map(|x| Rect {
                        x: x.x + origin[0],
                        y: x.y + origin[1],
                        ..x
                    })
                    .collect();
                let cells = match s.rects.is_empty() {
                    true => Cells::Grid(s.grid.unwrap_or([1, 1])),
                    false => {
                        (
                            rects_of.insert(handle, rects),
                            Cells::Rects {
                                first: 0,
                                count: r.frames(),
                            },
                        )
                            .1
                    }
                };
                Entry {
                    handle,
                    digest,
                    group,
                    bytes,
                    kind: Kind::Picture,
                    place,
                    sampling: r.sampling,
                    border: r.border,
                    layer,
                    origin,
                    size: [r.width, r.height],
                    cells,
                    keepers: match place {
                        Place::Own => s.keepers.unwrap_or(1),
                        _ => 0,
                    },
                }
            }
            _ => unreachable!("a record the bake made reads back"),
        };
        entries.push(entry);
    }
    entries.sort_unstable_by_key(|e| e.handle);
    let mut rects = Vec::new();
    for e in &mut entries {
        if let (Cells::Rects { first, .. }, Some(r)) = (&mut e.cells, rects_of.get(&e.handle)) {
            *first = rects.len() as u32;
            rects.extend_from_slice(r);
        }
    }
    let ledger = ledger(
        &held,
        &entries,
        &groups,
        &used,
        &manifest,
        &mut refused,
        &at,
        seeds,
    );
    if !refused.is_empty() {
        return Err(refused);
    }
    extra_variants.sort_unstable_by_key(|v| (v.handle, v.encoding));
    let catalogue =
        catalogue::write_with_variants(manifest.layer, pools, &entries, &rects, &extra_variants);
    let facts = facts(inputs, &held, seeds);
    let mut paths: Vec<String> = held
        .iter()
        .map(|(p, ..)| format!("{:016x} {p}", fnv1a(p.as_bytes())))
        .collect();
    paths.sort_unstable();
    paths.extend(
        groups
            .iter()
            .map(|g| format!("group {:016x} {g}", fnv1a(g.as_bytes()))),
    );
    let mut records: Vec<(u64, Rc<[u8]>)> = held
        .iter()
        .map(|h| (h.3.digest, h.3.record.clone()))
        .chain(extra_records)
        .collect();
    records.sort_unstable_by_key(|r| r.0);
    records.dedup_by_key(|r| r.0);
    notes.sort_unstable();
    let mut clips = crate::aseprite::clips(
        sheets
            .into_iter()
            .filter(|(picture, _)| named.contains(picture))
            .map(|(_, row)| row),
        inputs.hz,
    )
    .map_err(|(file, why)| vec![crate::aseprite::fault(why).at(at(&file), 0)])?;
    for (path, _, _, made) in &held {
        for clip in &made.clips {
            if let Some(prior) = clips.iter().find(|c| c.id() == clip.id()) {
                if encode(prior) != encode(clip) {
                    return Err(vec![crate::gltf_motion::no(
                        "A-model-clip-name",
                        path,
                        "models give one clip name different simulation content",
                    )
                    .at(at(path), 0)]);
                }
            } else {
                clips.push(clip.clone());
            }
        }
    }
    Ok(Baked {
        clips,
        records,
        made: made_now,
        catalogue,
        paths: paths.join("\n") + "\n",
        facts,
        ledger,
        notes,
        memo: memo_out,
        work,
    })
}

/// The refusals of a rectangle's declaration, `<picture>#<name>`: a picture
/// that is not there or not a picture, a name that is no rectangle of it (with
/// the nearest), and two names of it with one key.
/// A picture its settings keep whole (`tiles`, `glyphs`) is its producer's own
/// texture (B4): named by a `Texture`, never by a `Picture` a sprite draws;
/// and a `Texture` names no other.
fn kept(n: &Name, whole: Option<&str>) -> Option<Fault> {
    let (message, fix) = match (n.kind, whole) {
        (Kind::Picture, Some(w)) => (
            format!("names `{}` as a picture a sprite draws, and its settings keep it whole (`{w}`) as its producer's own texture", n.text),
            format!("declare it `Texture` and draw it with `Tiles::of` or `Sprites::glyph_picture`, or take `{w}` out of `{}.import`", n.text),
        ),
        (Kind::Texture, None) => (
            format!("declares `{}` a texture its producer keeps whole, and its settings do not keep it whole", n.text),
            format!("write `tiles` or `glyphs` in `{}.import`, or declare it `Picture`", n.text),
        ),
        _ => return None,
    };
    Some(Fault::new("A-kind", message, &fix))
}

fn rectangle(
    n: &Name,
    root: &str,
    assets: &BTreeMap<&str, (Kind, &[u8])>,
    set: &BTreeMap<&str, (Settings, String)>,
    near: impl Fn(&str, &mut dyn Iterator<Item = &str>) -> Option<String>,
    seeds: Seeds,
) -> Option<Refusal> {
    let (path, name) = n.text.rsplit_once('#')?;
    let fault = match assets.get(path) {
        None if !seeds.has(Seed::MissingUnchecked) => {
            let message = format!("names `{path}`, and there is no such file in {root}");
            Fault::new(
                "A-missing",
                message,
                "add the file, or name one that is there",
            )
            .nearest(near(path, &mut assets.keys().copied()))
        }
        Some((k, _)) if *k != Kind::Picture && !seeds.has(Seed::KindUnchecked) => {
            let message = format!("names a rectangle of `{path}`, which is {}", kind_name(*k));
            Fault::new("A-kind", message, "name a rectangle of a picture")
        }
        _ => {
            let (s, file) = set.get(path).cloned().unwrap_or_default();
            let names: Vec<&str> = s.rects.iter().map(|r| r.0.as_str()).collect();
            let key = |t: &str| exact_game_asset::key(fnv1a(t.as_bytes()));
            let clash = (names.iter()).find(|a| names.iter().any(|b| a != &b && key(a) == key(b)));
            if let Some(a) = clash.filter(|_| !seeds.has(Seed::IdsUnchecked)) {
                let message = format!("names `{a}` and another rectangle with one key");
                let fault = Fault::new("A-collision", message, "rename one of them");
                return Some(fault.at(file, 0));
            }
            if names.contains(&name) || seeds.has(Seed::RectUnchecked) {
                return None;
            }
            let message = match names.is_empty() {
                true => format!("names the rectangle `{name}` of `{path}`, which names none (its settings beside it cut it by `grid`, or not at all)"),
                false => format!("names the rectangle `{name}` of `{path}`, which has none of that name"),
            };
            let fix = "name one of its `rect` settings, or add `rect \"NAME\" X Y W H` beside it";
            Fault::new("A-rect", message, fix).nearest(near(name, &mut names.iter().copied()))
        }
    };
    Some(fault.at(n.file, n.line))
}

/// Decodes one file and makes its record, and gives its file's size.
fn make(
    kind: Kind,
    bytes: &[u8],
    s: &Settings,
    sampling: Sampling,
    layer: u32,
    seeds: Seeds,
) -> Result<(Vec<u8>, [u32; 2]), Fault> {
    let decode = |why: String| {
        Fault::new(
            "A-decode",
            why,
            "export it again from the program that made it",
        )
    };
    match kind {
        Kind::Model | Kind::ModelPicture => {
            crate::gltf::bake(bytes, "").map(|m| (m.record, [0, 0]))
        }
        Kind::Sound | Kind::Rectangle | Kind::Texture => {
            let w = wav::decode(bytes).map_err(decode)?;
            let write = if s.pack_pcm.is_some() {
                record::write_packed_sound
            } else {
                record::write_sound
            };
            Ok((write(w.rate, w.channels, &w.samples), [0, 0]))
        }
        Kind::Picture => {
            let plan = layout::plan(
                png::size(bytes, seeds).map_err(decode)?,
                s,
                sampling,
                layer,
                seeds,
            )?;
            let img = png::decode(bytes, seeds).map_err(decode)?;
            let source = [img.width, img.height];
            let laid = layout::lay(img, &plan, seeds)?;
            let cut = match laid.grid {
                Some([cols, rows]) => Cut::Grid { cols, rows },
                None => Cut::Rects(&laid.rects),
            };
            let record = record::write_picture(
                laid.size,
                laid.sampling,
                laid.border as u8,
                cut,
                &laid.pixels,
            );
            Ok((record, source))
        }
    }
}

/// The facts the declarations ask for, and no others: a path declared more
/// than once has the union of what each of its declarations asks.
fn facts(inputs: &Inputs, held: &[(String, Kind, Settings, Made)], seeds: Seeds) -> Vec<u8> {
    let mut rows: Vec<Fact> = Vec::new();
    for a in inputs
        .declared
        .iter()
        .filter(|a| !a.code && !a.facts.is_empty())
    {
        let Some((.., m)) = held.iter().find(|h| h.0 == a.path) else {
            continue;
        };
        let handle = fnv1a(a.path.as_bytes());
        let row = rows.iter().position(|r| r.handle == handle);
        if row.is_some() && seeds.has(Seed::FirstFactsRow) {
            continue;
        }
        let row = row.unwrap_or_else(|| {
            rows.push(Fact {
                handle,
                ..Fact::default()
            });
            rows.len() - 1
        });
        let f = &mut rows[row];
        for name in &a.facts {
            let bit = FACT_NAMES.iter().position(|n| n == name).expect("checked");
            f.asked |= 1 << bit;
            match bit {
                0 => f.frames = record::picture(&m.record).map_or(0, |r| r.frames()),
                1 => [f.width, f.height] = m.source,
                _ => {
                    let r = record::sound(&m.record).expect("a sound's record");
                    let ticks =
                        (u64::from(r.frames()) * u64::from(inputs.hz)).div_ceil(r.rate.into());
                    f.ticks = ticks.min(u32::MAX.into()) as u32;
                }
            }
        }
    }
    if seeds.has(Seed::DigestInFacts) {
        for f in rows.iter_mut().filter(|f| f.asked & 1 != 0) {
            let digest = held.iter().find(|h| fnv1a(h.0.as_bytes()) == f.handle);
            f.frames ^= digest.map_or(0, |h| h.3.digest as u32);
        }
    }
    encode(&Facts::new(rows))
}

/// The ledger: delivered, CPU and GPU bytes by kind and by group, largest first;
/// and each delivered budget the manifest states, refused over, naming the
/// largest records.
#[allow(clippy::too_many_arguments)]
fn ledger(
    held: &[(String, Kind, Settings, Made)],
    entries: &[Entry],
    groups: &[&str],
    used: &[[u32; 2]],
    manifest: &Manifest,
    refused: &mut Vec<Refusal>,
    at: &dyn Fn(&str) -> String,
    seeds: Seeds,
) -> String {
    let layer_bytes = u64::from(manifest.layer).pow(2) * 4;
    let mut rows: BTreeMap<(u8, String), [u64; 3]> = BTreeMap::new();
    let mut model_pictures = BTreeSet::new();
    let mut dependencies: BTreeMap<String, BTreeSet<u64>> = BTreeMap::new();
    for (p, kind, s, m) in held {
        let e = entries
            .iter()
            .find(|e| e.handle == fnv1a(p.as_bytes()))
            .expect("an entry");
        if *kind == Kind::ModelPicture && !model_pictures.insert(e.digest) {
            continue;
        }
        let group = s.group.clone().unwrap_or("start".into());
        let model = (*kind == Kind::Model).then(|| {
            exact_game_asset::animation::AnimatedModel::read(&m.record)
                .expect("checked model")
                .geometry
        });
        if let Some(model) = model {
            dependencies
                .entry(group.clone())
                .or_default()
                .extend((0..model.counts()[5]).filter_map(|i| model.picture(i)));
        }
        let model_gpu = model.map_or(0, |m| {
            u64::from(e.size[0]) * 36 + u64::from(e.size[1]) * 8 + u64::from(m.counts()[2]) * 128
        });
        let cpu = match kind {
            Kind::Model => {
                model_gpu
                    + model.map_or(0, |m| {
                        u64::from(m.counts()[2]) * 48 + u64::from(m.counts()[4]) * 80
                    })
            }
            Kind::ModelPicture => m.record.len() as u64 - 16,
            Kind::Picture => u64::from(e.size[0]) * u64::from(e.size[1]) * 4,
            Kind::Sound | Kind::Rectangle | Kind::Texture => u64::from(e.size[0]) * 2,
        };
        // A picture kept whole is an array of each producer that keeps it.
        let keepers = match seeds.has(Seed::KeepersOnce) {
            true => e.keepers.min(1),
            false => e.keepers,
        };
        let gpu = if *kind == Kind::ModelPicture {
            cpu
        } else if *kind == Kind::Model {
            model_gpu
        } else {
            cpu * u64::from(keepers)
        };
        for key in [
            (
                0,
                match kind {
                    Kind::Model => "model",
                    Kind::ModelPicture => "model-picture",
                    Kind::Sound => "sound",
                    _ => "picture",
                }
                .to_string(),
            ),
            (1, group),
        ] {
            let row = rows.entry(key).or_default();
            *row = [row[0] + m.record.len() as u64, row[1] + cpu, row[2] + gpu];
        }
    }
    for (group, handles) in dependencies {
        let mut digests = BTreeSet::new();
        let row = rows.entry((1, group)).or_default();
        for handle in handles {
            let e = entries
                .iter()
                .find(|e| e.handle == handle)
                .expect("picture dependency");
            if digests.insert(e.digest) {
                let bytes = u64::from(e.bytes);
                row[0] += bytes;
                row[1] += bytes - 16;
                row[2] += bytes - 16;
            }
        }
    }
    for (g, u) in groups.iter().zip(used) {
        let layers = u64::from(u[0] + u[1]) * layer_bytes;
        rows.entry((1, g.to_string())).or_default()[2] += layers;
        rows.entry((0, "picture".into())).or_default()[2] += layers;
    }
    let mut largest: Vec<(usize, &str)> = held
        .iter()
        .map(|h| (h.3.record.len(), h.0.as_str()))
        .collect();
    largest.sort_unstable_by(|a, b| b.cmp(a));
    let named = largest
        .iter()
        .take(3)
        .map(|(n, p)| format!("{p} ({n} bytes)"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut out = String::from("ledger: delivered, CPU and GPU bytes\n");
    for (which, label) in [(0, "kind"), (1, "group")] {
        let mut lines: Vec<_> = rows.iter().filter(|((w, _), _)| *w == which).collect();
        lines.sort_by(|a, b| b.1[0].cmp(&a.1[0]).then(a.0.cmp(b.0)));
        for ((_, name), [d, c, g]) in lines {
            out += &format!("  {label} {name}: delivered {d}, cpu {c}, gpu {g}\n");
        }
    }
    out += &format!("  largest: {named}\n");
    let budgets = manifest.delivered.map(|b| ("the whole".to_string(), b, 0));
    let budgets = budgets.into_iter().chain(
        manifest
            .groups
            .iter()
            .map(|(g, b)| (format!("group `{g}`"), *b, 1)),
    );
    for (what, budget, which) in budgets.filter(|_| !seeds.has(Seed::BudgetUnchecked)) {
        let group = what.trim_start_matches("group `").trim_end_matches('`');
        let total: u64 = match which {
            0 => rows
                .iter()
                .filter(|((w, _), _)| *w == 0)
                .map(|(_, r)| r[0])
                .sum(),
            _ => rows.get(&(1, group.to_string())).map_or(0, |r| r[0]),
        };
        if total > budget {
            let message = format!("{what} delivers {total} bytes, over its budget of {budget}; the largest records: {named}");
            refused.push(
                Fault::new(
                    "A-budget",
                    message,
                    "make the largest records smaller, or raise the budget",
                )
                .at(at("manifest"), 0),
            );
        }
    }
    out
}

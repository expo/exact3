pub mod axes;
mod games;
pub mod keys;
mod ledger;
mod mount_tests;
pub mod mounts;
mod sources;

use exact_gpu_device::*;
use exact_gpu_manifest::sha256;
use std::collections::{BTreeMap, BTreeSet};

pub type Digest = [u8; 32];

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A digest's reference in the ledgers: its first four bytes, unique within the census.
pub fn short(digest: &[u8]) -> String {
    hex(&digest[..4])
}

pub struct Variant {
    pub desc: PipelineDesc,
    pub bytes: Vec<u8>,
    pub layouts: BTreeMap<Digest, GroupLayout>,
    pub games: BTreeSet<String>,
    /// The formats of the mounts whose launches made it, by name: its own format alone
    /// when it draws to a mount's, and every mount's that made it when it does not.
    pub mounts: BTreeSet<String>,
}

pub struct GroupLayout {
    pub groups: Vec<Vec<BindingLayout>>,
    pub games: BTreeSet<String>,
}

impl Variant {
    pub fn entry(&self, range: ByteRange) -> &str {
        std::str::from_utf8(&self.bytes[range.offset as usize..][..range.length as usize]).unwrap()
    }
}
pub struct Module {
    pub text: String,
    pub renderers: BTreeSet<String>,
    pub cases: BTreeSet<String>,
    pub games: BTreeSet<String>,
    pub variants: BTreeMap<Digest, Variant>,
}

/// The modules by source digest, and the games that register no producer.
#[derive(Default)]
pub struct Census(pub BTreeMap<Digest, Module>, pub Vec<String>);

pub fn source(f: &Frame, r: ByteRange) -> &str {
    std::str::from_utf8(&f.bytes[r.offset as usize..][..r.length as usize]).unwrap()
}

fn copy_entry(frame: &Frame, r: ByteRange, bytes: &mut Vec<u8>) -> ByteRange {
    let name = source(frame, r);
    let offset = bytes.len() as u32;
    bytes.extend(name.as_bytes());
    ByteRange {
        offset,
        length: r.length,
    }
}

/// A pipeline as the census identifies it: its digest, its descriptor with no session
/// handle, and the bytes of its entries' names.
pub fn canonical(frame: &Frame, p: &PipelineDesc) -> (Digest, PipelineDesc, Vec<u8>) {
    let mut d = p.clone();
    let mut bytes = Vec::new();
    d.vertex_entry = copy_entry(frame, d.vertex_entry, &mut bytes);
    d.fragment_entry = d.fragment_entry.map(|r| copy_entry(frame, r, &mut bytes));
    d.layout = Handle::new(0, 1);
    d.shader = Handle::new(0, 1);
    let commands = vec![Command::CreateRenderPipeline(Handle::new(0, 1), d.clone())];
    let frame = Frame { commands, bytes };
    (sha256(&encode(&frame)), d, frame.bytes)
}

impl Census {
    /// The descriptors a game's launch prepares on a mount that states `mount`: the
    /// game's pipelines in that mount's sets.
    pub fn prepared(&self, game: &str, mount: &Format) -> BTreeSet<Digest> {
        let mount = mounts::name(mount);
        let variants = self.0.values().flat_map(|m| m.variants.iter());
        variants
            .filter(|(_, v)| v.games.contains(game) && v.mounts.contains(&mount))
            .map(|(id, _)| *id)
            .collect()
    }

    /// Reads one launch: the first frame of `case` on a mount that states `mount` for its
    /// target (LLP 1187.000 A13). A pipeline it makes for another mount's format is refused.
    pub fn launch(
        &mut self,
        case: &str,
        mount: &Format,
        names: &[String],
        games: &[&str],
        frame: &Frame,
    ) -> Result<(), String> {
        for c in &frame.commands {
            if let Command::CreateRenderPipeline(_, p) = c {
                mounts::held(case, mount, p)?;
            }
        }
        let mut shaders = BTreeMap::new();
        let mut bindings = BTreeMap::new();
        let mut layouts = BTreeMap::new();
        for c in &frame.commands {
            match c {
                Command::CreateBindGroupLayout(h, entries) => {
                    bindings.insert(h.index, entries);
                }
                Command::CreatePipelineLayout(h, groups) => {
                    layouts.insert(h.index, groups);
                }
                Command::CreateShaderModule(h, code, _) => {
                    let text = source(frame, *code);
                    line_ends(case, text).unwrap();
                    let id = sha256(text.as_bytes());
                    let Some(name) = names.get(shaders.len()) else {
                        panic!(
                            "{case}: module {} has no name; fix: name it in the fixture",
                            shaders.len()
                        )
                    };
                    let m = self.0.entry(id).or_insert_with(|| Module {
                        text: text.into(),
                        renderers: Default::default(),
                        cases: Default::default(),
                        games: Default::default(),
                        variants: Default::default(),
                    });
                    assert_eq!(text, m.text);
                    m.renderers.insert(name.into());
                    m.cases.insert(case.into());
                    m.games.extend(games.iter().map(|g| g.to_string()));
                    shaders.insert(h.index, id);
                }
                Command::CreateRenderPipeline(_, p) => {
                    let m = self.0.get_mut(&shaders[&p.shader.index]).unwrap();
                    let groups: Vec<_> = layouts[&p.layout.index]
                        .iter()
                        .map(|g| bindings[&g.index].clone())
                        .collect();
                    let group_id = sha256(&encode(&Frame {
                        commands: groups
                            .iter()
                            .enumerate()
                            .map(|(i, g)| {
                                Command::CreateBindGroupLayout(Handle::new(i as u32, 1), g.clone())
                            })
                            .collect(),
                        bytes: Vec::new(),
                    }));
                    let (id, d, bytes) = canonical(frame, p);
                    let v = m.variants.entry(id).or_insert_with(|| Variant {
                        desc: d,
                        bytes,
                        layouts: BTreeMap::new(),
                        games: Default::default(),
                        mounts: Default::default(),
                    });
                    v.mounts.insert(mounts::name(mount));
                    let layout = v.layouts.entry(group_id).or_insert_with(|| GroupLayout {
                        groups,
                        games: BTreeSet::new(),
                    });
                    layout.games.extend(games.iter().map(|g| g.to_string()));
                    v.games.extend(games.iter().map(|g| g.to_string()));
                }
                _ => (),
            }
        }
        assert!(!shaders.is_empty(), "{case}: no creation frame");
        assert_eq!(
            shaders.len(),
            names.len(),
            "{case}: a named module was not created"
        );
        Ok(())
    }
}
/// A carriage return in a module would change the key of every text a checkout's line
/// ends touch, so a module holding one is refused.
pub fn line_ends(case: &str, text: &str) -> Result<(), String> {
    match text.contains('\r') {
        false => Ok(()),
        true => Err(format!(
            "{case}: a module holds a carriage return; fix: check out WGSL with LF line ends"
        )),
    }
}

pub fn join(set: &BTreeSet<String>) -> String {
    set.iter().map(String::as_str).collect::<Vec<_>>().join("+")
}
pub fn collect() -> Census {
    axes::check(axes::read).unwrap();
    let mut census = Census::default();
    games::fixtures(&mut census);
    assert!(census.0.values().all(|m| !m.variants.is_empty()));
    census
}

/// The census of the launches a capture wrote into `dir`.
pub fn captured(dir: &std::path::Path) -> Census {
    let mut census = Census::default();
    games::read(&mut census, dir);
    census
}

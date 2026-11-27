//! The art as a host is given it: written by the generator into a directory of
//! this run, baked in process as the page's build bakes it, and arrived in a
//! session as the page arrives it.
#![allow(dead_code)]

use exact_game_asset_bake::{bake, Inputs, Memo, Seeds};
use exact_game_core::authoring::Asset;
use exact_game_core::{data, ViewId};
use exact_game_plant_life::{art, host, Args, Drawn, IDENTITY, SEED};
use exact_game_session::{Arrives, Origin, Seed, Session};
use exact_gpu_device::{Command, Frame};
use std::path::{Path, PathBuf};

/// A catalogue and every record it names, by digest.
pub struct Baked {
    pub catalogue: Vec<u8>,
    pub records: Vec<(u64, Vec<u8>)>,
}

fn walk(root: &Path, dir: &Path, files: &mut Vec<(String, Vec<u8>)>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("the art is written")
        .map(|e| e.expect("an entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            walk(root, &path, files);
        } else {
            let name = path.strip_prefix(root).expect("under the root");
            let name = name.to_string_lossy().replace('\\', "/");
            files.push((name, std::fs::read(&path).expect("a file of the art")));
        }
    }
}

/// Runs the generator and bakes what it wrote, every model of `art::paths` declared.
pub fn baked() -> Baked {
    baked_from(None)
}

/// [`baked`] from the generator with its source changed by `seed`, a text
/// replacement, as `art/art.test.mjs` seeds it.
pub fn baked_from(seed: Option<(&str, &str)>) -> Baked {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"));
    // A directory of this test's own: tests of one binary run at once.
    let thread = format!("{:?}", std::thread::current().id());
    let thread: String = thread.chars().filter(char::is_ascii_digit).collect();
    let name = format!("plant-life-art-{}-{thread}", std::process::id());
    let dir = std::env::temp_dir().join(name);
    let mut script = fixture.join("art/art.mjs");
    if let Some((from, to)) = seed {
        let source = dir.join("source");
        std::fs::create_dir_all(&source).expect("a directory for the seeded source");
        for file in ["kit.mjs", "crops.json"] {
            std::fs::copy(fixture.join("art").join(file), source.join(file)).expect(file);
        }
        let text = std::fs::read_to_string(&script).expect("the generator's source");
        assert!(text.contains(from), "the seed's text is in the generator");
        let png = fixture.join("../../../tools/browser/png.mjs");
        let text = text.replace("../../../../tools/browser/png.mjs", &png.to_string_lossy());
        script = source.join("art.mjs");
        std::fs::write(&script, text.replace(from, to)).expect("the seeded source");
    }
    let run = std::process::Command::new("bun")
        .arg(&script)
        .arg(dir.join("art"))
        .output()
        .expect("bun runs the art's generator");
    assert!(
        run.status.success(),
        "{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let mut files = Vec::new();
    let art = dir.join("art");
    walk(&dir, &art, &mut files);
    std::fs::remove_dir_all(&dir).expect("the art's directory is removed");
    let declared = art::paths()
        .into_iter()
        .enumerate()
        .map(|(line, path)| Asset {
            name: path.into(),
            kind: 5,
            code: false,
            path: path.into(),
            facts: vec![],
            file: "src/art.rs".into(),
            line: line as u32 + 1,
        })
        .collect();
    let inputs = Inputs {
        root: "assets".into(),
        files,
        declared,
        named: vec![],
        hz: exact_game_plant_life::balance::HZ,
    };
    let b = bake(&inputs, &Memo::default(), Seeds::default()).unwrap_or_else(|e| panic!("{e:?}"));
    let records = b
        .records
        .into_iter()
        .map(|(d, r)| (d, r.to_vec()))
        .collect();
    Baked {
        catalogue: b.catalogue,
        records,
    }
}

/// A session of the drawn garden at a page's size, its art shelved, given and
/// arrived as a page's asset shell does: the steps of arrival it took.
pub fn arrived(baked: &Baked, size: [f32; 2]) -> (Session, u32) {
    arrived_with(baked, &baked.catalogue, size, Bound::Default, None, None).unwrap()
}

/// A host's bound on the bytes written a step, and when it sets it.
#[derive(Clone, Copy, Debug)]
pub enum Bound {
    /// None set: the session's [`BOUND`](exact_game_session::BOUND).
    Default,
    /// Set before the art is shelved.
    Before(u32),
    /// Set once the art is shelved, before the first advance.
    Shelved(u32),
}

/// The bytes of layer rows `frame` writes, and the widest row's pitch.
pub fn queued(frame: &Frame) -> (u32, u32) {
    let rows = frame.commands.iter().filter_map(|c| match c {
        Command::WriteTexture(_, _, bytes, pitch, _) => Some((bytes.length, *pitch)),
        Command::WriteTextureMip(_, _, bytes, pitch, _, _) => Some((bytes.length, *pitch)),
        _ => None,
    });
    rows.fold((0, 0), |(sum, most), (length, pitch)| {
        (sum + length, most.max(pitch))
    })
}

/// [`arrived`] from `catalogue`, under a host's `bound`, with `seed` in the
/// art's arrival and `session` in the session's: the steps it took, or the
/// first step whose arrival or upload wrote more than the bound, or a row
/// wider than it, or the session's refusal.
pub fn arrived_with(
    baked: &Baked,
    catalogue: &[u8],
    size: [f32; 2],
    bound: Bound,
    seed: Option<art::ArtSeed>,
    session: Option<Seed>,
) -> Result<(Session, u32), String> {
    let mut s = Session::new(1, 1);
    s.seed = session;
    let args = data::encode(&Args::default());
    let origin = || Ok(Origin::of::<Drawn>(IDENTITY, args, SEED, host::producers));
    s.make(origin).expect("the garden is made");
    if let Bound::Before(bound) = bound {
        s.layer_bound(bound).map_err(String::from)?;
    }
    s.shelve_with(catalogue.to_vec(), art::add)
        .map_err(String::from)?;
    if let Bound::Shelved(bound) = bound {
        s.layer_bound(bound).map_err(String::from)?;
    }
    s.attach(ViewId(0), size, 1.0)
        .expect("the view is attached");
    if let Some(seed) = seed {
        s.arrives(|m: &mut art::Models| m.seed(seed)).unwrap();
    }
    let wanted = s.arrives(|m: &mut art::Models| m.wanted()).unwrap();
    for digest in wanted {
        let bytes = baked.records.iter().find(|r| r.0 == digest).expect("baked");
        s.arrives(|m: &mut art::Models| m.record(digest, bytes.1.clone()))
            .unwrap()
            .expect("a baked record is taken");
    }
    let bound = match bound {
        Bound::Default => exact_game_session::BOUND,
        Bound::Before(bound) | Bound::Shelved(bound) => bound,
    };
    let mut steps = 0;
    while !s.arrived() {
        s.advance(0).map_err(String::from)?;
        let (queued, pitch) = queued(&s.upload().map_err(String::from)?);
        steps += 1;
        if queued > bound || pitch > bound {
            return Err(format!(
                "upload {steps} wrote {queued} bytes in rows of {pitch}, over the host's bound of {bound}"
            ));
        }
        let wrote = s.arrives(|m: &mut art::Models| m.written()).unwrap();
        if wrote > bound {
            return Err(format!(
                "step {steps} wrote {wrote} bytes, over the host's bound of {bound}"
            ));
        }
    }
    Ok((s, steps))
}

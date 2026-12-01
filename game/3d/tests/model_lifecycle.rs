//! Model replacement, shared overrides and bounded picture writes through the arrival and sync APIs.
#![cfg(not(target_arch = "wasm32"))]

#[path = "../../asset/tests/models/mod.rs"]
mod files;
use exact_game_3d::{ArrivalFault, ModelAssets, ModelLook, Solids};
use exact_game_asset::{model, Catalogue, Cells, Entry, Kind, Model, Sampling, Shelf};
use exact_game_core::*;
use exact_game_render_core::*;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Data)]
pub struct Choice {
    model: u32,
    material: u32,
    tinted: bool,
}
components! { resources: [Choice] }
struct Scene;
impl Game for Scene {
    type Args = Choice;
    fn registration() -> Registration {
        Registration::new().list(exact_game_3d::list()).list(list())
    }
    fn setup(w: &mut World, args: &Choice) {
        w.insert_resource(*args);
    }
    fn tick(_: &mut World, _: &Input, _: &Choice) {}
    fn present(w: &Read, p: &mut Present, _: &Settings) {
        p.global(|out| {
            let c = *out.resource::<Choice>(w);
            let mut look = ModelLook::of(Model(u64::from(c.model) + 1)).material(c.material);
            if c.tinted {
                look = look.base([0.2, 0.4, 0.6, 1.0]).emissive([0.1; 3]);
            }
            out.instance("model").look(look);
        });
    }
}

fn digest(bytes: &[u8]) -> u64 {
    let mut h = data::Hasher::new();
    h.bytes(bytes);
    h.finish()
}

fn records(textured: bool) -> (Vec<u8>, Vec<(u64, Vec<u8>)>) {
    records_with(textured, 256)
}

/// Texel bytes of a picture of `side` on a side with its mips.
fn texels(side: u32) -> u32 {
    (side * side * 4 - 1) / 3 * 4
}

/// Two models of one and three triangles, and with `textured` a picture of `side`
/// on a side, with its mips, which they name in the normal slot.
fn records_with(textured: bool, side: u32) -> (Vec<u8>, Vec<(u64, Vec<u8>)>) {
    let triangle = files::triangle();
    let source = model::ModelRecord::read(&triangle).unwrap();
    let mut material = source.material(0).unwrap();
    if textured {
        material.pictures[1] = [0, 0];
    }
    let mut entries = Vec::new();
    let mut records = Vec::new();
    for (handle, count) in [(1, 3), (2, 1)] {
        let parts: Vec<_> = (0..count)
            .map(|i| model::Part {
                vertices: [i * 3, 3],
                indices: [i * 3, 3],
                ..source.part(0).unwrap()
            })
            .collect();
        let bytes = model::write(
            &source.vertices().repeat(count as usize),
            &[0, 1, 2].repeat(count as usize),
            &parts,
            &[material],
            &[],
            if textured { &[3] } else { &[] },
        )
        .unwrap();
        entries.push(Entry {
            handle,
            digest: digest(&bytes),
            group: data::fnv1a(b"start"),
            bytes: bytes.len() as u32,
            kind: Kind::Model,
            place: exact_game_asset::Place::Unplaced,
            sampling: Sampling::Nearest,
            border: 0,
            layer: 0,
            origin: [0; 2],
            size: [count * 3; 2],
            cells: Cells::Grid([count, 1]),
            keepers: 0,
        });
        records.push((digest(&bytes), bytes));
    }
    if textured {
        let pixels = vec![255; texels(side) as usize];
        let bytes = exact_game_asset::model_picture::write(side, false, &pixels).unwrap();
        entries.push(Entry {
            handle: 3,
            digest: digest(&bytes),
            bytes: bytes.len() as u32,
            kind: Kind::ModelPicture,
            sampling: Sampling::Linear,
            size: [side; 2],
            cells: Cells::Grid([side.trailing_zeros() + 1, 1]),
            ..entries[0]
        });
        records.push((digest(&bytes), bytes));
    }
    let catalogue = exact_game_asset::catalogue::write(256, [0; 2], &entries, &[]);
    Catalogue::read(&catalogue).unwrap();
    (catalogue, records)
}

#[test]
#[cfg(debug_assertions)]
fn a_normal_in_a_colour_pool_is_refused_before_upload() {
    let (bytes, records) = records(true);
    let old = Catalogue::read(&bytes).unwrap();
    let mut entries: Vec<_> = (0..old.len()).map(|i| old.entry(i).unwrap()).collect();
    let model = *entries.iter().find(|e| e.kind == Kind::Model).unwrap();
    entries
        .iter_mut()
        .find(|e| e.kind == Kind::ModelPicture)
        .unwrap()
        .border = 1;
    let catalogue = exact_game_asset::catalogue::write(256, [0; 2], &entries, &[]);
    let mut group = exact_game_asset::Arrival::models(
        &Shelf::default(),
        catalogue,
        exact_game_asset::START,
        1024,
    )
    .unwrap();
    let data = records
        .iter()
        .find(|r| r.0 == model.digest)
        .unwrap()
        .1
        .clone();
    assert_eq!(
        group.record(model.digest, data),
        Err((exact_game_asset::Refused::Unlike, model.handle))
    );
    assert!(group.take_record().is_none());
}

fn arrive(assets: &ModelAssets, r: &mut Renderer, records: &[(u64, Vec<u8>)]) {
    let mut arrival = assets.group("start", 65536).unwrap();
    loop {
        let wanted: Vec<_> = arrival.wanted().collect();
        if wanted.is_empty() {
            break;
        }
        for digest in wanted {
            arrival
                .record(
                    digest,
                    records.iter().find(|v| v.0 == digest).unwrap().1.clone(),
                )
                .unwrap();
        }
    }
    while !arrival.step(r).unwrap() {}
    r.upload();
}

type Snapshot = Vec<(u64, Option<PayloadId>, [u32; 2])>;
struct Observed {
    solids: Solids,
    snapshot: Rc<RefCell<Snapshot>>,
}
impl Producer for Observed {
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.solids.register(r);
    }
    fn layer(&mut self, binding: u32, layer: u32) -> &mut [u8] {
        self.solids.layer(binding, layer)
    }
    fn sync(&mut self, c: &Changes<'_>, out: &mut Records<'_>) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.solids.sync(c, out);
        }));
        for (owner, _) in c.of::<ModelLook>() {
            *self.snapshot.borrow_mut() = (1..=4)
                .filter_map(|i| out.record(owner, i))
                .map(|r| (r.sort, r.payload, r.words))
                .collect();
        }
        if let Err(e) = result {
            std::panic::resume_unwind(e);
        }
    }
    fn draw(&self, role: Role, p: &mut Pass<'_>) {
        self.solids.draw(role, p);
    }
    fn report(&self, v: &ViewMath, r: &mut Reported<'_>) {
        self.solids.report(v, r);
    }
}

fn lifecycle() -> Result<(), &'static str> {
    let (catalogue, records) = records(false);
    let assets = ModelAssets::new(Shelf::default(), &catalogue).unwrap();
    let mut solids = Solids::new();
    solids.models(assets.clone());
    let snapshot = Rc::new(RefCell::new(Vec::new()));
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(Observed {
        solids,
        snapshot: snapshot.clone(),
    });
    arrive(&assets, &mut r, &records);
    let mut sim = Sim::new::<Scene>(Choice::default(), 1, Identity::default()).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 16.0,
            height: 16.0,
        },
        1.0,
    )
    .lit();
    #[cfg(debug_assertions)]
    let live = std::cell::Cell::new(0);
    let mut step = |choice| {
        sim.edit(|w| *w.resource_mut::<Choice>() = choice);
        r.advance(&mut sim, &mut [&mut view], 0, &Settings::default());
        #[cfg(debug_assertions)]
        live.set(r.counters().payloads_live);
        snapshot.borrow().clone()
    };
    let plain = step(Choice::default());
    if plain.len() != 3 {
        return Err("all three parts must draw");
    }
    #[cfg(debug_assertions)]
    let plain_count = live.get();
    let tint = Choice {
        tinted: true,
        ..Choice::default()
    };
    let overridden = step(tint);
    if overridden.len() != 3
        || overridden
            .iter()
            .any(|r| r.1 != overridden[0].1 || plain.iter().any(|p| p.1 == r.1))
    {
        return Err("all parts must share one private override");
    }
    if step(Choice::default()) != plain {
        return Err("removing an override must restore each shared material");
    }
    #[cfg(debug_assertions)]
    if live.get() != plain_count {
        return Err("removing an override must free its private payload");
    }
    let restored = step(tint);
    if restored.len() != 3 || restored.iter().any(|r| r.1 != restored[0].1) {
        return Err("restoring an override must reach every part");
    }
    let small = step(Choice { model: 1, ..tint });
    if small.len() != 1 || small[0].2[1] == restored[0].2[1] {
        return Err("model replacement must retire old parts");
    }
    let before = step(tint);
    let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        step(Choice {
            model: 1,
            material: 1,
            ..tint
        });
    }));
    if refused.is_ok() || *snapshot.borrow() != before {
        return Err("invalid override must refuse before changing any part");
    }
    Ok(())
}

#[test]
fn replacing_models_and_removing_restoring_overrides_keeps_each_part() {
    lifecycle().unwrap();
}

/// Steps a group of two models and a picture of `side` on a side, with its
/// mips, under `bound` until it has arrived: the steps it took and the bytes it
/// wrote, or the first step that wrote more than the bound, the last included.
fn steps(side: u32, bound: u32, fault: Option<ArrivalFault>) -> Result<(u32, u32), String> {
    let (catalogue, records) = records_with(true, side);
    let assets = ModelAssets::new(Shelf::default(), &catalogue).unwrap();
    let mut solids = Solids::new();
    solids.models(assets.clone());
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(solids);
    let mut arrival = assets.group("start", bound).unwrap();
    if let Some(fault) = fault {
        arrival.inject(fault);
    }
    loop {
        let Some(digest) = arrival.wanted().next() else {
            break;
        };
        let bytes = records.iter().find(|v| v.0 == digest).unwrap().1.clone();
        arrival.record(digest, bytes).unwrap();
    }
    let (mut steps, mut written) = (0, 0);
    loop {
        let done = arrival.step(&mut r).unwrap();
        steps += 1;
        if arrival.written() > bound {
            let over = arrival.written();
            return Err(format!(
                "step {steps} wrote {over} bytes, over a bound of {bound}"
            ));
        }
        written += arrival.written();
        if done {
            return Ok((steps, written));
        }
    }
}

/// A group arrives in steps of its bound: its bytes over the bound, and a
/// step for each of its three records' ends that ends a step short of it, at
/// two bounds and at two pictures sixteenfold apart.
fn bounded(fault: Option<ArrivalFault>) -> Result<(), String> {
    for side in [256, 1024] {
        for bound in [65_536, 8_192] {
            let (steps, written) = steps(side, bound, fault)?;
            if written < texels(side) {
                return Err(format!("{written} bytes written of a picture of {side}"));
            }
            let most = written.div_ceil(bound) + 3;
            if steps > most {
                return Err(format!(
                    "{steps} steps for a picture of {side} at a bound of {bound}, over {most}"
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn a_group_arrives_in_steps_of_its_bound_at_two_sizes() {
    bounded(None).unwrap();
}

#[test]
fn seeded_last_record_written_whole_is_refused() {
    let refused = bounded(Some(ArrivalFault::LastWhole));
    if cfg!(debug_assertions) {
        assert!(refused.unwrap_err().contains("over a bound"));
    }
}

#[test]
fn seeded_picture_written_a_row_a_step_is_refused() {
    let refused = bounded(Some(ArrivalFault::RowAStep));
    if cfg!(debug_assertions) {
        assert!(refused.unwrap_err().contains("steps for a picture of 256"));
    }
}

/// Two groups, `a` and `b`, each one model of `pictures` triangles whose
/// materials name the same `pictures` pictures of 256 on a side, with mips.
fn shared(pictures: u32) -> (Vec<u8>, Vec<(u64, Vec<u8>)>) {
    let triangle = files::triangle();
    let source = model::ModelRecord::read(&triangle).unwrap();
    let handles: Vec<u64> = (0..u64::from(pictures)).map(|j| 10 + j).collect();
    let materials: Vec<_> = (0..pictures)
        .map(|j| {
            let mut material = source.material(0).unwrap();
            material.pictures[j as usize % 5] = [j, 0];
            material
        })
        .collect();
    let parts: Vec<_> = (0..pictures)
        .map(|j| model::Part {
            vertices: [j * 3, 3],
            indices: [j * 3, 3],
            material: j,
            ..source.part(0).unwrap()
        })
        .collect();
    let vertices = source.vertices().repeat(pictures as usize);
    let indices = [0, 1, 2].repeat(pictures as usize);
    let bytes = model::write(&vertices, &indices, &parts, &materials, &[], &handles).unwrap();
    let (catalogue, mut records) = records_with(true, 256);
    let picture = Catalogue::read(&catalogue).unwrap().find(3).unwrap();
    let mut entries = Vec::new();
    for (handle, group) in [(1, "a"), (2, "b")] {
        entries.push(Entry {
            handle,
            digest: digest(&bytes),
            group: data::fnv1a(group.as_bytes()),
            bytes: bytes.len() as u32,
            size: [pictures * 3; 2],
            cells: Cells::Grid([pictures, pictures]),
            ..Catalogue::read(&catalogue).unwrap().find(1).unwrap()
        });
    }
    let mut next_layer = [0; 2];
    for (layer, &handle) in handles.iter().enumerate() {
        let colour = matches!(layer % 5, 0 | 3);
        let pixels = vec![layer as u8; texels(256) as usize];
        let bytes = exact_game_asset::model_picture::write(256, colour, &pixels).unwrap();
        entries.push(Entry {
            handle,
            layer: next_layer[usize::from(colour)],
            digest: digest(&bytes),
            border: u32::from(colour),
            ..picture
        });
        next_layer[usize::from(colour)] += 1;
        records.push((digest(&bytes), bytes));
    }
    records.push((digest(&bytes), bytes));
    let catalogue = exact_game_asset::catalogue::write(256, [0; 2], &entries, &[]);
    Catalogue::read(&catalogue).unwrap();
    (catalogue, records)
}

/// The texture bytes of the frames that write what waits, until none does.
fn uploaded(r: &mut Renderer) -> u64 {
    let mut bytes = 0;
    while r.writing() {
        for c in r.upload().commands {
            if let exact_gpu_device::Command::WriteTexture(_, _, b, ..)
            | exact_gpu_device::Command::WriteTextureMip(_, _, b, ..) = c
            {
                bytes += u64::from(b.length);
            }
        }
    }
    bytes
}

/// Group `a`, then `b`, of [`shared`] at `bound` a step: each group's steps
/// and bytes written, the texture bytes uploaded after each, and after a
/// rebuilt device.
fn twice(pictures: u32, bound: u32, fault: Option<ArrivalFault>) -> [[u64; 3]; 3] {
    let (catalogue, records) = shared(pictures);
    let assets = ModelAssets::new(Shelf::default(), &catalogue).unwrap();
    let mut solids = Solids::new();
    solids.models(assets.clone());
    let mut r = Renderer::new(Default::default(), 1, 1);
    r.add(solids);
    let mut read = [[0; 3]; 3];
    for (n, group) in ["a", "b"].into_iter().enumerate() {
        let mut arrival = assets.group(group, bound).unwrap();
        if let Some(fault) = fault {
            arrival.inject(fault);
        }
        loop {
            let Some(digest) = arrival.wanted().next() else {
                break;
            };
            let bytes = records.iter().find(|v| v.0 == digest).unwrap().1.clone();
            arrival.record(digest, bytes).unwrap();
        }
        let mut done = false;
        while !done {
            done = arrival.step(&mut r).unwrap();
            read[n][0] += 1;
            read[n][1] += u64::from(arrival.written());
        }
        read[n][2] = uploaded(&mut r);
    }
    r.rebuild(2);
    read[2][2] = uploaded(&mut r);
    read
}

/// A picture another group wrote is not written again: group `b` writes its
/// model's geometry and materials and no picture, in one step at the
/// default bound, at one and eight pictures; `a` writes each picture once,
/// and a rebuilt device is written each once again.
fn once(fault: Option<ArrivalFault>) -> Result<(), String> {
    for pictures in [1, 8] {
        // The one-picture case occupies one pool, and eight pictures occupy both colour spaces.
        let placeholders = if pictures == 1 { 5 } else { 4 };
        let all = u64::from(texels(256) * pictures) + 4 * placeholders;
        let [a, b, rebuilt] = twice(pictures, 1 << 20, fault);
        let law = a[1] == b[1] + all && a[2] == all && b[2] == 0 && b[0] == 1;
        if !law || rebuilt[2] != all {
            return Err(format!(
                "{pictures} pictures of {all} bytes: a {a:?}, b {b:?}, rebuilt {rebuilt:?}"
            ));
        }
    }
    Ok(())
}

#[test]
fn a_picture_another_group_wrote_is_not_written_again_at_two_sizes() {
    once(None).unwrap();
}

#[test]
fn seeded_picture_written_again_is_refused() {
    let refused = once(Some(ArrivalFault::WrittenAgain));
    if cfg!(debug_assertions) {
        assert!(refused.unwrap_err().starts_with("1 pictures"));
    }
}

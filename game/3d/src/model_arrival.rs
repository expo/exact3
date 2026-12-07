//! Bounded transfers from the common asset arrival into fixed model places.

use super::*;
use exact_game_asset::{model_picture::Mips, Missed};
use exact_game_render_core::Renderer;

/// A model group's checked records and bounded writes. Request `wanted`, give
/// each record, then step and submit the renderer's uploads until complete.
pub struct ModelArrival<M: Mode = ()> {
    assets: ModelAssets<M>,
    arrival: Arrival,
    pending: Option<(Entry, Vec<u8>)>,
    bound: u32,
    written: u32,
    stage: u32,
    at: usize,
    models: Vec<usize>,
    materials: Vec<[u8; PAYLOAD]>,
    done: bool,
    fault: Option<ArrivalFault>,
}

/// A behaviour of a group's arrival broken on purpose, for a check to refuse.
/// A release build breaks nothing.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArrivalFault {
    /// The group's last record is written whole, whatever the bound.
    LastWhole,
    /// A picture is written a row a step, whatever the bound.
    RowAStep,
    /// A picture another group's arrival wrote is written again.
    WrittenAgain,
    /// The installed mesh keeps its placeholder bounds.
    StaleBounds,
}

macro_rules! arrival {
    ($mode:ty; $($generic:tt)*) => {
impl $($generic)* ModelArrival<$mode> {
    pub(super) fn new(assets: ModelAssets<$mode>, group: u64, bound: u32) -> Result<Self, Refused> {
        let s = assets.0.borrow();
        if !s.registered {
            return Err(Refused::Place);
        }
        let arrival = Arrival::models(&s.shelf, s.catalogue.clone(), group, bound)?;
        drop(s);
        Ok(Self {
            assets,
            arrival,
            pending: None,
            bound,
            written: 0,
            stage: 0,
            at: 0,
            models: Vec::new(),
            materials: Vec::new(),
            done: false,
            fault: None,
        })
    }
    /// The bytes each step from the next writes, at most: what a host's
    /// arrival has left of its own bound. A step under a row or a vertex
    /// writes nothing.
    pub fn bound(&mut self, bytes: u32) {
        self.bound = bytes;
    }
    #[doc(hidden)]
    pub fn inject(&mut self, fault: ArrivalFault) {
        self.fault = Some(fault);
    }
    fn fault(&self, fault: ArrivalFault) -> bool {
        cfg!(debug_assertions) && self.fault == Some(fault)
    }
    pub fn wanted(&self) -> impl Iterator<Item = u64> + '_ {
        self.arrival.wanted()
    }
    /// Device bytes written by the most recent step.
    pub fn written(&self) -> u32 {
        self.written
    }


    fn write_picture(
        &mut self,
        renderer: &mut Renderer,
        e: Entry,
        data: &[u8],
        mut room: u32,
    ) -> Result<bool, Refused> {
        let p = Mips::read(data)?;
        let expected = self.assets.0.borrow().encodings[pool(&e)];
        if p.encoding != expected {
            return Err(Refused::Unlike);
        }
        let bs = p.encoding.block_size();
        let bpb = p.encoding.bytes_per_block();
        // Rows and levels until the step's bound is spent: a picture takes the
        // steps its bytes need, not one for each row.
        while let Some((side, bytes)) = p.level(self.stage) {
            let blocks_per_row = side.div_ceil(bs);
            let bx = self.at as u32 % blocks_per_row;
            let by = self.at as u32 / blocks_per_row;
            let count = (room / bpb).min(blocks_per_row - bx);
            if count == 0 {
                return Ok(false);
            }
            let px_x = bx * bs;
            let px_y = by * bs;
            let px_w = (side - px_x).min(count * bs);
            let px_h = (side - px_y).min(bs);
            renderer.write_layer_mip(
                POOLS[pool(&e)],
                e.layer,
                self.stage,
                [px_x, px_y, px_w, px_h],
                &bytes[self.at * bpb as usize..(self.at + count as usize) * bpb as usize],
            );
            self.at += count as usize;
            self.written += count * bpb;
            room -= count * bpb;
            if self.at == blocks_per_row as usize * blocks_per_row as usize {
                self.stage += 1;
                self.at = 0;
            }
            if self.fault(ArrivalFault::RowAStep) {
                room = 0;
            }
        }
        Ok(true)
    }
}
    };
}
arrival!((););
arrival!(M; <M: Moving>);

impl ModelArrival {
    pub fn record(&mut self, digest: u64, bytes: Vec<u8>) -> Result<(), Missed> {
        self.arrival.record(digest, bytes)
    }
    /// Transfers complete vertices, triangles, materials or mip texels. All
    /// records must be checked before the first write. A completed group wakes
    /// views without rewriting any instance record.
    pub fn step(&mut self, renderer: &mut Renderer) -> Result<bool, Refused> {
        self.written = 0;
        while !self.done {
            if self.pending.is_none() {
                self.pending = self.arrival.take_record();
                self.stage = 0;
                self.at = 0;
                if self.pending.is_none() {
                    if self.arrival.is_complete() {
                        self.finish(renderer);
                    }
                    break;
                }
            }
            let (e, data) = self.pending.take().expect("pending record");
            let room = match self.fault(ArrivalFault::LastWhole) && self.arrival.is_complete() {
                true => u32::MAX - self.written,
                false => self.bound.saturating_sub(self.written),
            };
            // A picture's layer is its own: one a completed write holds is not
            // written again, and a rebuilt device is written from what is kept.
            let complete = if e.kind == Kind::Model {
                self.write_model(renderer, e, &data, room, |_, _| {})?
            } else {
                let (word, bit) = (e.layer as usize / 64, 1 << (e.layer % 64));
                let held = self.assets.0.borrow().resident[pool(&e)][word] & bit != 0;
                let done = held && !self.fault(ArrivalFault::WrittenAgain)
                    || self.write_picture(renderer, e, &data, room)?;
                self.assets.0.borrow_mut().resident[pool(&e)][word] |= bit * u64::from(done);
                done
            };
            if !complete {
                self.pending = Some((e, data));
                break;
            }
        }
        Ok(self.done)
    }
}

impl<M: Moving> ModelArrival<M> {
    pub fn record(&mut self, digest: u64, bytes: Vec<u8>) -> Result<(), Missed> {
        self.assets
            .1
            .animation()
            .borrow()
            .admit(&mut self.arrival, digest, bytes)
    }
    pub fn step(&mut self, renderer: &mut Renderer) -> Result<bool, Refused> {
        self.written = 0;
        while !self.done {
            if self.pending.is_none() {
                self.pending = self.arrival.take_record();
                {
                    if let Some((e, bytes)) = self.pending.take() {
                        let motion = self.assets.1.motion().cloned();
                        let bytes = match motion.filter(|_| e.kind == Kind::Model) {
                            Some(motion) => motion.borrow_mut().open(e.handle, bytes)?,
                            None => bytes,
                        };
                        self.pending = Some((e, bytes));
                    }
                }
                self.stage = 0;
                self.at = 0;
                if self.pending.is_none() {
                    if self.arrival.is_complete() {
                        self.finish(renderer);
                    }
                    break;
                }
            }
            let (e, data) = self.pending.take().expect("pending record");
            let room = match self.fault(ArrivalFault::LastWhole) && self.arrival.is_complete() {
                true => u32::MAX - self.written,
                false => self.bound.saturating_sub(self.written),
            };
            // A picture's layer is its own: one a completed write holds is not
            // written again, and a rebuilt device is written from what is kept.
            let complete = if e.kind == Kind::Model {
                let motion = self.assets.1.motion().cloned();
                self.write_model(renderer, e, &data, room, |part, bytes| {
                    if let Some(motion) = &motion {
                        motion.borrow().material(e.handle, part, bytes);
                    }
                })?
            } else {
                let (word, bit) = (e.layer as usize / 64, 1 << (e.layer % 64));
                let held = self.assets.0.borrow().resident[pool(&e)][word] & bit != 0;
                let done = held && !self.fault(ArrivalFault::WrittenAgain)
                    || self.write_picture(renderer, e, &data, room)?;
                self.assets.0.borrow_mut().resident[pool(&e)][word] |= bit * u64::from(done);
                done
            };
            if !complete {
                self.pending = Some((e, data));
                break;
            }
        }
        Ok(self.done)
    }
}

impl<M: Mode> ModelArrival<M> {
    fn finish(&mut self, renderer: &mut Renderer) {
        let mut s = self.assets.0.borrow_mut();
        while s.unwritten_placeholders != 0 {
            let i = s.unwritten_placeholders.trailing_zeros() as usize;
            let enc = s.encodings[i];
            let block = white_block(enc);
            if self.bound.saturating_sub(self.written) < block.len() as u32 {
                return;
            }
            let bs = enc.block_size();
            renderer.write_layer_mip(POOLS[i], 0, 0, [0, 0, bs, bs], block);
            s.unwritten_placeholders &= !(1 << i);
            self.written += block.len() as u32;
        }
        if let Some(bounds) = &s.culling {
            if !(cfg!(debug_assertions) && self.fault == Some(ArrivalFault::StaleBounds)) {
                bounds.arrive(renderer, &s, &self.models);
            }
        }
        for &i in &self.models {
            s.models[i].ready = true;
        }
        renderer.asset_ready();
        self.done = true;
    }

    fn write_model(
        &mut self,
        renderer: &mut Renderer,
        e: Entry,
        data: &[u8],
        mut room: u32,
        bind: impl Fn(usize, &mut [u8]),
    ) -> Result<bool, Refused> {
        let mut s = self.assets.0.borrow_mut();
        let i = s
            .models
            .binary_search_by_key(&e.handle, |m| m.entry.handle)
            .map_err(|_| Refused::Absent)?;
        // Arrival validates the whole record before any geometry is written.
        if self.stage == 0 {
            let record = ModelRecord::read(data)?;
            let n = record.counts();
            self.materials.clear();
            for j in 0..n[2] {
                let part = record.part(j).expect("checked part");
                let m = record.material(part.material).expect("checked material");
                self.materials
                    .push(material_payload(&s.shelf, &record, part.material, &m)?);
                s.models[i].kinds[j as usize] = ((m.flags & 3) * 2 + ((m.flags >> 2) & 1)) as usize;
            }
            let m = &mut s.models[i];
            m.parts = (0..n[2])
                .map(|p| record.part(p).expect("checked part"))
                .collect();
            m.nodes = (0..n[4])
                .map(|p| record.node(p).expect("checked node"))
                .collect();
            self.models.push(i);
            self.stage = 1;
        }
        let n = e.size;
        let geometry = s.models[i].geometry.ok_or(Refused::Place)?;
        if self.stage == 1 {
            let count = ((room / 36) as usize).min(n[0] as usize - self.at);
            if count > 0 {
                let start = 40 + self.at * 36;
                renderer.write_vertices(geometry, self.at as u32, &data[start..start + count * 36]);
                self.at += count;
                room -= count as u32 * 36;
                self.written += count as u32 * 36;
            }
            if self.at != n[0] as usize {
                return Ok(false);
            }
            self.stage = 2;
            self.at = 0;
        }
        if self.stage == 2 {
            let count = ((room / 24) as usize * 3).min(n[1] as usize - self.at);
            if count > 0 {
                let start = 40 + n[0] as usize * 36 + self.at * 4;
                let indices: Vec<_> = data[start..start + count * 4]
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes(b.try_into().expect("word")))
                    .collect();
                renderer.write_indices(geometry, self.at as u32, &indices);
                let reversed: Vec<_> = indices
                    .chunks_exact(3)
                    .flat_map(|t| [t[0], t[2], t[1]])
                    .collect();
                renderer.write_indices(geometry, n[1] + self.at as u32, &reversed);
                self.at += count;
                room -= count as u32 * 8;
                self.written += count as u32 * 8;
            }
            if self.at != n[1] as usize {
                return Ok(false);
            }
            self.stage = 3;
            self.at = 0;
        }
        let m = &s.models[i];
        while self.at < m.parts.len() && room >= PAYLOAD as u32 {
            let bytes = &mut self.materials[self.at];
            bind(self.at, bytes);
            renderer.write_payload(m.payloads[self.at], bytes);
            self.at += 1;
            room -= PAYLOAD as u32;
            self.written += PAYLOAD as u32;
        }
        Ok(self.at == m.parts.len())
    }
}

fn material_payload(
    shelf: &Shelf,
    record: &ModelRecord<'_>,
    index: u32,
    m: &exact_game_asset::model::Material,
) -> Result<[u8; PAYLOAD], Refused> {
    let mut bytes = encode(&Material {
        base: m.base,
        emissive: m.emissive,
        metallic: m.metallic,
        roughness: m.roughness,
        alpha: match m.flags & 3 {
            1 => AlphaMode::CutOut(m.cutoff),
            2 => AlphaMode::Blended,
            _ => AlphaMode::Opaque,
        },
        double_sided: m.flags & 4 != 0,
        casts: true,
        receives: true,
        ..Material::new([0.0; 3])
    });
    let mut put = |at: usize, v: f32| bytes[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(44, index as f32);
    // The base slot has three words. Bytes 64..80 belong to the animation binding.
    // Each other slot packs pool plus one, eight layer bits and four address bits.
    for (slot, [picture, address]) in m.pictures.into_iter().enumerate() {
        if picture == NONE {
            continue;
        }
        let handle = record.picture(picture).ok_or(Refused::Index)?;
        let p = shelf.entry(handle).ok_or(Refused::Absent)?;
        let class = pool(&p) as u32 + 1;
        if slot == 0 {
            put(48, class as f32);
            put(52, p.layer as f32);
            put(56, address as f32);
        } else {
            let word = (class << 12) | (p.layer << 4) | address;
            put(80 + (slot - 1) * 4, word as f32);
        }
    }
    if m.pictures[1][0] != NONE {
        put(96, m.normal_scale);
    }
    if m.pictures[4][0] != NONE {
        put(100, m.occlusion_strength);
    }
    Ok(bytes)
}

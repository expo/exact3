//! Bounded transfers from the common asset arrival into fixed model places.

use super::*;
use exact_game_asset::{model_picture::Mips, Missed};
use exact_game_render_core::Renderer;

/// A model group's checked records and bounded writes. Request `wanted`, give
/// each record, then step and submit the renderer's uploads until complete.
pub struct ModelArrival {
    assets: ModelAssets,
    arrival: Arrival,
    pending: Option<(Entry, Vec<u8>)>,
    bound: u32,
    written: u32,
    stage: u32,
    at: usize,
    models: Vec<usize>,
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
}

impl ModelArrival {
    pub(super) fn new(assets: ModelAssets, group: u64, bound: u32) -> Result<Self, Refused> {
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
    pub fn record(&mut self, digest: u64, bytes: Vec<u8>) -> Result<(), Missed> {
        self.arrival.record(digest, bytes)
    }
    /// Device bytes written by the most recent step.
    pub fn written(&self) -> u32 {
        self.written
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
                        let mut s = self.assets.0.borrow_mut();
                        for &i in &self.models {
                            s.models[i].ready = true;
                        }
                        renderer.asset_ready();
                        self.done = true;
                    }
                    break;
                }
            }
            let (e, data) = self.pending.take().expect("pending record");
            let room = match self.fault(ArrivalFault::LastWhole) && self.arrival.is_complete() {
                true => u32::MAX - self.written,
                false => self.bound.saturating_sub(self.written),
            };
            let complete = if e.kind == Kind::Model {
                self.write_model(renderer, e, &data, room)?
            } else {
                self.write_picture(renderer, e, &data, room)?
            };
            if !complete {
                self.pending = Some((e, data));
                break;
            }
        }
        Ok(self.done)
    }

    fn write_model(
        &mut self,
        renderer: &mut Renderer,
        e: Entry,
        data: &[u8],
        mut room: u32,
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
            let m = &mut s.models[i];
            #[cfg(debug_assertions)]
            if m.parts.is_empty()
                && (0..n[3]).any(|p| {
                    record.material(p).expect("checked material").pictures[1..]
                        .iter()
                        .any(|p| p[0] != NONE)
                })
            {
                eprintln!("M-slots: only base colour is drawn for model {:016x}; keep other slots for a later lit producer", e.handle);
            }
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
        let Cells::Grid([parts, materials]) = e.cells else {
            return Err(Refused::Field);
        };
        let material_start = 40 + n[0] as usize * 36 + n[1] as usize * 4 + parts as usize * 48;
        let nodes = u32::from_le_bytes(data[24..28].try_into().expect("header"));
        let picture_start = material_start + materials as usize * 96 + nodes as usize * 80;
        while self.at < m.parts.len() && room >= PAYLOAD as u32 {
            let part = m.parts[self.at];
            let at = material_start + part.material as usize * 96;
            let b = &data[at..at + 96];
            let f = |p: usize| f32::from_le_bytes(b[p..p + 4].try_into().expect("float"));
            let flags = u32::from_le_bytes(b[40..44].try_into().expect("flags"));
            let material = Material {
                base: [0, 4, 8, 12].map(f),
                emissive: [16, 20, 24].map(f),
                metallic: f(28),
                roughness: f(32),
                alpha: match flags & 3 {
                    1 => AlphaMode::CutOut(f(36)),
                    2 => AlphaMode::Blended,
                    _ => AlphaMode::Opaque,
                },
                double_sided: flags & 4 != 0,
                casts: true,
                receives: true,
            };
            let mut bytes = encode(&material);
            bytes[44..48].copy_from_slice(&(part.material as f32).to_le_bytes());
            let picture = u32::from_le_bytes(b[48..52].try_into().expect("picture"));
            if picture != NONE {
                let at = picture_start + picture as usize * 8;
                let handle = u64::from_le_bytes(data[at..at + 8].try_into().expect("handle"));
                let p = s.shelf.entry(handle).ok_or(Refused::Absent)?;
                for (at, value) in [
                    (48, pool(&p) as f32 + 1.0),
                    (52, p.layer as f32),
                    (
                        56,
                        u32::from_le_bytes(b[52..56].try_into().expect("address")) as f32,
                    ),
                ] {
                    bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
                }
            }
            renderer.write_payload(m.payloads[self.at], &bytes);
            self.at += 1;
            room -= PAYLOAD as u32;
            self.written += PAYLOAD as u32;
        }
        let finished = self.at == m.parts.len();
        if finished {
            let m = &mut s.models[i];
            for (kind, part) in m.kinds.iter_mut().zip(&m.parts) {
                let at = material_start + part.material as usize * 96;
                let flags = u32::from_le_bytes(data[at + 40..at + 44].try_into().expect("flags"));
                *kind = ((flags & 3) * 2 + ((flags >> 2) & 1)) as usize;
            }
        }
        Ok(finished)
    }

    fn write_picture(
        &mut self,
        renderer: &mut Renderer,
        e: Entry,
        data: &[u8],
        mut room: u32,
    ) -> Result<bool, Refused> {
        let p = Mips::read(data)?;
        // Rows and levels until the step's bound is spent: a picture takes the
        // steps its bytes need, not one for each row.
        while let Some((side, bytes)) = p.level(self.stage) {
            let x = self.at as u32 % side;
            let y = self.at as u32 / side;
            let count = (room / 4).min(side - x);
            if count == 0 {
                return Ok(false);
            }
            renderer.write_layer_mip(
                POOLS[pool(&e)],
                e.layer,
                self.stage,
                [x, y, count, 1],
                &bytes[self.at * 4..(self.at + count as usize) * 4],
            );
            self.at += count as usize;
            self.written += count * 4;
            room -= count * 4;
            if self.at == side as usize * side as usize {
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

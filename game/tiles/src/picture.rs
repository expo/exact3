//! One retained snapshot per layer; only differing chunks rebuild atlas records.
use crate::Layer;
use exact_game_2d::{Atlas, Blend, Order, Sprite, Sprites};
use exact_game_core::{data::OrderedMap, math::Vec2, Owner, ViewId};
use exact_game_render_core::{
    Changes, Pass, Producer, Records, Registrar, Reported, Role, Seen, ViewMath,
};

/// The chunks of 64 parts a layer's part numbers hold.
pub(crate) const MAX_CHUNKS: usize = (u16::MAX as usize + 1) / 64;

/// The body of a tile producer's sync: the layers of look `$look` (mapped by
/// `$tiles` to their [`TileLayer`]) drawn by `$s`, each tile's sprite `$sprite`
/// of its cell `$tile`. Written once and expanded in each producer, so the
/// computed atlas's tiles compile as they did.
macro_rules! sync_layers {
    ($s:expr, $changes:ident, $out:ident, $look:ty, $tile:ident => $sprite:expr $(, $tiles:path)?) => {
        for (owner, layer) in $changes.of::<$look>() {
            $(let layer = layer.map($tiles);)?
            let scope = $out.view();
            #[cfg(debug_assertions)]
            let scope = if $s.unscoped { None } else { scope };
            let key = (scope, owner.clone());
            let before = $s.layers.remove(&key);
            let Some(layer) = layer else {
                if let Some(before) = before {
                    for base in before.slots.values() {
                        for part in *base..*base + 64 {
                            if let Some(payload) = $out.record(owner, part).and_then(|r| r.payload) {
                                $s.reports.0.borrow_mut().remove(&payload);
                            }
                            $s.sprites
                                .sprite_part($out, owner, part, None, exact_game_core::math::Vec2::ZERO, 0.0, 0);
                        }
                    }
                }
                continue;
            };
            let mut changed = Vec::new();
            let rebuild = before.as_ref().is_none_or(|b| {
                b.look.layer != layer.layer
                    || b.look.order != layer.order
                    || b.look.blend != layer.blend
            });
            #[cfg(debug_assertions)]
            let rebuild = rebuild || $s.rebuild_all;
            if rebuild {
                changed.extend(layer.cells.chunks.iter().map(|(key, _)| *key));
                #[cfg(debug_assertions)]
                let forget = $s.forget_removed;
                #[cfg(not(debug_assertions))]
                let forget = false;
                if let Some(old) = before.as_ref().filter(|_| !forget) {
                    changed.extend(
                        old.slots
                            .keys()
                            .filter(|key| layer.cells.chunks.get(key).is_none())
                            .copied(),
                    );
                }
            } else {
                layer
                    .cells
                    .chunks
                    .changes(&before.as_ref().unwrap().look.cells.chunks, |key| {
                        changed.push(key)
                    });
            }
            #[cfg(debug_assertions)]
            let recycle = !$s.retain_slots;
            #[cfg(not(debug_assertions))]
            let recycle = true;
            // A chunk with no tile to draw holds no slot.
            let drawn = |key: &[i32; 2]| {
                let cells = layer.cells.chunks.get(key);
                cells.is_some_and(|cells| cells.iter().any(|cell| cell.tile != 0))
            };
            // A layer's parts end at 65,536: more live chunks than that holds are
            // refused before a record or a slot changes.
            let held = before.as_ref().map(|b| &b.slots);
            let (mut freed, mut needed) = (0usize, 0usize);
            for key in &changed {
                let had = held.is_some_and(|slots| slots.get(key).is_some());
                match (!recycle || drawn(key), had) {
                    (true, false) => needed += 1,
                    (false, true) => freed += 1,
                    _ => {}
                }
            }
            if held.map_or(0, |slots| slots.len()) - freed + needed > $crate::picture::MAX_CHUNKS {
                if let Some(before) = before {
                    $s.layers.insert(key, before);
                }
                panic!("E0406");
            }
            let mut cache = before.unwrap_or_else(|| $crate::picture::Cached {
                look: layer.clone(),
                slots: exact_game_core::data::OrderedMap::new(),
                next: 0,
                free: Vec::new(),
            });
            if recycle {
                for key in &changed {
                    if drawn(key) {
                        continue;
                    }
                    if let Some(base) = cache.slots.remove(key) {
                        #[cfg(debug_assertions)]
                        $s.work.set($s.work.get() + 1);
                        for part in base..base + 64 {
                            if let Some(payload) = $out.record(owner, part).and_then(|r| r.payload) {
                                $s.reports.0.borrow_mut().remove(&payload);
                            }
                            $s.sprites
                                .sprite_part($out, owner, part, None, exact_game_core::math::Vec2::ZERO, 0.0, 0);
                        }
                        cache.free.push(base);
                    }
                }
            }
            for key in changed {
                if recycle && !drawn(&key) {
                    continue;
                }
                let base = match cache.slots.get(&key) {
                    Some(base) => *base,
                    None => {
                        let base = cache.free.pop().unwrap_or_else(|| {
                            let base = cache.next;
                            cache.next = base.checked_add(64).expect("E0406");
                            base
                        });
                        cache.slots.insert(key, base);
                        base
                    }
                };
                #[cfg(debug_assertions)]
                $s.work.set($s.work.get() + 1);
                let cells = layer.cells.chunks.get(&key);
                for i in 0..64 {
                    let cell = cells.map_or($crate::Cell::EMPTY, |cells| cells[i]);
                    let blend = layer.blend;
                    #[cfg(debug_assertions)]
                    let blend = if $s.ignore_blend {
                        exact_game_2d::Blend::Opaque
                    } else {
                        blend
                    };
                    let sprite = (cell.tile != 0).then(|| {
                        let $tile = cell.tile - 1;
                        $sprite
                            .layer(layer.layer)
                            .order(layer.order)
                            .blend(blend)
                            .flip([cell.flags & $crate::FLIP_X != 0, cell.flags & $crate::FLIP_Y != 0])
                    });
                    let offset = exact_game_core::math::Vec2::new(
                        (key[0] * $crate::CHUNK) as f32 + (i % 8) as f32 + 0.5,
                        (key[1] * $crate::CHUNK) as f32 + (i / 8) as f32 + 0.5,
                    );
                    if let Some(payload) =
                        $out.record(owner, base + i as u32).and_then(|r| r.payload)
                    {
                        $s.reports.0.borrow_mut().remove(&payload);
                    }
                    let payload = $s.sprites.sprite_part(
                        $out,
                        owner,
                        base + i as u32,
                        sprite.as_ref(),
                        offset,
                        $changes.translation(owner).y,
                        0,
                    );
                    if let Some(payload) = payload {
                        $s.reports.0.borrow_mut().insert(payload, key);
                    }
                }
            }
            cache.look = layer.clone();
            $s.layers.insert(key, cache);
        }
        };
}
pub(crate) use sync_layers;
/// A saved layer's picture. Atlas ids are one-based; zero draws nothing.
/// Opaque layers discard atlas alpha below one half and write depth elsewhere.
#[derive(Clone, PartialEq)]
pub struct TileLayer {
    /// A cheap shared-page snapshot of the saved cells.
    pub cells: Layer,
    /// The draw layer: in front of lower layers of every 2D producer at one `z`.
    pub layer: i16,
    /// The draw order inside this producer.
    pub order: Order,
    /// Cutout by default; alpha and additive blending use the 2D blend rules.
    pub blend: Blend,
}
impl TileLayer {
    pub fn new(cells: &Layer) -> Self {
        Self {
            cells: cells.clone(),
            layer: 0,
            order: Order::Key(0),
            blend: Blend::Opaque,
        }
    }
}
pub(crate) struct Cached {
    pub(crate) look: TileLayer,
    pub(crate) slots: OrderedMap<[i32; 2], u32>,
    pub(crate) next: u32,
    pub(crate) free: Vec<u32>,
}
/// Draws changed chunks through the 2D atlas producer. An unused game links none of it.
/// Retained association between drawn payloads and chunk coordinates.
#[derive(Clone, Default)]
pub struct ReportIndex(pub(crate) Chunks);
type Chunks =
    std::rc::Rc<std::cell::RefCell<OrderedMap<exact_game_render_core::PayloadId, [i32; 2]>>>;
pub struct Tiles {
    pub(crate) sprites: Sprites,
    pub(crate) reports: ReportIndex,
    pub(crate) layers: OrderedMap<(Option<ViewId>, Owner), Cached>,
    #[cfg(debug_assertions)]
    pub(crate) work: std::rc::Rc<std::cell::Cell<u64>>,
    #[cfg(debug_assertions)]
    pub(crate) rebuild_all: bool,
    #[cfg(debug_assertions)]
    pub(crate) forget_removed: bool,
    #[cfg(debug_assertions)]
    pub(crate) unscoped: bool,
    #[cfg(debug_assertions)]
    pub(crate) retain_slots: bool,
    #[cfg(debug_assertions)]
    pub(crate) ignore_alpha: bool,
    #[cfg(debug_assertions)]
    pub(crate) ignore_blend: bool,
}
impl Tiles {
    pub fn new(atlas: Atlas) -> Self {
        Self {
            sprites: Sprites::new(atlas),
            reports: ReportIndex::default(),
            layers: OrderedMap::new(),
            #[cfg(debug_assertions)]
            work: Default::default(),
            #[cfg(debug_assertions)]
            rebuild_all: false,
            #[cfg(debug_assertions)]
            forget_removed: false,
            #[cfg(debug_assertions)]
            unscoped: false,
            #[cfg(debug_assertions)]
            retain_slots: false,
            #[cfg(debug_assertions)]
            ignore_alpha: false,
            #[cfg(debug_assertions)]
            ignore_blend: false,
        }
    }
    #[cfg(debug_assertions)]
    pub fn seed_forget_removed(&mut self) {
        self.forget_removed = true;
    }
    #[cfg(debug_assertions)]
    pub fn seed_ignore_alpha(&mut self) {
        self.ignore_alpha = true;
    }
    #[cfg(debug_assertions)]
    pub fn seed_ignore_blend(&mut self) {
        self.ignore_blend = true;
    }
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seed_layer_depth(&mut self, seed: exact_game_2d::LayerDepthSeed) {
        self.sprites.seed_layer_depth(seed);
    }
    #[cfg(debug_assertions)]
    pub fn seed_unscoped(&mut self) {
        self.unscoped = true;
    }
    #[cfg(debug_assertions)]
    pub fn seed_retain_slots(&mut self) {
        self.retain_slots = true;
    }
    pub fn report_index(&self) -> ReportIndex {
        self.reports.clone()
    }
    /// Chunk rebuild count, shared with a test after the renderer takes the producer.
    #[cfg(debug_assertions)]
    pub fn counter(&self) -> std::rc::Rc<std::cell::Cell<u64>> {
        self.work.clone()
    }
    #[cfg(debug_assertions)]
    pub fn seed_rebuild_all(&mut self) {
        self.rebuild_all = true;
    }
}
impl Producer for Tiles {
    fn register(&mut self, out: &mut Registrar<'_>) {
        #[cfg(debug_assertions)]
        if self.ignore_alpha {
            self.sprites.register_for::<TileLayer>(out, "tiles");
            return;
        }
        self.sprites.register_cutout_for::<TileLayer>(out, "tiles");
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        sync_layers!(self, changes, out, TileLayer, tile => Sprite::cell(tile, Vec2::splat(1.0)));
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        self.sprites.draw(role, pass);
    }
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        self.sprites.report(view, out);
    }
}
/// A look a tiles producer draws: a [`TileLayer`], or a game's own look that
/// holds one, so a second atlas has a look of its own (one producer draws a look).
pub trait TileLook: exact_game_core::Look {
    fn tiles(&self) -> &TileLayer;
}
impl TileLook for TileLayer {
    fn tiles(&self) -> &TileLayer {
        self
    }
}
impl Tiles {
    /// Registers the shared atlas pipeline for the looks `L`.
    pub(crate) fn register_look<L: TileLook>(&mut self, out: &mut Registrar<'_>) {
        #[cfg(debug_assertions)]
        if self.ignore_alpha {
            self.sprites.register_for::<L>(out, "tiles");
            return;
        }
        self.sprites.register_cutout_for::<L>(out, "tiles");
    }
}
/// A visible chunk's screen rectangle and tile count, grouped from the renderer's look report.
#[derive(Clone, Debug, PartialEq)]
pub struct ChunkReport {
    pub owner: Owner,
    pub chunk: [i32; 2],
    pub rect: [f32; 4],
    pub tiles: u32,
}
pub fn chunk_report(seen: &[Seen], index: &ReportIndex) -> Vec<ChunkReport> {
    let mut chunks: Vec<ChunkReport> = Vec::new();
    for seen in seen.iter().filter(|s| s.producer == "tiles") {
        let Some(chunk) = seen
            .record
            .payload
            .and_then(|p| index.0.borrow().get(&p).copied())
        else {
            continue;
        };
        if let Some(row) = chunks
            .iter_mut()
            .find(|row| row.owner == seen.owner && row.chunk == chunk)
        {
            row.tiles += 1;
            row.rect[0] = row.rect[0].min(seen.placed.rect[0]);
            row.rect[1] = row.rect[1].min(seen.placed.rect[1]);
            row.rect[2] = row.rect[2].max(seen.placed.rect[2]);
            row.rect[3] = row.rect[3].max(seen.placed.rect[3]);
        } else {
            chunks.push(ChunkReport {
                owner: seen.owner.clone(),
                chunk,
                rect: seen.placed.rect,
                tiles: 1,
            });
        }
    }
    chunks
}

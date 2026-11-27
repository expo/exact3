//! Local particle generations in the producer's existing blend and pose order.
use super::*;
use exact_game_core::{Tick, ViewId};
use exact_game_fx::{Content, Emit, Generation, Ring, Table};

/// The world's tick rate and the whole-look admission budget.
#[derive(Clone, Copy)]
pub struct ParticleOptions {
    pub hz: u32,
    pub slots: u32,
    pub ring_entries: u32,
}
impl Default for ParticleOptions {
    fn default() -> Self {
        Self {
            hz: 60,
            slots: 16_384,
            ring_entries: 65_536,
        }
    }
}
impl Sprites {
    /// Adds bursts and local streams; refuses invalid effects before allocating device data.
    pub fn particles(self, effects: impl Content) -> Self {
        self.particles_with(effects, ParticleOptions::default())
    }
    /// Adds particles at the game's tick rate and slot budget. World space needs the next lane.
    #[inline]
    pub fn particles_with(self, effects: impl Content, options: ParticleOptions) -> Self {
        let (table, packed) = checked(effects.compile(options.hz, self.atlas.cells())).into_parts();
        let mut payloads = Vec::new();
        for ((row, _), mut bytes) in table.rows().iter().zip(packed) {
            match row.definition {
                exact_game_fx::Definition::Particle(e) => {
                    if e.world {
                        refusal::particle(
                            "FX12",
                            row.name,
                            "space",
                            "the next particle lane draws it; use local space here",
                        );
                    }
                    for (at, value) in self.atlas.grid.into_iter().enumerate() {
                        bytes[132 + at * 4..136 + at * 4].copy_from_slice(&value.to_le_bytes());
                    }
                    payloads.extend(
                        bytes
                            .chunks_exact(48)
                            .map(|p| <[u8; 48]>::try_from(p).unwrap()),
                    );
                }
                exact_game_fx::Definition::Trail(_) => payloads.extend([[0; 48]; 4]),
            }
        }
        if options.ring_entries == 0 {
            self.install_particles::<false>(table, payloads, options)
        } else {
            self.install_particles::<true>(table, payloads, options)
        }
    }
    fn install_particles<const HISTORY: bool>(
        mut self,
        table: Table,
        payloads: Vec<[u8; 48]>,
        options: ParticleOptions,
    ) -> Self {
        self.extras = Some(Box::new(Particles::<HISTORY> {
            other: self
                .extras
                .take()
                .unwrap_or_else(|| Box::new(KindList::default())),
            table,
            payloads,
            effects: None,
            pipelines: None,
            scopes: Vec::new(),
            budget: options.slots,
            ring_budget: options.ring_entries,
        }));
        self.particle_layers()
    }
    pub(crate) fn particle_batch(&self, batch: Batch, blend: Blend) -> Batch {
        match &self.extras {
            Some(e) => e.batch(batch, blend),
            None => batch,
        }
    }
}
fn checked<T>(value: Result<T, exact_game_fx::Refusal>) -> T {
    value.unwrap_or_else(|r| refusal::particle(r.code, r.effect, r.field, r.fix))
}
const PART: u32 = 65_532;
const KIND: u32 = 14;

struct Held {
    owner: Owner,
    part: u32,
    look: Generation,
    pending: Option<Generation>,
    payload: Option<PayloadId>,
    bytes: [u8; 96],
    history: Option<Ring>,
    allocation: Option<(PayloadId, Vec<[u8; 48]>)>,
    first: Tick,
    blocked: bool,
    y: f32,
    #[cfg(debug_assertions)]
    warned: bool,
}
struct Scope {
    view: Option<ViewId>,
    rows: Vec<Held>,
    deadline: Option<Tick>,
}
struct Particles<const HISTORY: bool> {
    other: Box<dyn Extras>,
    table: Table,
    payloads: Vec<[u8; 48]>,
    effects: Option<PayloadId>,
    pipelines: Option<[PipelineId; 2]>,
    scopes: Vec<Scope>,
    budget: u32,
    ring_budget: u32,
}
impl Held {
    fn remove(&mut self, out: &mut Records<'_>) {
        out.remove(&self.owner, self.part);
        if let Some(id) = self.payload.take() {
            out.free_payload(id);
        }
        if let Some((id, _)) = self.allocation.take() {
            out.free_payload(id);
        }
    }
    fn same_generation(&self, look: &Generation) -> bool {
        self.look.effect == look.effect
            && self.look.since == look.since
            && self.look.phase == look.phase
            && self.look.seed == look.seed
            && self.look.burst == look.burst
    }
    fn entries(&self) -> u32 {
        self.history
            .as_ref()
            .map_or(u32::from(self.blocked), |ring| ring.capacity() as u32 + 1)
    }
    fn update<const HISTORY: bool>(
        &mut self,
        look: Generation,
        c: &Changes<'_>,
        out: &mut Records<'_>,
        table: &Table,
        restart: Option<exact_game_core::Restart>,
    ) {
        if !self.same_generation(&look) {
            self.remove(out);
            self.history = None;
            self.blocked = false;
            self.first = c.tick();
            self.look = look;
        }
        if !HISTORY {
            self.blocked |= self.look.density != look.density;
        } else {
            if let (Some(ring), Some(restart)) = (&mut self.history, restart) {
                ring.restore(match restart {
                    exact_game_core::Restart::Restore(tick) => Some(tick),
                    exact_game_core::Restart::AnotherHistory => None,
                });
            }
            if self.history.is_none() && self.look.density != look.density {
                let mut ring = checked(table.ring(look.effect));
                ring.sample_density(self.first, checked(self.look.density_word()));
                self.history = Some(ring);
            }
            if let Some(ring) = &mut self.history {
                if restart.is_none() {
                    if let Some(tick) = c.previous_tick() {
                        ring.sample_density(tick, checked(self.look.density_word()));
                    }
                }
                ring.sample_density(c.tick(), checked(look.density_word()));
            }
        }
        self.look = look;
        if look.order_y {
            self.y = c.pose(&self.owner).translation.y;
        }
    }
}
impl<const HISTORY: bool> Extras for Particles<HISTORY> {
    fn register(&mut self, r: &mut Registrar<'_>, parts: &mut shader::Parts, faults: u32) {
        self.other.register(r, parts, faults);
        r.look::<Emit>();
        r.report_rejections();
        r.deadline();
        r.displayed_tick();
        self.pipelines = Some([CoreBlend::Alpha, CoreBlend::Add].map(|blend| {
            r.pipeline(
                Pipeline::new(Role::Color, "particle_vertex", &[])
                    .procedural()
                    .fragment("particle_fragment")
                    .blend(blend)
                    .depth_write(false),
            )
        }));
    }
    fn patch_shader(&self, wgsl: String, faults: u32) -> String {
        let mut source = self.other.patch_shader(wgsl, faults);
        source.push_str(exact_game_fx::LOCAL_WGSL);
        source.push_str(SHADER);
        source.push_str(PICTURE);
        source
    }
    fn sync(&mut self, sprites: &mut SyncState<'_>, c: &Changes<'_>, out: &mut Records<'_>) {
        if self.effects.is_none() && !self.payloads.is_empty() {
            let run = out.payloads(self.payloads.len() as u32);
            for (at, bytes) in self.payloads.iter().enumerate() {
                out.payload_at(run, at as u32, bytes);
            }
            self.effects = Some(run);
        }
        self.other.sync(sprites, c, out);
        let restart = c.restart();
        let view = out.view();
        let scope_at = self
            .scopes
            .iter()
            .position(|s| s.view == view)
            .unwrap_or_else(|| {
                self.scopes.push(Scope {
                    view,
                    rows: Vec::new(),
                    deadline: None,
                });
                self.scopes.len() - 1
            });
        let scope = &mut self.scopes[scope_at];
        for (owner, emit) in c.of::<Emit>() {
            if let Some(earlier) = emit.and_then(|e| e.earlier) {
                if let Some(at) = scope.rows.iter().position(|h| {
                    &h.owner == owner && h.part == PART && h.same_generation(&earlier)
                }) {
                    let mut old = scope.rows.remove(at);
                    out.remove(owner, PART);
                    if let Ok(at) = scope
                        .rows
                        .binary_search_by(|h| (&h.owner, h.part).cmp(&(owner, PART + 1)))
                    {
                        scope.rows.remove(at).remove(out);
                    }
                    old.part = PART + 1;
                    let at = scope
                        .rows
                        .partition_point(|h| (&h.owner, h.part) < (owner, old.part));
                    scope.rows.insert(at, old);
                }
            }
            for (part, look) in [emit.map(|e| e.now), emit.and_then(|e| e.earlier)]
                .into_iter()
                .enumerate()
            {
                if let Some(look) = look {
                    let row = checked(self.table.effect(look.effect));
                    if look.burst != (row.effect.count != 0) {
                        refusal::particle(
                            "FX12",
                            row.name,
                            "kind",
                            "match the effect's burst or stream kind",
                        );
                    }
                    checked(look.payload(owner, None));
                }
                let part = PART + part as u32;
                let at = scope
                    .rows
                    .binary_search_by(|h| (&h.owner, h.part).cmp(&(owner, part)));
                match (at, look) {
                    (Ok(at), None) => {
                        scope.rows.remove(at).remove(out);
                    }
                    (Ok(at), Some(look)) => {
                        scope.rows[at].pending = Some(look);
                    }
                    (Err(at), Some(look)) => {
                        scope.rows.insert(
                            at,
                            Held {
                                owner: owner.clone(),
                                part,
                                look,
                                pending: None,
                                payload: None,
                                bytes: [0; 96],
                                history: None,
                                allocation: None,
                                first: c.tick(),
                                blocked: false,
                                y: if look.order_y {
                                    c.pose(owner).translation.y
                                } else {
                                    0.0
                                },
                                #[cfg(debug_assertions)]
                                warned: false,
                            },
                        );
                    }
                    (Err(_), None) => {}
                }
            }
        }
        scope.deadline = None;
        let (mut remaining, mut rings, mut fits) = (self.budget, self.ring_budget, true);
        for held in &mut scope.rows {
            if let Some(look) = held.pending {
                held.update::<HISTORY>(look, c, out, &self.table, restart);
            }
        }
        let mut at = 0;
        while at < scope.rows.len() {
            let end = at + scope.rows[at..].partition_point(|h| h.owner == scope.rows[at].owner);
            let (slots, entries) =
                scope.rows[at..end]
                    .iter()
                    .fold((0, 0), |(slots, entries), held| {
                        (
                            slots + checked(self.table.effect(held.look.effect)).slots,
                            entries + held.entries(),
                        )
                    });
            fits &= slots <= remaining && entries <= rings;
            if fits {
                remaining -= slots;
                rings -= entries;
            }
            for held in &mut scope.rows[at..end] {
                let changed = held.pending.take().is_some();
                if !fits {
                    held.remove(out);
                    #[cfg(debug_assertions)]
                    if !held.warned && held.part == PART {
                        eprintln!("particle budgets {}/{} leave out {}/{} slots/ring entries: raise the budget or reduce the effect", self.budget, self.ring_budget, slots, entries);
                        held.warned = true;
                    }
                    continue;
                }
                let look = held.look;
                let effect = checked(self.table.effect(look.effect));
                if let Some(ring) = held
                    .history
                    .as_ref()
                    .filter(|_| HISTORY && (changed || held.allocation.is_none()))
                {
                    let bytes = ring.payload();
                    let fresh = held.allocation.is_none();
                    let (id, previous) = held.allocation.get_or_insert_with(|| {
                        (out.payloads(bytes.len() as u32), vec![[0; 48]; bytes.len()])
                    });
                    for (at, bytes) in bytes.into_iter().enumerate() {
                        if fresh || previous[at] != bytes {
                            out.payload_at(*id, at as u32, &bytes);
                            previous[at] = bytes;
                        }
                    }
                }
                let end = checked(look.deadline(&self.table));
                scope.deadline = Some(scope.deadline.map_or(end, |old| old.max(end)));
                let ring = held.history.as_ref().filter(|_| HISTORY).map(|ring| {
                    (
                        held.allocation.as_ref().unwrap().0.index(),
                        ring.capacity() as u32,
                    )
                });
                let bytes = checked(look.payload(&held.owner, ring));
                let fresh = held.payload.is_none();
                let id = *held.payload.get_or_insert_with(|| out.payloads(2));
                for (at, part) in bytes.chunks_exact(48).enumerate() {
                    if fresh || part != &held.bytes[at * 48..at * 48 + 48] {
                        out.payload_at(id, at as u32, part);
                    }
                }
                held.bytes = bytes;
                let layer = i16::try_from(look.layer).unwrap_or_else(|_| {
                    refusal::particle("FX12", effect.name, "layer", "use a layer in -32768..32767")
                });
                let blend = if effect.effect.additive {
                    Blend::Add
                } else {
                    Blend::Alpha
                };
                let order = if look.order_y {
                    Order::Y
                } else {
                    Order::Key(look.key)
                };
                let sort = sprites.sort_key(blend, layer, order, held.y);
                let words = [
                    self.effects.expect("effects allocated").index() + look.effect.0 * 4,
                    pack_word1(KIND, blend, order, 0, layer),
                ];
                let record = out.record(&held.owner, held.part);
                if fresh
                    || record.is_none_or(|r| r.words != words || (!look.order_y && r.sort != sort))
                {
                    out.set(
                        &held.owner,
                        held.part,
                        Draw::new(sort)
                            .payload(id)
                            .words(words)
                            .count(effect.slots)
                            .ordered_by_pose(look.order_y),
                    );
                }
            }
            at = end;
        }
        if scope.rows.is_empty() {
            self.scopes.remove(scope_at);
        }
    }
    fn batch(&self, batch: Batch, blend: Blend) -> Batch {
        batch.counted(
            self.pipelines.expect("registered particles")[usize::from(blend == Blend::Add)],
            6,
        )
    }
    fn until(&self, view: ViewId) -> Option<Tick> {
        self.scopes
            .iter()
            .filter(|s| s.view.is_none() || s.view == Some(view))
            .filter_map(|s| s.deadline)
            .max()
    }
    fn forget(&mut self, view: ViewId) {
        self.other.forget(view);
    }
    fn parallax(&self, layer: i16, faults: u32) -> f32 {
        self.other.parallax(layer, faults)
    }
    fn report(
        &self,
        view: &ViewMath,
        out: &mut Reported<'_>,
        layers: Option<&dyn layers::Pictures>,
    ) -> bool {
        for scope in &self.scopes {
            if scope.view == out.view() {
                for held in &scope.rows {
                    if held.payload.is_none() && held.part == PART {
                        out.reject(&held.owner, "particle budget: raise slots or ring entries");
                    }
                }
            }
        }
        self.other.report(view, out, layers)
    }
    fn ensure(&mut self, tag: KindTag, make: fn() -> Box<dyn Kind2d>) -> &mut dyn Kind2d {
        self.other.ensure(tag, make)
    }
    fn set_pixel(&mut self, kind: Box<dyn Kind2d>) -> bool {
        self.other.set_pixel(kind)
    }
    #[cfg(debug_assertions)]
    fn text_parts(&self, id: PayloadId) -> Option<Vec<u32>> {
        self.other.text_parts(id)
    }
}

// The kept-atlas rewrite consumes the spaces in this sampling expression.
const PICTURE: &str = "fn particle_picture(in:VertexOut)->vec4f{return textureSampleLevel(sprite_atlas, sprite_sampler, in.uv_or_local, 0.0)*in.colour;}";
const SHADER: &str = {
    const TEXT: ([u8; SOURCE.len()], usize) = exact_game_fx::minify::compact(SOURCE, false);
    match std::str::from_utf8(TEXT.0.split_at(TEXT.1).0) {
        Ok(text) => text,
        Err(_) => panic!("particle shader is UTF-8"),
    }
};
const SOURCE: &str = r#"
fn fx_word(base: u32, offset: u32) -> u32 {
    let p = payloads_2d[base + offset / 12u];
    let i = offset % 12u;
    if i < 4u { return bitcast<vec4u>(p.a)[i]; }
    if i < 8u { return bitcast<vec4u>(p.b)[i - 4u]; }
    if i < 10u { return bitcast<vec2u>(p.c)[i - 8u]; }
    return select(p.aux, p.extra, i == 11u);
}
fn fx_float(base: u32, offset: u32) -> f32 { return bitcast<f32>(fx_word(base, offset)); }
struct FxRead {
    alive: u32, birth: u32, frame: u32, size: f32,
    position: vec3f, colour: u32, velocity: vec3f, spin: f32,
}
fn fx_read(record: ExactRecord, slot: u32, time: vec3u) -> FxRead {
    let e = record.word0;
    let g = record.payload;
    let burst = fx_word(g, 1u) != 0u;
    let offset = select(fx_offset(slot, fx_word(e, 0u), fx_word(e, 1u)), 0u, burst);
    let age = fx_slot(time.x, time.y, time.z, fx_word(g, 2u), fx_word(g, 3u), fx_word(g, 4u),
        fx_word(g, 5u), fx_word(g, 6u), fx_word(g, 7u) != 0u, offset, fx_word(e, 3u), burst, false);
    var out: FxRead;
    if age == 0xffffffffu { return out; }
    let birth = fx_slot(time.x, time.y, time.z, fx_word(g, 2u), fx_word(g, 3u), fx_word(g, 4u),
        fx_word(g, 5u), fx_word(g, 6u), fx_word(g, 7u) != 0u, offset, fx_word(e, 3u), burst, true);
    let seed = fx_word(g, 8u);
    var density = fx_word(g, 9u);
    let ring = fx_word(g, 16u);
    let length = fx_word(g, 17u);
    if length != 0u {
        let delta = (age >> 8u) + select(0u, 1u, time.z < (age & 255u));
        let low = fx_sub(time.x, delta);
        let high = time.y - select(0u, 1u, time.x < delta);
        var entry = (1u + (low & (length - 1u))) * 16u;
        if (fx_word(ring, 15u) & 4u) != 0u && !exact_track_started(low, high, fx_word(ring, 0u), fx_word(ring, 1u)) {
            entry = 0u;
        }
        if (fx_word(ring, entry + 15u) & 4u) != 0u && (entry == 0u || (fx_word(ring, entry) == low && fx_word(ring, entry + 1u) == high)) {
            density = fx_word(ring, entry + 14u);
        }
    }
    if !fx_admit(fx_draw(seed, slot, birth, 0u), density) { return out; }
    let life = fx_life(fx_float(e, 11u), fx_float(e, 12u), fx_draw(seed, slot, birth, 1u));
    let ticks = f32(age) / 256.0;
    if ticks >= life { return out; }
    let fraction = ticks / life;
    let seconds = ticks / f32(fx_word(e, 4u));
    for (var axis = 0u; axis < 3u; axis++) {
        let initial = fx_initial(seed, slot, birth, axis, 2u, fx_float(e, 15u), fx_float(e, 13u), fx_float(e, 14u));
        out.position[axis] = fx_place(seed, slot, birth, axis, 2u, fx_word(e, 7u), fx_float(e, 8u), fx_float(e, 9u), fx_float(e, 10u),
            fx_float(g, 10u), initial, fx_float(e, 16u + axis), fx_float(e, 19u), seconds);
        out.velocity[axis] = fx_velocity(initial, fx_float(e, 16u + axis), fx_float(e, 19u), seconds);
    }
    out.alive = 1u;
    out.birth = birth;
    out.size = exact_track_f32(fx_float(e, 20u), fx_float(e, 21u), fraction, fx_word(e, 22u)) * fx_float(g, 11u);
    out.colour = fx_tint(exact_track_colour(fx_word(e, 23u), fx_word(e, 24u), fraction, fx_word(e, 25u)), fx_word(g, 12u));
    out.frame = select(fx_frame(fx_word(e, 28u), fx_word(e, 29u), fraction), 0xffffffffu, fx_word(e, 28u) == 0xffffffffu);
    out.spin = fx_float(e, 26u) * seconds;
    return out;
}
@vertex fn particle_vertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) instance: u32) -> VertexOut {
    let record = exact_record(instance);
    let particle = fx_read(record, vertex / 6u, exact_globals.time.xyz);
    var out: VertexOut;
    out.position = vec4f(2.0, 2.0, 2.0, 1.0);
    if particle.alive == 0u { return out; }
    let corners = array(vec2f(-0.5,-0.5), vec2f(0.5,-0.5), vec2f(0.5,0.5), vec2f(-0.5,-0.5), vec2f(0.5,0.5), vec2f(-0.5,0.5));
    var pose = exact_pose(record.pose);
    let center = exact_world(pose, particle.position);
    let v = exact_world(pose, particle.velocity) - pose.translation;
    let speed = length(v.xy);
    let stretch = fx_float(record.word0, 27u);
    var angle = particle.spin;
    if speed > 0.0 && stretch > 0.0 { angle += atan2(v.y, v.x) - 1.5707963267948966; }
    let corner = corners[vertex % 6u] * particle.size * vec2f(1.0, 1.0 + stretch * speed);
    let local = vec2f(corner.x * cos(angle) - corner.y * sin(angle), corner.x * sin(angle) + corner.y * cos(angle));
    out.position = depth_2d(exact_clip(center + vec3f(local, 0.0)), record.word1);
    out.colour = unpack4x8unorm(particle.colour);
    out.meta_word = 14u;
    out.uv_or_local = corners[vertex % 6u] * 2.0;
    if particle.frame != 0xffffffffu {
        let columns = fx_word(record.word0, 33u);
        let rows = fx_word(record.word0, 34u);
        let corner = corners[vertex % 6u] + vec2f(0.5);
        out.uv_or_local = (vec2f(f32(particle.frame % columns), f32(particle.frame / columns)) + vec2f(corner.x, 1.0 - corner.y)) / vec2f(f32(columns), f32(rows));
        out.meta_word = 0u;
    }
    return out;
}
@fragment fn particle_fragment(in: VertexOut) -> @location(0) vec4f {
    if in.meta_word == 0u { return particle_picture(in); }
    let alpha = 1.0 - smoothstep(0.35, 1.0, length(in.uv_or_local));
    return vec4f(in.colour.rgb, in.colour.a * alpha);
}
"#;

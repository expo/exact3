//! Registered geometry buffers and per-view world geometry tracking.

use crate::mirror::Mirror;
use crate::poses::{ScopeKey, ViewKey};
use crate::renderer::{RenderCounters, RenderFault};
use exact_game_core::data::{KeyMap, KeySet};
use exact_gpu_device::VertexFormat;
use std::cell::RefCell;

/// The bytes of one vertex attribute.
pub(crate) fn bytes_of(format: VertexFormat) -> u64 {
    match format {
        VertexFormat::Float32 | VertexFormat::Uint32 | VertexFormat::Unorm8x4 => 4,
        VertexFormat::Float32x2 => 8,
        VertexFormat::Float32x3 => 12,
        VertexFormat::Float32x4 => 16,
    }
}

/// The views whose last frames drew one geometry from the world scope: one
/// inline, and a set only while two or more do.
pub(crate) enum WorldUsers {
    Empty,
    One(ViewKey),
    Many(KeySet<ViewKey>),
}

impl WorldUsers {
    fn insert(&mut self, view: ViewKey, _counters: &mut RenderCounters) {
        match self {
            Self::Empty => *self = Self::One(view),
            Self::One(one) if *one == view => {}
            Self::One(one) => {
                let mut views = KeySet::new();
                views.insert(*one);
                views.insert(view);
                *self = Self::Many(views);
                #[cfg(debug_assertions)]
                {
                    _counters.geometry_user_set_ops += 2;
                    _counters.geometry_user_sets[0] += 1;
                }
            }
            Self::Many(views) => {
                views.insert(view);
                #[cfg(debug_assertions)]
                {
                    _counters.geometry_user_set_ops += 1;
                }
            }
        }
    }

    /// Removes `view`; a set left with one view or none gives way to it, unless
    /// `keep` (a seeded fault).
    fn remove(&mut self, view: ViewKey, keep: bool, _counters: &mut RenderCounters) {
        match self {
            Self::One(one) if *one == view => *self = Self::Empty,
            Self::Many(views) => {
                views.remove(view);
                #[cfg(debug_assertions)]
                {
                    _counters.geometry_user_set_ops += 1;
                }
                if views.len() < 2 && !keep {
                    let rest = views.iter().next();
                    *self = rest.map_or(Self::Empty, Self::One);
                    #[cfg(debug_assertions)]
                    {
                        _counters.geometry_user_sets[1] += 1;
                    }
                }
            }
            _ => {}
        }
    }

    fn iter(&self) -> impl Iterator<Item = ViewKey> + '_ {
        let (one, many) = match self {
            Self::Empty => (None, None),
            Self::One(view) => (Some(*view), None),
            Self::Many(views) => (None, Some(views)),
        };
        one.into_iter()
            .chain(many.into_iter().flat_map(KeySet::iter))
    }
}

/// Which views' last frames drew each world-scope geometry. A host installs it
/// once a second view draws ([`crate::Renderer::track_view_geometry`]); until
/// then a rewrite wakes the world scope. Scheduled frames of one view, and plain
/// frames once a host that can seat a second view asks
/// ([`crate::Renderer::record_view_geometry`]), record what they drew in it,
/// with no set operation; a renderer that draws only plain frames of one view
/// for a host that never asks links none of it.
pub(crate) trait GeometryViews {
    /// Sets the world geometries `view`'s frame draws in `planned`: each
    /// geometry it gained or lost changes once, whatever passes draw it.
    fn update(
        &mut self,
        view: ViewKey,
        planned: &[Vec<crate::frame::Plan>],
        faults: [bool; 2],
        counters: &mut RenderCounters,
    );
    /// Drops `view` from every geometry it drew.
    fn forget(&mut self, view: ViewKey, keep: bool, counters: &mut RenderCounters);
    /// Wakes each view whose last frame drew one of `producer`'s geometries.
    fn wake(&self, producer: u32, geometry: u32, shared: &mut KeySet<ScopeKey>);
    /// Whether rewrites wake only the views that drew them.
    fn tracking(&self) -> bool;
    /// The world geometries `view`'s last frame drew, if one was recorded.
    fn drawn(&self, view: ViewKey) -> Option<&[(u32, u32)]>;
}

/// [`GeometryViews`]: each view's distinct world geometries, in order, and each
/// geometry's users. Bounded by the attached views and registered geometries.
#[derive(Default)]
struct WorldViews {
    drawn: KeyMap<ViewKey, Vec<(u32, u32)>>,
    users: Vec<Vec<WorldUsers>>,
    /// The list a frame builds, kept for its room.
    scratch: Vec<(u32, u32)>,
    /// Until tracking starts, frames record only what they drew, with no set
    /// operation, and a rewrite wakes the world scope.
    tracking: bool,
}

impl WorldViews {
    fn users(&mut self, (producer, geometry): (u32, u32)) -> &mut WorldUsers {
        let (producer, geometry) = (producer as usize, geometry as usize);
        if self.users.len() <= producer {
            self.users.resize_with(producer + 1, Vec::new);
        }
        let row = &mut self.users[producer];
        if row.len() <= geometry {
            row.resize_with(geometry + 1, || WorldUsers::Empty);
        }
        &mut row[geometry]
    }
}

impl GeometryViews for WorldViews {
    fn update(
        &mut self,
        view: ViewKey,
        planned: &[Vec<crate::frame::Plan>],
        [rebuild, keep]: [bool; 2],
        counters: &mut RenderCounters,
    ) {
        let mut now = std::mem::take(&mut self.scratch);
        now.clear();
        for plan in planned.iter().flatten() {
            let world = plan.batches.iter().filter(|batch| {
                batch.emits() && batch.geometry != u32::MAX && batch.scope.is_none()
            });
            now.extend(world.map(|batch| (plan.producer as u32, batch.geometry)));
        }
        now.sort_unstable();
        now.dedup();
        let old = self.drawn.remove(view).unwrap_or_default();
        if !self.tracking {
            self.drawn.set(view, now);
            self.scratch = old;
            return;
        }
        let (mut a, mut b) = (0, 0);
        while a < old.len() || b < now.len() {
            #[cfg(debug_assertions)]
            {
                counters.geometry_user_visits += 1;
            }
            match (old.get(a), now.get(b)) {
                (Some(was), Some(is)) if was == is => {
                    if rebuild {
                        self.users(*was).remove(view, keep, counters);
                        self.users(*was).insert(view, counters);
                    }
                    (a, b) = (a + 1, b + 1);
                }
                (Some(was), is) if is.is_none_or(|is| was < is) => {
                    self.users(*was).remove(view, keep, counters);
                    a += 1;
                }
                (_, is) => {
                    self.users(*is.expect("one list has an entry"))
                        .insert(view, counters);
                    b += 1;
                }
            }
        }
        self.drawn.set(view, now);
        self.scratch = old;
    }

    fn forget(&mut self, view: ViewKey, keep: bool, counters: &mut RenderCounters) {
        let drawn = self.drawn.remove(view).unwrap_or_default();
        if !self.tracking {
            return;
        }
        for drawn in drawn {
            #[cfg(debug_assertions)]
            {
                counters.geometry_user_visits += 1;
            }
            self.users(drawn).remove(view, keep, counters);
        }
    }

    fn wake(&self, producer: u32, geometry: u32, shared: &mut KeySet<ScopeKey>) {
        if !self.tracking {
            shared.insert(ScopeKey(None));
            return;
        }
        let users = self.users.get(producer as usize);
        let users = users.and_then(|row| row.get(geometry as usize));
        shared.extend(
            users
                .into_iter()
                .flat_map(WorldUsers::iter)
                .map(|view| ScopeKey(Some(view.0))),
        );
    }

    fn tracking(&self) -> bool {
        self.tracking
    }

    fn drawn(&self, view: ViewKey) -> Option<&[(u32, u32)]> {
        self.drawn.get(view).map(Vec::as_slice)
    }
}

/// Wakes the views whose last frames drew a producer's world geometry; untracked,
/// the world scope, which one view draws.
pub(crate) fn wake_world(
    views: Option<&dyn GeometryViews>,
    (producer, geometry): (u32, u32),
    shared: &mut KeySet<ScopeKey>,
) {
    match views {
        Some(views) => views.wake(producer, geometry, shared),
        None => {
            shared.insert(ScopeKey(None));
        }
    }
}

impl crate::Renderer {
    /// [`crate::Renderer::new`] for a host that seats one view: its plain
    /// frames record nothing, so it links no geometry-user tracking.
    pub fn single(
        capabilities: exact_gpu_device::Capabilities,
        generation: u32,
        identity: u64,
    ) -> crate::Renderer {
        let plain = Some(&crate::frame::PLAIN);
        Self::empty(capabilities, generation, identity, plain)
    }

    /// Records the world geometries each frame draws, plain or scheduled,
    /// without tracking users, so tracking started later begins from them.
    /// [`crate::Renderer::new`] and [`crate::Renderer::frame_scheduled`] call
    /// it; a host that seats a second view on a single renderer calls it first.
    #[doc(hidden)]
    pub fn record_view_geometry(&mut self) {
        if self.world_views.is_none() {
            self.world_views = Some(Box::<WorldViews>::default());
        }
    }

    pub(crate) fn tracks_view_geometry(&self) -> bool {
        self.world_views
            .as_ref()
            .is_some_and(|views| views.tracking())
    }

    /// Tracks which views draw each world geometry, so a rewrite of one wakes
    /// only those views. A host that draws plain frames calls it once a second
    /// view is attached; [`crate::Renderer::frame_scheduled`] calls it once two
    /// views are seated. A seated view whose last frame was recorded counts as
    /// drawing what that frame drew; any other counts as drawing every geometry
    /// until its next frame.
    #[doc(hidden)]
    pub fn track_view_geometry(&mut self) {
        if self.tracks_view_geometry() {
            return;
        }
        let recorded = self.world_views.take();
        let recorded = recorded.filter(|_| !self.fault(RenderFault::TrackingFromEveryGeometry));
        let mut views = WorldViews {
            tracking: true,
            ..WorldViews::default()
        };
        let all: Vec<(u32, u32)> = (self.slots.iter().enumerate())
            .flat_map(|(p, slot)| {
                (0..slot.registered.geometry.len() as u32).map(move |g| (p as u32, g))
            })
            .collect();
        for seat in self.seats.keys() {
            let drawn = recorded.as_ref().and_then(|recorded| recorded.drawn(seat));
            let drawn = drawn.map_or_else(|| all.clone(), <[_]>::to_vec);
            for &geometry in &drawn {
                #[cfg(debug_assertions)]
                {
                    self.counters.geometry_user_visits += 1;
                }
                views.users(geometry).insert(seat, &mut self.counters);
            }
            views.drawn.set(seat, drawn);
        }
        self.world_views = Some(Box::new(views));
    }
}

/// Vertices a producer registered, and the indices that draw them.
pub(crate) struct Geometry {
    /// Overlay scopes with a batch that draws this geometry.
    pub scopes: KeySet<ScopeKey>,
    pub layout: Vec<VertexFormat>,
    pub vertices: Mirror,
    pub indices: Option<Mirror>,
    /// Number of drawable indices or vertices, excluding any upload padding.
    pub elements: u32,
    pub arrival: Option<Box<[crate::mirror::Dirty; 2]>>,
    /// Bounds of drawn ranges, invalidated on an index write.
    pub(crate) reaches: RefCell<KeyMap<(u32, u32), (u32, u32)>>,
}

impl Geometry {
    /// Refuses, with the fix, vertices that are not whole or indices past them.
    pub fn new(
        producer: &'static str,
        layout: &[VertexFormat],
        vertices: Vec<u8>,
        indices: Option<Vec<u32>>,
    ) -> Geometry {
        let stride = layout.iter().map(|format| bytes_of(*format)).sum::<u64>() as usize;
        if stride == 0 || vertices.is_empty() || !vertices.len().is_multiple_of(stride) {
            crate::refusal::geometry_vertices(producer, vertices.len(), stride);
        }
        let count = (vertices.len() / stride) as u32;
        let elements = indices.as_ref().map_or(count, |v| v.len() as u32);
        let indices = indices.map(|indices| {
            let Some(highest) = indices.iter().copied().max() else {
                crate::refusal::geometry_empty_indices(producer);
            };
            if highest >= count {
                crate::refusal::geometry_index(producer, highest, count);
            }
            // Triangle lists can address vertex 0xffff. Only strips reserve it for restart.
            let width = if highest <= u16::MAX as u32 { 2 } else { 4 };
            let mut bytes = vec![0; (indices.len() * width).next_multiple_of(4)];
            pack(&mut bytes, width, &indices);
            Mirror::of(width, bytes)
        });
        Geometry {
            scopes: KeySet::new(),
            layout: layout.to_vec(),
            vertices: Mirror::of(stride, vertices),
            indices,
            elements,
            arrival: None,
            reaches: RefCell::new(KeyMap::new()),
        }
    }

    pub fn remember(&mut self, which: usize, first: u32, count: u32) {
        if let Some(arrival) = &mut self.arrival {
            arrival[which].mark(first, first + count);
        }
    }

    /// The lowest and the highest vertex that `count` elements from `first` draw,
    /// before a base vertex is added. The range is inside the geometry.
    pub fn reach(&self, first: u32, count: u32) -> (u32, u32) {
        let Some(indices) = &self.indices else {
            return (first, (first + count).saturating_sub(1));
        };
        let mut reaches = self.reaches.borrow_mut();
        if let Some(&reach) = reaches.get((first, count)) {
            return reach;
        }
        let bytes = indices.bytes(first, first + count);
        let mut reach = (u32::MAX, 0);
        for word in bytes.chunks_exact(indices.stride()) {
            let index = unpack(word);
            reach = (reach.0.min(index), reach.1.max(index));
        }
        reaches.set((first, count), reach);
        reach
    }

    pub fn write_indices(&mut self, first: u32, values: &[u32]) -> u64 {
        let Some(m) = &mut self.indices else {
            crate::refusal::geometry_empty_indices("asset")
        };
        if u64::from(first) + values.len() as u64 > u64::from(self.elements) {
            crate::refusal::vertices_range("asset indices", values.len() * 4, first, self.elements);
        }
        let Some(&highest) = values.iter().max() else {
            return 0;
        };
        if highest >= self.vertices.len() {
            crate::refusal::geometry_index("asset", highest, self.vertices.len());
        }
        self.reaches.get_mut().clear();
        if m.stride() == 2 && highest > u16::MAX as u32 {
            let (words, _) = m.bytes(0, self.elements).as_chunks::<2>();
            let mut bytes: Vec<_> = words.iter().flat_map(|&[a, b]| [a, b, 0, 0]).collect();
            pack(&mut bytes[first as usize * 4..], 4, values);
            *m = Mirror::of(4, bytes);
            m.mark_all();
            return u64::from(self.elements) * 4;
        }
        // A partial write shares a four-byte word with either neighbour.
        let width = m.stride();
        let align = (4 / width) as u32;
        let start = first - first % align;
        let end = (first + values.len() as u32).next_multiple_of(align);
        m.write_run(start, end - start, |out| {
            pack(&mut out[(first - start) as usize * width..], width, values);
        })
    }
}

fn unpack(word: &[u8]) -> u32 {
    let mut bytes = [0; 4];
    bytes[..word.len()].copy_from_slice(word);
    u32::from_le_bytes(bytes)
}

fn pack(mut out: &mut [u8], width: usize, values: &[u32]) {
    for index in values {
        let (to, rest) = out.split_at_mut(width);
        to.copy_from_slice(&index.to_le_bytes()[..width]);
        out = rest;
    }
}

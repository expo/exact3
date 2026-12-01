//! One fixed script of what a rigid step is handed, and the digest of every
//! number in it: ordinals, exposure, patches, rounded coordinates, which
//! faces hold a body, extents, ranges of cells, reaches and reported changes.
use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_core::Entity;
use exact_game_rigid_source::{
    Accepted, Approach, Binding, Budget, Cells, Change, Fault, Feature, Heights, Part,
    PartGeometry, Patch, Reach, RigidHeights, RigidSource, RigidTiles, SourceMotion, TileEdits,
    TileWatch, Window,
};
use exact_game_tiles::{Cell, Layer, ONE_WAY, SOLID};

const OWNER: Entity = Entity {
    index: 9,
    generation: 4,
};

/// FNV-1a over the bytes of each word, least significant first.
struct Digest(u64);

impl Digest {
    fn word(&mut self, v: u64) {
        for byte in v.to_le_bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    }

    fn point(&mut self, p: [f32; 3]) {
        p.iter().for_each(|v| self.word(u64::from(v.to_bits())));
    }

    fn patch(&mut self, patch: Patch) {
        patch.words().iter().for_each(|w| self.word(*w));
    }

    fn window(&mut self, w: Window) {
        self.point([w.min.x, w.min.y, w.min.z]);
        self.point([w.max.x, w.max.y, w.max.z]);
    }

    fn part(&mut self, at: Part, g: &PartGeometry) {
        self.word(at.bits());
        self.word(u64::from(g.pieces()) << 8 | g.sided() as u64);
        for piece in 0..g.pieces() {
            (0..8)
                .filter_map(|i| g.vertex(piece, i))
                .for_each(|v| self.point(v));
            let features = (0..8).map(Feature::Vertex);
            let features = features
                .chain((0..12).map(Feature::Edge))
                .chain((0..6).map(Feature::Face));
            for feature in features.filter_map(|f| g.feature(piece, f)) {
                self.word(u64::from(feature.ordinal) << 1 | u64::from(feature.exposed));
            }
            (0..6)
                .filter_map(|f| g.patch(piece, f))
                .for_each(|p| self.patch(p));
            for across in (0..3).filter_map(|e| g.across(piece, e)) {
                self.word(across.part.bits());
                self.word(u64::from(across.piece) << 8 | u64::from(across.edge));
                self.patch(across.patch);
                self.point(across.ghost);
            }
        }
        for side in g.outline() {
            self.word(u64::from(side.ordinal) << 8 | u64::from(side.face));
            for corner in side.corners {
                self.word(u64::from(corner.ordinal) << 1 | u64::from(corner.exposed));
            }
            self.patch(side.patch);
            for end in side.ends.iter().chain(side.ghosts.iter().flatten()) {
                self.point([end[0], end[1], 0.]);
            }
            self.word(
                side.ghosts
                    .iter()
                    .fold(0, |bits, g| bits << 1 | u64::from(g.is_some())),
            );
        }
        self.window(g.bounds());
        // Which faces hold a body resting just under the part's top, one
        // coming down onto it, and one below it.
        let top = f64::from(g.bounds().max.y);
        let meets = [(-0.003, 0., true), (0.25, -0.5, false), (-0.5, 0., false)];
        for (above, descent, held) in meets {
            let approach = Approach {
                bottom: top + above,
                descent,
                held,
                slop: 0.005,
            };
            let holds = |bits, face| bits << 1 | u64::from(g.supports(face, approach));
            self.word((0..6).fold(0, holds));
        }
    }

    fn extent(&mut self, receipt: &impl Accepted) {
        let extent = receipt.extent();
        self.word(u64::from(extent.is_some()));
        extent.into_iter().for_each(|w| self.window(w));
    }

    fn cells(&mut self, cells: Cells) {
        for v in cells.first.iter().chain(&cells.last) {
            self.word(*v as u32 as u64);
        }
    }

    fn change(&mut self, change: &Change) {
        self.word(change.part.bits());
        for state in [&change.old, &change.new] {
            self.word(u64::from(state.is_some()));
            if let Some(g) = state {
                self.part(change.part, g);
            }
        }
    }
}

fn binding() -> Binding {
    Binding {
        collider: OWNER,
        root: None,
        on: 1,
        touches: !0,
        friction: 0.5,
        restitution: 0.,
    }
}

fn window(min: [f32; 3], max: [f32; 3]) -> Window {
    Window {
        min: Vec3::new(min[0], min[1], min[2]),
        max: Vec3::new(max[0], max[1], max[2]),
    }
}

fn source<'a>(layer: &'a Layer, edits: &'a TileEdits, watch: &'a TileWatch) -> RigidTiles<'a> {
    RigidTiles {
        layer,
        edits,
        watch,
        binding: binding(),
        motion: SourceMotion::Fixed,
    }
}

fn tiles(d: &mut Digest, faults: &[Fault]) {
    let budget = || Budget::new(1 << 40, 1 << 40).seeded(faults);
    let (mut layer, mut state) = (Layer::default(), 0x9e37_79b9_7f4a_7c15u64);
    for cell in (-5..5).flat_map(|x| (-5..5).map(move |y| [x, y])) {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        let flags = [SOLID, SOLID, SOLID, ONE_WAY, 0, 0, 0][(state % 7) as usize];
        layer.set(cell, Cell { tile: 1, flags });
    }
    for far in [[16_777_214, 5], [-16_777_215, -3], [16_777_213, 5]] {
        layer.set(
            far,
            Cell {
                tile: 1,
                flags: SOLID,
            },
        );
    }
    let (mut edits, mut watch) = (TileEdits::of(&layer), TileWatch::default());
    watch.observe(OWNER, &layer, &mut edits).unwrap();
    let mut seen = None;
    source(&layer, &edits, &watch)
        .revise(&mut seen, &mut budget(), &mut |_| {})
        .unwrap();
    let windows = [
        window([-5.5, -5.5, 0.], [5.5, 5.5, 0.]),
        window([1., -2., -3.], [2., 0.25, 3.]),
        window([16_777_212.5, 4.5, 0.], [16_777_216., 6., 0.]),
        window([-16_777_216., -4., 0.], [-16_777_214., -2.5, 0.]),
    ];
    let receipt = seen.as_ref().unwrap();
    d.extent(receipt);
    let ranges: Vec<Cells> = windows.iter().map(|w| receipt.cells(*w).unwrap()).collect();
    ranges.iter().for_each(|r| d.cells(*r));
    receipt
        .list(&ranges, &mut budget(), &mut |at, g| d.part(at, &g))
        .unwrap();
    for cell in [[0, 0], [-2, 3], [4, -4], [16_777_214, 5]] {
        let was = layer.get(cell);
        let flags = if was.flags == 0 { SOLID } else { 0 };
        layer.set(cell, Cell { tile: 1, flags });
    }
    watch.observe(OWNER, &layer, &mut edits).unwrap();
    source(&layer, &edits, &watch)
        .revise(&mut seen, &mut budget(), &mut |c| d.change(&c))
        .unwrap();
    d.extent(seen.as_ref().unwrap());
}

fn heights(d: &mut Digest, faults: &[Fault]) {
    let budget = || Budget::new(1 << 40, 1 << 40).seeded(faults);
    let grids = [
        (Vec3::new(0.3, 0., -0.2), 0.1, [6, 5]),
        (Vec3::new(1_000_000.25, 0., -65_536.5), 0.25, [3, 3]),
    ];
    for (origin, spacing, cells) in grids {
        let height = |[x, z]: [i32; 2]| ((x * 37 + z * 17).rem_euclid(11) / 4) as f32 * 0.125;
        let mut heights = Heights::read(origin, spacing, [0, 0], cells, height);
        let mut seen = None;
        for pass in 0..2 {
            let source = RigidHeights {
                heights: &heights,
                binding: binding(),
                motion: SourceMotion::Fixed,
            };
            source
                .revise(&mut seen, &mut budget(), &mut |c| d.change(&c))
                .unwrap();
            d.extent(seen.as_ref().unwrap());
            if pass == 0 {
                assert!(heights.set([2, 2], height([2, 2]) + 0.7));
            }
        }
        let receipt = seen.as_ref().unwrap();
        let (o, far) = (origin, origin + Vec3::new(1., 0., 1.) * spacing * 7.);
        let windows = [
            window([o.x, -9., o.z], [far.x, 9., far.z]),
            window(
                [o.x + spacing * 2., 0., o.z + spacing],
                [o.x + spacing * 2., 0., o.z + spacing * 3.],
            ),
        ];
        let ranges: Vec<Cells> = windows.iter().map(|w| receipt.cells(*w).unwrap()).collect();
        ranges.iter().for_each(|r| d.cells(*r));
        receipt
            .list(&ranges, &mut budget(), &mut |at, g| d.part(at, &g))
            .unwrap();
    }
}

fn motion(d: &mut Digest) {
    // An eighth of a turn about Z, and a third of one about the diagonal.
    let turn = |x: f32, y: f32, z: f32, w: f32| Quat { x, y, z, w };
    let previous = Pose {
        translation: Vec3::new(1.5, -2.25, 0.5),
        rotation: turn(0., 0., 0.382_683_43, 0.923_879_5),
        ..Pose::IDENTITY
    };
    let current = Pose {
        translation: Vec3::new(-3.1, 4.7, 0.5),
        rotation: turn(0.5, 0.5, 0.5, 0.5),
        ..Pose::IDENTITY
    };
    let body = window([10.1, -0.3, 0.7], [10.9, 0.45, 1.3]);
    let motions = [
        SourceMotion::Fixed,
        SourceMotion::Advance { previous, current },
        SourceMotion::Jump {
            previous: Some(previous),
            current,
        },
        SourceMotion::Jump {
            previous: None,
            current,
        },
    ];
    for motion in motions {
        match motion.reach(OWNER, body).unwrap() {
            Reach::Path(reach) => d.window(reach),
            Reach::Ends { old, new } => old.into_iter().chain([new]).for_each(|w| d.window(w)),
        }
        let lowest = [[10.5, 0.2, 1.], [10.25, -0.1, 1.]];
        let approach = motion.approach(lowest, false, 0.005).unwrap();
        d.word(approach.bottom.to_bits());
        d.word(approach.descent.to_bits());
    }
}

/// The digest of the script, with behaviours broken on purpose or none.
pub fn digest(faults: &[Fault]) -> u64 {
    let mut d = Digest(0xcbf2_9ce4_8422_2325);
    tiles(&mut d, faults);
    heights(&mut d, faults);
    motion(&mut d);
    d.0
}

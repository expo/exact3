//! A tile layer with its saved record and one process's watch, as the tile
//! tests build them.
use exact_game_core::{data, math::Vec3, Entity};
use exact_game_rigid_source::{
    Accepted, Binding, Budget, Cells, Change, Fault, Part, PartGeometry, RigidSource, RigidTiles,
    SourceError, SourceMotion, TileEdits, TileReceipt, TileWatch, Window,
};
use exact_game_tiles::{Cell, Layer, Rect, ONE_WAY, SOLID};

pub const STONE: Cell = Cell {
    tile: 1,
    flags: SOLID,
};
pub const PLANK: Cell = Cell {
    tile: 2,
    flags: ONE_WAY,
};
pub const OWNER: Entity = Entity {
    index: 3,
    generation: 1,
};

/// Says which condition did not hold, and gives up.
macro_rules! ensure {
    ($held:expr) => {{
        let held: bool = $held;
        if !held {
            eprintln!("not held: {}", stringify!($held));
            return false;
        }
    }};
}

pub fn binding(collider: Entity) -> Binding {
    Binding {
        collider,
        root: None,
        on: 1,
        touches: !0,
        friction: 0.5,
        restitution: 0.,
    }
}

pub fn ample(faults: &[Fault]) -> Budget {
    Budget::new(1 << 40, 1 << 40).seeded(faults)
}

/// A layer, its saved record and the watch of one process.
pub struct Bed {
    pub layer: Layer,
    pub edits: TileEdits,
    pub watch: TileWatch,
}

impl Bed {
    pub fn new(layer: Layer) -> Bed {
        let edits = TileEdits::of(&layer);
        let mut bed = Bed {
            layer,
            edits,
            watch: TileWatch::default(),
        };
        bed.observe();
        bed
    }

    pub fn observe(&mut self) {
        self.watch
            .observe(OWNER, &self.layer, &mut self.edits)
            .unwrap();
    }

    pub fn set(&mut self, cell: [i32; 2], to: Cell) {
        self.layer.set(cell, to);
        self.observe();
    }

    /// The bed a process that loads its save has.
    pub fn loaded(&self) -> Bed {
        let mut bed = Bed {
            layer: data::decode(&data::encode(&self.layer)).unwrap(),
            edits: data::decode(&data::encode(&self.edits)).unwrap(),
            watch: TileWatch::default(),
        };
        bed.observe();
        bed
    }

    pub fn source(&self, owner: Entity) -> RigidTiles<'_> {
        RigidTiles {
            layer: &self.layer,
            edits: &self.edits,
            watch: &self.watch,
            binding: binding(owner),
            motion: SourceMotion::Fixed,
        }
    }

    pub fn revise(
        &self,
        seen: &mut Option<TileReceipt>,
        budget: &mut Budget,
    ) -> Result<(bool, Vec<Change>), SourceError> {
        let mut changes = Vec::new();
        let known = self
            .source(OWNER)
            .revise(seen, budget, &mut |c| changes.push(c))?;
        Ok((known, changes))
    }

    pub fn accepted(&self, faults: &[Fault]) -> TileReceipt {
        let mut seen = None;
        self.revise(&mut seen, &mut ample(faults)).unwrap();
        seen.unwrap()
    }
}

pub fn floor(columns: i32, rows: i32) -> Layer {
    let mut layer = Layer::default();
    layer.fill(
        Rect {
            min: [0, 0],
            max: [columns, rows],
        },
        STONE,
    );
    layer
}

pub fn window(x: [f32; 2], y: [f32; 2]) -> Window {
    Window {
        min: Vec3::new(x[0], y[0], 0.),
        max: Vec3::new(x[1], y[1], 0.),
    }
}

pub fn listed(
    receipt: &TileReceipt,
    windows: &[Window],
    budget: &mut Budget,
) -> Vec<(Part, PartGeometry)> {
    let ranges: Vec<Cells> = windows.iter().map(|w| receipt.cells(*w).unwrap()).collect();
    let mut parts = Vec::new();
    receipt
        .list(&ranges, budget, &mut |part, g| parts.push((part, g)))
        .unwrap();
    parts
}

pub fn part(receipt: &TileReceipt, cell: [i32; 2], faults: &[Fault]) -> Option<PartGeometry> {
    receipt.part(Part::cell(cell), &mut ample(faults)).unwrap()
}

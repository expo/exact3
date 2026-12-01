struct Scene;
impl Game for Scene {
    type Args = ();
    fn registration() -> Registration {
        sources::register(Registration::new())
    }
    fn setup(w: &mut World, _: &()) {
        initialize(w, Some(limits()));
    }
    fn tick(_: &mut World, _: &Input, _: &()) {}
}
pub(super) fn sim() -> Sim {
    Sim::new::<Scene>((), 0, Identity::default()).unwrap()
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Law {
    Depth,
    Crossing,
    Seam,
    Removed,
    Untouched,
    Refused,
    Plain,
    Advance,
    Jump,
    Section,
    HeightEdit,
    Fold,
    FromBelow,
}
#[derive(Clone, Debug)]
struct Draw {
    law: Law,
    shape: u8,
    tiles: Vec<(i32, u8)>,
    levels: Vec<f32>,
    speed: f32,
    offset: i32,
    first_sample: [i32; 2],
    ridge: f32,
}
impl Draw {
    fn new(law: Law, mut draw: impl FnMut() -> u32) -> Self {
        let len = 4 + (draw() % 4) as i32;
        let mut tiles = vec![
            (0, SOLID),
            (1, if law == Law::Seam { ONE_WAY } else { SOLID }),
            (2, SOLID),
        ];
        for x in 3..len {
            match draw() % 3 {
                0 => (),
                v => tiles.push((x, if v == 1 { SOLID } else { ONE_WAY })),
            }
        }
        let levels = (0..=len)
            .map(|x| {
                if law == Law::Fold {
                    [0., 0.25, 0., 0.5][x as usize % 4]
                } else if x <= 3 {
                    0.
                } else {
                    (draw() % 4) as f32 * 0.25
                }
            })
            .collect();
        if law == Law::FromBelow {
            tiles[0].1 = ONE_WAY;
        }
        Self {
            law,
            shape: (draw() % 3) as u8,
            tiles,
            levels,
            speed: 2. + (draw() % 4) as f32,
            offset: 0,
            first_sample: [0, 0],
            ridge: if law == Law::Fold {
                (1 + draw() % 3) as f32 / 8.
            } else {
                0.
            },
        }
    }
    fn height(&self, x: usize, z: usize) -> f32 {
        self.levels[x] + if z == 1 && x % 2 == 1 { self.ridge } else { 0. }
    }
    fn mesh(&self) -> (Vec<Vec3>, Vec<[u32; 3]>) {
        let vertices = (0..self.levels.len())
            .flat_map(|x| {
                (0..3).map(move |z| {
                    Vec3::new(
                        self.offset as f32 + x as f32,
                        self.height(x, z),
                        z as f32 - 1.,
                    )
                })
            })
            .collect();
        let triangles = (0..self.levels.len() as u32 - 1)
            .flat_map(|x| {
                (0..2).flat_map(move |z| {
                    let i = 3 * x + z;
                    [[i, i + 1, i + 4], [i, i + 4, i + 3]]
                })
            })
            .collect();
        (vertices, triangles)
    }
    fn shape(&self) -> (Shape, f32) {
        match self.shape {
            0 => (block(0.2, 0.2), 0.2),
            1 => (circle(0.2), 0.2),
            _ => (
                Shape::Capsule {
                    radius: 0.15,
                    half_height: 0.15,
                },
                0.3,
            ),
        }
    }
}
struct Floor {
    layer: Layer,
    edits: src::TileEdits,
    watch: src::TileWatch,
    heights: src::Heights,
    owner: Entity,
}
impl Floor {
    fn new(d: &Draw, owner: Entity) -> Self {
        let mut layer = Layer::default();
        for &(x, flags) in &d.tiles {
            layer.set([d.offset + x, 0], Cell { tile: 1, flags });
        }
        let mut edits = src::TileEdits::of(&layer);
        let mut watch = src::TileWatch::default();
        watch.observe(owner, &layer, &mut edits).unwrap();
        let [first_x, first_z] = d.first_sample;
        let heights = src::Heights::read(
            Vec3::new((d.offset - first_x) as f32, 0., (-1 - first_z) as f32),
            1.,
            d.first_sample,
            [first_x + d.levels.len() as i32 - 1, first_z + 2],
            |[x, z]| d.height((x - first_x) as usize, (z - first_z) as usize),
        );
        Self {
            layer,
            edits,
            watch,
            heights,
            owner,
        }
    }
    fn step(
        &mut self,
        w: &mut World,
        field: bool,
        motion: src::SourceMotion,
        budget: &mut src::Budget,
    ) -> Result<StepReport, src::Refusal> {
        let binding = src::Binding {
            collider: self.owner,
            root: (!matches!(motion, src::SourceMotion::Fixed)).then_some(self.owner),
            on: 1,
            touches: !0,
            friction: 0.,
            restitution: 0.,
        };
        self.bound_step(w, field, binding, motion, budget)
    }
    fn bound_step(
        &mut self,
        w: &mut World,
        field: bool,
        binding: src::Binding,
        motion: src::SourceMotion,
        budget: &mut src::Budget,
    ) -> Result<StepReport, src::Refusal> {
        sources::step(w, &mut [self.input(field, binding, motion)], budget)
    }
    fn input(
        &mut self,
        field: bool,
        binding: src::Binding,
        motion: src::SourceMotion,
    ) -> src::Input<'_> {
        if field {
            src::Input::Heights {
                binding,
                motion,
                heights: &mut self.heights,
            }
        } else {
            src::Input::Tiles {
                binding,
                motion,
                layer: &self.layer,
                edits: &mut self.edits,
                watch: &self.watch,
            }
        }
    }
}
const DEPTH: f32 = 0.012;
pub(super) fn ample() -> src::Budget {
    src::Budget::new(1 << 24, 1 << 28)
}

//! The generation that owns a patch also owns its slot in the saved manifolds.
use super::*;
use exact_game_core::{Data, Registration};
use rigid::{Accepted, HeightReceipt, Part, PartGeometry, TileReceipt, Window};

#[derive(Clone, PartialEq, Data)]
#[data(name = "exact.physics.obstacle_receipt")]
pub enum Receipt {
    #[data(tag = 0)]
    Tiles { receipt: TileReceipt },
    #[data(tag = 1)]
    Heights { receipt: HeightReceipt },
}
impl Accepted for Receipt {
    fn extent(&self) -> Option<Window> {
        match self {
            Self::Tiles { receipt } => receipt.extent(),
            Self::Heights { receipt } => receipt.extent(),
        }
    }
    fn owner(&self) -> Entity {
        match self {
            Self::Tiles { receipt } => receipt.owner(),
            Self::Heights { receipt } => receipt.owner(),
        }
    }
    fn planar(&self) -> Result<(), SourceError> {
        match self {
            Self::Tiles { receipt } => receipt.planar(),
            Self::Heights { receipt } => receipt.planar(),
        }
    }
    fn cells(&self, w: Window) -> Result<rigid::Cells, SourceError> {
        match self {
            Self::Tiles { receipt } => receipt.cells(w),
            Self::Heights { receipt } => receipt.cells(w),
        }
    }
    fn list(
        &self,
        ranges: &[rigid::Cells],
        b: &mut Budget,
        f: &mut dyn FnMut(Part, PartGeometry),
    ) -> Result<(), SourceError> {
        match self {
            Self::Tiles { receipt } => receipt.list(ranges, b, f),
            Self::Heights { receipt } => receipt.list(ranges, b, f),
        }
    }
    fn part(&self, p: Part, b: &mut Budget) -> Result<Option<PartGeometry>, SourceError> {
        match self {
            Self::Tiles { receipt } => receipt.part(p, b),
            Self::Heights { receipt } => receipt.part(p, b),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Data)]
#[data(name = "exact.physics.obstacle_binding")]
pub struct LastBinding {
    pub collider: Entity,
    pub root: Option<Entity>,
    pub on: u32,
    pub touches: u32,
    pub friction: f32,
    pub restitution: f32,
}
impl From<Binding> for LastBinding {
    fn from(
        Binding {
            collider,
            root,
            on,
            touches,
            friction,
            restitution,
        }: Binding,
    ) -> Self {
        Self {
            collider,
            root,
            on,
            touches,
            friction,
            restitution,
        }
    }
}
#[derive(Clone, PartialEq)]
pub struct Kept<R = Receipt> {
    pub receipt: R,
    pub binding: LastBinding,
    pub motion: SourceMotion,
    pub slots: Slots,
}
use exact_game_data::{Cursor, DecodeError, Reader, Record, Shape, Writer};
const fn field<T: Data>(tag: u32, name: &'static str) -> exact_game_data::Slot {
    exact_game_data::Slot {
        tag,
        name,
        shape: T::shape,
        skip: exact_game_data::skip::<T>,
        default: None,
    }
}
impl<R: Data> Kept<R> {
    const ID: u64 = exact_game_data::fnv1a(b"exact.physics.obstacle");
    const FIELDS: &'static [exact_game_data::Slot] = &[
        field::<R>(0, "receipt"),
        field::<LastBinding>(1, "binding"),
        field::<SourceMotion>(2, "motion"),
        field::<Slots>(3, "slots"),
    ];
}
impl<R: Data> Data for Kept<R> {
    fn shape() -> Shape {
        Shape::Record(Record {
            id: Self::ID,
            name: exact_game_data::shown("exact.physics.obstacle"),
            fields: exact_game_data::fields(Self::FIELDS),
        })
    }
    fn encode(&self, w: &mut Writer) {
        self.receipt.encode(w);
        self.binding.encode(w);
        self.motion.encode(w);
        self.slots.encode(w);
    }
    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        let mut c = Cursor::default();
        c.plan(r, Self::ID, Self::FIELDS)?;
        let value = Self {
            receipt: c.field(r)?,
            binding: c.field(r)?,
            motion: c.field(r)?,
            slots: c.field(r)?,
        };
        c.finish(r);
        Ok(value)
    }
}
#[derive(Clone, PartialEq)]
struct Ordered<R>(Vec<Kept<R>>);
impl<R> Default for Ordered<R> {
    fn default() -> Self {
        Self(Vec::new())
    }
}
impl<R: Accepted> Data for Ordered<R> {
    fn shape() -> Shape {
        Vec::<Kept<R>>::shape()
    }
    fn encode(&self, w: &mut Writer) {
        self.0.encode(w);
    }
    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        let at = r.position();
        let entries = Vec::<Kept<R>>::decode(r)?;
        let mut previous = None;
        for s in &entries {
            let owner = s.binding.collider;
            if previous.is_some_and(|p| p >= owner)
                || owner != s.receipt.owner()
                || s.motion.check(owner).is_err()
                || !s.slots.valid(owner)
            {
                return Err(DecodeError::Invalid {
                    at,
                    what: "invalid saved obstacle index",
                });
            }
            previous = Some(owner);
        }
        Ok(Self(entries))
    }
}
impl<R: Accepted> exact_game_data::SavedField for Ordered<R> {
    const INLINE: bool = false;
}

pub trait Records<R>: exact_game_core::Resource {
    fn new(rows: Vec<Kept<R>>) -> Self;
    fn entries(&self) -> &[Kept<R>];
    fn register(r: Registration) -> Registration;
}
macro_rules! records {
    ($module:ident,$ty:ident,$kind:ty,$wire:literal) => {
        mod $module {
            use super::*;
            #[derive(Clone, Default, PartialEq, Data)]
            #[data(name=$wire)]
            pub struct $ty {
                sources: Ordered<$kind>,
            }
            exact_game_core::components! { resources:[$ty], }
            impl Records<$kind> for $ty {
                fn new(rows: Vec<Kept<$kind>>) -> Self {
                    Self {
                        sources: Ordered(rows),
                    }
                }
                fn entries(&self) -> &[Kept<$kind>] {
                    &self.sources.0
                }
                fn register(r: Registration) -> Registration {
                    r.list(list())
                }
            }
            impl $ty {
                pub fn receipt(&self, owner: Entity) -> Option<&$kind> {
                    self.entries()
                        .binary_search_by_key(&owner, |s| s.binding.collider)
                        .ok()
                        .map(|i| &self.entries()[i].receipt)
                }
                pub fn iter(&self) -> impl Iterator<Item = &Kept<$kind>> {
                    self.entries().iter()
                }
            }
        }
        pub use $module::$ty;
    };
}
records!(mixed, Obstacles, Receipt, "exact.physics.obstacles");
records!(
    tile,
    TileObstacles,
    TileReceipt,
    "exact.physics.tile_obstacles"
);
records!(
    height,
    HeightObstacles,
    HeightReceipt,
    "exact.physics.height_obstacles"
);

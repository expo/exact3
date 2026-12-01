//! Vectors, a rotation and a pose, as plain records of `f32`.

use crate::{sin_cos, sqrt, Lerp};
use exact_game_data::{
    About, Data, DecodeError, Field, Fields, Form, Reader, Record, SavedField, Shape, Told, Writer,
};
use std::ops::{Add, AddAssign, Div, Mul, MulAssign, Neg, Sub, SubAssign};

// Mask the result after dividing so invalid lengths need no control-flow edge.
#[inline]
fn direction_mask(length: f32) -> u32 {
    // Positive finite values occupy the unsigned bit range 1..+infinity.
    0u32.wrapping_sub((length.to_bits().wrapping_sub(1) < f32::INFINITY.to_bits() - 1) as u32)
}

/// Declares a record of same-typed fields with its canonical encoding, in field order.
macro_rules! record {
    ($(#[$doc:meta])* $name:ident { $($field:ident),+ }: $of:ty) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq)]
        #[repr(C)]
        pub struct $name {
            $(pub $field: $of),+
        }

        impl Data for $name {
            #[inline]
            fn encode(&self, w: &mut Writer) {
                $(self.$field.encode(w);)+
            }
            #[inline]
            fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
                Ok(Self { $($field: Data::decode(r)?),+ })
            }
            fn shape() -> Shape {
                let names = [$(stringify!($field)),+];
                let field = |(tag, name)| Field { tag: tag as u32, name, shape: <$of>::shape(), default: None };
                Shape::Record(Record {
                    id: exact_game_data::fnv1a(stringify!($name).as_bytes()),
                    name: stringify!($name),
                    fields: names.into_iter().enumerate().map(field).collect(),
                })
            }
            /// Written by position: `(1, 2, 0)`.
            fn about() -> About {
                About::Record(stringify!($name), Fields { form: Form::Positional, fields: &[], marked: &exact_game_data::DESCRIBED })
            }
        }

        impl SavedField for $name {
            const INLINE: bool = true;
        }
    };
}

/// Declares componentwise arithmetic and the products of a vector.
macro_rules! vector {
    ($name:ident { $($field:ident),+ }) => {
        impl $name {
            #[inline]
            pub const fn new($($field: f32),+) -> Self {
                Self { $($field),+ }
            }
            #[inline]
            pub const fn splat(v: f32) -> Self {
                Self { $($field: v),+ }
            }
            #[inline]
            pub fn dot(self, other: Self) -> f32 {
                0.0 $(+ self.$field * other.$field)+
            }
            #[inline]
            pub fn length_squared(self) -> f32 {
                self.dot(self)
            }
            #[inline]
            pub fn length(self) -> f32 {
                sqrt(self.length_squared())
            }
            /// The vector at length one, or zero when it has no direction.
            #[inline]
            pub fn normalize_or_zero(self) -> Self {
                let length = self.length();
                let mask = direction_mask(length);
                Self { $($field: f32::from_bits((self.$field / length).to_bits() & mask)),+ }
            }
            pub const ZERO: Self = Self::splat(0.0);
            pub const ONE: Self = Self::splat(1.0);
        }
        impl Add for $name {
            type Output = Self;
            #[inline]
            fn add(self, o: Self) -> Self {
                Self { $($field: self.$field + o.$field),+ }
            }
        }
        impl Sub for $name {
            type Output = Self;
            #[inline]
            fn sub(self, o: Self) -> Self {
                Self { $($field: self.$field - o.$field),+ }
            }
        }
        impl Mul<f32> for $name {
            type Output = Self;
            #[inline]
            fn mul(self, s: f32) -> Self {
                Self { $($field: self.$field * s),+ }
            }
        }
        impl Mul for $name {
            type Output = Self;
            #[inline]
            fn mul(self, o: Self) -> Self {
                Self { $($field: self.$field * o.$field),+ }
            }
        }
        impl Div<f32> for $name {
            type Output = Self;
            #[inline]
            fn div(self, s: f32) -> Self {
                Self { $($field: self.$field / s),+ }
            }
        }
        impl Neg for $name {
            type Output = Self;
            #[inline]
            fn neg(self) -> Self {
                Self { $($field: -self.$field),+ }
            }
        }
        impl AddAssign for $name {
            #[inline]
            fn add_assign(&mut self, o: Self) {
                *self = *self + o;
            }
        }
        impl SubAssign for $name {
            #[inline]
            fn sub_assign(&mut self, o: Self) {
                *self = *self - o;
            }
        }
        impl MulAssign<f32> for $name {
            #[inline]
            fn mul_assign(&mut self, s: f32) {
                *self = *self * s;
            }
        }
        impl Lerp for $name {
            #[inline]
            fn lerp(self, to: Self, t: f32) -> Self {
                Self { $($field: self.$field.lerp(to.$field, t)),+ }
            }
        }
    };
}

record! {
    /// A vector in the plane.
    Vec2 { x, y }: f32
}
vector!(Vec2 { x, y });

record! {
    /// A vector in space.
    Vec3 { x, y, z }: f32
}
vector!(Vec3 { x, y, z });

impl Vec2 {
    pub const X: Self = Self::new(1.0, 0.0);
    pub const Y: Self = Self::new(0.0, 1.0);

    /// The vector turned counterclockwise by an angle in radians.
    pub fn rotate(self, angle: f32) -> Self {
        let (s, c) = sin_cos(angle);
        Self::new(self.x * c - self.y * s, self.x * s + self.y * c)
    }
}

impl Vec3 {
    pub const X: Self = Self::new(1.0, 0.0, 0.0);
    pub const Y: Self = Self::new(0.0, 1.0, 0.0);
    pub const Z: Self = Self::new(0.0, 0.0, 1.0);

    #[inline]
    pub fn cross(self, o: Self) -> Self {
        Self::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
}

record! {
    /// A rotation, as a unit quaternion.
    Quat { x, y, z, w }: f32
}

// Bit offsets from 1.0 of 1 / sqrt(square), rounded after each operation.
#[inline(always)]
fn near_unit_scale(square: f32) -> Option<f32> {
    const ONE: u32 = 1.0f32.to_bits();
    const OFFSETS: [i8; 16] = [2, 2, 2, 2, 1, 1, 1, 1, 0, 0, -2, -2, -4, -4, -6, -6];
    let index = square.to_bits().wrapping_sub(ONE - 8) as usize;
    OFFSETS
        .get(index)
        .map(|&offset| f32::from_bits(ONE.wrapping_add_signed(i32::from(offset))))
}

#[cfg(test)]
#[test]
fn every_near_unit_scale_matches_the_two_rounded_operations() {
    let one = 1.0f32.to_bits();
    let law = |lookup: fn(f32) -> Option<f32>| {
        for bits in one - 9..=one + 8 {
            let square = f32::from_bits(bits);
            let expected = (one - 8..one + 8)
                .contains(&bits)
                .then(|| (1.0 / libm::sqrtf(square)).to_bits());
            if lookup(square).map(f32::to_bits) != expected {
                return Err(bits);
            }
        }
        Ok(())
    };
    assert_eq!(law(near_unit_scale), Ok(()));
    #[cfg(debug_assertions)]
    assert_eq!(
        law(|square| near_unit_scale(square).map(|_| 1.0)),
        Err(one - 8)
    );
}

impl Quat {
    pub const IDENTITY: Self = Self {
        x: 0.0,
        y: 0.0,
        z: 0.0,
        w: 1.0,
    };

    /// The rotation by an angle in radians about an axis of length one.
    pub fn from_axis_angle(axis: Vec3, angle: f32) -> Self {
        let (s, c) = sin_cos(angle * 0.5);
        Self {
            x: axis.x * s,
            y: axis.y * s,
            z: axis.z * s,
            w: c,
        }
    }

    #[inline]
    pub fn length(self) -> f32 {
        sqrt(self.x * self.x + self.y * self.y + self.z * self.z + self.w * self.w)
    }

    /// Largest difference from one in squared length that a pose keeps.
    pub const UNIT_BAND: f32 = 1e-5;

    /// Smallest squared length admitted as a rotation. Smaller squares give the identity.
    pub const MIN_UNIT_SQUARED: f32 = f32::MIN_POSITIVE;

    #[inline]
    fn keeps_length(squared: f32) -> bool {
        (squared - 1.0).abs() <= Self::UNIT_BAND
    }

    /// The rotation as a pose admits it: itself when its squared length is within
    /// [`Self::UNIT_BAND`] of one, at length one otherwise, and the identity when it has no length.
    pub fn unit(self) -> Self {
        let squared = self.dot(self);
        match Self::keeps_length(squared) {
            true => self,
            false if squared < Self::MIN_UNIT_SQUARED => Self::IDENTITY,
            false => self.normalize(),
        }
    }

    /// The rotation at length one. The identity when it has no length.
    #[inline(always)]
    pub fn normalize(self) -> Self {
        let squared = self.dot(self);
        if cfg!(target_arch = "wasm32") {
            if let Some(k) = near_unit_scale(squared) {
                return Self {
                    x: self.x * k,
                    y: self.y * k,
                    z: self.z * k,
                    w: self.w * k,
                };
            }
        }
        let length = sqrt(squared);
        let k = 1.0 / length;
        let mask = direction_mask(length);
        Self {
            x: f32::from_bits((self.x * k).to_bits() & mask),
            y: f32::from_bits((self.y * k).to_bits() & mask),
            z: f32::from_bits((self.z * k).to_bits() & mask),
            w: f32::from_bits(((self.w * k).to_bits() & mask) | (1.0f32.to_bits() & !mask)),
        }
    }

    /// The rotation that undoes this one, for a unit quaternion.
    #[inline]
    pub fn inverse(self) -> Self {
        Self {
            x: -self.x,
            y: -self.y,
            z: -self.z,
            w: self.w,
        }
    }

    /// The vector turned by this rotation.
    #[inline]
    pub fn rotate(self, v: Vec3) -> Vec3 {
        let q = Vec3::new(self.x, self.y, self.z);
        let t = q.cross(v) * 2.0;
        v + t * self.w + q.cross(t)
    }

    /// The cosine of half the turn between two unit rotations, signed by which of
    /// the two quaternions of `o` is nearer.
    #[inline(always)]
    pub fn dot(self, o: Self) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z + self.w * o.w
    }

    /// The rotation that takes the axes to `x`, `y` and `z`, which are of length
    /// one, at right angles and right-handed.
    pub fn from_columns(x: Vec3, y: Vec3, z: Vec3) -> Self {
        let q = |x, y, z, w| Self { x, y, z, w };
        let trace = x.x + y.y + z.z;
        let quat = if trace > 0.0 {
            let s = sqrt(trace + 1.0) * 2.0;
            q((y.z - z.y) / s, (z.x - x.z) / s, (x.y - y.x) / s, 0.25 * s)
        } else if x.x > y.y && x.x > z.z {
            let s = sqrt(1.0 + x.x - y.y - z.z) * 2.0;
            q(0.25 * s, (y.x + x.y) / s, (z.x + x.z) / s, (y.z - z.y) / s)
        } else if y.y > z.z {
            let s = sqrt(1.0 + y.y - x.x - z.z) * 2.0;
            q((y.x + x.y) / s, 0.25 * s, (z.y + y.z) / s, (z.x - x.z) / s)
        } else {
            let s = sqrt(1.0 + z.z - x.x - y.y) * 2.0;
            q((z.x + x.z) / s, (z.y + y.z) / s, 0.25 * s, (x.y - y.x) / s)
        };
        quat.normalize()
    }
}

impl Mul for Quat {
    type Output = Self;
    /// The rotation that applies `o`, then `self`.
    #[inline(always)]
    fn mul(self, o: Self) -> Self {
        Self {
            x: self.w * o.x + self.x * o.w + self.y * o.z - self.z * o.y,
            y: self.w * o.y - self.x * o.z + self.y * o.w + self.z * o.x,
            z: self.w * o.z + self.x * o.y - self.y * o.x + self.z * o.w,
            w: self.w * o.w - self.x * o.x - self.y * o.y - self.z * o.z,
        }
    }
}

impl Quat {
    /// Mixed componentwise toward `to`, or toward `-to` (the same rotation) when
    /// `nearer` and that is the nearer of the two, and brought back to length one.
    fn mix(self, to: Self, t: f32, nearer: bool) -> Self {
        let sign = if nearer && self.dot(to) < 0.0 {
            -1.0
        } else {
            1.0
        };
        Self {
            x: self.x.lerp(to.x * sign, t),
            y: self.y.lerp(to.y * sign, t),
            z: self.z.lerp(to.z * sign, t),
            w: self.w.lerp(to.w * sign, t),
        }
        .normalize()
    }
}

impl Lerp for Quat {
    /// The short way round, mixed componentwise and brought back to length one.
    fn lerp(self, to: Self, t: f32) -> Self {
        self.mix(to, t, true)
    }
}

/// Where something is: a translation, a rotation and a scale, in 40 bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
#[repr(C)]
pub struct Pose {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Pose {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    /// Whether a byte copier can skip root admission. Exceptional arithmetic
    /// and signed zeros go through the composition itself.
    #[inline]
    pub fn admission_keeps_bits(self) -> bool {
        let t = self.translation;
        self.keeps_root_rotation()
            & (t.x.to_bits() != (-0.0f32).to_bits())
            & (t.y.to_bits() != (-0.0f32).to_bits())
            & (t.z.to_bits() != (-0.0f32).to_bits())
    }

    /// Whether composing with the identity only adds zero to the translation.
    #[inline]
    fn keeps_root_rotation(self) -> bool {
        let (t, q, s) = (self.translation, self.rotation, self.scale);
        let ordinary_zero = |f: f32| f.to_bits() != (-0.0f32).to_bits();
        t.x.is_finite()
            & t.y.is_finite()
            & t.z.is_finite()
            & ordinary_zero(q.x)
            & ordinary_zero(q.y)
            & ordinary_zero(q.z)
            & ordinary_zero(q.w)
            & s.x.is_finite()
            & s.y.is_finite()
            & s.z.is_finite()
            & Quat::keeps_length(q.dot(q))
    }

    /// The world pose of this transform at the root of a hierarchy.
    #[inline]
    pub fn admitted(self) -> Pose {
        if self.keeps_root_rotation() {
            return Pose {
                translation: self.translation + Vec3::ZERO,
                ..self
            };
        }
        Pose::IDENTITY.compose(Pose {
            rotation: self.rotation.unit(),
            ..self
        })
    }

    /// A point of this pose's space, in its parent's.
    #[inline]
    pub fn transform(self, point: Vec3) -> Vec3 {
        self.rotation.rotate(point * self.scale) + self.translation
    }

    /// The pose of a child whose parent is at `self` and whose own pose, in the
    /// parent's space, is `local`. It is exact when this scale is the same on
    /// every axis or `local` does not rotate; otherwise the product shears, which
    /// no pose holds.
    #[inline]
    pub fn compose(self, local: Pose) -> Pose {
        Pose {
            translation: self.transform(local.translation),
            rotation: self.rotation * local.rotation,
            scale: self.scale * local.scale,
        }
    }

    /// The pose drawn at `phase` (0 at `a`, 1 at `b`) between two ticks' poses.
    /// After a break (`epoch_changed`) it is `b`. Rotation turns along the shorter
    /// arc when that arc is at most [`Pose::MAX_DRAWN_TURN`], whichever of its two
    /// quaternions `b` holds, and is `b`'s at once otherwise: a larger turn in one
    /// tick may have gone either way. Each rotation, a break's too, is first
    /// brought to length one ([`Quat::unit`]), so a rotation of no length is drawn
    /// as none.
    pub fn between(a: Pose, b: Pose, phase: f32, epoch_changed: bool) -> Pose {
        Self::drawn(a, b, phase, epoch_changed, true)
    }

    /// As [`Pose::between`], mixing toward `b`'s quaternion as given rather than
    /// the nearer of its two: a seeded failure for the check of `between`.
    #[doc(hidden)]
    pub fn between_unsigned(a: Pose, b: Pose, phase: f32, epoch_changed: bool) -> Pose {
        Self::drawn(a, b, phase, epoch_changed, false)
    }

    /// As [`Pose::between`], drawing a break's rotation at the length it has: a
    /// seeded failure for the check of `between`.
    #[doc(hidden)]
    pub fn between_as_given(a: Pose, b: Pose, phase: f32, epoch_changed: bool) -> Pose {
        match epoch_changed {
            true => b,
            false => Self::drawn(a, b, phase, false, true),
        }
    }

    fn drawn(a: Pose, b: Pose, phase: f32, epoch_changed: bool, nearer: bool) -> Pose {
        if epoch_changed {
            let rotation = b.rotation.unit();
            return Pose { rotation, ..b };
        }
        let (from, to) = (a.rotation.unit(), b.rotation.unit());
        // The turn is at most 120 degrees when its half's cosine is at least 0.5.
        let rotation = match from.dot(to).abs() >= 0.5 {
            true => from.mix(to, phase, nearer),
            false => to,
        };
        Pose {
            translation: a.translation.lerp(b.translation, phase),
            rotation,
            scale: a.scale.lerp(b.scale, phase),
        }
    }

    /// The largest turn between two ticks that [`Pose::between`] draws turning:
    /// 120 degrees, in radians.
    pub const MAX_DRAWN_TURN: f32 = 2.0 * core::f32::consts::FRAC_PI_3;
}

impl Default for Pose {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl Lerp for Pose {
    fn lerp(self, to: Self, t: f32) -> Self {
        Self {
            translation: self.translation.lerp(to.translation, t),
            rotation: self.rotation.lerp(to.rotation, t),
            scale: self.scale.lerp(to.scale, t),
        }
    }
}

impl Data for Pose {
    fn encode(&self, w: &mut Writer) {
        self.translation.encode(w);
        self.rotation.encode(w);
        self.scale.encode(w);
    }
    fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
        Ok(Self {
            translation: Data::decode(r)?,
            rotation: Data::decode(r)?,
            scale: Data::decode(r)?,
        })
    }
    fn shape() -> Shape {
        let field = |tag, name, shape| Field {
            tag,
            name,
            shape,
            default: None,
        };
        Shape::Record(Record {
            id: exact_game_data::fnv1a(b"Pose"),
            name: "Pose",
            fields: vec![
                field(0, "translation", Vec3::shape()),
                field(1, "rotation", Quat::shape()),
                field(2, "scale", Vec3::shape()),
            ],
        })
    }
    /// `rotation` and `scale` default to the identity's, not to the zero quaternion.
    fn about() -> About {
        static FIELDS: [Told; 3] = [
            Told {
                default: None,
                unit: "",
                about: Vec3::about,
            },
            Told {
                default: Some(|w| Quat::IDENTITY.encode(w)),
                unit: "",
                about: Quat::about,
            },
            Told {
                default: Some(|w| Vec3::ONE.encode(w)),
                unit: "",
                about: Vec3::about,
            },
        ];
        About::Record(
            "Pose",
            Fields {
                form: Form::Named,
                fields: &FIELDS,
                marked: &exact_game_data::DESCRIBED,
            },
        )
    }
}

impl SavedField for Pose {
    const INLINE: bool = true;
}

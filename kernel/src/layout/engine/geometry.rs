//! Geometry primitives (`Point`, `Size`, `Rect`, `Line`) and resolution helpers
//! for the kernel's `exact-layout` bridge.
use core::ops::Add;

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
pub struct Point<T> {
    pub x: T,
    pub y: T,
}

impl Point<f32> {
    pub const ZERO: Self = Self { x: 0.0, y: 0.0 };
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
pub struct Size<T> {
    pub width: T,
    pub height: T,
}

impl Size<f32> {
    pub const ZERO: Self = Self {
        width: 0.0,
        height: 0.0,
    };
}

impl Size<Option<f32>> {
    pub const NONE: Self = Self {
        width: None,
        height: None,
    };

    pub fn maybe_apply_aspect_ratio(self, aspect_ratio: Option<f32>) -> Self {
        match aspect_ratio {
            Some(ratio) => match (self.width, self.height) {
                (Some(w), None) => Self {
                    width: Some(w),
                    height: Some(w / ratio),
                },
                (None, Some(h)) => Self {
                    width: Some(h * ratio),
                    height: Some(h),
                },
                _ => self,
            },
            None => self,
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
pub struct Rect<T> {
    pub left: T,
    pub right: T,
    pub top: T,
    pub bottom: T,
}

impl Rect<f32> {
    pub const ZERO: Self = Self {
        left: 0.0,
        right: 0.0,
        top: 0.0,
        bottom: 0.0,
    };

    pub fn horizontal_axis_sum(self) -> f32 {
        self.left + self.right
    }

    pub fn vertical_axis_sum(self) -> f32 {
        self.top + self.bottom
    }
}

impl Add for Rect<f32> {
    type Output = Self;
    fn add(self, rhs: Self) -> Self {
        Self {
            left: self.left + rhs.left,
            right: self.right + rhs.right,
            top: self.top + rhs.top,
            bottom: self.bottom + rhs.bottom,
        }
    }
}

#[derive(Copy, Clone, PartialEq, Eq, Debug, Default, Hash)]
pub struct Line<T> {
    pub start: T,
    pub end: T,
}

pub trait MaybeResolve<Context, Concrete> {
    fn maybe_resolve(
        self,
        context: Context,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Concrete;
}

pub trait ResolveOrZero<Context, Concrete> {
    fn resolve_or_zero(
        self,
        context: Context,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Concrete;
}

impl<T: Copy + MaybeResolve<Option<f32>, Option<f32>>>
    MaybeResolve<Size<Option<f32>>, Size<Option<f32>>> for Size<T>
{
    fn maybe_resolve(
        self,
        context: Size<Option<f32>>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Size<Option<f32>> {
        Size {
            width: self.width.maybe_resolve(context.width, &calc_resolver),
            height: self.height.maybe_resolve(context.height, &calc_resolver),
        }
    }
}

impl<T: Copy + ResolveOrZero<Option<f32>, f32>> ResolveOrZero<Option<f32>, Rect<f32>> for Rect<T> {
    fn resolve_or_zero(
        self,
        context: Option<f32>,
        calc_resolver: impl Fn(*const (), f32) -> f32,
    ) -> Rect<f32> {
        Rect {
            left: self.left.resolve_or_zero(context, &calc_resolver),
            right: self.right.resolve_or_zero(context, &calc_resolver),
            top: self.top.resolve_or_zero(context, &calc_resolver),
            bottom: self.bottom.resolve_or_zero(context, &calc_resolver),
        }
    }
}

//! Typed column recipes supplied only by a plan that declares a grid template.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use alloc::collections::BTreeMap;
use exact_core::layout_seam::{LayoutDriver, LayoutDriverFactory};
use exact_layout::{AuthoredPercentage, GridTrackSize, LengthValue};

pub(crate) type Columns = Box<dyn Fn(u32) -> Option<Vec<GridTrackSize>>>;

#[derive(Clone, Copy, Debug)]
pub enum Breadth {
    Auto,
    MinContent,
    MaxContent,
    Px(f32),
    Percent(i32),
    Fr(f32),
    FitPx(f32),
    FitPercent(i32),
}

#[derive(Clone, Copy, Debug)]
pub enum Track {
    Size(Breadth),
    MinMax(Breadth, Breadth),
}

fn breadth(value: Breadth) -> GridTrackSize {
    let percent = |n| LengthValue::AuthoredPercent(AuthoredPercentage::from_basis_points(n));
    match value {
        Breadth::Auto => GridTrackSize::Auto,
        Breadth::MinContent => GridTrackSize::MinContent,
        Breadth::MaxContent => GridTrackSize::MaxContent,
        Breadth::Px(n) => GridTrackSize::Length(LengthValue::Px(n)),
        Breadth::Percent(n) => GridTrackSize::Length(percent(n)),
        Breadth::Fr(n) => GridTrackSize::Fr(n),
        Breadth::FitPx(n) => GridTrackSize::FitContent(LengthValue::Px(n)),
        Breadth::FitPercent(n) => GridTrackSize::FitContent(percent(n)),
    }
}

impl super::CoreLayoutDriver {
    /// This driver with a plan's column recipes, by template ID.
    pub fn with_columns(mut self, rows: BTreeMap<u32, Vec<Track>>) -> Self {
        let rows = rows
            .into_iter()
            .map(|(id, tracks)| {
                let tracks: Vec<_> = tracks
                    .into_iter()
                    .map(|track| match track {
                        Track::Size(size) => breadth(size),
                        Track::MinMax(min, max) => {
                            GridTrackSize::MinMax(Box::new((breadth(min), breadth(max))))
                        }
                    })
                    .collect();
                (id, tracks)
            })
            .collect::<BTreeMap<_, _>>();
        self.columns = Some(Box::new(move |id| rows.get(&id).cloned()));
        self
    }
}

pub fn install(
    factory: LayoutDriverFactory,
    rows: BTreeMap<u32, Vec<Track>>,
) -> Result<Box<dyn LayoutDriver>, String> {
    let driver = (factory() as Box<dyn core::any::Any>)
        .downcast::<super::CoreLayoutDriver>()
        .map_err(|_| "grid templates require the core layout driver")?;
    Ok(Box::new(driver.with_columns(rows)))
}

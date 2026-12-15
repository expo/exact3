//! One immutable generation per session. A leaf retains its generation across yields and rollback.
use super::{point_units, Measurement};
use crate::CoreFault;
use alloc::{boxed::Box, collections::BTreeMap, rc::Rc, string::String};
use core::cell::RefCell;

#[derive(Clone, Copy)]
pub struct ButtonRequest<'a> {
    pub configuration: [u32; 2],
    pub title: &'a str,
    pub symbol: [i32; 2],
    /// In layout units. None asks for max-content, zero for min-content.
    pub width: Option<i32>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    configuration: [u32; 2],
    symbol: [i32; 2],
    width: Option<i32>,
    title: String,
}

type Measure = dyn Fn(ButtonRequest<'_>) -> [f32; 3];

type Symbol = dyn Fn(&str) -> Option<(f32, f32)>;

pub struct ButtonMetrics {
    symbol: Box<Symbol>,
    pub generation: u64,
    measure: Box<Measure>,
    cache: RefCell<BTreeMap<Key, Measurement>>,
}

impl ButtonMetrics {
    pub fn new(
        generation: u64,
        measure: impl Fn(ButtonRequest<'_>) -> [f32; 3] + 'static,
    ) -> Rc<Self> {
        Self::with_symbols(generation, measure, |_| None)
    }

    pub fn with_symbols(
        generation: u64,
        measure: impl Fn(ButtonRequest<'_>) -> [f32; 3] + 'static,
        symbol: impl Fn(&str) -> Option<(f32, f32)> + 'static,
    ) -> Rc<Self> {
        Rc::new(Self {
            symbol: Box::new(symbol),
            generation,
            measure: Box::new(measure),
            cache: Default::default(),
        })
    }

    pub fn symbol_size(&self, source: &str) -> Option<(f32, f32)> {
        (self.symbol)(source.strip_prefix("symbol:")?)
    }

    pub fn button_receipt(&self, request: ButtonRequest<'_>) -> Result<Measurement, CoreFault> {
        let key = Key {
            configuration: request.configuration,
            symbol: request.symbol,
            width: request.width,
            title: request.title.into(),
        };
        if let Some(hit) = self.cache.borrow().get(&key) {
            return Ok(*hit);
        }
        let [width, height, baseline] = (self.measure)(request);
        let receipt = Measurement {
            width: point_units(width)?,
            height: point_units(height)?,
            baseline: point_units(baseline)?,
        };
        if receipt.baseline > receipt.height {
            return Err(CoreFault::OutOfBounds);
        }
        // Keep transient labels from retaining an unbounded history of a live list.
        if key.title.len() <= 4096 {
            let mut cache = self.cache.borrow_mut();
            if cache.len() >= 256 {
                cache.clear();
            }
            cache.insert(key, receipt);
        }
        Ok(receipt)
    }
}

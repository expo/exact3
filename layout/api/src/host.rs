//! A host-sized containing block, separate from its subtree's authored parent.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use crate::*;
type U = LayoutUnit;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HostAxis {
    Definite,
    Maximum,
    Fit,
}

#[derive(Clone, Copy, Debug)]
pub struct HostBlock {
    axes: [HostAxis; 2],
    extent: [U; 2],
}

impl HostBlock {
    pub fn measure(source: &dyn MeasureLeaf, axes: [HostAxis; 2]) -> Result<Self, LeafFailure> {
        let metrics = source.measure([None; 2])?;
        if !metrics.valid([None; 2]) {
            return Err(LeafFailure::InvalidReply);
        }
        Ok(Self {
            axes,
            extent: metrics.size,
        })
    }

    pub fn offer(self) -> [Available; 2] {
        self.extent.map(Available::Definite)
    }

    /// The top layer takes its positioning and clipping origin from the viewport.
    /// The host supplies computed insets, including its user-agent defaults.
    pub fn top_layer_style(authored: &BoxStyle) -> BoxStyle {
        let mut s = authored.clone();
        if s.position != Position::Fixed {
            s.position = Position::Absolute;
        }
        s
    }

    /// Commit both axes together after all lengths have resolved.
    pub fn root_style(
        self,
        authored: &BoxStyle,
        calc: &CalcTable,
    ) -> Result<BoxStyle, UnitDiagnostic> {
        let mut s = authored.clone();
        if s.position == Position::Static {
            s.position = Position::Relative;
        }
        let basis = Some(self.extent[0]);
        let padding = resolve_lengths(s.padding, [basis; 4], calc)?.map(Option::unwrap_or_default);
        let edges = [
            padding[1] + padding[3] + s.border.left + s.border.right,
            padding[0] + padding[2] + s.border.top + s.border.bottom,
        ];
        for (a, [start, end]) in [[3, 1], [0, 2]].into_iter().enumerate() {
            if self.axes[a] == HostAxis::Definite {
                continue;
            }
            for side in [start, end] {
                s.inset[side] = LengthValue::Auto;
                if s.margin[side] == LengthValue::Auto {
                    s.margin[side] = LengthValue::Px(0.);
                }
            }
            if a == 0 && !matches!(s.position, Position::Absolute | Position::Fixed) {
                s.position = Position::Absolute;
                let block_basis = Some(self.extent[1]);
                let offset = if self.axes[1] == HostAxis::Definite
                    && authored.position == Position::Relative
                {
                    let top = resolve_length(authored.inset[0], block_basis, calc)?;
                    let bottom = resolve_length(authored.inset[2], block_basis, calc)?;
                    top.or_else(|| bottom.map(|v| U::ZERO - v))
                } else {
                    None
                };
                s.inset[0] =
                    offset.map_or(LengthValue::Auto, |v| LengthValue::Px(v.to_f64() as f32));
                s.inset[2] = LengthValue::Auto;
            }
            if self.axes[a] == HostAxis::Maximum || s.size[a] == LengthValue::Auto {
                let edge = if s.box_sizing == BoxSizing::ContentBox {
                    edges[a]
                } else {
                    U::ZERO
                };
                let cap = (self.extent[a] - edge).max(U::ZERO);
                let own = resolve_length(s.max_size[a], Some(self.extent[a]), calc)?;
                s.max_size[a] = LengthValue::Px(own.map_or(cap, |v| v.min(cap)).to_f64() as f32);
            }
        }
        Ok(s)
    }

    pub fn used(self, rect: LayoutRect, end_margin: [U; 2]) -> [U; 2] {
        let end = [
            rect.x + rect.width + end_margin[0],
            rect.y + rect.height + end_margin[1],
        ];
        core::array::from_fn(|a| match self.axes[a] {
            HostAxis::Definite => self.extent[a],
            HostAxis::Maximum => end[a].max(U::ZERO).min(self.extent[a]),
            HostAxis::Fit => end[a].max(U::ZERO),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::cell::Cell;

    struct Source<'a>(&'a Cell<usize>, Result<LeafMetrics, LeafFailure>);
    impl MeasureLeaf for Source<'_> {
        fn measure(&self, _: [Option<U>; 2]) -> Result<LeafMetrics, LeafFailure> {
            self.0.set(self.0.get() + 1);
            self.1
        }
    }
    #[test]
    fn each_host_offer_reads_one_immutable_measurement() {
        for n in [16, 128] {
            for seed in [false, true] {
                let reads = Cell::new(0);
                let good = Source(&reads, Ok(LeafMetrics::fixed([U::from_raw(128); 2])));
                let axes = [HostAxis::Definite, HostAxis::Maximum];
                let start = std::time::Instant::now();
                for _ in 0..n {
                    if seed {
                        core::hint::black_box(HostBlock::measure(&good, axes).unwrap());
                    }
                    let block = HostBlock::measure(&good, axes).unwrap();
                    assert_eq!(
                        block.used(LayoutRect::default(), [U::ZERO; 2]),
                        [U::from_raw(128), U::ZERO]
                    );
                }
                println!(
                    "{n} hosts, seed {seed}, {} measurements, {:?}",
                    reads.get(),
                    start.elapsed()
                );
                assert_eq!(reads.get() == n, !seed);
                let absent = Source(&reads, Err(LeafFailure::Unavailable));
                assert!(matches!(
                    HostBlock::measure(&absent, axes),
                    Err(LeafFailure::Unavailable)
                ));
                let invalid = Source(&reads, Ok(LeafMetrics::fixed([U::from_raw(-1); 2])));
                assert!(matches!(
                    HostBlock::measure(&invalid, axes),
                    Err(LeafFailure::InvalidReply)
                ));
            }
        }
    }
}

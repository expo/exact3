#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    Equal,
    Unit,
    Differs,
}

/// The ledgers' rule for one coordinate, the core's against the reference's.
pub fn coordinate(core: f64, reference: f64) -> Class {
    let units = reference * 64.;
    if core.is_finite() && core.to_bits() == reference.to_bits() {
        Class::Equal
    } else if units.is_finite()
        && units.fract() != 0.
        && (core == units.floor() / 64. || core == units.ceil() / 64.)
    {
        Class::Unit
    } else {
        Class::Differs
    }
}

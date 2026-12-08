//! Product-specialized Plan wire decoder and validator pair (LLP 1228.000 D3.1).

use exact_plan::Plan;

/// Product-specialized Plan wire decoder function pointer.
pub type DecodeLink = fn(&[u8]) -> Result<Plan, exact_plan::PlanError>;

/// Product-specialized Plan codec carrying both wire decode and in-memory validation
/// scoped to the product's admitted table bitmask (LLP 1228.000 D3.1).
#[derive(Clone, Copy)]
pub struct PlanCodec {
    pub decode: DecodeLink,
    pub validate: fn(&Plan) -> Result<(), exact_plan::PlanError>,
}

impl PlanCodec {
    /// Dynamic codec admitting every Format table for GUI plans.
    pub const DYNAMIC: Self = Self {
        decode: exact_plan::Plan::decode,
        validate: exact_plan::Plan::validate,
    };

    /// Dynamic codec admitting every Format table for terminal plans.
    pub const TERMINAL: Self = Self {
        decode: exact_plan::Plan::decode_terminal,
        validate: exact_plan::Plan::validate,
    };

    /// Product-specialized GUI codec admitting only tables set in `ADMITTED`.
    pub const fn admitted<const ADMITTED: u128>() -> Self {
        Self {
            decode: exact_plan::Plan::decode_admitted::<ADMITTED>,
            validate: exact_plan::Plan::validate_admitted_tables::<ADMITTED>,
        }
    }

    /// Product-specialized terminal codec admitting only tables set in `ADMITTED`.
    pub const fn terminal_admitted<const ADMITTED: u128>() -> Self {
        Self {
            decode: exact_plan::Plan::decode_terminal_admitted::<ADMITTED>,
            validate: exact_plan::Plan::validate_admitted_tables::<ADMITTED>,
        }
    }
}

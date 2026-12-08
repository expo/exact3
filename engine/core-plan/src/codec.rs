//! Product-specialized Plan wire decoder, validator, and Mode-1/Mode-2 verifier
//! dispatch (LLP 1228.000 D3.1 / D3.2).

use exact_plan::{Plan, VerifiedPlan, VerifyError, VerifyMode};

/// Product-specialized Plan wire decoder function pointer.
pub type DecodeLink = fn(&[u8]) -> Result<Plan, exact_plan::PlanError>;

/// Product-specialized Plan verifier hook (`from_aot_linked` for Mode-1 baked
/// products; `VerifiedPlan::verify` for Mode-2 OTA products, LLP 1228.000 D3.2).
pub type VerifyLink = fn(Plan) -> Result<VerifiedPlan, VerifyError>;

/// Product-specialized Plan codec carrying wire decode, in-memory validation,
/// and Mode-1/Mode-2 body verification scoped to the product's admitted tables.
#[derive(Clone, Copy)]
pub struct PlanCodec {
    pub decode: DecodeLink,
    pub validate: fn(&Plan) -> Result<(), exact_plan::PlanError>,
    pub verify: VerifyLink,
}

fn verify_aot(plan: Plan) -> Result<VerifiedPlan, VerifyError> {
    Ok(VerifiedPlan::from_aot_linked(plan))
}

fn verify_ota_cutover(plan: Plan) -> Result<VerifiedPlan, VerifyError> {
    VerifiedPlan::verify(plan, VerifyMode::LegacyScnfExempt)
}

fn verify_ota_strict(plan: Plan) -> Result<VerifiedPlan, VerifyError> {
    VerifiedPlan::verify(plan, VerifyMode::Strict)
}

impl PlanCodec {
    /// Dynamic Mode-2 codec admitting every Format table for GUI plans.
    pub const DYNAMIC: Self = Self {
        decode: exact_plan::Plan::decode,
        validate: exact_plan::Plan::validate,
        verify: verify_ota_cutover,
    };

    /// Dynamic Mode-2 codec admitting every Format table for terminal plans.
    pub const TERMINAL: Self = Self {
        decode: exact_plan::Plan::decode_terminal,
        validate: exact_plan::Plan::validate,
        verify: verify_ota_cutover,
    };

    /// Product-specialized Mode-1 GUI codec (build-verified; zero `plan::verify` linked).
    pub const fn admitted<const ADMITTED: u128>() -> Self {
        Self {
            decode: exact_plan::Plan::decode_admitted::<ADMITTED>,
            validate: exact_plan::Plan::validate_admitted_tables::<ADMITTED>,
            verify: verify_aot,
        }
    }

    /// Product-specialized Mode-1 terminal codec (build-verified; zero `plan::verify` linked).
    pub const fn terminal_admitted<const ADMITTED: u128>() -> Self {
        Self {
            decode: exact_plan::Plan::decode_terminal_admitted::<ADMITTED>,
            validate: exact_plan::Plan::validate_admitted_tables::<ADMITTED>,
            verify: verify_aot,
        }
    }

    /// Product-specialized Mode-2 OTA codec verifying every downloaded plan on-device.
    pub const fn ota_admitted<const ADMITTED: u128>(strict_scnf: bool) -> Self {
        Self {
            decode: exact_plan::Plan::decode_admitted::<ADMITTED>,
            validate: exact_plan::Plan::validate_admitted_tables::<ADMITTED>,
            verify: if strict_scnf {
                verify_ota_strict
            } else {
                verify_ota_cutover
            },
        }
    }
}

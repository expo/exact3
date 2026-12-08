//! Product-specialized Plan wire decoder, validator, and Mode-1/Mode-2 verifier
//! dispatch (LLP 1228.000 D3.1 / D3.2, LLP 1229.003 D2.1).

use alloc::format;
use alloc::string::String;
use exact_plan::{Plan, VerifiedPlan, VerifyError, VerifyMode};

/// Product-specialized Plan wire decoder function pointer.
pub type DecodeLink = fn(&[u8]) -> Result<Plan, exact_plan::PlanError>;

/// Product-specialized Plan verifier hook (`exact_plan::aot_link::from_build_verified_aot`
/// strictly for baked AOT boot; `VerifiedPlan::verify` for OTA activation).
pub type VerifyLink = fn(Plan) -> Result<VerifiedPlan, VerifyError>;

/// Product-specialized Plan codec carrying wire decode, in-memory validation,
/// AOT boot verification, and optional fail-closed OTA verification (`LLP 1229.003` D2.1).
#[derive(Clone, Copy)]
pub struct PlanCodec {
    pub decode: DecodeLink,
    pub validate: fn(&Plan) -> Result<(), exact_plan::PlanError>,
    /// Boot-time verifier hook (`from_build_verified_aot` on baked AOT products for `0 B`
    /// verifier ratchet; NEVER called on downloaded OTA plans!).
    pub boot_verify: VerifyLink,
    /// On-device OTA verifier hook (`None` on baked AOT codecs so OTA activation fails
    /// closed rather than trusting unverified bytes; `Some(VerifiedPlan::verify)` on OTA codecs).
    pub ota_verify: Option<VerifyLink>,
}

fn verify_aot(plan: Plan) -> Result<VerifiedPlan, VerifyError> {
    Ok(exact_plan::aot_link::from_build_verified_aot(plan))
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
        boot_verify: verify_ota_cutover,
        ota_verify: Some(verify_ota_cutover),
    };

    /// Dynamic Mode-2 codec admitting every Format table for terminal plans.
    pub const TERMINAL: Self = Self {
        decode: exact_plan::Plan::decode_terminal,
        validate: exact_plan::Plan::validate,
        boot_verify: verify_ota_cutover,
        ota_verify: Some(verify_ota_cutover),
    };

    /// Product-specialized Mode-1 GUI codec (build-verified; zero `plan::verify` linked;
    /// `ota_verify == None` so OTA activation fails closed).
    pub const fn admitted<const ADMITTED: u128>() -> Self {
        Self {
            decode: exact_plan::Plan::decode_admitted::<ADMITTED>,
            validate: exact_plan::Plan::validate_admitted_tables::<ADMITTED>,
            boot_verify: verify_aot,
            ota_verify: None,
        }
    }

    /// Product-specialized Mode-1 terminal codec (build-verified; zero `plan::verify` linked;
    /// `ota_verify == None` so OTA activation fails closed).
    pub const fn terminal_admitted<const ADMITTED: u128>() -> Self {
        Self {
            decode: exact_plan::Plan::decode_terminal_admitted::<ADMITTED>,
            validate: exact_plan::Plan::validate_admitted_tables::<ADMITTED>,
            boot_verify: verify_aot,
            ota_verify: None,
        }
    }

    /// Product-specialized Mode-2 OTA codec verifying every downloaded plan on-device.
    pub const fn ota_admitted<const ADMITTED: u128>(strict_scnf: bool) -> Self {
        let v: VerifyLink = if strict_scnf {
            verify_ota_strict
        } else {
            verify_ota_cutover
        };
        Self {
            decode: exact_plan::Plan::decode_admitted::<ADMITTED>,
            validate: exact_plan::Plan::validate_admitted_tables::<ADMITTED>,
            boot_verify: v,
            ota_verify: Some(v),
        }
    }

    /// Verify a downloaded OTA `Plan` strictly through `self.ota_verify`, failing closed
    /// when this codec is a baked AOT codec (`ota_verify == None`, `LLP 1229.003` D2.1).
    pub fn verify_ota(&self, plan: Plan) -> Result<VerifiedPlan, String> {
        let Some(verify) = self.ota_verify else {
            return Err(
                "OTA activation refused: baked AOT PlanCodec has no on-device verifier".into(),
            );
        };
        verify(plan).map_err(|e| format!("OTA plan verification failed: {e:?}"))
    }

    /// Decode and fail-closed verify an OTA plan wire buffer (`LLP 1229.003` D2.1).
    pub fn decode_and_verify_ota(&self, bytes: &[u8]) -> Result<VerifiedPlan, String> {
        let plan = (self.decode)(bytes).map_err(|e| format!("decode OTA plan: {e}"))?;
        self.verify_ota(plan)
    }
}

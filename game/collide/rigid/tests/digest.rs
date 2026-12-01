//! The fixed script's digest, the same on every architecture
//! (`scripts/three-architectures`).
mod common {
    pub mod script;
}
use common::script;

const PINNED_DIGEST: u64 = 0x40da_ebf9_e7dd_8a75;

#[test]
fn the_fixed_script_has_its_pinned_digest() {
    assert_eq!(
        script::digest(&[]),
        PINNED_DIGEST,
        "{:#018x}",
        script::digest(&[])
    );
}

#[cfg(debug_assertions)]
#[test]
fn seeded_faults_move_the_digest() {
    use exact_game_rigid_source::Fault;
    for fault in [
        Fault::VisitOrdinals,
        Fault::Truncated,
        Fault::ExposureIgnored,
        Fault::PatchPerCell,
    ] {
        assert_ne!(script::digest(&[fault]), PINNED_DIGEST, "{fault:?}");
    }
}

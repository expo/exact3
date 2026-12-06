//! The recorded semantic gate as a test: the recording's checksum, then every selected program
//! and scripted variant on the compiler and runner against the committed Lean observations.

#[test]
fn recorded_gate_agrees_with_the_lean_observations() {
    assert_eq!(contract_difftest::gate::run(&[]), Ok(true));
}

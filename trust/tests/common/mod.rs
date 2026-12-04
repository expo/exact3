//! Shared test helpers for `exact-trust`.
#[cfg(not(feature = "ring"))]
#[derive(Clone, Copy, Debug, Default)]
pub struct RingEd25519Verifier;

#[cfg(not(feature = "ring"))]
impl exact_trust::Ed25519Verifier for RingEd25519Verifier {
    fn verify(&self, public_key: &[u8; 32], message: &[u8], signature: &[u8; 64]) -> bool {
        ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, public_key)
            .verify(message, signature)
            .is_ok()
    }
}

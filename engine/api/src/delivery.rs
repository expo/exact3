//! Build-authority boundary for development-feature admission (LLP 1193 D3, LLP 1210.000 D1).
//!
//! Kept in `exact-engine-api` with zero cryptography dependencies so updater-free apps
//! and host boundaries can carry [`BuildAuthority`] without linking `trust/` (P9).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AuthorityKind {
    Production,
    #[cfg(any(test, feature = "dev-authority"))]
    Development,
}

/// Unforgeable proof of whether the host binary links a development link unit (LLP 1193 D3).
/// Production builds omit the `dev-authority` feature and cannot construct a development authority.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildAuthority(AuthorityKind);

impl BuildAuthority {
    /// Production build authority: development features remain unconditionally disabled.
    pub const PRODUCTION: Self = Self(AuthorityKind::Production);

    /// Constructs development authority exclusively when the `dev-authority` link unit
    /// (or unit test harness) is linked.
    #[cfg(any(test, feature = "dev-authority"))]
    pub const fn development_linked() -> Self {
        Self(AuthorityKind::Development)
    }

    /// Returns `true` only when constructed by a linked development unit.
    pub const fn is_development(self) -> bool {
        match self.0 {
            AuthorityKind::Production => false,
            #[cfg(any(test, feature = "dev-authority"))]
            AuthorityKind::Development => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_is_not_development_and_differs_from_linked_authority() {
        assert!(!BuildAuthority::PRODUCTION.is_development());
        let dev = BuildAuthority::development_linked();
        assert!(dev.is_development());
        assert_ne!(BuildAuthority::PRODUCTION, dev);
    }
}

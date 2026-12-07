#![forbid(unsafe_code)]

//! Native authorization code sign-in with S256 PKCE and typed credential storage.

mod config;
mod error;
mod session;
mod transport;

pub use config::{callback_scheme, AuthConfig};
pub use error::{AuthError, AuthOutcome};
pub use session::committed_revision;
pub use session::{AccountSnapshot, AccountState, AuthSessionController, PendingAuthRequest};
pub use session::{Commit, Prepared, Refresh, RefreshCompletion, RefreshRequest, Refreshed};
pub use transport::{HttpsTokenTransport, LoopbackHttpTransport, TokenResponse, TokenTransport};

use sha2::{Digest, Sha256};

/// A stable key for the issuer and subject, each prefixed by its UTF-8 byte length.
pub fn account_key(issuer: &str, subject: &str) -> String {
    let mut hash = Sha256::new();
    for field in [issuer, subject] {
        let length = u32::try_from(field.len()).expect("account identity must fit in 32 bits");
        hash.update(length.to_be_bytes());
        hash.update(field.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

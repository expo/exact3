use exact_secrets::SecretError;
use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AuthError {
    InvalidConfig(&'static str),
    CorruptSession,
    Locked,
    Storage,
    StorageUnavailable,
    StorageBusy,
    StorageIndeterminate,
    CredentialRecovery,
    CredentialCleanup,
    RandomUnavailable,
    SignInInProgress,
    NoPendingSignIn,
    StaleSignIn,
    StaleGeneration,
    InvalidCallback,
    StateMismatch,
    IssuerMismatch,
    AccessDenied,
    AuthorizationRefused,
    TokenTransport,
    TokenHttp(u16),
    InvalidTokenResponse,
    ExpiredToken,
    GenerationExhausted,
    NoRefreshToken,
    /// The provider refused the grant itself, with an OAuth `invalid_grant` answer.
    InvalidGrant,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AuthOutcome {
    pub ok: bool,
    pub code: &'static str,
    pub message: String,
    pub retryable: bool,
}

impl AuthError {
    pub(crate) fn detail(self) -> (&'static str, &'static str, bool) {
        match self {
            Self::InvalidConfig(help) => ("invalid_config", help, false),
            Self::CorruptSession => ("corrupt_session", "Restore valid session metadata before using the account.", false),
            Self::Locked => ("locked", "Unlock the device to read or change credentials.", true),
            Self::Storage => ("storage", "Check credential storage and try again.", true),
            Self::StorageUnavailable => ("storage_unavailable", "Make the credential store available and try again.", true),
            Self::StorageBusy => ("storage_busy", "Retry after the credential store lease is released.", true),
            Self::StorageIndeterminate => ("storage_indeterminate", "Reload the account to confirm the credential commit before retrying.", true),
            Self::CredentialRecovery => ("credential_recovery", "Use the issuing OAuth client and original access_secret binding, or sign out with the original access_secret binding.", true),
            Self::CredentialCleanup => ("credential_cleanup", "Retry loading the account or signing out to finish clearing the credential slots.", true),
            Self::RandomUnavailable => ("random_unavailable", "Try again when system randomness is available.", true),
            Self::SignInInProgress => ("sign_in_in_progress", "Finish the open sign-in first.", true),
            Self::NoPendingSignIn => ("no_pending_sign_in", "Start a new sign-in.", true),
            Self::StaleSignIn => ("stale_sign_in", "Finish the current sign-in.", true),
            Self::StaleGeneration => ("stale_generation", "Reload the committed account and try again.", true),
            Self::InvalidCallback => ("invalid_callback", "Start a new sign-in and use its registered callback.", true),
            Self::StateMismatch => ("state_mismatch", "Start a new sign-in to obtain a matching callback state.", true),
            Self::IssuerMismatch => ("issuer_mismatch", "Check the configured authorization issuer.", false),
            Self::AccessDenied => ("access_denied", "Sign-in was cancelled.", false),
            Self::AuthorizationRefused => ("authorization_refused", "Check the authorization server configuration and try again.", true),
            Self::TokenTransport => ("token_transport", "Check the token endpoint connection and try again.", true),
            Self::TokenHttp(429 | 500..) => ("token_http", "Check the token endpoint and retry the callback.", true),
            Self::TokenHttp(_) => ("token_http", "Check the token endpoint and start a new sign-in.", false),
            Self::InvalidTokenResponse => ("invalid_token_response", "Configure the token endpoint to return a bearer credential and its account identity.", false),
            Self::ExpiredToken => ("expired_token", "Sign in again to obtain an unexpired credential.", true),
            Self::GenerationExhausted => ("generation_exhausted", "Reopen the auth session.", false),
            Self::NoRefreshToken => ("no_refresh_token", "Sign in again: this login keeps no refresh token.", false),
            Self::InvalidGrant => ("invalid_grant", "Sign in again: the provider refused the grant.", false),
        }
    }
}

impl From<AuthError> for AuthOutcome {
    fn from(error: AuthError) -> Self {
        let (code, message, retryable) = error.detail();
        Self {
            ok: false,
            code,
            message: message.into(),
            retryable,
        }
    }
}

impl AuthOutcome {
    pub(crate) fn success(code: &'static str) -> Self {
        Self {
            ok: true,
            code,
            message: String::new(),
            retryable: false,
        }
    }
}

impl fmt::Display for AuthError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (code, help, _) = self.detail();
        if let Self::TokenHttp(status) = self {
            return write!(out, "{code} (HTTP {status}). {help}");
        }
        write!(out, "{code}. {help}")
    }
}

impl std::error::Error for AuthError {}

impl From<SecretError> for AuthError {
    fn from(error: SecretError) -> Self {
        match error {
            SecretError::UnavailableBeforeFirstUnlock(_) => Self::Locked,
            SecretError::Unavailable(_) => Self::StorageUnavailable,
            SecretError::Busy => Self::StorageBusy,
            SecretError::DurabilityUnknown(_) => Self::StorageIndeterminate,
            SecretError::InvalidData(_) | SecretError::InvalidName(_) | SecretError::Io(_) => {
                Self::Storage
            }
        }
    }
}

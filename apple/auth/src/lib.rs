//! The Apple sign-in link unit (LLP 1172.009 E5, E11): the Keychain credential store and the
//! checks the system sign-in sheet runs before it opens. An app whose `app.json` selects
//! `oauth2-pkce` links it beside its archive; every other app links none of it, and its
//! generated `Links.swift` names no sign-in code (P9).
//!
//! The sheet itself is `swift/AuthHost.swift`. It asks [`sheet_scheme`] through the C entry
//! before it opens, so the rule for a callback is the account link's, written once (P11).

mod keychain;
#[cfg(target_vendor = "apple")]
mod security;

#[cfg(unix)]
pub use keychain::keep_readable_with;
pub use keychain::{
    lease_directory, read_answer, refusal, Item, KeychainBackend, SecOps, DUPLICATE_ITEM,
    FLIGHT_FILE, INTERACTION_NOT_ALLOWED, ITEM_NOT_FOUND, LEASE_FILE, LEASE_MARK,
    MISSING_ENTITLEMENT,
};
#[cfg(target_vendor = "apple")]
pub use security::Security;

use exact_auth_oauth::{callback_scheme, AuthError};
use url::Url;

/// Why a sheet does not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The callback is not one the account link accepts.
    Callback = -1,
    /// The authorization URL is not an HTTP(S) URL.
    Url = -2,
    /// The authorization URL's one `redirect_uri` is not the callback.
    Redirect = -3,
    /// The caller's buffer cannot hold the scheme.
    Space = -4,
}

/// The scheme a sheet for `url` waits on, once `url` is checked against the app's `callback`:
/// an HTTP(S) URL whose query carries exactly one `redirect_uri`, equal to `callback`. A sheet
/// told to wait on another scheme would never see its callback, so it is refused before launch.
pub fn sheet_scheme(callback: &str, url: &str) -> Result<String, Refusal> {
    let scheme = callback_scheme(callback).map_err(|_| Refusal::Callback)?;
    let url = Url::parse(url).map_err(|_| Refusal::Url)?;
    if !matches!(url.scheme(), "https" | "http") {
        return Err(Refusal::Url);
    }
    let mut redirects = url.query_pairs().filter(|(name, _)| name == "redirect_uri");
    match (redirects.next(), redirects.next()) {
        (Some((_, redirect)), None) if redirect == callback => Ok(scheme),
        _ => Err(Refusal::Redirect),
    }
}

/// How a sheet ended, as the host reports it: the codes the hooks' C entry
/// `exact_apple_auth_start` hands its caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SheetEnd {
    /// The sheet reached the callback.
    Callback = 0,
    /// The person closed the sheet.
    Cancelled = 1,
    /// The sheet failed, or was refused before it opened.
    Failed = 2,
}

/// The answer the account door takes for a sheet's end (`AccountDoor::authorized`): the
/// callback URL, `AccessDenied` when the person closed the sheet, and `AuthorizationRefused`
/// for any other end. A cancelled sheet is never an empty callback.
pub fn answer(end: SheetEnd, callback: &str) -> Result<String, AuthError> {
    match end {
        SheetEnd::Callback if !callback.is_empty() => Ok(callback.to_owned()),
        SheetEnd::Cancelled => Err(AuthError::AccessDenied),
        SheetEnd::Callback | SheetEnd::Failed => Err(AuthError::AuthorizationRefused),
    }
}

/// The C entry for [`sheet_scheme`]; see `include/exact_apple_auth.h`.
///
/// # Safety
/// Each pointer is valid for its length, and `out` for `cap` writable bytes.
#[no_mangle]
pub unsafe extern "C" fn exact_apple_auth_sheet_scheme(
    callback: *const u8,
    callback_len: usize,
    url: *const u8,
    url_len: usize,
    out: *mut u8,
    cap: usize,
) -> isize {
    // SAFETY: the caller passes each pointer with its length.
    let text = |ptr: *const u8, len| unsafe { bytes(ptr, len) };
    let (Ok(callback), Ok(url)) = (
        std::str::from_utf8(text(callback, callback_len)),
        std::str::from_utf8(text(url, url_len)),
    ) else {
        return Refusal::Url as isize;
    };
    match sheet_scheme(callback, url) {
        Ok(scheme) if scheme.len() <= cap && !out.is_null() => {
            // SAFETY: `out` holds `cap` bytes, at least the scheme's length.
            unsafe { std::ptr::copy_nonoverlapping(scheme.as_ptr(), out, scheme.len()) };
            scheme.len() as isize
        }
        Ok(_) => Refusal::Space as isize,
        Err(refusal) => refusal as isize,
    }
}

/// # Safety
/// `ptr` is valid for `len` bytes, or `len` is zero.
unsafe fn bytes<'a>(ptr: *const u8, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: the caller's contract.
        unsafe { std::slice::from_raw_parts(ptr, len) }
    }
}

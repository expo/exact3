// The sign-in sheet's C entry (LLP 1172.009 E5), linked only by an app whose manifest signs in.
#include <stddef.h>
#include <stdint.h>

// Checks an authorization URL against the app's callback before a sheet opens, and writes the
// scheme the sheet waits on into `out`. Answers the scheme's length in bytes, or a refusal:
// -1 a callback the account link refuses, -2 a URL that is not HTTP(S), -3 a URL whose one
// `redirect_uri` is not the callback, -4 an `out` too small for the scheme.
intptr_t exact_apple_auth_sheet_scheme(const uint8_t *callback, size_t callback_len,
                                       const uint8_t *url, size_t url_len, uint8_t *out,
                                       size_t cap);

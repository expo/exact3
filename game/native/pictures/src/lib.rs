//! The pictures of the games that open the native host's window, drawn through
//! both executors (LLP 1187 D1): the checks are `tests/both.rs`. They are a
//! package of their own because each of those games depends on the host with
//! its wgpu screen; as test dependencies of the host they would link that
//! screen into every example built without it.
#![forbid(unsafe_code)]

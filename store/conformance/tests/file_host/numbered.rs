#![cfg(unix)]

// The numbered files run the shared schedules, which the native directory's target also
// includes. The store-kind checks build every kind themselves, so they belong to this
// target alone.
#[path = "mod.rs"]
mod schedules;
mod store_kind;

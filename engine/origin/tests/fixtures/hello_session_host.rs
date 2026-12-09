//! The smallest app's session (`engine/interim/tests/linking/origin_styled.rs`) over a
//! registry with the core rows alone, as a device host fills Hello's: no router, request,
//! reply, seek or list entry.
include!("hello_session.rs");

fn main() {
    run(exact_core_link::dynamic(StyleColumn::Web));
}

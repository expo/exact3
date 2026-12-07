//! The styled Notebook host's seed (`engine/interim/tests/linking/origin_styled.rs`): the
//! same construction given a constant full link set, so the seek driver and request
//! settlement Notebook selects neither of stay linked. The check must refuse it.
#![allow(dead_code)]
include!("notebook_host.rs");
include!("notebook_origin_styled.rs");

fn main() {
    let envelope = input(1);
    open(&envelope, links());
}

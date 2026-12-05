//! The fulfilment check's seed (`engine/interim/tests/linking/origin_styled.rs`): Hello's
//! session over a registry that selects the requests row and its reply entry, as a device
//! host's requests row does, so the runner's fulfilment is linked. The check must refuse it.
include!("hello_session.rs");

fn main() {
    let requests = Links {
        requests: Links::ALL.requests,
        ..Links::CORE
    };
    run(requests, Some(ReplyEntry::LINKED));
}

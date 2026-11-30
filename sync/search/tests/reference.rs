//! Searches of the reference core through the public owner.

mod support;

use exact_sync_api::{Owner, Poll};
use exact_sync_client::ReferenceClient;
use exact_sync_reference::{Limits, Server};
use exact_sync_search::{store::ModelPort, world::Menu};

support::fixed_menus! {
    ReferenceClient;
    reference_small: "small", 7;
    reference_lean: "lean", 6;
    reference_altered: "altered", 6;
    reference_unknown_reason: "unknown_reason", 8;
    reference_unregistered: "unregistered", 6;
    reference_copied: "copied", 6;
    reference_tight: "tight", 6;
    reference_third: "third", 6;
    reference_third_wide: "third_wide", 6;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_reference_small_9: "small", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_reference_lean_9: "lean", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_reference_altered_9: "altered", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_reference_unregistered_9: "unregistered", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_reference_copied_9: "copied", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_reference_tight_9: "tight", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_reference_third_9: "third", 9;
    #[ignore = "exhaustive release check at depth 9"]
    hourly_reference_third_wide_9: "third_wide", 9;
    #[ignore = "exhaustive release check at depth 11"]
    hourly_reference_small_11: "small", 11;
    #[ignore = "exhaustive release check at depth 10"]
    hourly_reference_repeated_add_key: "repeated_add_key", 10;
}

#[test]
fn server_decides_duplicate_adds_in_both_schedules() {
    let menu = Menu::repeated_add_key();
    let setup = &menu.setup;
    for confirm_first in [false, true] {
        let mut owner = Owner::<ReferenceClient, _>::open(
            ModelPort::default(),
            setup.incarnation,
            setup.installation,
            setup.limits,
        )
        .unwrap();
        assert_eq!(owner.certify(), Ok(0));
        let mut server = Server::start(
            setup.incarnation,
            Limits {
                run: setup.limits.run,
                kept: setup.limits.kept,
                rows: setup.limits.rows,
                gone: setup.limits.gone,
            },
            0,
        );
        server.register(setup.installation);
        let first = owner.act(&menu.intents[0].0, &[]).unwrap().0;
        if confirm_first {
            owner
                .install(&server.request(&owner.request().unwrap()))
                .unwrap();
        }
        let second = owner.act(&menu.intents[1].0, &[]).unwrap().0;
        assert_eq!(owner.poll(second), Ok(Poll::Pending));
        owner
            .install(&server.request(&owner.request().unwrap()))
            .unwrap();
        assert_eq!(owner.poll(first), Ok(Poll::Settled));
        assert_eq!(owner.poll(second), Ok(Poll::Refused(3)));
    }
}

use super::world_after;

use exact_sync_api::{Batch, Commit, Core, Handle, Inadmissible, Limits, Owner, Port, Stored};
use exact_sync_client::ReferenceClient;

use crate::judge::ledger::{AppliedBatch, Effect};
use crate::judge::{judge_records, judge_request};
use crate::store::{Contents, Fate};
use crate::wire::{self, Reply};
use crate::world::{Event, Menu, World};

const OPEN: Event = Event::Open { durable: false };
const CERT: Event = Event::Certify(Fate::Returned);
const REFUSED_ACT: Event = Event::Act {
    intent: 2,
    fate: Fate::Returned,
};
const TAKE: Event = Event::Take;
const DELIVER: Event = Event::Deliver(0);
const INSTALL: Event = Event::Install {
    reply: 0,
    fate: Fate::Returned,
};

struct Permissive {
    stored: Stored,
    limits: Limits,
}

impl Port for Permissive {
    type Error = Inadmissible;

    fn load(&mut self) -> Result<(Stored, bool), Self::Error> {
        Ok((self.stored.clone(), true))
    }

    fn commit(&mut self, batch: &Batch) -> Commit<Self::Error> {
        // Preserve the other admission results and allow precisely the missing stamp.
        match self.stored.admit(batch, self.limits) {
            Ok(()) | Err(Inadmissible::StrictFrontier) => {
                self.stored.apply_in_place(batch);
                Commit::Applied
            }
            Err(error) => Commit::Failed(error),
        }
    }
}

fn refuses_stale_acknowledgement(
    menu: &Menu,
    world: &World<ReferenceClient>,
    effect: Effect,
    proposal: Batch,
    depth: usize,
) {
    let setup = &menu.setup;
    let mut actual = world.port().contents().clone();
    let mut port = Permissive {
        stored: actual.stored.clone(),
        limits: setup.limits,
    };
    assert_eq!(
        port.stored.admit(&proposal, setup.limits),
        Err(Inadmissible::StrictFrontier)
    );
    assert_eq!(port.commit(&proposal), Commit::Applied);
    actual.stored = port.stored.clone();

    let mut ledger = (*world.ledger).clone();
    ledger.applied(AppliedBatch::new(effect, &[], Fate::Returned));
    let summary = ledger.current();
    judge_records(&world.facts, &actual, summary).unwrap();
    assert_eq!(actual.stored.frontier(), summary.frontier);
    assert_eq!(actual.stored.position, summary.position);

    let mut owner = Owner::<ReferenceClient, _>::open(
        port,
        setup.incarnation,
        setup.installation,
        setup.limits,
    )
    .unwrap_or_else(|(_, error)| panic!("{error:?}"));
    assert_eq!(owner.certify(), Ok(summary.last));
    let request = owner.request().unwrap();
    let Contents { stored, .. } = actual;
    let stamp = stored.head.as_ref().unwrap().strict_frontier;
    assert_eq!(
        judge_request(&stored, stamp, setup.limits, &request)
            .unwrap()
            .acknowledged,
        stamp
    );
    let error = judge_request(&stored, summary.acknowledged, setup.limits, &request).unwrap_err();
    assert_eq!(error.promise, "§5.7");
    assert!(error
        .detail
        .contains(&format!("request acknowledged is {stamp}")));
    println!(
        "small at depth {depth} refused by {}: {}",
        error.promise, error.detail
    );
}

#[test]
fn seeded_strict_dismissal_omits_the_head() {
    let menu = Menu::small();
    let world = world_after(
        &menu,
        &[
            OPEN,
            CERT,
            REFUSED_ACT,
            TAKE,
            DELIVER,
            INSTALL,
            Event::DropRequest(0),
            Event::DropReply(0),
            Event::Act {
                intent: 0,
                fate: Fate::Returned,
            },
            TAKE,
            DELIVER,
            INSTALL,
        ],
    );
    let port = world.port();
    let mut proposal = ReferenceClient::dismiss(
        &port.contents().stored,
        Handle {
            installation: menu.setup.installation,
            number: 1,
        },
        &[],
    )
    .unwrap();
    assert!(proposal.strict && proposal.head.take().is_some());
    refuses_stale_acknowledgement(&menu, &world, Effect::Dismiss(1), proposal, 14);
}

#[test]
fn seeded_strict_install_omits_the_acknowledgement_advance() {
    let menu = Menu::small();
    let world = world_after(&menu, &[OPEN, CERT, REFUSED_ACT, TAKE, DELIVER]);
    let port = world.port();
    let before = &port.contents().stored;
    let bytes = world.reply(0).unwrap();
    let mut proposal = ReferenceClient::install(before, bytes, menu.setup.limits).unwrap();
    assert!(proposal.strict);
    // F and the stamp share one record. Preserve the reply's F advance and omit the stamp.
    proposal.head.as_mut().unwrap().strict_frontier = before.head.as_ref().unwrap().strict_frontier;
    let Reply::Response(reply) =
        wire::decode_reply(bytes, menu.setup.limits.rows, menu.setup.limits.kept)
    else {
        panic!("expected the server's strict install reply");
    };
    refuses_stale_acknowledgement(
        &menu,
        &world,
        Effect::Install {
            reply,
            altered: false,
        },
        proposal,
        7,
    );
}

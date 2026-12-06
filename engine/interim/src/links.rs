use super::*;
use exact_runner::runner::{ListFeedbackEntry, RequestEntry, RequestLinks};
use exact_runner::RunnerLinks;
use std::ops::{Deref, DerefMut};

type RouterFactory = fn(&Plan) -> Result<Option<Box<dyn Routing>>, RunnerError>;
type InstallInputBindings = fn(&mut host::Host);

/// The checked router selected by an interim host's registry, and the other runner links.
#[derive(Clone, Copy)]
pub struct Links {
    pub router: Option<fn(&RouterSelection) -> SelectedRouter>,
    pub requests: Option<SelectedRequests>,
    #[doc(hidden)]
    pub runner: RunnerLinks,
}

/// The selected request protocol.
#[derive(Clone, Copy)]
pub struct SelectedRequests {
    pub(super) protocol: &'static RequestLinks,
}

impl SelectedRequests {
    /// The requests row's link, which classifies no account resource.
    pub const ORDINARY: Self = Self::linked(&RequestLinks::ORDINARY);
    /// The account requests row's link, selected for a plan whose resources
    /// can read an account answer, an account send or a credentialed fetch.
    pub const ACCOUNT: Self = Self::linked(&RequestLinks::LINKED);

    const fn linked(protocol: &'static RequestLinks) -> Self {
        Self { protocol }
    }

    /// Whether this link classifies account resources.
    pub fn classifies_accounts(&self) -> bool {
        self.protocol.classifies_accounts()
    }
}

/// The requests row's settlement, committed-work collector and fulfilment entries.
#[doc(hidden)]
pub struct ReplyEntry<S: Answering> {
    collect: ReplyLinks<S>,
    request_collect: ReplyLinks<S>,
    settlement: RequestEntry<S>,
    driver: exact_runner::runner::ReplyDriver<S>,
}

impl<S: Answering> ReplyEntry<S> {
    pub const LINKED: Self = Self {
        collect: ReplyLinks::LINKED,
        request_collect: ReplyLinks::FOR_REQUESTS,
        settlement: RequestEntry::LINKED,
        driver: Runner::reply_driver(),
    };
}

impl<S: Answering> SelectedLinks<S> {
    /// The seek row installs this entry for the engine the product constructs.
    #[doc(hidden)]
    pub const SEEK: SeekDriver<S> = Runner::seek_driver();

    /// A lists row installs this entry with its link.
    #[doc(hidden)]
    pub const LIST_FEEDBACK: ListFeedbackEntry<S> = ListFeedbackEntry::LINKED;

    /// Assemble a product's typed entries from its registry.
    #[doc(hidden)]
    pub fn from_registry(
        Linked(links, publish): Linked,
        reply: Option<ReplyEntry<S>>,
        seek: Option<SeekDriver<S>>,
        lists: Option<ListFeedbackEntry<S>>,
    ) -> Self {
        let (requests, replies, driver) = match reply {
            Some(entry) => (
                links.requests.map(|link| (link.protocol, entry.settlement)),
                Some(if links.requests.is_some() {
                    entry.request_collect
                } else {
                    entry.collect
                }),
                Some(entry.driver),
            ),
            None => (None, None, None),
        };
        Self {
            router: links.router,
            publish,
            runner: RunnerSelection::with_registry_entries(
                links.runner,
                requests,
                lists,
                driver,
                seek,
            ),
            replies,
        }
    }
}

/// Whether this plan needs a selected router's live input bindings.
pub struct RouterSelection {
    input_bindings: bool,
}

/// The parts a host receives from its selected router link.
pub struct SelectedRouter {
    pub factory: RouterFactory,
    pub canonical_url: host::Url,
    pub input_bindings: Option<InstallInputBindings>,
    /// Mounted scrolls still need entry coverage when the live reader is omitted.
    pub mounted_scroll_bindings: Option<InstallInputBindings>,
}

impl Links {
    pub const CORE: Self = Self {
        router: None,
        requests: None,
        runner: RunnerLinks::CORE,
    };

    pub const ALL: Self = Self {
        router: Some(checked_router),
        requests: Some(SelectedRequests::linked(&RequestLinks::LINKED)),
        runner: RunnerLinks {
            router: None,
            ..RunnerLinks::ALL
        },
    };

    pub fn required(plan: &Plan) -> Self {
        Self::from(RunnerLinks::required(plan))
    }
}

pub(super) fn resolve_router(
    select: Option<fn(&RouterSelection) -> SelectedRouter>,
    plan: &Plan,
) -> Option<SelectedRouter> {
    select.and_then(|select| {
        let routed = plan.router.is_some();
        let input_bindings = routed;
        #[cfg(exact_native)]
        let input_bindings = input_bindings || build::has_native_navigation(plan);
        let router = select(&RouterSelection { input_bindings });
        (!routed || router.input_bindings.is_some() || router.mounted_scroll_bindings.is_some())
            .then_some(router)
    })
}

impl From<RunnerLinks> for Links {
    fn from(runner: RunnerLinks) -> Self {
        Self {
            router: runner.router.map(|_| checked_router as _),
            requests: runner.requests.map(SelectedRequests::linked),
            runner: RunnerLinks {
                router: None,
                ..runner
            },
        }
    }
}

impl Deref for Links {
    type Target = RunnerLinks;

    fn deref(&self) -> &Self::Target {
        &self.runner
    }
}

impl DerefMut for Links {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.runner
    }
}

/// A selected host router or a standalone caller constructing just the router.
pub trait CheckedRouterRequest {
    type Answer;
    fn checked_router(&self) -> Self::Answer;
}

/// Build the checked router, or select it with its input bindings for an interim host.
pub fn checked_router<R: CheckedRouterRequest>(request: &R) -> R::Answer {
    request.checked_router()
}

impl CheckedRouterRequest for Plan {
    type Answer = Result<Option<Box<dyn Routing>>, RunnerError>;

    fn checked_router(&self) -> Self::Answer {
        checked::checked(self)
    }
}

impl CheckedRouterRequest for RouterSelection {
    type Answer = SelectedRouter;

    fn checked_router(&self) -> Self::Answer {
        SelectedRouter {
            factory: checked::checked,
            canonical_url: host::canonical_url,
            input_bindings: self
                .input_bindings
                .then_some(host::Host::select_input_bindings),
            mounted_scroll_bindings: self
                .input_bindings
                .then_some(host::Host::select_scroll_bindings),
        }
    }
}

impl Links {
    /// The links `units` needs, reading every code unit it runs: a collection plan's
    /// write arguments too ([`exact_runner::uses::Units`]).
    pub fn required_units(units: &(impl exact_runner::uses::Units + ?Sized)) -> Self {
        Self::from(RunnerLinks::required_units(units))
    }

    /// Refuse each capability a code unit of `plan` needs that these links do not hold, by
    /// the refusal construction gives an ordinary plan. A selected router stands for the
    /// runner's, which construction resolves from it.
    pub fn check(&self, plan: &(impl exact_runner::uses::Units + ?Sized)) -> Result<(), String> {
        let router = self.router.map(|_| selection::standing_router as _);
        RunnerLinks {
            router,
            ..self.runner
        }
        .check_units(plan)
    }
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;

// A module of its own: an impl here would renumber the derived ones above.
mod selection;

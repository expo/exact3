use super::*;
use exact_runner::runner::RequestLinks;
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
    const fn linked(protocol: &'static RequestLinks) -> Self {
        Self { protocol }
    }
}

/// The requests row's committed-work collector and fulfilment entry.
#[doc(hidden)]
pub struct ReplyEntry<S: Answering> {
    collect: ReplyLinks<S>,
    driver: exact_runner::runner::ReplyDriver<S>,
}

impl<S: Answering> ReplyEntry<S> {
    pub const LINKED: Self = Self {
        collect: ReplyLinks::LINKED,
        driver: Runner::reply_driver(),
    };
}

impl<S: Answering> SelectedLinks<S> {
    /// The seek row installs this entry for the engine the product constructs.
    #[doc(hidden)]
    pub const SEEK: SeekDriver<S> = Runner::seek_driver();

    /// Assemble a product's entry selection without taking either driver's address.
    #[doc(hidden)]
    pub fn from_registry(
        Linked(links, publish): Linked,
        reply: Option<ReplyEntry<S>>,
        seek: Option<SeekDriver<S>>,
    ) -> Self {
        let (replies, driver) = reply.map(|entry| (entry.collect, entry.driver)).unzip();
        let requests = replies.and(links.requests).map(|link| link.protocol);
        Self {
            router: links.router,
            publish,
            runner: RunnerSelection::with_entries(links.runner, requests, driver, seek),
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

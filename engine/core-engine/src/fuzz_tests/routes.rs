//! The routed rows plan: a route table with a parameter and a notfound row, the parent
//! reading the router, and `open`, Back and a handler that writes the router twice as
//! generated turns. Every input is a turn, a refused one and one repeated included; a
//! location the table refuses opens none. The router a fresh session holds is computed from
//! the inputs alone: the stack of visits after each navigation.
use super::*;

/// The keyed plan under the route table, its parent showing the top visit's location.
pub(super) fn source(keyed: &str) -> String {
    replaced(
        keyed,
        &[
            (
                "routes nav\n  home \"/\"\n",
                "routes nav\n  home \"/\"\n    row \"/rows/:id\"\n  about \"/about\"\n  notfound\n",
            ),
            (
                "    column\n",
                "    column\n      text top(nav).url testId=\"url\"\n      text \"follow\" input=follow testId=\"follow\"\n",
            ),
            (
                "  action refresh\n",
                "  action follow(url: string)\n    let was = nav\n    nav = push(was, \"/rows/9?x=1\")\n    nav = go(was, url)\n  action refresh\n",
            ),
        ],
    )
}

/// Locations as a host hands them over: declared, with a parameter to decode, refused by
/// the table and absorbed by notfound.
const URLS: [&str; 10] = [
    "/",
    "/rows/1",
    "/rows/2",
    "/rows/3",
    "/rows/a b",
    "/about",
    "/rows/1#top",
    "/ROWS/1",
    "/nowhere",
    "/rows/1/",
];

/// Locations typed into the handler that writes the router: its first write, refused by
/// the table, is overwritten by `go` to this one.
const FOLLOWS: [&str; 7] = [
    "/",
    "/rows/1",
    "/rows/2",
    "/about",
    "/rows/1#top",
    "/rows/../about",
    "/rows/1?x=1",
];

/// A generated navigation.
pub(super) fn step(rng: &mut Rng) -> Step {
    match rng.below(4) {
        0 => Step::Back,
        1 => Step::Follow(FOLLOWS[rng.below(FOLLOWS.len())].into()),
        _ => Step::Open(URLS[rng.below(URLS.len())].into()),
    }
}

/// The table's spelling of a location, as this oracle states it: `None` where the table
/// refuses it.
fn spelled(url: &str) -> Option<&str> {
    match url {
        "/rows/a b" | "/rows/1?x=1" => None,
        "/rows/../about" => Some("/about"),
        url => Some(url),
    }
}

/// The visits a fresh session holds after the generated navigations: ids, base URLs and
/// fragments, root first, and the next id.
#[derive(Clone, Debug)]
pub(super) struct Stack {
    pub visits: Vec<(u64, String, String)>,
    pub next: u64,
}

impl Default for Stack {
    fn default() -> Self {
        Self {
            visits: vec![(0, "/".into(), String::new())],
            next: 1,
        }
    }
}

impl Stack {
    /// Go to a location: back to it where it is on the stack, else a new visit on top.
    fn go(&mut self, url: &str) {
        let (base, frag) = url.split_once('#').unwrap_or((url, ""));
        match self.visits.iter().rposition(|(_, u, _)| u == base) {
            Some(at) => {
                let is_top = at + 1 == self.visits.len();
                self.visits.truncate(at + 1);
                if is_top || !frag.is_empty() {
                    self.visits[at].2 = frag.into();
                }
            }
            None => {
                self.visits.push((self.next, base.into(), frag.into()));
                self.next += 1;
            }
        }
    }

    /// Advance by one navigation; the verdict a turn gets, `None` when it opens none.
    pub(super) fn step(&mut self, step: &Step) -> Option<Verdict> {
        match step {
            Step::Open(url) => {
                self.go(spelled(url)?);
                Some(Verdict::Accepted)
            }
            Step::Follow(url) => match spelled(url) {
                Some(url) => {
                    self.go(url);
                    Some(Verdict::Accepted)
                }
                None => Some(Verdict::CommitRefused),
            },
            Step::Back => {
                if self.visits.len() > 1 {
                    self.visits.pop();
                }
                Some(Verdict::Accepted)
            }
            _ => None,
        }
    }

    /// The router value of these visits, each entry made by the route crate at its id.
    pub(super) fn router(&self, plan: &Plan) -> Option<exact_route::Router> {
        let routes = exact_core_eval::routes::Routes::new(plan).ok()?;
        let (mut router, _) = exact_route::Router::launch(&routes.table, "/");
        for (id, url, frag) in &self.visits[1..] {
            router.next = *id;
            let full = if frag.is_empty() {
                url.clone()
            } else {
                format!("{url}#{frag}")
            };
            router = exact_route::push(&routes.table, router, &full).0;
        }
        router.next = self.next;
        Some(router)
    }
}

/// The engine's verdict, committed visits and URL against the stack's, after a navigation.
pub(super) fn differs(
    e: &CoreEngine,
    stack: &Stack,
    expected: Option<Verdict>,
    verdict: Option<Verdict>,
) -> Option<String> {
    if verdict != expected {
        return Some(format!("verdict {verdict:?}, the stack's {expected:?}"));
    }
    let committed = committed(e)?;
    let visits: Vec<(u64, String, String)> = exact_route::stack(&committed)
        .iter()
        .map(|v| (v.id, v.url.clone(), v.fragment.clone()))
        .collect();
    if visits != stack.visits || committed.next != stack.next {
        return Some(format!(
            "visits {visits:?} next {}, the stack's {:?} next {}",
            committed.next, stack.visits, stack.next
        ));
    }
    let (_, base, frag) = stack.visits.last()?;
    let top = if frag.is_empty() {
        base.clone()
    } else {
        format!("{base}#{frag}")
    };
    if e.url != top {
        return Some(format!("url {}, the stack's {top}", e.url));
    }
    match exact_engine_host::canonical_url(&e.plan, Some(&e.url)) {
        Ok(again) if again == e.url => None,
        again => Some(format!("url {} reopens as {again:?}", e.url)),
    }
}

/// Run a navigation turn; `None` when no turn opened, for a location the table refuses.
pub(super) fn navigate(e: &mut CoreEngine, step: &Step) -> Option<Verdict> {
    match step {
        Step::Open(url) => match e.open(url) {
            Ok(_) => Some(Verdict::Accepted),
            Err(r) if r.reason == Reason::Table => Some(Verdict::CommitRefused),
            Err(_) => None,
        },
        Step::Back => Some((e.post(Event::Back), e.run()).1),
        Step::Follow(url) => follow(e, url),
        _ => None,
    }
}

/// Type a location into the handler that writes the router.
pub(super) fn follow(e: &mut CoreEngine, url: &str) -> Option<Verdict> {
    let Ok(Answered::Node(Some(node))) = e.sync(Question::Find {
        test_id: "follow".into(),
    }) else {
        return None;
    };
    let input = Event::Text {
        node,
        text: url.into(),
    };
    Some((e.post(input), e.run()).1)
}

/// The live session's committed router.
pub(super) fn committed(e: &CoreEngine) -> Option<exact_route::Router> {
    let (routes, value) = e.session.as_ref()?.route()?;
    routes.router(value)
}

/// Bring a fresh session to the committed router in one turn.
pub(super) fn restore(h: &mut Host, router: Option<&exact_route::Router>) -> Result<(), String> {
    match router {
        Some(r) if h.engine.set_router(r.clone()) != Verdict::Accepted => {
            Err("setting the router".into())
        }
        _ => Ok(()),
    }
}

/// The URL and navigation entries the engine holds, against a projection of its committed
/// router from nothing: the fresh session reaches its router by a navigation, so this is
/// what sees a navigation that projects them wrong in both.
pub(super) fn kept(e: &CoreEngine) -> Option<String> {
    let (url, entries) = crate::routing::projection::<true, true, { u32::MAX }>(
        &e.plan,
        e.session.as_ref()?,
        e.viewport,
        e.dual_screen,
        e.hinge,
    )?;
    if url != e.url {
        return Some(format!("url {} kept, {url} projected", e.url));
    }
    let (kept, fresh) = (
        format!("{:?}", e.entries.rows),
        format!("{:?}", entries.rows),
    );
    (kept != fresh).then(|| format!("entries {kept} kept, {fresh} projected"))
}

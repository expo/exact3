//! A paged served collection's page loop (LLP 1198.001 D1): one page at a time. A page's
//! reply is decoded in one pass, its rows and the next page's place together, and released
//! as one page commit; the next page's request is minted only after that commit is
//! answered, so one request or one commit is out at a time. A reply whose next place
//! would pass the declared `max-pages`, repeats a place this load already followed, or
//! leaves the first request's origin is refused before anything of it is committed: the
//! pages committed before it, and every row an earlier load left, stay as they are. A
//! reload stages beside the complete load, which stays shown until its final page.
//!
//! Every entry here is reached through [`PagingLinks`], which only
//! `CollectionLinks::with_paging` names, so a product without a paged collection links
//! none of it.

use super::*;
use exact_collection_door::{PageAck, PageCommit, PageRefused};
use exact_core_fetch::{PageFailure, PageReply};
use exact_plan::collection::Paging;
use exact_runner::failure::FailureCode;
use served::{Decoded, Served};
use std::collections::HashSet;

/// The entries a paged served collection links.
pub struct PagingLinks {
    pub(crate) read: PagedPlan,
    pub(crate) runner: &'static exact_runner::runner::PageLinks,
    pub(crate) open: fn(&Paging, &exact_runner::Request, &'static PagingLinks) -> PageSlot,
    pub(crate) reply: fn(&mut Served, Reply) -> Result<Vec<Row>, PortRefusal>,
    /// The page decoder: by field names, or, for a product that maps fields, at their
    /// pointers.
    decode: DecodePage,
    /// Whether `decode` reads mapped fields.
    pub(crate) mapped: bool,
    pub(crate) release: fn(&mut Served, Vec<Row>) -> CollectionOp,
    pub(crate) answer: AnswerPage,
    pub(crate) settle: fn(&mut Served),
    /// Whether the other links do not page `plan`: it is not served, or its decoder
    /// reads mapped fields and these do not, or the reverse.
    pub(crate) mismatched: fn(CollectionLinks, &CollectionPlan) -> bool,
    pub(crate) close: fn(&mut PageSlot),
}

type DecodePage = fn(
    &exact_plan::Plan,
    &exact_plan::FetchesRow,
    exact_plan::TypesId,
    &[String],
    &Paging,
    PageReply<'_>,
) -> (
    Result<exact_core_fetch::DecodedPage, PageFailure>,
    exact_core_fetch::Counts,
);

pub(crate) type PagedPlan =
    fn(&[u8], Admission) -> Result<(CollectionPlan, Paging), exact_plan::collection::Error>;
pub(crate) type AnswerPage = fn(
    &PageSlot,
    Result<PageAck, PageRefused>,
    (u32, &[RowField], bool),
) -> Result<OriginAnswer, &'static str>;

impl PagingLinks {
    /// The product entry for a paged served collection.
    pub const PAGED: Self = Self {
        read: CollectionPlan::decode_paged,
        runner: &exact_runner::runner::PageLinks::PAGED,
        open: PageLoop::open,
        reply: page_rows,
        decode: |plan, row, ty, _, paging, reply| {
            exact_core_fetch::decode_bound_paged_spelled(plan, row, ty, paging, reply)
        },
        mapped: false,
        release,
        answer,
        settle,
        mismatched: |links, plan| {
            let mapped = links.paging.is_some_and(|paging| paging.mapped);
            plan.declaration().served.is_none() || mapped != links.has_mapped_decoder()
        },
        close: PageLoop::close,
    };

    /// The entry for a paged collection that maps fields from pointers.
    pub const PAGED_MAPPED: Self = Self {
        decode: exact_core_fetch::decode_bound_paged,
        mapped: true,
        ..Self::PAGED
    };
}

/// Development counts of a paged load (W10): requests minted, pages released to the
/// writer and answered, and the most requests and commits out at once, which the loop
/// keeps at one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PageCounts {
    pub requests: usize,
    pub commits: usize,
    pub answered: usize,
    pub most_out: usize,
    out: usize,
}

impl PageCounts {
    fn minted(&mut self) {
        self.out += 1;
        self.most_out = self.most_out.max(self.out);
    }

    fn ended(&mut self) {
        self.out = self.out.saturating_sub(1);
    }
}

/// Seeded faults the paging checks refuse (tests only).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PageSeed {
    #[default]
    None,
    /// A next place already followed is followed again.
    RepeatedCursor,
    /// The next page is asked when its predecessor is released, before its commit.
    AskBeforeCommit,
    /// Each page's answer carries every row of the load so far, not the page's.
    WholeLoad,
    /// The next page's request URL is committed as its token, not the place it names.
    EncodedToken,
    /// The first URL is held as followed as written, not as a `Link` resolves it.
    RawFirstUrl,
    /// A staged page of a reload is shown before its load's final page publishes it.
    ShowStaged,
}

/// Every load after the first stages in its own space and is read only once its final page
/// commits; the first load is read page by page as it commits.
const FIRST_LOAD: u64 = 1;

/// The next page a reply named: its place as the source wrote it (a cursor, or the `Link`
/// URL as resolved), committed as the page's token, and the URL that asks it.
struct NextPage {
    token: String,
    url: String,
}

/// A paged load as the served source holds it: its entries, and its loop behind a box
/// whose drop and fields only those entries name, so a product without paging links none.
pub struct PageSlot {
    pub(crate) links: &'static PagingLinks,
    state: Box<dyn std::any::Any>,
}

impl PageSlot {
    pub(crate) fn state(&self) -> &PageLoop {
        self.state.downcast_ref().expect("a page loop")
    }

    pub(crate) fn state_mut(&mut self) -> &mut PageLoop {
        self.state.downcast_mut().expect("a page loop")
    }
}

/// Where one paged load stands.
pub struct PageLoop {
    paging: Paging,
    /// The first request: every next page is asked with its method and headers, and stays
    /// on its origin.
    first: exact_runner::Request,
    /// The URL of the page asked last.
    current: String,
    /// The page asked, released or committing, from 1.
    page: u32,
    /// The store's load, once page 1 committed.
    load_id: Option<u64>,
    /// The next places this load followed (the first URL among them when the next place
    /// is a `Link`): at most `max-pages`.
    seen: HashSet<String>,
    /// The released page's number and rows, until its commit is answered.
    committing: Option<(u32, Vec<Row>)>,
    /// The load the last answer read committed the page to; none for a refusal. The
    /// answer is settled with it once the runner accepts it.
    answered: std::cell::Cell<Option<u64>>,
    /// The next page, staged with the page that named it.
    next: Option<NextPage>,
    closed: bool,
    pub(crate) counts: PageCounts,
    #[cfg(test)]
    pub(crate) seed: PageSeed,
    #[cfg(test)]
    loaded: Vec<Row>,
}

impl PageLoop {
    fn open(
        paging: &Paging,
        first: &exact_runner::Request,
        links: &'static PagingLinks,
    ) -> PageSlot {
        // A `Link` names a place as it resolves it: the first URL is held in that form, so
        // a next page naming it in any other spelling is a repeat.
        let mut seen = HashSet::new();
        if paging.body_cursor().is_none() {
            let resolved = exact_core_fetch::normalized_request_url(&first.url);
            seen.insert(resolved.unwrap_or_else(|| first.url.clone()));
        }
        let mut counts = PageCounts::default();
        counts.requests = 1;
        counts.minted();
        let state = Box::new(Self {
            paging: paging.clone(),
            first: first.clone(),
            current: first.url.clone(),
            page: 1,
            load_id: None,
            seen,
            committing: None,
            answered: std::cell::Cell::new(None),
            next: None,
            closed: false,
            counts,
            #[cfg(test)]
            seed: PageSeed::None,
            #[cfg(test)]
            loaded: Vec::new(),
        });
        PageSlot { links, state }
    }

    /// Close: the next page is never asked, and an answer still out settles nothing more.
    fn close(slot: &mut PageSlot) {
        let page = slot.state_mut();
        page.closed = true;
        page.next = None;
    }

    /// The development counts of this load.
    pub fn counts(&self) -> PageCounts {
        self.counts
    }
}

fn failure(served: &Served, reason: &str, what: &str) -> PortRefusal {
    PortRefusal {
        code: FailureCode::Shape.name(),
        message: format!("{}: {what}", served.source),
        reason: reason.into(),
    }
}

/// The reply's successful HTTP response, or the refusal the ordinary declared source
/// gives any other outcome.
fn response(served: &Served, reply: Reply) -> Result<exact_runner::Response, PortRefusal> {
    let outcome = http(reply).map_err(|why| refusal(FailureCode::Error.name(), &why, ""))?;
    match outcome {
        Outcome::Response(response) if (200..300).contains(&response.status) => Ok(response),
        outcome => Err(ordinary(served, outcome)),
    }
}

/// The ordinary declared source's refusal of `outcome`: its data error, or the reply
/// outside the declared shape.
fn ordinary(served: &Served, outcome: Outcome) -> PortRefusal {
    let plan = &served.decoding;
    let fetch = &plan.fetches[served.row.0 as usize];
    let decoded =
        exact_runner::runner::decode_reply_of(plan, fetch, served.ty, &served.source, outcome);
    decoded.map_or_else(
        |why| match why {
            exact_runner::DataError::Failed(code, message, reason) => PortRefusal {
                code: code.name(),
                message,
                reason,
            },
            other => refusal(FailureCode::Error.name(), &format!("{other:?}"), ""),
        },
        |_| {
            let message = format!("{}: the reply is outside the declared shape", served.source);
            refusal(FailureCode::Shape.name(), &message, "")
        },
    )
}

/// One page's reply: its rows, converted, or why it is refused. The next page's place
/// is staged with them and followed only after their commit is answered.
fn page_rows(served: &mut Served, reply: Reply) -> Result<Vec<Row>, PortRefusal> {
    let page = served.paging.as_mut().expect("a paged source").state_mut();
    page.counts.ended();
    #[cfg(test)]
    if page.seed == PageSeed::RawFirstUrl && page.page == 1 {
        page.seen = HashSet::from([page.first.url.clone()]);
    }
    let response = response(served, reply)?;
    let slot = served.paging.as_ref().expect("a paged source");
    let (page, decode) = (slot.state(), slot.links.decode);
    let plan = &served.decoding;
    let fetch = &plan.fetches[served.row.0 as usize];
    let headers = &response.headers;
    let reply = PageReply {
        body: &response.body,
        headers,
        first_url: &page.first.url,
        current_url: &page.current,
    };
    let (decoded, counts) = decode(
        plan,
        fetch,
        served.ty,
        &served.field_pointers,
        &page.paging,
        reply,
    );
    served.counts.bytes += counts.bytes;
    served.counts.numbers += counts.numbers;
    let (value, next) = match decoded {
        Ok(decoded) => decoded,
        Err(PageFailure::Rows(Some(why))) => return Err(served.field_refusal(why, "")),
        Err(PageFailure::Rows(None)) => {
            served.counts.reread += response.body.len() as u64;
            return Err(ordinary(served, Outcome::Response(response)));
        }
        Err(PageFailure::CursorShape(pointer, actual)) => {
            let what =
                format!("the next page's cursor at `{pointer}` must be text or null, got {actual}");
            return Err(failure(served, "CursorShape", &what));
        }
        Err(PageFailure::Link(reason, fix)) => return Err(failure(served, reason, fix)),
        Err(PageFailure::CrossOriginNext(first, target, fix)) => {
            let what = format!("the next page at {target} leaves {first}; {fix}");
            return Err(failure(served, "CrossOriginNext", &what));
        }
        Err(PageFailure::InvalidRequestUrl) => {
            let what = "the page's request URL cannot be read";
            return Err(failure(served, "InvalidRequestUrl", what));
        }
    };
    let (number, max) = (page.page, u32::from(page.paging.max_pages));
    if let Some(next) = &next {
        if number >= max {
            let what = format!(
                "page {number} names a next page past `max-pages {max}`; raise `max-pages` or \
                 serve larger pages"
            );
            return Err(failure(served, "PageCapExceeded", &what));
        }
        #[cfg(test)]
        let repeated = page.seed != PageSeed::RepeatedCursor && page.seen.contains(&next.token);
        #[cfg(not(test))]
        let repeated = page.seen.contains(&next.token);
        if repeated {
            let what = format!(
                "page {number} names a next page this load already followed; serve a cursor \
                 that advances"
            );
            return Err(failure(served, "RepeatedNextCursor", &what));
        }
    }
    #[cfg(test)]
    let decoded = Decoded(&value, served::Seed::None);
    #[cfg(not(test))]
    let decoded = Decoded(&value);
    let rows = match served.convert_ranked {
        Some(convert) => convert(&served.convert, decoded),
        None => served.convert.convert_flat(decoded),
    };
    let rows = rows.map_err(|why| served.convert_refusal(why))?;
    served.counts.converted += rows.len();
    let page = served.paging.as_mut().expect("a paged source").state_mut();
    if let Some(next) = next {
        page.seen.insert(next.token.clone());
        page.next = Some(NextPage {
            token: next.token,
            url: next.url,
        });
    }
    Ok(rows)
}

/// The commit of the page whose rows were converted: the store's load once page 1 named
/// it, and the next page's place as its token.
fn release(served: &mut Served, rows: Vec<Row>) -> CollectionOp {
    let page = served.paging.as_mut().expect("a paged source").state_mut();
    let final_page = page.next.is_none();
    page.counts.commits += 1;
    page.counts.minted();
    page.committing = Some((page.page, rows.clone()));
    #[cfg(test)]
    page.loaded.extend(rows.iter().cloned());
    let next_token = page.next.as_ref().map(|next| next.token.clone());
    #[cfg(test)]
    let next_token = match page.seed {
        PageSeed::EncodedToken => page.next.as_ref().map(|next| next.url.clone()),
        _ => next_token,
    };
    let commit = PageCommit {
        load_id: page.load_id,
        page: page.page,
        final_page,
        rows,
        next_token,
    };
    #[cfg(test)]
    if page.seed == PageSeed::AskBeforeCommit {
        if let Some(NextPage { url, .. }) = page.next.take() {
            page.page += 1;
            page.counts.requests += 1;
            page.counts.minted();
            page.current = url.clone();
            served.request = Some(exact_runner::Request {
                url,
                ..page.first.clone()
            });
        }
    }
    CollectionOp::CommitPage(Box::new(commit))
}

/// The runner's form of a page's answer: the committed page's rows as the window shows
/// them, or the refusal, as a replace's refusal reads.
fn answer(
    slot: &PageSlot,
    result: Result<PageAck, PageRefused>,
    shape: (u32, &[RowField], bool),
) -> Result<OriginAnswer, &'static str> {
    let value = |row: &Row| crate::row_value(shape, row);
    let page = slot.state();
    page.answered
        .set(result.as_ref().ok().map(|ack| ack.load_id));
    let (number, rows) = page.committing.as_ref().ok_or("no page commit is out")?;
    #[cfg(test)]
    let rows = match page.seed {
        PageSeed::WholeLoad => &page.loaded,
        _ => rows,
    };
    Ok(match result {
        Ok(_) if page.closed => OriginAnswer::Served(Err(refusal(
            "collection-served",
            "the collection closed before its last page; the pages committed stay",
            "Closed",
        ))),
        Ok(ack)
            if ack.page != *number
                || page.load_id.is_some_and(|id| id != ack.load_id)
                || ack.final_page != page.next.is_none() =>
        {
            return Err("the answer names another page than the one out");
        }
        // A reload's final page publishes its whole load: shown by a read at its head.
        Ok(ack) if ack.load_id != FIRST_LOAD && ack.final_page => {
            OriginAnswer::Served(Ok(runner_head(ack.head)))
        }
        // A reload's earlier page is staged: the load shown is as it was.
        #[cfg(test)]
        Ok(ack) if ack.load_id != FIRST_LOAD && page.seed == PageSeed::ShowStaged => {
            OriginAnswer::Paged {
                head: runner_head(ack.head),
                more: true,
                rows: rows.iter().map(value).collect::<Result<_, _>>()?,
            }
        }
        Ok(ack) if ack.load_id != FIRST_LOAD => OriginAnswer::Paged {
            head: runner_head(ack.head),
            more: true,
            rows: Vec::new(),
        },
        Ok(ack) => OriginAnswer::Paged {
            head: runner_head(ack.head),
            more: !ack.final_page,
            rows: rows.iter().map(value).collect::<Result<_, _>>()?,
        },
        Err(PageRefused::Replace(ReplaceRefusal::Port(
            why @ (OriginRefusal::RecoveryRequired
            | OriginRefusal::Store(
                records::origin::StoreWhy::OpenAsCurrentWriter
                | records::origin::StoreWhy::ReopenStore,
            )),
        ))) => OriginAnswer::Served(Err(port_refusal(RECOVERY, why))),
        Err(why) => {
            let reason = format!("{why:?}");
            let reason = reason.split(['(', ' ', '{']).next().unwrap_or_default();
            OriginAnswer::Served(Err(refusal("collection-served", &why.to_string(), reason)))
        }
    })
}

/// A page's answer, accepted: the next page is staged to be asked after a commit that
/// names one, and the load ends with a final page, a refusal or a close.
fn settle(served: &mut Served) {
    let page = served.paging.as_mut().expect("a paged source").state_mut();
    let committed = page.answered.take();
    page.counts.answered += 1;
    page.counts.ended();
    page.committing = None;
    let next = page.next.take();
    let (Some(load_id), Some(NextPage { url, .. }), false) = (committed, next, page.closed) else {
        return;
    };
    page.load_id = Some(load_id);
    page.page += 1;
    page.current = url.clone();
    page.counts.requests += 1;
    page.counts.minted();
    served.request = Some(exact_runner::Request {
        url,
        ..page.first.clone()
    });
}

impl<A: Application> Collecting<A> {
    /// Development counts of a paged served collection's load.
    pub fn page_counts(&self) -> Option<PageCounts> {
        Some(self.served.as_ref()?.paging.as_ref()?.state().counts)
    }
}

#[cfg(test)]
#[path = "paged_tests.rs"]
mod paged_tests;

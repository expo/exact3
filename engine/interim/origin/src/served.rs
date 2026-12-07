//! A served collection's source (LLP 1198.001 D1, road 1): this engine asks the declared
//! source itself, under a capability of its own, when the app opens, beside the window read
//! of the stored rows. The reply's body is projected and converted to the collection's rows,
//! then released as one replace of the whole
//! collection; the writer commits it in one strict batch, and its answer tells the runner's
//! origin state the outcome. A refused reply (the request's failure, a body outside the
//! shape, a row the converter refuses) releases nothing and leaves the stored rows.

use super::*;
use exact_collection_api::source::{self, Kind as ConvertKind, View};
use exact_core_fetch::MappedFieldFailure;
use exact_plan::{FetchesId, TypesId};
use exact_runner::failure::FailureCode;

/// A capability for a served collection's request, minted by this engine's door.
#[derive(Clone, Debug)]
pub struct SourceCapability {
    ticket: Ticket,
    session: u64,
    generation: u64,
    owner: u64,
    stamp: ReplyStamp,
}

impl SourceCapability {
    pub(crate) fn info(&self) -> CapabilityInfo {
        CapabilityInfo {
            ticket: self.ticket,
            session: self.session,
            generation: self.generation,
            owner: self.owner,
            kind: Kind::OneShot,
        }
    }
}

/// Development counts of a served collection's work (W10): body bytes and number lexemes
/// the decoder read, body bytes read again to name a refused reply's failure (at most the
/// body, once, and only for a refused reply), rows converted, and replaces released with
/// their rows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServedCounts {
    pub requests: usize,
    pub bytes: u64,
    pub numbers: u64,
    pub reread: u64,
    /// Field kinds inspected to explain a refused flat reply.
    #[cfg(debug_assertions)]
    pub kind_inspections: usize,
    pub converted: usize,
    pub replaces: usize,
    pub replaced_rows: usize,
}

pub(super) type DecodeMapped =
    fn(&Served, &[u8]) -> (Result<Option<Value>, PortRefusal>, exact_core_fetch::Counts);
pub(super) type ConvertRows =
    for<'a> fn(&source::Plan, Decoded<'a>) -> Result<Vec<Row>, source::Refusal>;

/// The served collection's source, its rows' converter and the outstanding request.
pub(crate) struct Served {
    /// The collection's name, for the journal and refusals.
    name: String,
    /// The source's name, its `fetches` row and the list type it is declared to answer.
    pub(crate) source: String,
    pub(crate) row: FetchesId,
    pub(crate) ty: TypesId,
    /// The app's plan, for source projection.
    pub(crate) decoding: Plan,
    key: usize,
    second_key: Option<usize>,
    /// Per-field RFC 6901 JSON Pointers, empty when all fields use their declared names.
    pub(crate) field_pointers: Vec<String>,
    decode_mapped: Option<DecodeMapped>,
    pub(super) convert: source::Plan,
    pub(crate) convert_ranked: Option<ConvertRows>,
    /// The request, formed at admission and sent once, when the app opens; for a paged
    /// collection, each next page's, staged after its predecessor's commit.
    pub(crate) request: Option<exact_runner::Request>,
    /// A paged collection's load; none for a flat one, which pays a pointer.
    pub(crate) paging: Option<crate::paged::PageSlot>,
    /// Its work, until the carrier takes it.
    work: Option<Work<SourceCapability>>,
    /// The request's ticket and where it stands, once asked.
    asked: Option<(Ticket, Asked)>,
    /// The ticket cancelled at close, for the carrier to stop carrying.
    cancelled: Vec<Ticket>,
    /// Rows a reply converted, until they are released as one replace.
    rows: Option<Vec<Row>>,
    /// Replaces released and not yet answered: counted where they are minted and spent.
    out: usize,
    pub(super) counts: ServedCounts,
    #[cfg(test)]
    pub(crate) seed: Seed,
}

/// Where the one request stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Out,
    Answered,
    Cancelled,
}

/// Seeded excess work and faults the served checks refuse (tests only).
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Seed {
    #[default]
    None,
    /// The converter runs twice over the reply.
    ConvertTwice,
    /// The adapter yields a row's last two fields in each other's place.
    FieldsReordered,
    /// Each row is released as a replace of its own.
    ReplacePerRow,
    /// A refused reply's page is staged before the converter finished: an empty replace.
    StagedBeforeConvert,
    /// Rows convert individually instead of as one reply, skipping composite-key checks.
    SkipDuplicateCompositeKey,
    /// Inspect the kinds of fields in a reply even when projection succeeds.
    #[cfg(debug_assertions)]
    InspectSuccessfulRows,
}

impl Served {
    /// The source of `plan`'s served declaration, admitted: called with no arguments and
    /// naming no kept secret, which this slice does not send (refused by name), with the
    /// converter for the collection `parts` declare.
    pub(crate) fn new(
        plan: &CollectionPlan,
        parts: &catalog::Parts,
        shape: u32,
        links: CollectionLinks,
    ) -> Result<Self, String> {
        let (inner, declaration) = (plan.plan(), plan.declaration());
        let name = declaration.name.clone();
        let served_part = declaration
            .served
            .as_ref()
            .ok_or_else(|| format!("collection {name:?} is not served"))?;
        let row = served_part.source;
        let fetch = inner.fetches.get(row.0 as usize).ok_or_else(|| {
            format!("collection {name:?}: its source's request is not in the plan")
        })?;
        let declared = &inner.sources[fetch.source.0 as usize];
        let source = inner.str(declared.name).to_owned();
        let rows = inner.type_(declared.ty);
        if rows.kind != TypeKind::List || rows.elem != Some(declaration.shape) {
            return Err(format!(
                "collection {name:?} is served by `{source}`, which does not answer a list of \
                 the collection's rows; serve it from a source declared `as shape {}[]`",
                inner.str(inner.type_(declaration.shape).name)
            ));
        }
        let request = exact_runner::runner::request_of(inner, fetch, &source, &[], |_| None)
            .map_err(|why| {
                format!(
                    "collection {name:?} is served by `{source}`, whose request cannot be sent: \
                     {why:?}; a served collection's source names no kept secret in this slice"
                )
            })?;
        if let Some((header, _)) = request
            .headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case("Authorization"))
        {
            return Err(format!(
                "collection {name:?}: remove the `{header}` header from source `{source}`"
            ));
        }
        let convert = parts
            .with_collection(shape, |collection| match links.ranked {
                Some(ranked) => (ranked.prepare)(
                    &collection,
                    parts.served_position.expect("checked served order"),
                ),
                None => source::Plan::new(&collection),
            })
            .map_err(|why| format!("collection {name:?}: its rows cannot be served: {why:?}"))?
            .bound_number_keys();
        let start = inner.type_(declaration.shape).fields.start;
        let key = (declaration.key.0 - start) as usize;
        let second_key = served_part.second_key.map(|id| (id.0 - start) as usize);
        let field_pointers = served_part.field_pointers.clone();
        // The links were checked against the plan: they page exactly when it carries paging.
        let paging = (links.paging)
            .zip(plan.paging())
            .map(|(links, paging)| (links.open)(paging, &request, links));
        Ok(Self {
            name,
            source,
            row,
            ty: declared.ty,
            decoding: inner.clone(),
            key,
            second_key,
            field_pointers,
            decode_mapped: links.decode_mapped,
            convert,
            convert_ranked: links.ranked.map(|ranked| ranked.convert),
            request: Some(request),
            paging,
            work: None,
            asked: None,
            cancelled: Vec::new(),
            rows: None,
            out: 0,
            counts: ServedCounts::default(),
            #[cfg(test)]
            seed: Seed::None,
        })
    }

    /// The request, once: its work under `capability`, and the journal's line for it in
    /// the form the runner writes for a request it enqueues.
    fn ask(&mut self, capability: SourceCapability) -> Option<(Work<SourceCapability>, String)> {
        let request = self.request.take()?;
        let ticket = capability.ticket;
        self.asked = Some((ticket, Asked::Out));
        self.counts.requests += 1;
        let line = format!(
            "request {ticket} ({}): {} {}",
            self.name, request.method, request.url
        );
        let work = Work {
            capability,
            target: self.name.clone(),
            method: request.method,
            url: request.url,
            headers: request.headers,
            body: request.body,
            forced: false,
        };
        Some((work, line))
    }

    pub(super) fn decode_mapped(
        &self,
        body: &[u8],
    ) -> (Result<Option<Value>, PortRefusal>, exact_core_fetch::Counts) {
        let plan = &self.decoding;
        let fetch = &plan.fetches[self.row.0 as usize];
        let (value, counts) =
            exact_core_fetch::decode_bound_mapped(plan, fetch, self.ty, &self.field_pointers, body);
        let value = value
            .transpose()
            .map_err(|why| self.field_refusal(why, "FieldKind"));
        (value, counts)
    }

    pub(crate) fn field_refusal(&self, why: MappedFieldFailure, reason: &str) -> PortRefusal {
        let at = self.location(Some(why.row), why.slot);
        let message = if why.actual == "missing" && reason.is_empty() {
            format!(
                "{}: {at} is missing or not of its declared type",
                self.source
            )
        } else {
            format!(
                "{}: {at} expected {}, got {}",
                self.source, why.expected, why.actual
            )
        };
        PortRefusal {
            code: "shape",
            message,
            reason: reason.into(),
        }
    }

    /// The rows of `reply` or their refusal. A field mismatch names its row and path.
    /// Data errors keep the ordinary declared source's code, message and reason.
    /// The store applies the collection's declared order when it writes the rows.
    fn rows(&mut self, reply: Reply) -> Result<Vec<Row>, PortRefusal> {
        let refused = |why: exact_runner::DataError| match why {
            exact_runner::DataError::Failed(code, message, reason) => PortRefusal {
                code: code.name(),
                message,
                reason,
            },
            other => refusal(FailureCode::Error.name(), &format!("{other:?}"), ""),
        };
        let outcome = http(reply).map_err(|why| refusal(FailureCode::Error.name(), &why, ""))?;
        let plan = &self.decoding;
        let fetch = &plan.fetches[self.row.0 as usize];
        let ordinary = |outcome| {
            let decoded =
                exact_runner::runner::decode_reply_of(plan, fetch, self.ty, &self.source, outcome);
            decoded.map_or_else(refused, |_| {
                let message = format!("{}: the reply is outside the declared shape", self.source);
                refusal(FailureCode::Shape.name(), &message, "")
            })
        };
        let response = match outcome {
            Outcome::Response(response) if (200..300).contains(&response.status) => response,
            outcome => return Err(ordinary(outcome)),
        };
        let mut field_failure = None;
        let value = match self.decode_mapped {
            Some(decode) => {
                let (value, counts) = decode(self, &response.body);
                self.counts.bytes += counts.bytes;
                self.counts.numbers += counts.numbers;
                value?
            }
            None => {
                let (value, why, counts) =
                    exact_core_fetch::decode_bound_flat(plan, fetch, self.ty, &response.body);
                self.counts.bytes += counts.bytes;
                self.counts.numbers += counts.numbers;
                #[cfg(debug_assertions)]
                {
                    self.counts.kind_inspections += counts.kind_inspections;
                }
                field_failure = why;
                value
            }
        };
        let Some(value) = value else {
            // The ordinary decoder decides data errors before a shape refusal is enriched.
            self.counts.reread += response.body.len() as u64;
            let ordinary = ordinary(Outcome::Response(response));
            return Err(match field_failure {
                Some(why) if ordinary.code == "shape" => self.field_refusal(why, ""),
                _ => ordinary,
            });
        };
        #[cfg(all(test, debug_assertions))]
        if self.seed == Seed::InspectSuccessfulRows {
            if let Value::List(items) = &value {
                for item in items.iter() {
                    if let Value::Record(fields) = item {
                        for field in fields.iter() {
                            std::hint::black_box(field.is_str());
                            self.counts.kind_inspections += 1;
                        }
                    }
                }
            }
        }
        #[cfg(test)]
        if self.seed == Seed::ConvertTwice {
            let _ = self.convert.convert(Decoded(&value, self.seed));
            self.counts.converted += list_len(&value);
        }
        #[cfg(test)]
        let decoded = Decoded(&value, self.seed);
        #[cfg(not(test))]
        let decoded = Decoded(&value);
        #[cfg(test)]
        if self.seed == Seed::StagedBeforeConvert {
            self.rows = Some(Vec::new());
        }
        #[cfg(test)]
        if self.seed == Seed::SkipDuplicateCompositeKey {
            return self.convert_each_row(&value);
        }
        let rows = match self.convert_ranked {
            Some(convert) => convert(&self.convert, decoded),
            None => self.convert.convert_flat(decoded),
        };
        let rows = rows.map_err(|why| self.convert_refusal(why))?;
        self.counts.converted += rows.len();
        Ok(rows)
    }

    fn field_name(&self, slot: usize) -> Option<&str> {
        let plan = &self.decoding;
        let record = plan.type_(plan.type_(self.ty).elem?);
        let field = plan.field(record.fields.iter().nth(slot)?);
        Some(plan.str(field.name))
    }

    /// Name the row by its place and the field by its name and JSON Pointer.
    fn location(&self, row: Option<usize>, slot: Option<usize>) -> String {
        match (
            row,
            slot.and_then(|slot| self.field_name(slot).map(|name| (slot, name))),
        ) {
            (Some(row), Some((slot, field))) => {
                let (slash, path) = self
                    .field_pointers
                    .get(slot)
                    .filter(|path| !path.is_empty())
                    .map_or(("/", field), |path| ("", path.as_str()));
                format!("row {} field `{field}` at `{slash}{path}`", row + 1)
            }
            (Some(row), None) => format!("row {}", row + 1),
            (None, _) => "the reply".to_owned(),
        }
    }

    /// A converter's refusal as `failure(x)` reads it.
    pub(crate) fn convert_refusal(&self, why: source::Refusal) -> PortRefusal {
        let slot = why
            .field
            .and_then(|number| number.checked_sub(1))
            .map(|n| n as usize);
        let is_key = slot.is_some_and(|slot| slot == self.key || Some(slot) == self.second_key);
        let at = self.location(why.row, slot);
        let (what, reason) = match why.kind {
            ConvertKind::Case => ("is missing or not of its declared type", ""),
            ConvertKind::InexactNumber if is_key => (
                "must be an integer of magnitude at most 2^53 - 1",
                "InexactNumber",
            ),
            ConvertKind::InexactNumber => {
                ("is not a number its field holds exactly", "InexactNumber")
            }
            ConvertKind::RepeatedKey => ("repeats a key an earlier row holds", "RepeatedKey"),
            ConvertKind::ProjectionTooWide => (
                "is too long to order the collection by",
                "ProjectionTooWide",
            ),
        };
        PortRefusal {
            code: "shape",
            message: format!("{}: {at} {what}", self.source),
            reason: reason.into(),
        }
    }

    /// The replaces to release: one of every row a reply converted.
    fn take_rows(&mut self) -> Vec<Vec<Row>> {
        let Some(rows) = self.rows.take() else {
            return Vec::new();
        };
        #[cfg(test)]
        if self.seed == Seed::ReplacePerRow {
            self.counts.replaces += rows.len();
            self.counts.replaced_rows += rows.len();
            return rows.into_iter().map(|row| vec![row]).collect();
        }
        self.counts.replaces += 1;
        self.counts.replaced_rows += rows.len();
        vec![rows]
    }
}

/// Whether a stored row holds a number key past the exact range.
pub(crate) fn inexact(presented: &records::Presented) -> bool {
    (presented.row.fields.iter())
        .any(|field| matches!(field, records::Value::Signed(n) if n.unsigned_abs() > source::NUMBER_KEY_MAX))
}

#[cfg(test)]
fn list_len(value: &Value) -> usize {
    match value {
        Value::List(items) => items.len(),
        _ => 0,
    }
}

/// A decoded reply as the converter views it: a list of records whose fields are in the
/// shape's declared order (the order `decode_bound` builds them in, whatever order the
/// reply's members have), each number the text of its lexeme.
#[derive(Clone, Copy)]
pub(crate) struct Decoded<'a>(pub(crate) &'a Value, #[cfg(test)] pub(crate) Seed);

impl<'a> View<'a> for Decoded<'a> {
    fn list(self) -> Option<impl Iterator<Item = Self>> {
        match self.0 {
            Value::List(items) => Some(items.iter().map(move |item| self.with(item))),
            _ => None,
        }
    }

    fn record(self) -> Option<impl Iterator<Item = Self>> {
        let Value::Record(fields) = self.0 else {
            return None;
        };
        let (n, reordered) = (fields.len(), self.reordered());
        let place = move |i: usize| match reordered && n >= 2 && i + 2 >= n {
            true => 2 * n - 3 - i,
            false => i,
        };
        Some((0..n).map(move |i| self.with(&fields[place(i)])))
    }

    fn option(self) -> Option<Option<Self>> {
        match self.0 {
            Value::Option(inner) => Some(inner.as_deref().map(|inner| self.with(inner))),
            _ => None,
        }
    }

    fn text(self) -> Option<&'a str> {
        self.0.as_str()
    }

    fn boolean(self) -> Option<bool> {
        match self.0 {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

impl<'a> Decoded<'a> {
    /// Whether the seed reorders a record's fields; never outside tests.
    fn reordered(self) -> bool {
        #[cfg(test)]
        return self.1 == Seed::FieldsReordered;
        #[cfg(not(test))]
        false
    }

    fn with(self, value: &'a Value) -> Self {
        Decoded(
            value,
            #[cfg(test)]
            self.1,
        )
    }
}

impl<A: Application> Collecting<A> {
    /// Development counts of the served collection's work.
    pub fn served_counts(&self) -> Option<ServedCounts> {
        self.served.as_ref().map(|served| served.counts)
    }

    /// Ask the served collection's source, once, when the app opens: its work joins what
    /// the carrier takes, and the runner's journal records the request.
    pub(crate) fn ask_served(&mut self) {
        let ticket = self.door.next;
        let Some(served) = self.served.as_mut() else {
            return;
        };
        // Wrapping would take 2^64 issued operations.
        self.door.next += 1;
        let (info, stamp) = self.door.epoch.issue_for_owner(self.session, ticket, OWNER);
        let capability = SourceCapability {
            ticket,
            session: info.session,
            generation: info.generation,
            owner: info.owner,
            stamp,
        };
        let Some((work, line)) = served.ask(capability) else {
            return;
        };
        served.work = Some(work);
        if let Some(runner) = self.engine.selected_runner() {
            runner.log(line);
        }
    }

    /// Close the served collection: its outstanding request is cancelled, so its reply
    /// changes nothing.
    pub fn close_served(&mut self) {
        if let Some(served) = self.served.as_mut() {
            if let Some((ticket, asked @ Asked::Out)) = served.asked.as_mut() {
                *asked = Asked::Cancelled;
                served.cancelled.push(*ticket);
            }
        }
        if let Some(served) = self.served.as_mut() {
            served.work = None;
            // A paged load's page not yet released, and its next page, are dropped.
            if let Some(page) = served.paging.as_mut() {
                (page.links.close)(page);
                served.rows = None;
                served.request = None;
            }
        }
    }

    /// Served replies whose rows the writer has not answered: released and unanswered, or
    /// converted and not yet released. Not edits, so not part of [`Collecting::unsaved`].
    /// An origin collection reads one pointer.
    pub fn unstored_replies(&self) -> usize {
        (self.served.as_ref()).map_or(0, |s| s.out + usize::from(s.rows.is_some()))
    }

    /// A replace's capability was spent by its answer.
    pub(crate) fn replace_answered(&mut self) {
        if let Some(served) = self.served.as_mut() {
            served.out -= 1;
        }
    }

    /// A paged collection's page answered and accepted: the loop settles it, and a next
    /// page it staged is asked.
    pub(crate) fn page_answered(&mut self) {
        let Some(served) = self.served.as_mut() else {
            return;
        };
        let Some(settle) = served.paging.as_ref().map(|page| page.links.settle) else {
            return;
        };
        settle(served);
        self.ask_next_page();
    }

    /// Ask a paged collection's next page when its loop staged one after the first.
    pub(crate) fn ask_next_page(&mut self) {
        let staged = self.served.as_ref().is_some_and(|served| {
            served.paging.is_some() && served.request.is_some() && served.asked.is_some()
        });
        if staged {
            self.ask_served();
        }
    }

    /// The served request's work, once, for the carrier.
    pub(crate) fn take_source_work(&mut self) -> Option<Work<SourceCapability>> {
        self.served.as_mut()?.work.take()
    }

    pub(crate) fn take_served_cancelled(&mut self) -> Vec<Ticket> {
        (self.served.as_mut()).map_or_else(Vec::new, |served| std::mem::take(&mut served.cancelled))
    }

    /// The replaces a reply's rows release, each with a capability of its own.
    pub(crate) fn take_replaces(&mut self) -> Vec<CollectionWork<CollectionCapability>> {
        let batches = (self.served.as_mut()).map_or_else(Vec::new, |served| {
            let batches = served.take_rows();
            served.out += batches.len();
            batches
        });
        let mut out = Vec::with_capacity(batches.len());
        for rows in batches {
            let served = self.served.as_mut().expect("rows of a served reply");
            let (kind, op) = match served.paging.as_ref().map(|page| page.links.release) {
                Some(release) => (CollectionKind::Page, release(served, rows)),
                None => (CollectionKind::Replace, CollectionOp::Replace { rows }),
            };
            let capability = self.mint(kind, None, 0);
            out.push(CollectionWork { capability, op });
        }
        out
    }

    /// Whether a reply to the served request may be delivered under `capability`, checked
    /// as the door checks one (the session, the construction, the ticket outstanding),
    /// before a recording host saves the reply.
    pub(crate) fn admit_served(&self, capability: &SourceCapability) -> Result<(), Verdict> {
        if capability.session != self.session {
            return Err(Verdict::WrongSession);
        }
        let construction = Construction {
            session: capability.session,
            generation: capability.generation,
            stamp: capability.stamp,
        };
        (self.door.epoch).check_construction(self.session, &construction, |_| true)?;
        let (Some(served), Some(_)) = (self.served.as_ref(), self.engine.selected_runner_ref())
        else {
            return Err(Verdict::UnknownCapability);
        };
        match served.asked {
            Some((ticket, Asked::Out)) if ticket == capability.ticket => Ok(()),
            Some((ticket, Asked::Answered)) if ticket == capability.ticket => {
                Err(Verdict::Consumed)
            }
            Some((ticket, Asked::Cancelled)) if ticket == capability.ticket => {
                Err(Verdict::Cancelled)
            }
            _ => Err(Verdict::UnknownCapability),
        }
    }

    /// The served request's reply, admitted by [`Collecting::admit_served`]. It spends the
    /// ticket and is a turn of that ticket, so a recording session journals the reply with
    /// it: rows a reply converted wait to be released as one replace, and the turn writes
    /// nothing; a refused reply is told to the runner's origin state as its failure,
    /// keeping the rows. A call's or a durable answer to the HTTP request is refused as the
    /// ordinary engine refuses one, `ReplyRefused`, and fails the request. A reply after
    /// close is cancelled and changes nothing.
    pub(crate) fn deliver_served(
        &mut self,
        capability: &SourceCapability,
        reply: Reply,
    ) -> Verdict {
        if let Err(verdict) = self.admit_served(capability) {
            return verdict;
        }
        let served = self.served.as_mut().expect("admitted");
        served.asked = Some((capability.ticket, Asked::Answered));
        let http = matches!(reply, Reply::Response { .. } | Reply::Failed { .. });
        let answer = match http {
            false => {
                let message = format!("{}: an answer that is not an HTTP reply", served.source);
                OriginAnswer::Served(Err(refusal(FailureCode::Error.name(), &message, "")))
            }
            true => match match served.paging.as_ref().map(|page| page.links.reply) {
                Some(page_rows) => page_rows(served, reply),
                None => served.rows(reply),
            } {
                Ok(rows) => {
                    served.rows = Some(rows);
                    OriginAnswer::Sourced
                }
                Err(why) => OriginAnswer::Served(Err(why)),
            },
        };
        let verdict = self.deliver_origin(capability.ticket, answer);
        match http {
            true => verdict,
            false => Verdict::ReplyRefused,
        }
    }
}

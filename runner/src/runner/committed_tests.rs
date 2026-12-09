//! The document and a turn's state move together (LLP 1196 D1b item 6). An action changes
//! a visible label and an animated font weight and sends a mutation. When the kernel
//! reports a defect of its own at the font rows' presentation, after the document has
//! advanced, the turn is committed: its slot, its pending request and its send stand,
//! and the error says so. When a staged commit is refused before it finishes, the tree
//! and the state both go back. Every turn that shares the action's conclusion keeps the
//! same rule: a reply, a queue's delivery, a route, and an origin collection's edit and
//! its owed publication.
use super::*;
use crate::instance::RefusalFault;
use crate::{Answer, Outcome, Store};
use exact_plan::collection::{CollectionPlan, WriteSite};
use std::cell::RefCell;
use std::rc::Rc;

impl<D: DataSource> Runner<D> {
    /// The seam: the kernel's own defect at the presentation's apply, when a test arms it.
    pub(super) fn seeded_presentation(&self) -> Result<(), exact_kernel::KernelError> {
        let internal = exact_kernel::ApplyError::Internal {
            op_index: 0,
            what: "seeded".into(),
        };
        self.refusal_checkpoint("presentation")
            .map_err(|_| exact_kernel::KernelError::Apply(internal))
    }
}

/// Every send is answered later, with 1; but `save(2)` is answered at once, with 2.
struct Later;
impl DataSource for Later {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
    fn answer(&mut self, _: &mut Store, _: &str, args: &[Value]) -> Result<Answer, DataError> {
        Ok(match args.first() {
            Some(Value::Number(n)) if *n == 2. => Answer::Now(Value::Number(2.)),
            _ => Answer::Later(crate::Request::continuation(1)),
        })
    }
    fn parse(
        &mut self,
        _: &mut Store,
        _: &str,
        _: &[Value],
        _: Outcome,
    ) -> Result<Answer, DataError> {
        Ok(Answer::Now(Value::Number(1.)))
    }
}

const ACTION: &str = r#"shape Amount
  value: number
component App
  state label = "old"
  state heavy = false
  mutation saved as shape Amount
  action go
    label = "new"
    heavy = true
    send saved = save()
  action seek
    label = "new"
    heavy = true
    send saved = save()
    scrollIntoView("feed", "r80")
  view
    column
      text label testId="label" font-weight=(heavy ? 700 : 300) transition="font-weight 400ms linear"
"#;

const LIST: &str = r#"      list id="feed" virtualized=true height=60 estimated-item-height=20
        for j in range(100) key=`r${j}`
          text `${j}`
"#;

/// A runner over the action's plan: with no list and no lists row, or with both.
fn boot(list: bool) -> Runner<Later> {
    let source = if list {
        format!("{ACTION}{LIST}")
    } else {
        ACTION.replace("    scrollIntoView(\"feed\", \"r80\")\n", "")
    };
    let plan = contract::compile(&source).unwrap();
    let links = RunnerLinks {
        lists: RunnerLinks::ALL.lists.filter(|_| list),
        ..RunnerLinks::ALL
    };
    let kernel = exact_kernel::Kernel::with_monospace();
    let (delivery, viewport) = Default::default();
    Runner::boot_with_delivery_linked(
        links,
        plan,
        Later,
        kernel,
        None,
        vec![],
        delivery,
        viewport,
        "/",
    )
    .unwrap()
}

/// Where the turn left the label, in the document and in its slot, and what it left of
/// the send: the mutation pending, its request in flight and handed to the host.
#[derive(Debug, PartialEq)]
struct Left {
    document: String,
    slot: String,
    sent: (bool, usize, usize),
}

fn left(r: &Runner<Later>) -> Left {
    let label = r.kernel.find_first_by_test_id("label").unwrap();
    let text = r.kernel.node_by_key(label).unwrap().props;
    let slot = r.slots.iter().find_map(|v| v.as_str()).unwrap();
    Left {
        document: text.str(exact_kernel::PropId::Text).unwrap().into(),
        slot: slot.into(),
        sent: (r.pending_mut[0], r.pending.len(), r.requests.len()),
    }
}

fn advanced() -> Left {
    Left {
        document: "new".into(),
        slot: "new".into(),
        sent: (true, 1, 1),
    }
}

fn as_it_was() -> Left {
    Left {
        document: "old".into(),
        slot: "old".into(),
        sent: (false, 0, 0),
    }
}

/// Arm a refusal at `point`, for the next turn that reaches it.
fn arm<D: DataSource>(r: &mut Runner<D>, point: &'static str) -> Rc<RefCell<RefusalFault>> {
    let fault = Rc::new(RefCell::new(RefusalFault {
        point,
        skip: 0,
        hits: 0,
        operations: Vec::new(),
    }));
    r.refusal_fault = Some(fault.clone());
    fault
}

/// Run `action` with a refusal armed at `point`: the error, and what the turn left.
fn refused_at(list: bool, action: &str, point: &'static str) -> (RunnerError, Left) {
    let mut r = boot(list);
    assert_eq!(left(&r), as_it_was());
    let fault = arm(&mut r, point);
    let error = r.act(action, vec![]).expect_err(point);
    assert_eq!(fault.borrow().hits, 1, "{point} was not reached once");
    (error, left(&r))
}

#[test]
fn an_error_after_a_one_phase_commit_keeps_the_turns_state_and_says_committed() {
    let (error, left) = refused_at(false, "go", "presentation");
    assert_eq!(left, advanced(), "{error:?}");
    assert!(error.committed(), "{error:?}");
}

#[test]
fn an_error_after_a_staged_commit_finished_keeps_the_turns_state_and_says_committed() {
    let (error, left) = refused_at(true, "seek", "presentation");
    assert_eq!(left, advanced(), "{error:?}");
    assert!(error.committed(), "{error:?}");
}

#[test]
fn a_staged_commit_refused_before_it_finishes_puts_back_the_tree_and_the_state() {
    let (error, left) = refused_at(true, "seek", "into_view");
    assert_eq!(left, as_it_was(), "{error:?}");
    assert!(!error.committed(), "{error:?}");
}

/// A runner over `source`, with every link.
fn booted<D: DataSource>(source: &str, data: D) -> Runner<D> {
    let plan = contract::compile(source).unwrap();
    let kernel = exact_kernel::Kernel::with_monospace();
    Runner::boot(plan, data, kernel, Default::default(), "/").unwrap()
}

/// The document's text at the label.
fn shown<D: DataSource>(r: &Runner<D>) -> String {
    let label = r.kernel.find_first_by_test_id("label").unwrap();
    let text = r.kernel.node_by_key(label).unwrap().props;
    text.str(exact_kernel::PropId::Text).unwrap().into()
}

/// Whether the armed turn failed at the presentation, once, and said it was committed.
fn committed_at_presentation<T>(
    fault: &Rc<RefCell<RefusalFault>>,
    result: Result<T, RunnerError>,
) -> bool {
    let error = result.err().expect("the presentation fails");
    assert_eq!(fault.borrow().hits, 1, "{error:?}");
    error.committed()
}

fn ok() -> Outcome {
    Outcome::Response(crate::Response {
        status: 200,
        headers: Vec::new(),
        body: b"{}".to_vec(),
    })
}

/// The label shows the mutation's answer, and is heavy once it shows `<heavy-at>`; the
/// mutation's sends are delivered in `<mode>`.
const ANSWERS: &str = r#"component App
  mutation saved as shape number<mode>
  derive n = match saved { case some(a) => a, case none => 0 }
  action first
    send saved = save(1)
  action second
    send saved = save(2)
  action third
    send saved = save(3)
  view
    column
      text `${n}` testId="label" font-weight=(n == <heavy-at> ? 700 : 300) transition="font-weight 400ms linear"
"#;

#[test]
fn an_error_after_a_replys_commit_keeps_the_answer_and_says_committed() {
    let source = ANSWERS.replace("<mode>", "").replace("<heavy-at>", "1");
    let mut r = booted(&source, Later);
    r.act("first", vec![]).unwrap();
    let asked = r.take_requests().remove(0);
    assert_eq!((shown(&r).as_str(), r.pending.len()), ("0", 1));
    let fault = arm(&mut r, "presentation");
    let result = r.fulfill(asked.ticket, ok());
    assert!(committed_at_presentation(&fault, result));
    // The answer stands in the document and its slot, and its request is spent: a
    // refused reply's request would be back in flight, and then released as failed.
    assert_eq!((shown(&r).as_str(), r.pending.len()), ("1", 0));
    assert_eq!(
        (r.pending_mut[0], r.failed_mut[0].is_some()),
        (false, false)
    );
}

#[test]
fn an_error_after_a_queues_delivery_keeps_the_delivery_and_the_queue_goes_on() {
    let source = ANSWERS
        .replace("<mode>", " queue")
        .replace("<heavy-at>", "2");
    let mut r = booted(&source, Later);
    for action in ["first", "second", "third"] {
        r.act(action, vec![]).unwrap();
    }
    let asked = r.take_requests().remove(0);
    r.fulfill(asked.ticket, ok()).unwrap();
    assert_eq!((shown(&r).as_str(), r.queues.waiting[0].len()), ("1", 2));
    // The head is delivered and answered at once, in a commit of its own.
    let fault = arm(&mut r, "presentation");
    let at = r.now_ms();
    let result = r.advance(at);
    assert!(committed_at_presentation(&fault, result));
    // The delivered send does not wait again, and the queue is not held as a refused
    // delivery holds it: the send behind it is asked next.
    assert_eq!((shown(&r).as_str(), r.queues.waiting[0].len()), ("2", 1));
    assert!(r.queues.stalled[0].is_none());
    r.refusal_fault = None;
    r.advance(at).unwrap();
    assert_eq!((r.queues.waiting[0].len(), r.take_requests().len()), (0, 1));
}

const ROUTES: &str = r#"routes nav
  home "/"
    away "/away"
  notfound
component App
  view
    column
      text top(nav).name testId="label" font-weight=(top(nav).name == "away" ? 700 : 300) transition="font-weight 400ms linear"
"#;

#[test]
fn an_error_after_a_routes_commit_keeps_the_route_and_says_committed() {
    let mut r = booted(ROUTES, Later);
    r.take_router_change();
    assert_eq!(shown(&r), "home");
    let fault = arm(&mut r, "presentation");
    let result = r.host_go("/away");
    assert!(committed_at_presentation(&fault, result));
    // The document, the router's slot and the change the host hears all stand at the
    // route: going there again leaves the router as it is.
    assert_eq!(shown(&r), "away");
    assert_eq!(r.take_router_change().map(|c| c.url), Some("/away".into()));
    r.refusal_fault = None;
    assert!(r.host_go("/away").unwrap().is_none());
}

/// The source of a runner whose plan has an origin collection. Every commit's conclusion
/// reaches the collection through it, as the selected engine's source does.
#[derive(Default)]
pub(super) struct Collected(Option<Box<OriginState>>, CaptureEntry<Collected>);
impl DataSource for Collected {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
    fn keep_sent(
        &mut self,
        _: &Store,
        let_go: &[crate::InFlight<'_>],
        refused: bool,
    ) -> Vec<Option<u64>> {
        if let Some(state) = self.0.as_deref_mut() {
            state.concluded(refused);
        }
        vec![None; let_go.len()]
    }
}

impl Collected {
    fn origin_hooks() -> OriginHooks<Self> {
        OriginHooks::new(
            |source| source.1,
            |source| source.0.as_deref(),
            |source| source.0.as_deref_mut(),
        )
    }
}

/// The label is heavy once an action says so or the collection has failed.
const COLLECTION: &str = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  state heavy = false
  action add
    heavy = true
    write notes.add(Note(title="a"))
  action nudge
    heavy = true
  view
    column
      text testId="label" font-weight=((heavy || failed(notes)) ? 700 : 300) transition="font-weight 400ms linear" failed(notes) ? "failed" : "fine"
      list virtualized=true height=384 estimated-item-height=48
        for n in notes
          row height=48
            text n.title
"#;

fn collecting() -> Runner<Collected> {
    collecting_from(COLLECTION, |_, _| None, live())
}

fn live() -> Draws {
    Draws::Live(Box::new(|| [7; 16]))
}

/// A runner over `source`'s collection plan, lowered for the port, with the collection's
/// state installed: the window in a root slot of its own, initialised as the declared
/// repeat's subject is. `read` gives each site's set field places, once a site, at open;
/// a test may hand-make the site as it reads it.
pub(super) fn collecting_from(
    source: &str,
    mut read: impl FnMut(&CollectionPlan, &mut WriteSite) -> Option<Vec<u32>>,
    draws: Draws,
) -> Runner<Collected> {
    use exact_plan::{SlotsId, SlotsRow, TypeKind, TypesId, TypesRow};
    let file = contract_syntax::parse(source).unwrap();
    let checked = contract_types::check(&file, contract_lower::tags::style).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let lowered = contract_lower::lower_with_collection_port(&checked, &analysis, None).unwrap();
    let contract_lower::LoweredPlan::Collection(opened, _) = lowered else {
        panic!("a collection selects an envelope");
    };
    let mut declaration = opened.declaration().clone();
    let sets = (declaration.sites.iter_mut().enumerate())
        .filter_map(|(at, site)| read(&opened, site).map(|places| (at, places)))
        .collect();
    let mut plan = Plan::decode(&opened.plan().encode()).unwrap();
    let shape = declaration.shape;
    let key_index = (declaration.key.0 - plan.type_(shape).fields.start) as usize;
    let rows = |t: &TypesRow| t.kind == TypeKind::List && t.elem == Some(shape);
    let list = plan.types.iter().position(rows).unwrap_or_else(|| {
        plan.types.push(TypesRow {
            kind: TypeKind::List,
            elem: Some(shape),
            fields: Default::default(),
            name: plan.types[shape.0 as usize].name,
        });
        plan.types.len() - 1
    });
    let window = SlotsId(plan.slots.len() as u32);
    plan.slots.push(SlotsRow {
        name: plan.types[shape.0 as usize].name,
        ty: TypesId(list as u32),
        init: plan.regions[declaration.region.0 as usize].subject,
        owner: None,
        late: false,
        persist: false,
    });
    let kernel = exact_kernel::Kernel::with_monospace();
    let selection =
        RunnerSelection::from(RunnerLinks::ALL).with_origin_hooks(Some(Collected::origin_hooks()));
    let mut r = Runner::boot_fresh_with_delivery_linked(
        selection,
        plan,
        Collected::default(),
        kernel,
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    let projected = declaration.projected_order().map(|(field, descending)| {
        let index = field.0 as usize - (declaration.key.0 as usize - key_index);
        (index, descending, &ProjectedOrderLinks::PROJECTED)
    });
    let state = OriginState::new(declaration, window, key_index, sets, 384., 1, draws)
        .with_projected_order(projected);
    r.data.0 = Some(Box::new(state));
    r
}

pub(super) fn collection(r: &mut Runner<Collected>) -> &mut OriginState {
    r.data.0.as_deref_mut().unwrap()
}

/// How many code units each action runs, by name.
fn units<D: DataSource>(r: &Runner<D>) -> Vec<(String, usize)> {
    (r.plan.actions.iter().enumerate())
        .map(|(at, row)| {
            let walked = Runner::action_units(
                &r.plan,
                &r.data,
                r.origin_hooks,
                ActionsId(at as u32),
                row.body,
            );
            (r.plan.str(row.name).to_owned(), walked.count())
        })
        .collect()
}

#[test]
fn an_action_runs_its_body_then_its_write_arguments_and_an_unmarked_one_its_body_alone() {
    let named = |pairs: &[(&str, usize)]| -> Vec<(String, usize)> {
        pairs.iter().map(|(n, c)| (n.to_string(), *c)).collect()
    };
    // `add` holds one marker; `nudge` none, so it walks the one unit every action walked
    // before write arguments were units.
    assert_eq!(units(&collecting()), named(&[("add", 2), ("nudge", 1)]));
    // A set's marker is walked as the others: its argument is one more unit, and a
    // `measure` there is prepared.
    let anchor = "    write notes.add(Note(title=\"a\"))\n";
    assert_eq!(
        COLLECTION.matches(anchor).count(),
        1,
        "the anchor matches once"
    );
    let set = "    write notes.set(\"k\", title=measure(\"set\").width.toString())\n";
    let source = COLLECTION.replace(anchor, &format!("{anchor}{set}{set}"));
    let mut r = collecting_from(&source, |opened, site| opened.set_fields(site), live());
    assert_eq!(units(&r), named(&[("add", 4), ("nudge", 1)]));
    assert_eq!(prepared(&mut r, every_unit), ["set"]);
    assert_eq!(prepared(&mut r, body_only), Vec::<String>::new());
    let ordinary = booted(
        "component A\n  state n = 0\n  action go\n    n = 1\n  view\n    text \"x\"\n",
        Later,
    );
    assert!(!ordinary.plan.actions.is_empty());
    assert!(units(&ordinary).iter().all(|(_, n)| *n == 1));
}

/// Every `measure` an action runs, by literal id, as the geometry link prepares them from
/// `walk`'s units.
fn prepared(r: &mut Runner<Collected>, walk: Walk) -> Vec<String> {
    let at = (r.plan.actions.iter()).position(|a| r.plan.str(a.name) == "add");
    let action = ActionsId(at.unwrap() as u32);
    let body = r.plan.action(action).body;
    let units: Vec<&[u8]> = walk(&r.plan, &r.data, action, body).collect();
    let measured = crate::geometry::KERNEL.ahead_units(&r.plan, units, &mut r.kernel, &r.scrolled);
    measured
        .iter()
        .map(|(at, _)| r.plan.str(*at).to_owned())
        .collect()
}

type Walk = for<'a> fn(
    &'a Plan,
    &'a Collected,
    ActionsId,
    exact_plan::Code,
) -> Box<dyn Iterator<Item = &'a [u8]> + 'a>;

fn every_unit<'a>(
    plan: &'a Plan,
    data: &'a Collected,
    action: ActionsId,
    body: exact_plan::Code,
) -> Box<dyn Iterator<Item = &'a [u8]> + 'a> {
    Box::new(Runner::action_units(
        plan,
        data,
        Some(Collected::origin_hooks()),
        action,
        body,
    ))
}

/// The defect, kept as the seed: the body alone, which holds only the write marker.
fn body_only<'a>(
    plan: &'a Plan,
    _: &'a Collected,
    _: ActionsId,
    body: exact_plan::Code,
) -> Box<dyn Iterator<Item = &'a [u8]> + 'a> {
    Box::new(std::iter::once(plan.code(body)))
}

/// The law: an action's preparation walks one unit, then one per write marker in it, and
/// answers each distinct `measure` once; counted at one and at eight writes.
#[test]
fn an_actions_preparation_grows_with_its_write_arguments_alone() {
    let anchor = "    write notes.add(Note(title=\"a\"))\n";
    assert_eq!(
        COLLECTION.matches(anchor).count(),
        1,
        "the anchor matches once"
    );
    for n in [1, 8] {
        let writes: String = (0..n)
            .map(|i| {
                format!("    write notes.put(Note(id=\"k{i}\", title=measure(\"v{i}\").width.toString()))\n")
            })
            .collect();
        let mut r = collecting_from(&COLLECTION.replace(anchor, &writes), |_, _| None, live());
        let walked = units(&r);
        assert_eq!(
            walked,
            [("add".to_string(), 1 + n), ("nudge".to_string(), 1)]
        );
        assert_eq!(prepared(&mut r, every_unit).len(), n);
        assert_eq!(prepared(&mut r, body_only).len(), 0);
    }
}

#[test]
fn a_measure_named_only_in_a_write_argument_is_prepared_and_the_body_alone_misses_it() {
    let anchor = "write notes.add(Note(title=\"a\"))";
    assert_eq!(
        COLLECTION.matches(anchor).count(),
        1,
        "the anchor matches once"
    );
    let measured = "write notes.add(Note(title=measure(\"label\").width.toString()))";
    let source = COLLECTION.replace(anchor, measured);
    let mut r = collecting_from(&source, |_, _| None, live());
    assert_eq!(prepared(&mut r, every_unit), ["label"]);
    assert_eq!(prepared(&mut r, body_only), Vec::<String>::new());
}

#[test]
fn a_second_capture_at_stamp_exhaustion_refuses_both_adds_in_one_public_turn() {
    for (collide, unnamed) in [(false, false), (true, false), (false, true)] {
        stamp_exhaustion(collide, unnamed);
    }
}

fn stamp_exhaustion(collide: bool, unnamed: bool) {
    let source = format!(
        r#"shape Note
  id: string
  updatedAt: number
collection notes: Note key id origin
  order (updatedAt desc)
component Notebook
  action first
    write {first}notes.add(Note(updatedAt=1))
  action second
    write two = notes.add(Note(updatedAt=1))
  view
    list virtualized=true height=384 estimated-item-height=48
      for n in notes
        row height=48
          text n.id
"#,
        first = if unnamed { "" } else { "one = " }
    );
    let head = Head::default();
    let floor = f64::MAX.next_down();
    let failure = Value::some(Value::record(vec![
        Value::str("collection-exhausted"),
        Value::str("a collection with room above its highest write stamp"),
        Value::str("admission"),
    ]));
    for retained in [1, 8] {
        let mut draws = [[7; 16], [8; 16]].into_iter();
        let mut r = collecting_from(
            &source,
            |_, _| None,
            Draws::Live(Box::new(move || {
                draws.next().expect("exactly two reached adds")
            })),
        );
        let state = r.data.0.take().unwrap();
        r.data.0 = Some(Box::new(state.with_projected_order(Some((
            1,
            true,
            &ProjectedOrderLinks::PROJECTED,
        )))));
        r.data.1 = CaptureEntry::STAMPED;
        r.origin_answer(OriginAnswer::Opened(Ok(head))).unwrap();
        let work = collection(&mut r).take_work();
        let Some(&OriginWork::Read { read, .. }) = work.last() else {
            panic!("an opened collection reads its window");
        };
        let rows = (0..retained)
            .map(|i| {
                Value::record(vec![
                    Value::str(&if collide && i == 0 {
                        "07".repeat(16)
                    } else {
                        format!("kept-{i}")
                    }),
                    Value::Number(if i == 0 { floor } else { -(i as f64) }),
                ])
            })
            .collect::<Vec<_>>();
        r.origin_answer(OriginAnswer::Window {
            read,
            rows: Ok((head, rows.clone())),
        })
        .unwrap();
        let window = r.slots.len() - 1;
        let before = collection(&mut r).counts();
        let start = std::time::Instant::now();
        // Two runner commits stand within the same public turn. Only its end can post.
        r.act("first", vec![]).unwrap();
        let Value::List(staged) = &r.slots[window] else {
            panic!("the first capture presents a run")
        };
        assert_eq!(staged.len(), retained + usize::from(!collide));
        r.act("second", vec![]).unwrap();
        r.origin_turn_ended(true, true);
        assert!(
            collection(&mut r).take_work().is_empty(),
            "a partial edit posted"
        );
        assert_eq!(r.slots[window], Value::list(rows));
        let after = collection(&mut r).counts();
        #[cfg(debug_assertions)]
        {
            let counted = (
                after.stamp_floor_reads - before.stamp_floor_reads,
                after.stamped_points - before.stamped_points,
                after.copied - before.copied,
                after.publications - before.publications,
            );
            eprintln!(
                "{retained} retained rows: {counted:?}, {:?}",
                start.elapsed()
            );
            assert_eq!((counted.0, counted.1, counted.3), (2, 2, 0));
            assert!(counted.2 <= 4 * retained + 1, "{counted:?}");
        }
        if unnamed {
            assert!(r.journal().any(|line| line.contains(
                "write to notes at first byte 0 refused at admission (collection-exhausted): a collection with room above its highest write stamp"
            )), "the reached unnamed add was not journaled: {:?}", r.journal().collect::<Vec<_>>());
        }
        let opened = r.data.0.as_deref().unwrap();
        for site in opened
            .declaration()
            .sites
            .iter()
            .filter(|site| site.result.is_some())
        {
            assert_eq!(
                r.slots[site.pending.unwrap().0 as usize],
                Value::Bool(false)
            );
            assert_eq!(r.slots[site.result.unwrap().0 as usize], failure);
        }
    }
}

#[test]
fn an_error_after_a_collection_edits_commit_keeps_the_edit_for_its_turn_and_says_committed() {
    let mut r = collecting();
    let head = Head::default();
    r.origin_answer(OriginAnswer::Opened(Ok(head))).unwrap();
    let work = collection(&mut r).take_work();
    let Some(&OriginWork::Read { read, .. }) = work.last() else {
        panic!("an opened collection reads its window");
    };
    let rows = Ok((head, vec![]));
    r.origin_answer(OriginAnswer::Window { read, rows })
        .unwrap();
    let fault = arm(&mut r, "presentation");
    let result = r.act("add", vec![]);
    assert!(committed_at_presentation(&fault, result));
    // The commit stood, so conclusion kept its point for the public turn: an engine that
    // accepts the turn releases the edit; a refused commit's point would be dropped.
    r.origin_turn_ended(true, true);
    let work = collection(&mut r).take_work();
    assert!(matches!(&work[..], [OriginWork::Edit { points, .. }] if points.len() == 1));
}

#[test]
fn an_error_after_an_owed_publications_commit_publishes_once_and_says_committed() {
    let mut r = collecting();
    let why = PortRefusal {
        code: "collection-unavailable",
        message: "the origin is away".into(),
        reason: "Unavailable".into(),
    };
    let fault = arm(&mut r, "presentation");
    let result = r.origin_answer(OriginAnswer::Opened(Err(why)));
    assert!(committed_at_presentation(&fault, result));
    assert_eq!(shown(&r), "failed");
    // What was published is owed no more: an accepted turn's boundary finds nothing owed.
    r.refusal_fault = None;
    r.act("nudge", vec![]).unwrap();
    assert!(!r.origin_turn_ended(true, true));
    assert_eq!(collection(&mut r).counts().publications, 1);
}

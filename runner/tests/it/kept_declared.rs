//! A declared source that says `keep` (LLP 1162.000 D2) keeps its last complete answer and
//! seeds the next launch's commit 0 with it, over a data source that selects the kept path
//! ([`DataSource::kept_entry`]) and holds the host's image. Each test names the rule it holds.
use exact_kernel::Kernel;
use exact_plan::Value;
use exact_runner::runner::TreeCheck;
use exact_runner::{
    Answer, DataError, DataSource, KeptEntry, Message, Outcome, Response, Runner, RunnerLinks,
    Store,
};
use std::cell::Cell;
use std::rc::Rc;

pub(super) const SOURCE: &str = r##"routes nav
  notes "/"
    note "/notes/:id"

shape Note
  id: number
  title: string

source allNotes() as shape Note[]
  url "https://notes.example/notes"

source other() as shape Note[]
  url "https://notes.example/other"

component App
  state count = 0
  derive openId = top(nav).params.id
  resource list = allNotes() as shape Note[] else empty() keep
  resource own = other() as shape Note[] else empty() keep
  derive titles = list.map((n) => n.title).join(",")
  derive pend = pending(list)
  derive fail = failed(list)
  derive cur = current(list)
  action bump
    count = count + 1
  view
    text titles
"##;

/// A data module that answers nothing (every source here is declared) and selects the kept
/// path by `KEPT`: 0 none, 1 the path, 2 the path encoding every entry again at each landed
/// answer (the cost law's seed). It holds the host's image until the boot takes it, and says a
/// reply was `no-store` when `no_store` is set as it lands, as the interim's source reads the
/// header.
pub(super) struct Module<const KEPT: u8 = 1> {
    image: Vec<(String, Vec<u8>)>,
    pub(super) no_store: Rc<Cell<bool>>,
}

impl<const KEPT: u8> Module<KEPT> {
    pub(super) fn holding(image: Vec<(String, Vec<u8>)>) -> Self {
        Module {
            image,
            no_store: Rc::default(),
        }
    }
}

impl<const KEPT: u8> DataSource for Module<KEPT> {
    fn query(&mut self, source: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
    fn answer(&mut self, _: &mut Store, source: &str, _: &[Value]) -> Result<Answer, DataError> {
        Err(DataError::UnknownSource(source.into()))
    }
}

impl<const KEPT: u8> Module<KEPT> {
    pub(super) fn selection() -> exact_runner::RunnerSelection<Self> {
        exact_runner::RunnerSelection::from(RunnerLinks::ALL).with_kept_entry(Self::kept_entry())
    }

    fn kept_entry() -> Option<KeptEntry<Self>> {
        let image = |m: &mut Self| std::mem::take(&mut m.image);
        let no_store = |m: &mut Self, _| m.no_store.take();
        match KEPT {
            0 => None,
            #[cfg(debug_assertions)]
            2 => Some(KeptEntry::reencoding_all(image, no_store)),
            _ => Some(KeptEntry::linked(image, no_store)),
        }
    }
}

fn plan() -> exact_plan::Plan {
    contract::compile(SOURCE).unwrap()
}

/// Boot over a source that selects the kept path and holds `image`, as a host that stores a
/// kept image does.
fn boot(image: Vec<(String, Vec<u8>)>) -> Runner<Module> {
    boot_with(Module::holding(image))
}

fn boot_with<const KEPT: u8>(module: Module<KEPT>) -> Runner<Module<KEPT>> {
    Runner::boot_fresh_with_delivery_linked(
        Module::<KEPT>::selection(),
        plan(),
        module,
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap()
}

pub(super) fn reply(body: &str, headers: &[(&str, &str)]) -> Outcome {
    let mut all = vec![("content-type".to_string(), "application/json".to_string())];
    all.extend(headers.iter().map(|(n, v)| (n.to_string(), v.to_string())));
    Outcome::Response(Response {
        status: 200,
        headers: all,
        body: body.as_bytes().to_vec(),
    })
}

pub(super) fn notes(titles: &[&str]) -> String {
    let rows: Vec<_> = (titles.iter().enumerate())
        .map(|(i, t)| format!(r#"{{"id":{},"title":"{t}"}}"#, i + 1))
        .collect();
    format!("[{}]", rows.join(","))
}

/// The ticket of `target`'s request, which must be out: taken now or left by an earlier call.
pub(super) fn ticket<D: DataSource>(r: &mut Runner<D>, target: &str) -> u64 {
    r.take_requests();
    let out = r.in_flight();
    (out.iter().find(|(name, _)| name == target))
        .unwrap_or_else(|| panic!("no request for {target}: {out:?}"))
        .1
}

/// Land the reply to `target`'s request.
pub(super) fn land<D: DataSource>(r: &mut Runner<D>, target: &str, outcome: Outcome) {
    let ticket = ticket(r, target);
    r.fulfill(ticket, outcome).unwrap();
}

pub(super) fn entries<D: DataSource>(r: &Runner<D>) -> Vec<(String, Vec<u8>)> {
    (r.kept_entries())
        .map(|(n, v)| (n.to_string(), v.to_vec()))
        .collect()
}

fn entry<D: DataSource>(r: &Runner<D>, resource: &str) -> Option<Vec<u8>> {
    let name = format!("{}{resource}", Store::KEPT);
    entries(r)
        .into_iter()
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v)
}

pub(super) fn derive<D: DataSource>(r: &Runner<D>, name: &str) -> Value {
    r.derive(name).cloned().unwrap()
}

/// A launch that kept `list` as Milk, Plans and `own` as Mine.
fn kept_launch() -> Vec<(String, Vec<u8>)> {
    let mut r = boot(Vec::new());
    land(&mut r, "list", reply(&notes(&["Milk", "Plans"]), &[]));
    land(&mut r, "own", reply(&notes(&["Mine"]), &[]));
    assert!(r.take_kept_writes());
    entries(&r)
}

#[test]
fn a_kept_answer_seeds_commit_0_and_its_reads_say_it_is_not_current() {
    let mut r = boot(kept_launch());
    assert_eq!(derive(&r, "titles"), Value::str("Milk,Plans"));
    assert_eq!(derive(&r, "pend"), Value::Bool(true), "asked in Open");
    assert_eq!(derive(&r, "fail"), Value::Bool(false));
    assert_eq!(
        derive(&r, "cur"),
        Value::Bool(false),
        "a kept answer is not current"
    );
    land(&mut r, "list", reply(&notes(&["Eggs"]), &[]));
    assert_eq!(derive(&r, "titles"), Value::str("Eggs"));
    assert_eq!(derive(&r, "pend"), Value::Bool(false));
    assert_eq!(derive(&r, "cur"), Value::Bool(true), "the answer landed");
}

#[test]
fn a_failed_refresh_leaves_the_kept_answer_shown_and_sets_the_failure() {
    let mut r = boot(kept_launch());
    let failed = Outcome::Failed {
        kind: exact_runner::FailureKind::Network,
        message: "offline".into(),
    };
    land(&mut r, "list", failed);
    assert_eq!(derive(&r, "titles"), Value::str("Milk,Plans"));
    assert_eq!(derive(&r, "fail"), Value::Bool(true));
    assert_eq!(derive(&r, "pend"), Value::Bool(false));
    assert_eq!(derive(&r, "cur"), Value::Bool(false));
    assert!(
        !r.take_kept_writes(),
        "a failure keeps nothing and forgets nothing"
    );
    assert!(entry(&r, "list").is_some());
}

#[test]
fn a_stream_message_keeps_nothing() {
    let mut r = boot(Vec::new());
    let message = Outcome::Messages(vec![Message {
        data: notes(&["Partial"]),
        ..Default::default()
    }]);
    let ticket = ticket(&mut r, "list");
    let _ = r.fulfill(ticket, message);
    assert!(!r.take_kept_writes());
    assert_eq!(entry(&r, "list"), None);
}

#[test]
fn a_no_store_reply_shows_and_leaves_the_entry_as_it_was() {
    let mut r = boot(kept_launch());
    let before = entry(&r, "list");
    let headers = [("Cache-Control", "private, No-Store")];
    assert!(exact_runner::says_no_store(&[(
        headers[0].0.to_string(),
        headers[0].1.to_string()
    )]));
    r.data().no_store.set(true);
    land(&mut r, "list", reply(&notes(&["Secret"]), &headers));
    assert_eq!(derive(&r, "titles"), Value::str("Secret"));
    assert!(!r.take_kept_writes());
    assert_eq!(entry(&r, "list"), before);
}

#[test]
fn a_refused_commit_keeps_nothing() {
    fn asks(_: &Kernel, ops: &[exact_kernel::Op]) -> bool {
        !ops.is_empty()
    }
    fn refuse(
        _: &Kernel,
        _: &[exact_kernel::Op],
        _: &[exact_kernel::Op],
    ) -> Result<(), exact_kernel::KernelError> {
        Err(exact_kernel::KernelError::DocumentCommit(
            "refused by the host",
        ))
    }
    let mut r = boot(Vec::new());
    r.set_tree_check(Some(TreeCheck {
        asks,
        check: refuse,
    }));
    let ticket = ticket(&mut r, "list");
    let _ = r.fulfill(ticket, reply(&notes(&["Milk"]), &[]));
    assert_eq!(
        derive(&r, "titles"),
        Value::str(""),
        "the commit was refused"
    );
    assert!(!r.take_kept_writes());
    assert_eq!(entry(&r, "list"), None);
}

#[test]
fn a_page_boot_neither_seeds_nor_forgets_the_entry() {
    let image = kept_launch();
    let mut render = boot_with(Module::<0>::holding(Vec::new()));
    land(&mut render, "list", reply(&notes(&["Page"]), &[]));
    let page = render.document_checkpoint("/");
    let mut r = Runner::boot_checkpoint_linked(
        RunnerLinks::ALL,
        plan(),
        Module::<1>::holding(image),
        Kernel::with_monospace(),
        &page,
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert_eq!(
        derive(&r, "titles"),
        Value::str("Page"),
        "commit 0 is the page"
    );
    // `own` the page left unanswered: its placeholder, not the kept "Mine".
    assert_eq!(r.resource("own"), Some(&Value::list(vec![])));
    assert!(
        !r.take_kept_writes(),
        "nothing kept or forgotten at a page's boot"
    );
    assert_eq!(entry(&r, "list"), None, "the image is not read");
}

#[test]
fn another_launch_state_shows_the_placeholder() {
    let source = SOURCE.replace(
        "  resource own = other() as shape Note[] else empty() keep\n",
        "  resource one = oneNote(openId) as shape Note[] else empty() keep\n",
    );
    assert_ne!(source, SOURCE);
    let source = source.replace(
        "source other() as shape Note[]",
        "source oneNote(id: string) as shape Note[]\n  url \"https://notes.example/notes/{id}\"\n\nsource other() as shape Note[]",
    );
    let boot_at = |url: &str, image| {
        Runner::boot_fresh_with_delivery_linked(
            Module::<1>::selection(),
            contract::compile(&source).unwrap(),
            Module::<1>::holding(image),
            Kernel::with_monospace(),
            Vec::new(),
            Default::default(),
            Default::default(),
            url,
        )
        .unwrap()
    };
    let mut a = boot_at("/notes/1", Vec::new());
    land(&mut a, "one", reply(&notes(&["One"]), &[]));
    let kept = entries(&a);
    let b = boot_at("/notes/1", kept.clone());
    assert_eq!(
        b.resource("one").map(|v| v.to_bytes().len() > 5),
        Some(true)
    );
    let c = boot_at("/notes/2", kept);
    assert_eq!(
        c.resource("one"),
        Some(&Value::list(vec![])),
        "not note 1's answer"
    );
}

#[test]
fn without_the_kept_link_or_without_keep_nothing_is_kept() {
    let mut r = boot_with(Module::<0>::holding(kept_launch()));
    assert_eq!(r.resource("list"), Some(&Value::list(vec![])), "no seed");
    land(&mut r, "list", reply(&notes(&["Milk"]), &[]));
    assert!(!r.take_kept_writes());
    assert_eq!(entry(&r, "list"), None);
    let source = SOURCE.replace(" keep\n", "\n");
    let mut r = Runner::boot_fresh_with_delivery_linked(
        Module::<1>::selection(),
        contract::compile(&source).unwrap(),
        Module::<1>::holding(kept_launch()),
        Kernel::with_monospace(),
        Vec::new(),
        Default::default(),
        Default::default(),
        "/",
    )
    .unwrap();
    assert_eq!(r.resource("list"), Some(&Value::list(vec![])), "no seed");
    land(&mut r, "list", reply(&notes(&["Milk"]), &[]));
    assert_eq!(
        entry(&r, "list"),
        None,
        "nothing seeded it and nothing kept it"
    );
}

/// The kept bytes a turn wrote, and whether it wrote any kept entry (what `take_kept` gives an
/// image for), from the writes the turn left.
fn kept_written<D: DataSource>(r: &mut Runner<D>) -> (usize, bool) {
    let writes = r.take_store_writes();
    let kept = writes.iter().filter(|w| w.name.starts_with(Store::KEPT));
    let bytes = kept
        .clone()
        .map(|w| w.value.as_ref().map_or(0, Vec::len))
        .sum();
    (bytes, kept.count() > 0)
}

/// The cost law (LLP 1177.010 W10). Workload: `n` notes in the answer, `t` input turns.
/// Counted work: the kept bytes a turn writes, and whether the turn changed a kept entry (what
/// `take_kept` gives an image for). Bound: a turn that lands a kept answer writes at most that
/// answer's entry, once; a turn that lands none writes 0 bytes and changes no entry.
fn cost<const KEPT: u8>(n: usize, t: usize) -> Result<(), String> {
    let mut r = boot_with(Module::<KEPT>::holding(Vec::new()));
    let titles: Vec<String> = (0..n).map(|i| format!("Note {i}")).collect();
    let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
    kept_written(&mut r);
    land(&mut r, "list", reply(&notes(&titles), &[]));
    let (written, changed) = kept_written(&mut r);
    let entry = entry(&r, "list").ok_or("the answer was not kept")?.len();
    if written > entry {
        return Err(format!(
            "the reply turn wrote {written} kept bytes for a {entry}-byte entry"
        ));
    }
    if !changed {
        return Err("the reply turn changed no kept entry".into());
    }
    for turn in 0..t {
        r.act("bump", vec![]).map_err(|e| format!("{e:?}"))?;
        let (written, changed) = kept_written(&mut r);
        if written > 0 || changed {
            return Err(format!(
                "input turn {turn} landed no answer and wrote {written} kept bytes"
            ));
        }
    }
    Ok(())
}

#[test]
fn kept_bytes_follow_the_answers_that_land_at_10_and_80_notes() {
    for n in [10, 80] {
        cost::<1>(n, 100).unwrap();
    }
}

/// Seed: every entry encoded again at each landed answer. The cost check refuses it.
#[cfg(debug_assertions)]
#[test]
fn the_cost_check_refuses_reencoding_every_entry_at_each_landed_answer() {
    for n in [10, 80] {
        let refused = cost::<2>(n, 100).unwrap_err();
        // The reply's own turn already writes the entry twice.
        assert!(refused.contains("the reply turn wrote"), "{refused}");
    }
}

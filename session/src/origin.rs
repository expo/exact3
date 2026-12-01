//! The development session on an app whose plan has one origin collection (LLP 1172.026.006
//! §9). The partition's writer runs on its own thread, `exact.partition`, over the data
//! directory the session's caller gives, else `<app>/.exact/data`; the engine is
//! `Collecting` at the writer's epoch. The session's one thread posts what each turn
//! releases and, at each wake, delivers every answer the writer queued.
//!
//! An app is an origin app when its ordinary compile refuses it only for want of the
//! collection port (`lower-collection-port`) and the session's compile, which carries the
//! port, returns a collection plan.
//!
//! Limits of this slice:
//! - The end waits ten seconds. An edit taken and not saved by its end (unanswered,
//!   unconfirmed, refused while it ran, or refused before it with its rollback still owed
//!   when it began) is counted in the close's `Unsaved` answer.
//! - The count can over-state: an edit the writer had taken and not answered by the end
//!   may still be finished by the writer's join, and saved. So may one whose commit stood
//!   when a store failure after it made the writer answer `Reconcile`, and one whose commit
//!   report was queued after the end's last receive timed out and before it counted. An
//!   edit refused before the end whose row a later add's turn took off the screen is
//!   counted while its named status is still owed.
//! - The end waits for a window read it posted, which is not an edit, as for an edit: a
//!   read unanswered holds the close for the whole wait with nothing to count.
//! - The writer's join has no timeout: a store call that never returns withholds the
//!   close's reply past the end's wait.
//! - A draw that fails ends the process (`panic = "abort"`): a `Draws::Live` that can refuse is the runner's.
//! - The launch wait cannot end a store call that never returns.
//! - Each start leaks its catalog (a few hundred bytes), because `Start`'s schema is `'static`.

use super::*;
use exact_collection_api::origin::StoreWhy;
use exact_collection_api::Descriptor;
use exact_collection_door::{
    CollectionOp, CollectionReply, CollectionWork, Collections, EditDelivery, EditReply,
    OriginRefusal,
};
use exact_engine_api::{
    Acknowledgement, Answered, CapabilityInfo, Question, Refusal, Revision, Ticket, Turn, Viewport,
    Work,
};
use exact_engine_origin::{Collecting, CollectionCapability, Origin};
use exact_partition_writer::{Answer, NotPosted, Posted, Report, Start, Worker};
use exact_plan::collection::CollectionPlan;
use exact_runner::runner::Draws;

/// What a remake of an origin session, and every journal replay on one, answers.
pub(crate) const NO_REMAKE: &str =
    "an app with an origin collection does not reload in place yet; restart the session";

/// How long the start waits for the writer's launch: a bound that only ends a hung start.
const LAUNCH: Duration = Duration::from_secs(120);

/// How long the session's end waits for the writer to answer what was posted.
pub(crate) const END: Duration = Duration::from_secs(10);

/// The ordinary compile's refusal of an app that declares a collection.
const PORT: &str = "lower-collection-port";

/// Where an origin session's work goes: the partition's writer, or a test's wrapper of it.
pub(crate) trait Door {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>>;
    fn pumped(&self);
    /// The writer's answers, and the session's wake for them, for a check's door that
    /// answers a post itself.
    #[cfg(test)]
    fn answers(&self, _: mpsc::Sender<Report<CollectionCapability>>, _: Box<dyn Fn() + Send>) {}
    /// How long the session's end waits: [`END`], or a check's shorter wait.
    #[cfg(test)]
    fn wait(&self) -> Duration {
        END
    }
    /// The partition's catalog for `plan` under `app_id`: the engine's one builder. A
    /// test's door may build another as a seed.
    fn schema(plan: &CollectionPlan, app_id: &str) -> Result<Descriptor<'static>, String>
    where
        Self: Sized,
    {
        exact_engine_origin::descriptor(plan, app_id)
    }
}

impl Door for Worker<CollectionCapability> {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        Worker::post(self, work).map_err(Box::new)
    }
    fn pumped(&self) {
        Worker::pumped(self)
    }
}

/// The app's engine without the collection port, or why not: `None` when the ordinary
/// compile refuses only for want of the port.
pub(super) fn plain(app: &Path) -> Result<Option<Interim>, String> {
    let mut port = false;
    let compiled = exact_engine_interim::Compiled::with_refusal(&app.join("app.contract"), |e| {
        port = e.id == PORT;
        e.to_string()
    });
    match compiled {
        Ok(compiled) => Interim::compiled(&compiled, identity(app)).map(Some),
        Err(_) if port => Ok(None),
        Err(why) => Err(why),
    }
}

/// Launch the writer over `data`, wait for its launch, build the engine at its epoch and
/// run the session; or answer the start with why not, having built no engine.
pub(super) fn start(begun: Begun, ready: Ready, app: &Path, data: Option<PathBuf>) {
    start_with(begun, ready, app, data, |worker| worker)
}

/// [`start`], the writer behind `door`.
pub(crate) fn start_with<D: Door>(
    begun: Begun,
    ready: Ready,
    app: &Path,
    data: Option<PathBuf>,
    door: impl FnOnce(Worker<CollectionCapability>) -> D,
) {
    match launch(&begun.inbox, begun.tell.clone(), app, data, door) {
        Ok(engine) => {
            let _ = ready.send(Ok(()));
            begun.run(engine, Box::new(|| Err(NO_REMAKE.into())), None)
        }
        Err(why) => drop(ready.send(Err(why))),
    }
}

/// The engine of an origin session: `Collecting`, the door its work is posted to, and the
/// answers the writer queued. The engine drops first, then the door: a writer is dropped
/// only together with the engine whose capabilities it holds.
pub(crate) struct Collected<D: Door = Worker<CollectionCapability>> {
    engine: Collecting,
    door: D,
    reports: mpsc::Receiver<Report<CollectionCapability>>,
    /// Posted and not yet answered.
    pub(crate) outstanding: usize,
    /// How long the end waits for the writer: [`END`]; a check's door may shorten it.
    wait: Duration,
    /// The end ran: nothing is left to wait for.
    ended: bool,
    /// Edits refused by the writer, or given back by it, so far.
    pub(crate) refused: usize,
}

/// Start the writer and wait, on the session's inbox, for its launch. The session's loop
/// runs only once it has an engine, and the start's caller waits for the launch's outcome,
/// so the launch is awaited here with a bound; nothing else reaches the inbox before the
/// start answers.
pub(crate) fn launch<D: Door>(
    inbox: &mpsc::Receiver<Msg>,
    tell: mpsc::Sender<Msg>,
    app: &Path,
    data: Option<PathBuf>,
    door: impl FnOnce(Worker<CollectionCapability>) -> D,
) -> Result<Collected<D>, String> {
    let compiled = contract::compile_path_collection_mapped(&app.join("app.contract"))
        .map_err(|e| e.to_string())?;
    launch_compiled(inbox, tell, app, compiled, data, door)
}

/// [`launch`] of the app as `compiled`.
pub(crate) fn launch_compiled<D: Door>(
    inbox: &mpsc::Receiver<Msg>,
    tell: mpsc::Sender<Msg>,
    app: &Path,
    compiled: contract::CompiledCollection,
    data: Option<PathBuf>,
    door: impl FnOnce(Worker<CollectionCapability>) -> D,
) -> Result<Collected<D>, String> {
    let name = compiled.plan.declaration().name.clone();
    let path = match data {
        Some(path) => path,
        None => crate::data_dir(app).map_err(|e| format!("{}: {e}", app.display()))?,
    };
    // The identity the compile read; the authored manifest must state it.
    let app_id = compiled.plan.plan().app_id.clone();
    match authored_id(app)? {
        Some(id) if id == app_id => {}
        Some(id) if !app_id.is_empty() => {
            let generated = app.join(".shells/app.json");
            let read = match generated.is_file() {
                true => generated,
                false => app.join("app.json"),
            };
            return Err(format!(
                "the collection `{name}` is kept under the app's id, and app.json states \
                 `{id}` where the compile read `{app_id}` from `{}`: make both state one id",
                read.display()
            ));
        }
        _ => {
            return Err(format!(
                "the collection `{name}` is kept under the app's id; state `id` in app.json"
            ))
        }
    }
    let refused = |why: exact_partition_writer::Refused| {
        format!(
            "the collection `{name}` cannot open {}: {why}",
            path.display()
        )
    };
    let start = Start {
        directory: || exact_store_sqlite::SqliteDirectory,
        path: path.clone(),
        schema: D::schema(&compiled.plan, &app_id)?,
        app_id: app_id.clone(),
        name: name.clone(),
    };
    let (send, reports) = mpsc::channel();
    #[cfg(test)]
    let answers = (send.clone(), tell.clone());
    let reply = move |report| drop(send.send(report));
    let wake = move || drop(tell.send(Msg::Collected));
    let worker = Worker::start(start, reply, wake).map_err(refused)?;
    let reported = || loop {
        match inbox.recv_timeout(LAUNCH) {
            Ok(Msg::Collected) => worker.pumped(),
            Ok(_) => continue,
            Err(_) => return Err(format!("the collection `{name}`'s writer did not launch")),
        }
        if let Ok(report) = reports.try_recv() {
            return Ok(report);
        }
    };
    let epoch = match reported()? {
        Report::Launched(Ok(epoch)) => epoch,
        Report::Launched(Err(why)) => return Err(refused(why)),
        Report::Answered(_) => unreachable!("an answer before the launch"),
    };
    let origin = Origin {
        app_id: app_id.clone(),
        epoch,
        draws: Draws::Live(Box::new(draw)),
    };
    let mut engine = Collecting::compiled(&compiled, identity(app), origin)?;
    // The start opens the collection once, so a store that refuses it refuses the start
    // and nothing is shown; the session's door opens it again when the app opens.
    let opening = engine.opening().expect("an engine not yet opened");
    if let Err(not) = worker.post(Posted::Origin(opening)) {
        return Err(refused(not.why));
    }
    match reported()? {
        Report::Answered(Answer::Origin {
            reply: CollectionReply::Opened(Ok(_)),
            ..
        }) => {}
        Report::Answered(Answer::Origin {
            reply: CollectionReply::Opened(Err(OriginRefusal::Descriptor)),
            ..
        }) => {
            return Err(format!(
                "the collection `{name}` was written by another declaration of its shape; \
                 this build has no migration yet; its rows are in `{}`: restore that \
                 declaration, or move or delete them to start with none",
                path.display()
            ))
        }
        Report::Answered(Answer::Origin {
            reply: CollectionReply::Opened(Err(OriginRefusal::OtherApp { app: stored, name })),
            ..
        }) => {
            // Each file that states the app's id: the authored one, and the generated one
            // the compile reads in its place when it is there.
            let generated = app.join(".shells/app.json");
            let mut files = format!("`{}`", app.join("app.json").display());
            if generated.is_file() {
                files += &format!(" and `{}`", generated.display());
            }
            return Err(format!(
                "the rows in `{}` are the collection `{name}` of the app with id `{stored}`, \
                 and this app's id is `{app_id}`: to open them, state `{stored}` as `app.id` \
                 in {files}",
                path.display()
            ));
        }
        Report::Answered(Answer::Origin {
            reply: CollectionReply::Opened(Err(why)),
            ..
        }) => return Err(refused(exact_partition_writer::Refused::Origin(why))),
        other => unreachable!("the start's open answered {other:?}"),
    }
    let mut engine = Collected {
        engine,
        door: door(worker),
        reports,
        outstanding: 0,
        wait: END,
        ended: false,
        refused: 0,
    };
    #[cfg(test)]
    {
        engine.wait = engine.door.wait();
        let (answers, tell) = answers;
        let wake = Box::new(move || drop(tell.send(Msg::Collected)));
        engine.door.answers(answers, wake);
    }
    engine.post_released();
    Ok(engine)
}

/// The `app.id` the app's authored `app.json` states, if it states one. A generated
/// `.shells/app.json`, which the compile reads in its place, does not count.
fn authored_id(app: &Path) -> Result<Option<String>, String> {
    let path = app.join("app.json");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let id = json.pointer("/app/id").and_then(serde_json::Value::as_str);
    Ok(id.filter(|id| !id.is_empty()).map(str::to_owned))
}

/// 16 bytes from the platform's secure source. The draw has no way to refuse, so a failure
/// ends the session's thread with the reason, before the add is made.
fn draw() -> [u8; 16] {
    let mut bytes = [0; 16];
    if let Err(why) = getrandom::fill(&mut bytes) {
        panic!("the platform's secure source refused a key's 16 bytes: {why}");
    }
    bytes
}

/// `op`, or why an engine that cannot be rebuilt ([`Carries::fixed`]) refuses it: each
/// operation that would rebuild the engine or write the app's sources, whether the session
/// or a host would apply it, is answered with why before any compile, host, source write
/// or journal write. A host's records that change only that host are admitted.
pub(crate) fn admitted<E: Carries>(engine: &E, op: Op) -> Result<Op, api::Refused> {
    match engine.fixed().filter(|_| writes(&op)) {
        Some(why) => Err(api::Refused::new(api::Code::EditRefused, why)),
        None => Ok(op),
    }
}

/// [`admitted`] for an edit the web paint ingress took: each writes the app's sources.
pub(crate) fn edit_admitted<E: Carries>(engine: &E) -> Result<(), api::Refused> {
    match engine.fixed() {
        Some(why) => Err(api::Refused::new(api::Code::EditRefused, why)),
        None => Ok(()),
    }
}

/// Whether `op` rebuilds the engine or writes the app's sources: a style or token edit,
/// the session's or a host's, a host's undo of one, a board edit, a reopen.
fn writes(op: &Op) -> bool {
    use exact_session_host::Record;
    use exact_studio::api::Op as Board;
    match op {
        Op::SetStyle { .. }
        | Op::EditStyle { .. }
        | Op::EditToken { .. }
        | Op::EditHostToken { .. }
        | Op::UndoHost { .. }
        | Op::Sync(Question::SetToken { .. })
        | Op::Studio {
            op: Board::Edit { .. },
            ..
        }
        | Op::Reopen(_) => true,
        Op::Host { record, .. } => matches!(
            serde_json::from_value(record.clone()),
            Ok(Record::SetToken { .. } | Record::SetStyle { .. })
        ),
        _ => false,
    }
}

impl<D: Door> Collected<D> {
    /// Post what the door released. The door opens once and releases an edit only after
    /// the last one's answer, so a running writer never gives a post back for want of
    /// room: that is a defect, asserted in a development build. A post given back, for any
    /// reason, is answered at once with a refusal for its capability, so nothing waits on
    /// an answer that cannot come: a read is to be retried when the store is available,
    /// and an open or an edit fails as a writer that must recover fails it. That refusal can
    /// release the next edit, and nothing else would wake the session for it, so the pass
    /// repeats until one releases nothing.
    fn post_released(&mut self) {
        loop {
            let released = self.engine.take_collection_work();
            if released.is_empty() {
                return;
            }
            released.into_iter().for_each(|work| self.post_work(work));
        }
    }

    /// Post `work`, or answer it at once with a refusal for its capability.
    fn post_work(&mut self, work: CollectionWork<CollectionCapability>) {
        let Err(not) = self.door.post(Posted::Origin(work)) else {
            self.outstanding += 1;
            return;
        };
        let stopped = matches!(not.why, exact_partition_writer::Refused::Ended);
        debug_assert!(stopped, "the writer gave back a post: {not:?}");
        let Posted::Origin(work) = not.work else {
            unreachable!("the session posts only an origin's work");
        };
        let recover = OriginRefusal::RecoveryRequired;
        let reply = match work.op {
            CollectionOp::Read { .. } => {
                CollectionReply::Read(Err(OriginRefusal::Store(StoreWhy::RetryWhenAvailable)))
            }
            CollectionOp::Open { .. } => CollectionReply::Opened(Err(recover)),
            CollectionOp::Edit(edit) => {
                let refused = EditReply::Refused {
                    op: edit.op,
                    why: recover,
                };
                CollectionReply::Edited(EditDelivery::Answer(refused))
            }
        };
        self.hand(&work.capability, reply);
    }

    /// Deliver `reply` to the engine. An edit's refusal is counted unless the engine
    /// refused the answer before spending its capability (another session's or
    /// construction's, unknown, spent, owned elsewhere, or a reply that does not fit),
    /// whatever the verdict of the turn that shows the rollback.
    pub(crate) fn hand(&mut self, capability: &CollectionCapability, reply: CollectionReply) {
        let refusal = matches!(
            reply,
            CollectionReply::Edited(EditDelivery::Answer(EditReply::Refused { .. }))
        );
        let verdict = self.engine.deliver_collection(capability, reply);
        let untaken = matches!(
            verdict,
            Verdict::WrongSession
                | Verdict::StaleGeneration
                | Verdict::UnknownCapability
                | Verdict::OwnerGone
                | Verdict::Consumed
                | Verdict::Cancelled
                | Verdict::ReplyRefused
        );
        self.refused += usize::from(refusal && !untaken);
    }

    /// The wake rule: the loop keeps no mark of its own beyond the message. Mark the
    /// writer pumped, drain its answers to empty, deliver each, then post what the
    /// deliveries released. A wake during the drain is a message, so another pump follows.
    /// The count of answers delivered.
    pub(crate) fn pump(&mut self) -> usize {
        self.door.pumped();
        let mut delivered = 0;
        while let Ok(report) = self.reports.try_recv() {
            let Report::Answered(answer) = report else {
                unreachable!("a second launch report");
            };
            self.deliver(answer);
            delivered += 1;
        }
        self.post_released();
        delivered
    }

    fn deliver(&mut self, answer: Answer<CollectionCapability>) {
        match answer {
            Answer::Origin { capability, reply } => {
                self.outstanding -= 1;
                self.hand(&capability, reply);
            }
            _ => unreachable!("the writer answers only an origin's work"),
        }
    }

    /// The session's end, once: wait, up to its `wait`, for the writer to answer what was
    /// posted, delivering each answer and posting what it releases, so an edit the screen
    /// showed is committed before the writer is dropped and its unanswered work
    /// discarded. What it leaves of the edits taken when it began: those with no outcome
    /// when it stops, those refused or given back while it ran, and those refused before
    /// it whose rollback no turn that stood had published when it began. A publication
    /// during the end shows nothing to the user who closed, so the last are read as it
    /// begins, and a refusal while it runs is counted once, by [`Collected::hand`].
    fn close(&mut self) -> api::Ended {
        if std::mem::replace(&mut self.ended, true) {
            return api::Ended::default();
        }
        let (began, refused) = (Instant::now(), self.refused);
        let owed = self.engine.rollbacks_owed();
        let (waits, mut timed_out) = (self.outstanding > 0, false);
        while self.outstanding > 0 {
            self.door.pumped();
            let left = (began + self.wait).saturating_duration_since(Instant::now());
            match self.reports.recv_timeout(left) {
                Ok(Report::Answered(answer)) => self.deliver(answer),
                Ok(Report::Launched(_)) => unreachable!("a second launch report"),
                Err(_) => {
                    timed_out = true;
                    break;
                }
            }
            self.post_released();
        }
        let waited = match (waits, timed_out) {
            (false, _) => Duration::ZERO,
            (true, true) => self.wait,
            (true, false) => began.elapsed(),
        };
        let (open, refused) = (self.engine.unsaved(), self.refused - refused + owed);
        // Of the open edits, those the writer answered without an outcome; the rest it never
        // answered, or never saw.
        api::Ended {
            unsaved: open + refused,
            refused,
            unconfirmed: self.engine.unconfirmed(),
            within_ms: waited.as_millis() as u64,
        }
    }

    #[cfg(test)]
    pub(crate) fn collecting(&self) -> &Collecting {
        &self.engine
    }
}

/// An engine the session's loop did not end (a check's own, or one dropped by unwinding)
/// ends here; after [`Carries::end`] nothing is left to wait for.
impl<D: Door> Drop for Collected<D> {
    fn drop(&mut self) {
        self.close();
    }
}

impl<D: Door> Engine for Collected<D> {
    type Capability = exact_engine_interim::Capability;
    fn info(capability: &Self::Capability) -> CapabilityInfo {
        <Collecting as Engine>::info(capability)
    }
    fn post(&mut self, event: Event) -> Verdict {
        self.engine.post(event)
    }
    fn run(&mut self) -> Verdict {
        let verdict = self.engine.run();
        self.post_released();
        verdict
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        let answered = self.engine.sync(question);
        self.post_released();
        answered
    }
    fn deliver(
        &mut self,
        capability: &Self::Capability,
        reply: exact_engine_api::Reply,
    ) -> Verdict {
        let verdict = self.engine.deliver(capability, reply);
        self.post_released();
        verdict
    }
    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.engine.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.engine.take_cancelled()
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        let verdict = self.engine.resize(viewport);
        self.post_released();
        verdict
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.acknowledge(shown)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.refuse(shown)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.engine.take_revision()
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let opened = self.engine.open(url);
        self.post_released();
        opened
    }
    fn url(&self) -> String {
        self.engine.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.engine.turns(from)
    }
    fn next_turn_index(&self) -> u64 {
        self.engine.next_turn_index()
    }
    fn forget_turns(&mut self, before: u64) {
        self.engine.forget_turns(before)
    }
}

/// Journal replay rebuilds an engine, which an origin session refuses ([`NO_REMAKE`]): its
/// replay entries are reached only past that refusal, and refuse.
impl<D: Door> Carries for Collected<D> {
    /// None: an app call is answered by an app source, and the origin engine's data source
    /// answers no source call, so it releases none.
    fn take_calls(&mut self) -> Vec<Call<Self::Capability>> {
        vec![]
    }
    fn dispatch_type(&mut self, test_id: &str, text: String) -> Result<Option<bool>, Verdict> {
        let typed = self.engine.type_from_host(test_id, text);
        self.post_released();
        typed
    }
    fn replay_event(&mut self, _: Event, _: Option<Arrival>, _: bool) -> Verdict {
        Verdict::AppRefused
    }
    fn replay_clock_step(&mut self, _: &exact_engine_api::ClockFiring) -> Verdict {
        Verdict::AppRefused
    }
    fn finish_journal_replay(&mut self) -> bool {
        false
    }
    /// An ordinary request the app released (an HTTP source's), answered: recorded at
    /// admission as an ordinary session records it, then what it released is posted.
    fn deliver_recorded(
        &mut self,
        capability: &Self::Capability,
        reply: exact_engine_api::Reply,
        admitted: impl FnOnce(&exact_engine_api::Reply),
    ) -> Result<Verdict, Verdict> {
        let delivered = self.engine.deliver_recorded(capability, reply, admitted);
        self.post_released();
        delivered
    }
    fn collected(&mut self) {
        self.pump();
    }
    fn fixed(&self) -> Option<&'static str> {
        Some(NO_REMAKE)
    }
    fn end(&mut self) -> api::Ended {
        // The seed: the reply is built before the end runs, which the engine's drop runs.
        #[cfg(test)]
        if std::env::var_os(super::origin_tests::closed::REPLY_FIRST).is_some() {
            return api::Ended::default();
        }
        self.close()
    }
}

impl<D: Door> Resolved for Collected<D> {
    fn state(&self, paths: &[String]) -> Result<Vec<String>, String> {
        self.engine.interim().state(paths)
    }
    fn state_schema(&self) -> Result<String, String> {
        self.engine.interim().state_schema()
    }
    fn screen(&self) -> Result<Vec<String>, String> {
        self.engine.interim().screen()
    }
    fn resolved(&self) -> Result<Option<Tables>, String> {
        self.engine.interim().walk()
    }
    fn style_trace(
        &mut self,
        node: u32,
        property: &str,
    ) -> Result<exact_style_api::StyleTrace, String> {
        let trace = self.engine.style_trace(node, property);
        self.post_released();
        trace
    }
}

impl<D: Door> Provenance for Collected<D> {
    fn detail(&self, turn: u64) -> Option<exact_engine_interim::Detail> {
        self.engine.interim().detail(turn).cloned()
    }
    fn declared(&self, kind: exact_engine_interim::Declaration, name: &str) -> Option<String> {
        let declared = self.engine.interim().declared(kind, name);
        declared.map(|p| p.to_string())
    }
    fn place(&self, source: exact_engine_api::Source) -> Option<String> {
        self.engine.interim().place(source).map(|p| p.to_string())
    }
    fn mounted(&self, sites: &[u64]) -> Vec<exact_engine_api::Mounted> {
        self.engine.interim().mounted(sites)
    }
    fn scene(&self) -> Vec<exact_engine_api::Mounted> {
        self.engine.interim().scene()
    }
    fn located(&mut self, kind: u8, id: u64) -> Option<String> {
        let place = self.engine.located(kind, id);
        self.post_released();
        place.map(|p| p.to_string())
    }
    fn excluded(&self, test_id: &str) -> Option<Vec<exact_engine_interim::Exclusion>> {
        self.engine.interim().excluded(test_id)
    }
}

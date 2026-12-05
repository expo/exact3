//! The development session on an app whose plan has one origin collection (LLP 1172.026.006
//! §9). The partition's writer runs on its own thread, `exact.partition`, over the data
//! directory the session's caller gives, else `<app>/.exact/data`; the engine is
//! `Collecting` at the writer's epoch. The session's one thread posts what each turn
//! releases and, at each wake, delivers every answer the writer queued.
//!
//! An app is an origin app when its ordinary compile refuses it only for want of the
//! collection port (`lower-collection-port`) and the session's compile, which carries the
//! port, returns a collection plan. A served collection's app runs the same way: its
//! catalog names the source, the engine asks it when the app opens, and the writer
//! commits each reply's rows; the request still out when the session ends is cancelled.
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
use exact_collection_api::Descriptor;
use exact_collection_door::{CollectionReply, CollectionWork, Collections};
use exact_engine_api::{
    Acknowledgement, Answered, CapabilityInfo, Question, Refusal, Revision, Ticket, Turn, Viewport,
    Work,
};
use exact_engine_origin::{Collecting, CollectionCapability, CollectionLinks, Origin};
use exact_engine_origin_development::Development;
use exact_origin_start::{Launched, Progress, StartRefused, Started, Why};
use exact_partition_writer::{NotPosted, Posted, ProjectedOrigin, Worker};
use exact_plan::collection::CollectionPlan;
use exact_runner::runner::Draws;
use exact_store_api::Refusal as ByteRefusal;
use exact_store_file_host::{collection_partition, NativeDirectory};

/// What a remake of an origin session, and every journal replay on one, answers.
pub(crate) const NO_REMAKE: &str =
    "an app with an origin collection does not reload in place yet; restart the session";

/// How long the start waits for each of the writer's reports: a bound that only ends a
/// hung start.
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
    /// The writer's orderly close, after the end: its store closes on its own thread, so
    /// the next launch does no recovery ([`Worker::close`]).
    fn close(&self) -> Result<usize, exact_partition_writer::Refused>;
    /// The writer's answers, and the session's wake for them, for a check's door that
    /// answers a post itself.
    #[cfg(test)]
    fn answers(
        &self,
        _: mpsc::Sender<exact_partition_writer::Report<CollectionCapability>>,
        _: Box<dyn Fn() + Send>,
    ) {
    }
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
    fn close(&self) -> Result<usize, exact_partition_writer::Refused> {
        Worker::close(self)
    }
}

/// The session's door as the start's.
pub(crate) struct Posts<D>(D);

impl<D: Door> exact_origin_start::Door<CollectionCapability> for Posts<D> {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        Door::post(&self.0, work)
    }
    fn pumped(&self) {
        Door::pumped(&self.0)
    }
    fn close(&self) -> Result<usize, exact_partition_writer::Refused> {
        Door::close(&self.0)
    }
}

/// The origin engine as the start drives it; it reads as the engine itself.
pub(crate) struct Opened(Collecting);

impl std::ops::Deref for Opened {
    type Target = Collecting;
    fn deref(&self) -> &Collecting {
        &self.0
    }
}

impl std::ops::DerefMut for Opened {
    fn deref_mut(&mut self) -> &mut Collecting {
        &mut self.0
    }
}

impl exact_origin_start::Collection for Opened {
    type Capability = CollectionCapability;
    fn opening(&mut self) -> Option<CollectionWork<CollectionCapability>> {
        self.0.opening()
    }
    fn take_collection_work(&mut self) -> Vec<CollectionWork<CollectionCapability>> {
        Collections::take_collection_work(&mut self.0)
    }
    fn deliver_collection(
        &mut self,
        capability: &CollectionCapability,
        reply: CollectionReply,
    ) -> Verdict {
        Collections::deliver_collection(&mut self.0, capability, reply)
    }
    fn close_served(&mut self) {
        self.0.close_served()
    }
    fn unsaved(&self) -> usize {
        self.0.unsaved()
    }
    fn unconfirmed(&self) -> usize {
        self.0.unconfirmed()
    }
    fn rollbacks_owed(&self) -> usize {
        self.0.rollbacks_owed()
    }
    fn unstored_replies(&self) -> usize {
        self.0.unstored_replies()
    }
    fn unshown_refusals(&self) -> usize {
        self.0.unshown_refusals()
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

/// The engine of an origin session: the started collection, which it dereferences to (the
/// engine, the door its work is posted to and the answers the writer queued), and the end's
/// wait. The engine drops first, then the door: a writer is dropped only together with the
/// engine whose capabilities it holds.
pub(crate) struct Collected<D: Door = Worker<CollectionCapability>> {
    started: Started<Opened, Posts<D>>,
    /// How long the end waits for the writer: [`END`]; a check's door may shorten it.
    wait: Duration,
}

impl<D: Door> std::ops::Deref for Collected<D> {
    type Target = Started<Opened, Posts<D>>;
    fn deref(&self) -> &Self::Target {
        &self.started
    }
}

impl<D: Door> std::ops::DerefMut for Collected<D> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.started
    }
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

pub(super) fn collection_directory(app_id: &str, name: &str) -> impl FnOnce() -> NativeDirectory {
    let partition = collection_partition(app_id, name);
    move || NativeDirectory::new(partition, Default::default())
}

/// [`launch`] of the app as `compiled`: the shared start, pumped on each of the writer's
/// wakes until it answers, its writer joined on this thread when it is dropped.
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
    let cannot_open = |reason: &str| {
        format!(
            "the collection `{name}` cannot open {}: {reason}",
            path.display()
        )
    };
    if path.is_file() {
        return Err(cannot_open("the data path is a file. Provide a directory."));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| cannot_open(&error.to_string()))?;
    }
    #[cfg(test)]
    let told = tell.clone();
    let wake = move || drop(tell.send(Msg::Collected));
    let envelope = compiled.envelope.clone();
    let identity = identity(app);
    let open = move |launched: Launched, selection| {
        let origin = Origin {
            app_id: launched.app_id,
            epoch: launched.epoch,
            draws: Draws::Live(Box::new(draw)),
        };
        Collecting::compiled_selected(&compiled, identity, origin, selection).map(Opened)
    };
    let refused = |why| rendered(app, &app_id, why);
    let directory = collection_directory(&app_id, &name);
    let order_entries = |declaration: &exact_plan::collection::Declaration| {
        let collection = CollectionLinks::for_plan(declaration);
        let writer = if collection.has_projected_order() {
            ProjectedOrigin::LINKS
        } else {
            None
        };
        exact_origin_start::ProductLinks { collection, writer }
    };
    let starting = exact_origin_start::start_reading(
        CollectionPlan::decode_extended,
        order_entries,
        &envelope,
        path.clone(),
        directory,
        D::schema,
        LAUNCH,
        wake,
        open,
    );
    let mut starting = starting.map_err(refused)?.joining();
    let started = loop {
        let left = starting
            .deadline()
            .saturating_duration_since(Instant::now());
        match inbox.recv_timeout(left) {
            Ok(Msg::Collected) | Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(_) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(format!("the collection `{name}`'s writer did not launch"))
            }
        }
        starting = match starting.pump() {
            Progress::Waiting(starting) => starting,
            Progress::Ready(started) => break started,
            Progress::Refused(why) => return Err(refused(why)),
        };
    };
    let started = started.with_door(|writer| Posts(door(writer.into_worker())));
    let mut engine = Collected { started, wait: END };
    #[cfg(test)]
    {
        engine.wait = engine.door().0.wait();
        let wake = Box::new(move || drop(told.send(Msg::Collected)));
        engine.door().0.answers(engine.answers(), wake);
    }
    engine.post_released();
    Ok(engine)
}

/// The session's sentence for a refused start of the app at `app`, whose id is `app_id`,
/// with its remedy: the manifests that state the id are named here, not in the start.
pub(crate) fn rendered(app: &Path, app_id: &str, refused: StartRefused) -> String {
    let StartRefused { name, path, why } = refused;
    let path = path.display();
    match why {
        Why::Store(why) => {
            let reason = match why {
                why @ exact_partition_writer::Refused::Partition(
                    exact_collection_door::OriginRefusal::ProductLinks { .. },
                ) => return why.to_string(),
                exact_partition_writer::Refused::Store(ByteRefusal::DifferentStoreKind {
                    found,
                }) => format!(
                    "the directory holds {found}. This build keeps collections in Exact's store. \
                     Move or remove the directory to start with no development rows."
                ),
                exact_partition_writer::Refused::Store(ByteRefusal::DifferentPartition) => {
                    format!(
                        "its rows were written under another app id or collection name than \
                         `{app_id}` / `{name}`. To open them, restore the id and name they were \
                         written under. To start with no development rows, move the directory \
                         aside."
                    )
                }
                exact_partition_writer::Refused::Store(ByteRefusal::Busy) => "another session \
                     holds the directory open. End that session before opening it here."
                    .to_owned(),
                why => why.to_string(),
            };
            format!("the collection `{name}` cannot open {path}: {reason}")
        }
        Why::Catalog(why) | Why::Engine(why) | Why::Envelope(why) => why,
        Why::Links => exact_plan::collection::Error::ProductLinks { name }.to_string(),
        Why::NoAppId => {
            format!("the collection `{name}` is kept under the app's id; state `id` in app.json")
        }
        Why::Silent => format!("the collection `{name}`'s writer did not launch"),
        Why::Relative => format!(
            "the collection `{name}` cannot open {path}: the path is not absolute; give an \
             absolute data directory"
        ),
        Why::Descriptor => format!(
            "the collection `{name}` was written by another declaration of its shape; \
             this build has no migration yet; its rows are in `{path}`: restore that \
             declaration, or move or delete them to start with none"
        ),
        Why::OtherApp { app: stored, name } => {
            // Each file that states the app's id: the authored one, and the generated one
            // the compile reads in its place when it is there.
            let generated = app.join(".shells/app.json");
            let mut files = format!("`{}`", app.join("app.json").display());
            if generated.is_file() {
                files += &format!(" and `{}`", generated.display());
            }
            format!(
                "the rows in `{path}` are the collection `{name}` of the app with id `{stored}`, \
                 and this app's id is `{app_id}`: to open them, state `{stored}` as `app.id` \
                 in {files}"
            )
        }
    }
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
    /// The session's end, once: the started collection's, waiting up to the door's wait,
    /// as the close's answer.
    fn close(&mut self) -> api::Ended {
        let wait = self.wait;
        #[cfg(test)]
        let unshown = self.started.engine.unshown_refusals();
        #[allow(unused_mut)]
        let mut ended = self.started.end(wait);
        // The seed: the end counts no replace the writer refused while it ran.
        #[cfg(test)]
        if std::env::var_os(super::origin_tests::closed::REFUSAL_UNCOUNTED).is_some() {
            ended.unstored_replies = self.started.engine.unstored_replies() + unshown;
        }
        // The seed: the end counts no reply it dropped.
        #[cfg(test)]
        if std::env::var_os(super::origin_tests::closed::UNCOUNTED).is_some() {
            ended.unstored_replies = 0;
        }
        // The seed: the end drops the store's refusal of its close.
        #[cfg(test)]
        if std::env::var_os(super::origin_tests::closed::CLOSE_DROPPED).is_some() {
            ended.store_close = None;
        }
        api::Ended {
            unsaved: ended.unsaved,
            refused: ended.refused,
            unconfirmed: ended.unconfirmed,
            within_ms: ended.waited.as_millis() as u64,
            unstored_replies: ended.unstored_replies,
            store_close: ended.store_close.map(|why| why.to_string()),
        }
    }

    #[cfg(test)]
    pub(crate) fn collecting(&self) -> &Collecting {
        &self.started.engine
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
    /// The inner engine's capabilities, and a served collection's request's.
    type Capability = exact_engine_origin::Capability;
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
    /// App-source calls released alongside the origin collection (LLP 1210.003 D1).
    fn take_calls(&mut self) -> Vec<Call<Self::Capability>> {
        self.engine.take_calls()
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

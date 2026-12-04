//! The resident session (LLP 1172.025 A2, A7): one engine per app and worktree, the journal
//! of the external events it was given, and the work it released that is not yet answered.
//! Clients attach over a socket, act and detach; nothing is rebuilt between them.
//!
//! Everything mutable a session creates lives under its directory, except its socket, and
//! nothing is process-wide: two sessions run in one process.
#![forbid(unsafe_code)]

/// A closure that takes one kind of answer out of a reply and hands back any other.
macro_rules! pick {
    ($kind:path, $v:ident => $e:expr) => {{
        // Keep a mismatched protocol answer intact for its diagnostic.
        #[allow(clippy::result_large_err)]
        let pick = |a| match a {
            $kind($v) => Ok($e),
            other => Err(other),
        };
        pick
    }};
}

mod abandoned;
#[doc(hidden)]
pub mod authored;
mod board;
#[cfg(test)]
mod calls_tests;
#[cfg(test)]
mod captured_calls_tests;
mod carried;
pub mod cli;
pub mod client;
#[cfg(test)]
mod close_tests;
mod condition;
pub mod edit;
mod handles;
mod hosts;
mod observed;
mod origin;
#[cfg(test)]
mod origin_tests;
mod paint_requests;
mod state;
pub mod test_driver;
mod test_faults;

pub use carried::{built as built_carrier, CarrierChannel, CarrierStarts, Carrying, Starts};
pub use hosts::Hosts;
/// What serves `verify` (LLP 1172.025 A8): given the app's directory and the walk's depth and
/// states, the receipt as a handle's verdict. It
/// is given nothing of the session's own state, so a walk cannot move its checkpoint.
/// `exact-session` links the walk; a session started without one refuses `verify` by name.
pub type Verifier = Arc<
    dyn Fn(&Path, Option<u32>, Option<u64>, Option<String>, Option<String>) -> api::OpenVerdict
        + Send
        + Sync,
>;

/// A carrier bound to one app; `Hosts::carrier` uses the shared host launch type.
pub type Launch = Box<dyn Fn(&Path) -> Result<Box<dyn exact_session_host::Host>, String> + Send>;

pub use exact_session_api as api;

use api::{send, Code, Op, Refused, Reply, Request};
use exact_engine_api::{Arrival, Call, Calls, Engine, Event, Verdict};
use exact_engine_calls::{AppSources, CapturedAppSources};
use exact_engine_interim::{Answering, Calling, CapturedInputs, Interim};
use exact_scene::{Side, Tables, TextColour};
use exact_style::StyleRead;
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader};
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError as Woke};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

/// The socket of the session kept under `dir`. A socket's path is at most 103 bytes on
/// Darwin (`sun_path`), so it is not under `dir`, which an app's path can make any length:
/// it is a short name in the user's temporary directory, drawn from `dir`'s canonical
/// path, so a second session, or a client, for the same directory derives the same name.
/// It is held while the session runs and removed when it ends.
pub fn socket(dir: &Path) -> PathBuf {
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let name = digest(0, dir.as_os_str().as_encoded_bytes());
    std::env::temp_dir().join(format!("exact-sock-{name:016x}"))
}

/// The session's id for an app directory: one per app and worktree.
pub fn id(app: &Path) -> io::Result<String> {
    let id = digest(0, app.canonicalize()?.as_os_str().as_encoded_bytes()) as u32;
    Ok(format!("{id:08x}"))
}

/// `<app>/.exact/<id>`, created, where `.exact` holds a `.gitignore` that ignores itself.
pub fn default_dir(app: &Path) -> io::Result<PathBuf> {
    Ok(exact_root(app)?.join(id(app)?))
}

/// `<app>/.exact/data`, under `.exact` created: where the development session keeps an
/// origin app's rows, beside its own state, across sessions and rebuilds, one per checkout.
/// Nothing removes it; only the start of an app with an origin collection asks for it.
pub(crate) fn data_dir(app: &Path) -> io::Result<PathBuf> {
    Ok(exact_root(app)?.join("data"))
}

/// `<app>/.exact`, created, holding a `.gitignore` that ignores it.
fn exact_root(app: &Path) -> io::Result<PathBuf> {
    let root = app.join(".exact");
    std::fs::create_dir_all(&root)?;
    if !root.join(".gitignore").exists() {
        std::fs::write(root.join(".gitignore"), "*\n")?;
    }
    Ok(root)
}

/// A copy of the app directory `from` at `to`, without any session's state under `.exact`,
/// for a host whose edits must change its own copy and not the session's files.
pub fn copy_app(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        let to = to.join(path.file_name().unwrap_or_default());
        match path.is_dir() {
            true if path.ends_with(".exact") => {}
            true => copy_app(&path, &to)?,
            false => drop(std::fs::copy(&path, &to)?),
        }
    }
    Ok(())
}

/// An engine's resolved scene, walked without presenting it, so that reading it moves no
/// revision and no checkpoint. The session reads a style on its own engine from it, as a
/// host reads one from the scene it presents (LLP 1172.025 A2a).
pub trait Resolved {
    fn state(&self, paths: &[String]) -> Result<Vec<String>, String>;
    fn state_schema(&self) -> Result<String, String>;
    fn screen(&self) -> Result<Vec<String>, String>;
    /// The scene as a whole snapshot would carry it; none before the app has a root.
    fn resolved(&self) -> Result<Option<Tables>, String>;
    fn style_trace(
        &mut self,
        node: u32,
        property: &str,
    ) -> Result<exact_style_api::StyleTrace, String>;
}

/// An engine's app calls (LLP 1172.005 E20), which the session asks its carrier.
pub trait Carries: Engine {
    /// Drain the calls released since the last drain.
    fn take_calls(&mut self) -> Vec<Call<Self::Capability>>;
    /// Dispatch a development carrier's typing and report the accepting field's policy.
    fn dispatch_type(&mut self, test_id: &str, text: String) -> Result<Option<bool>, Verdict>;
    /// Execute an ordinary journaled event and restore its original recording.
    fn replay_event(
        &mut self,
        event: Event,
        arrival: Option<Arrival>,
        admitted_observation: bool,
    ) -> Verdict;
    /// Replay a captured wake already admitted by the journal's original engine.
    fn replay_clock_step(&mut self, firing: &exact_engine_api::ClockFiring) -> Verdict;
    /// Retire presentation effects from the journal before admitting live input.
    fn finish_journal_replay(&mut self) -> bool;
    /// Save an admitted reply before its body moves to the runner.
    fn deliver_recorded(
        &mut self,
        capability: &Self::Capability,
        reply: exact_engine_api::Reply,
        admitted: impl FnOnce(&exact_engine_api::Reply),
    ) -> Result<Verdict, Verdict>;
    /// Deliver what the partition's writer answered since the last wake; nothing for an
    /// engine with no origin collection.
    fn collected(&mut self) {}
    /// Why this engine can be neither rebuilt nor have its app's sources edited, if it
    /// cannot: every such operation is answered with it before anything moves.
    fn fixed(&self) -> Option<&'static str> {
        None
    }
    /// End the engine's outside work before the session answers its close: what it left
    /// of the edits the app took; nothing, at once, for an engine with no origin
    /// collection.
    fn end(&mut self) -> api::Ended {
        api::Ended::default()
    }
}

impl<S: Answering> Carries for Interim<S>
where
    Interim<S>: Engine<Capability = exact_engine_interim::Capability>,
{
    fn dispatch_type(&mut self, test_id: &str, text: String) -> Result<Option<bool>, Verdict> {
        self.type_from_host(test_id, text)
    }

    fn replay_event(
        &mut self,
        event: Event,
        arrival: Option<Arrival>,
        admitted_observation: bool,
    ) -> Verdict {
        Interim::replay_journal_event(self, event, arrival, admitted_observation)
    }

    fn replay_clock_step(&mut self, firing: &exact_engine_api::ClockFiring) -> Verdict {
        Interim::replay_clock_step(self, firing)
    }

    fn finish_journal_replay(&mut self) -> bool {
        Interim::finish_journal_replay(self)
    }

    /// None: the session builds this engine only for a plan with no app source.
    fn take_calls(&mut self) -> Vec<Call<Self::Capability>> {
        vec![]
    }

    fn deliver_recorded(
        &mut self,
        capability: &Self::Capability,
        reply: exact_engine_api::Reply,
        admitted: impl FnOnce(&exact_engine_api::Reply),
    ) -> Result<Verdict, Verdict> {
        Interim::deliver_recorded(self, capability, reply, admitted)
    }
}

trait SessionCalls: Answering {}

impl SessionCalls for AppSources {}

impl<const CLOCK: bool, const SHOWN: bool> SessionCalls for CapturedAppSources<CLOCK, SHOWN> where
    CapturedInputs<CLOCK, SHOWN>: Answering
{
}

impl<S: SessionCalls> Carries for Calling<S> {
    fn dispatch_type(&mut self, test_id: &str, text: String) -> Result<Option<bool>, Verdict> {
        self.type_from_host(test_id, text)
    }

    fn replay_event(
        &mut self,
        event: Event,
        arrival: Option<Arrival>,
        admitted_observation: bool,
    ) -> Verdict {
        Interim::replay_journal_event(self, event, arrival, admitted_observation)
    }

    fn replay_clock_step(&mut self, firing: &exact_engine_api::ClockFiring) -> Verdict {
        Interim::replay_clock_step(self, firing)
    }

    fn finish_journal_replay(&mut self) -> bool {
        Interim::finish_journal_replay(self)
    }

    fn take_calls(&mut self) -> Vec<Call<Self::Capability>> {
        Calls::take_calls(self)
    }

    fn deliver_recorded(
        &mut self,
        capability: &Self::Capability,
        reply: exact_engine_api::Reply,
        admitted: impl FnOnce(&exact_engine_api::Reply),
    ) -> Result<Verdict, Verdict> {
        Interim::deliver_recorded(self, capability, reply, admitted)
    }
}

impl<S: Answering> Resolved for Interim<S>
where
    Interim<S>: Engine<Capability = exact_engine_interim::Capability>,
{
    fn style_trace(
        &mut self,
        node: u32,
        property: &str,
    ) -> Result<exact_style_api::StyleTrace, String> {
        StyleRead::style_trace(self, node, property)
    }
    fn state(&self, paths: &[String]) -> Result<Vec<String>, String> {
        self.state(paths)
    }
    fn state_schema(&self) -> Result<String, String> {
        Interim::state_schema(self)
    }
    fn screen(&self) -> Result<Vec<String>, String> {
        self.screen()
    }

    fn resolved(&self) -> Result<Option<Tables>, String> {
        self.walk()
    }
}

impl<S: SessionCalls> Resolved for Calling<S> {
    fn style_trace(
        &mut self,
        node: u32,
        property: &str,
    ) -> Result<exact_style_api::StyleTrace, String> {
        StyleRead::style_trace(&mut **self, node, property)
    }
    fn state(&self, paths: &[String]) -> Result<Vec<String>, String> {
        (**self).state(paths)
    }
    fn state_schema(&self) -> Result<String, String> {
        (**self).state_schema()
    }
    fn screen(&self) -> Result<Vec<String>, String> {
        (**self).screen()
    }

    fn resolved(&self) -> Result<Option<Tables>, String> {
        self.walk()
    }
}

impl<S: SessionCalls> Provenance for Calling<S> {
    fn detail(&self, turn: u64) -> Option<exact_engine_interim::Detail> {
        (**self).detail(turn).cloned()
    }
    fn declared(&self, kind: exact_engine_interim::Declaration, name: &str) -> Option<String> {
        (**self).declared(kind, name).map(|p| p.to_string())
    }
    fn place(&self, source: exact_engine_api::Source) -> Option<String> {
        (**self).place(source).map(|p| p.to_string())
    }
    fn mounted(&self, sites: &[u64]) -> Vec<exact_engine_api::Mounted> {
        (**self).mounted(sites)
    }
    fn scene(&self) -> Vec<exact_engine_api::Mounted> {
        (**self).scene()
    }
    fn located(&mut self, kind: u8, id: u64) -> Option<String> {
        (**self).located(kind, id).map(|p| p.to_string())
    }
    fn excluded(&self, test_id: &str) -> Option<Vec<exact_engine_interim::Exclusion>> {
        (**self).excluded(test_id)
    }
}

/// What an engine's development provenance adds to its turn records, for the record's
/// reader (LLP 1172.025 A3): read only, so reading it moves nothing.
pub trait Provenance {
    /// Turn `turn`'s detail; none where the engine keeps none.
    fn detail(&self, turn: u64) -> Option<exact_engine_interim::Detail>;
    /// `file:line:col` of the slot, resource or action `name`.
    fn declared(&self, kind: exact_engine_interim::Declaration, name: &str) -> Option<String>;
    /// `file:line:col` of a source range's start.
    fn place(&self, source: exact_engine_api::Source) -> Option<String>;
    /// Every node of the current scene these plan sites made, with its row keys.
    fn mounted(&self, sites: &[u64]) -> Vec<exact_engine_api::Mounted>;
    /// Every node of the current scene.
    fn scene(&self) -> Vec<exact_engine_api::Mounted>;
    /// `file:line:col` of plan node `id` (kind 0) or plan region `id` (kind 2).
    fn located(&mut self, kind: u8, id: u64) -> Option<String>;
    /// The regions that keep out each node whose test id is this literal; none when the
    /// plan declares no such node.
    fn excluded(&self, test_id: &str) -> Option<Vec<exact_engine_interim::Exclusion>>;
}

impl<S: Answering> Provenance for Interim<S>
where
    Interim<S>: Engine<Capability = exact_engine_interim::Capability>,
{
    fn detail(&self, turn: u64) -> Option<exact_engine_interim::Detail> {
        Interim::detail(self, turn).cloned()
    }
    fn declared(&self, kind: exact_engine_interim::Declaration, name: &str) -> Option<String> {
        Interim::declared(self, kind, name).map(|p| p.to_string())
    }
    fn place(&self, source: exact_engine_api::Source) -> Option<String> {
        Interim::place(self, source).map(|p| p.to_string())
    }
    fn mounted(&self, sites: &[u64]) -> Vec<exact_engine_api::Mounted> {
        Interim::mounted(self, sites)
    }
    fn scene(&self) -> Vec<exact_engine_api::Mounted> {
        Interim::scene(self)
    }
    fn located(&mut self, kind: u8, id: u64) -> Option<String> {
        Interim::located(self, kind, id).map(|p| p.to_string())
    }
    fn excluded(&self, test_id: &str) -> Option<Vec<exact_engine_interim::Exclusion>> {
        Interim::excluded(self, test_id)
    }
}

/// The value `property` resolves to on `node` in a scene's tables: `#rrggbbaa` for
/// `text_color`, in the light scheme; `<n>px` for `row_gap`, the space the scene leaves
/// between the node's first two children; none where the node sets or has none.
pub fn resolved(scene: &Tables, node: u32, property: &str) -> Result<Option<String>, String> {
    let item = |n: u32| scene.items.iter().find(|i| i.node.node == n);
    match property {
        "text_color" => {
            let row = TextColour::of(&scene.sides).get(&u64::from(node));
            Ok(row.map(|(c, _)| format!("#{:08x}", c.light)))
        }
        "row_gap" => {
            let children = item(node).map_or(&[][..], |i| &i.children[..]);
            let mut frames = children.iter().filter_map(|&c| item(c)).map(|i| i.node);
            Ok(match (frames.next(), frames.next()) {
                (Some(a), Some(b)) => Some(format!("{}px", b.y - (a.y + a.height))),
                _ => None,
            })
        }
        _ => Err(format!(
            "no property `{property}` is read; read `text_color` or `row_gap`"
        )),
    }
}

/// FNV-1a, continued from `from` (zero starts it).
pub(crate) fn digest(from: u64, bytes: &[u8]) -> u64 {
    const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    let start = if from == 0 { BASIS } else { from };
    (bytes.iter()).fold(start, |h, b| (h ^ *b as u64).wrapping_mul(0x0100_0000_01b3))
}

pub enum Started {
    /// This call started the session; it runs until a client closes it.
    New(Handle),
    /// A session already answers at that directory.
    Attached,
}

pub struct Handle {
    threads: Vec<JoinHandle<()>>,
    inbox: mpsc::Sender<Msg>,
}

impl Handle {
    /// Block until the session has closed.
    pub fn join(self) {
        for thread in self.threads {
            thread.join().expect("a session thread panicked");
        }
    }

    /// Answer yes or no about the host journal's retained entries. Never return their contents.
    #[doc(hidden)]
    pub fn check_host_journal(&self, host: &str, index: usize, sample: &str) -> Result<(), String> {
        let (tell, answer) = mpsc::channel();
        self.inbox
            .send(Msg::CheckHostJournal(
                host.into(),
                index,
                sample.into(),
                tell,
            ))
            .map_err(|_| "the session ended before checking its host journal")?;
        answer
            .recv()
            .map_err(|_| "the session did not check its host journal")?
            .map_err(str::to_owned)
    }
}

/// Start or attach to a session with its own restore authority.
pub fn start<E, F>(dir: &Path, make: F) -> Result<Started, String>
where
    E: Carries + Resolved + Provenance + 'static,
    F: Fn() -> Result<E, String> + Send + 'static,
{
    start_with(dir, make, Hosts::default())
}

/// Start a private engine session for the interim host.
#[doc(hidden)]
pub fn embed<E, F>(dir: &Path, make: F) -> Result<Started, String>
where
    E: Carries + Resolved + Provenance + 'static,
    F: Fn() -> Result<E, String> + Send + 'static,
{
    start_in(dir, make, Hosts::default())
}

/// Start a session holding the hosts `hosts` launches. Under `<app>/.exact`, it acts for
/// `<app>` and keeps the design file its edits write so it can restore earlier checkpoints.
pub fn start_with<E, F>(dir: &Path, make: F, hosts: Hosts) -> Result<Started, String>
where
    E: Carries + Resolved + Provenance + 'static,
    F: Fn() -> Result<E, String> + Send + 'static,
{
    start_in(dir, make, hosts)
}

fn start_in<E, F>(dir: &Path, make: F, hosts: Hosts) -> Result<Started, String>
where
    E: Carries + Resolved + Provenance + 'static,
    F: Fn() -> Result<E, String> + Send + 'static,
{
    let app = dir
        .parent()
        .filter(|p| p.ends_with(".exact"))
        .and_then(Path::parent);
    start_engine(app, dir, make, hosts)
}

/// Start with an explicit app, independently of where the session keeps its state.
pub fn start_for<E, F>(
    app: Option<&Path>,
    dir: &Path,
    make: F,
    hosts: Hosts,
) -> Result<Started, String>
where
    E: Carries + Resolved + Provenance + 'static,
    F: Fn() -> Result<E, String> + Send + 'static,
{
    start_engine(app, dir, make, hosts)
}

fn start_engine<E, F>(
    app: Option<&Path>,
    dir: &Path,
    make: F,
    hosts: Hosts,
) -> Result<Started, String>
where
    E: Carries + Resolved + Provenance + 'static,
    F: Fn() -> Result<E, String> + Send + 'static,
{
    begin(app, dir, hosts, move |begun, ready| {
        let engine = match make() {
            Ok(engine) => engine,
            Err(e) => return ready.send(Err(e)).unwrap_or(()),
        };
        let _ = ready.send(Ok(()));
        begun.run(engine, Box::new(make), None)
    })
}

/// The session for the app directory `app`, keeping its state under `dir`, as
/// `exact-session` starts it, or the one already there. Its engine issues app calls only
/// when the app's plan has an app source, and only then is `carrying` asked for the carrier
/// that answers them (LLP 1172.005 E20), before the session answers: building it is long.
pub fn start_app(
    dir: &Path,
    app: &Path,
    hosts: Hosts,
    carrying: Carrying,
) -> Result<Started, String> {
    start_app_verifying(dir, app, hosts, carrying, None)
}

/// [`start_app`] with a data directory, absolute, for an app whose plan has an origin
/// collection: the partition's writer keeps its rows there while the session runs. With
/// none, they are kept in `<app>/.exact/data`, as [`start_app`] keeps them; an app with no
/// origin collection reads neither and creates nothing there.
pub fn start_app_with_data(
    dir: &Path,
    app: &Path,
    hosts: Hosts,
    carrying: Carrying,
    data: Option<PathBuf>,
) -> Result<Started, String> {
    let calls = |plain: &Interim, _: &Path| !plain.own_app_sources().is_empty();
    start_chosen(dir, app, (hosts, None, None, data), carrying, calls)
}

/// [`start_app`], serving `verify` with `verifier`.
pub fn start_app_verifying(
    dir: &Path,
    app: &Path,
    hosts: Hosts,
    carrying: Carrying,
    verifier: Option<Verifier>,
) -> Result<Started, String> {
    let calls = |plain: &Interim, _: &Path| !plain.own_app_sources().is_empty();
    start_chosen(dir, app, (hosts, verifier, None, None), carrying, calls)
}

/// [`start_app`], building the calling engine where `calls` says.
fn start_chosen(
    dir: &Path,
    app: &Path,
    (hosts, verifier, faults, data): Chosen,
    carrying: Carrying,
    calls: fn(&Interim, &Path) -> bool,
) -> Result<Started, String> {
    begin(Some(app), dir, hosts, move |mut begun, ready| {
        let app = begun
            .app
            .clone()
            .expect("an app session has an app directory");
        begun.verifier = verifier;
        begun.test_faults = faults;
        let plain = match origin::plain(&app) {
            Ok(Some(engine)) => engine,
            Ok(None) => return origin::start(begun, ready, &app, data),
            Err(e) => return ready.send(Err(e)).unwrap_or(()),
        };
        if !calls(&plain, &app) {
            let _ = ready.send(Ok(()));
            return begun.run(plain, Box::new(move || interim(&app)), None);
        }
        drop(plain);
        let from = app.clone();
        let make = move || calling(&app);
        let engine = match make() {
            Ok(engine) => engine,
            Err(e) => return ready.send(Err(e)).unwrap_or(()),
        };
        let carried = carry(carrying(&from), begun.tell.clone());
        let _ = ready.send(Ok(()));
        begun.run(engine, Box::new(make), Some(carried))
    })
}

/// What a session starts with besides its app: hosts, verifier, test faults, data directory.
type Chosen = (
    Hosts,
    Option<Verifier>,
    Option<test_faults::Faults>,
    Option<PathBuf>,
);

/// What a session's thread starts with, before it has an engine.
struct Begun {
    app: Option<PathBuf>,
    verifier: Option<Verifier>,
    test_faults: Option<test_faults::Faults>,
    dir: PathBuf,
    hosts: Hosts,
    inbox: mpsc::Receiver<Msg>,
    tell: mpsc::Sender<Msg>,
    ending: Ending,
}

impl Begun {
    fn run<E: Carries + Resolved + Provenance>(
        self,
        engine: E,
        make: Box<dyn Fn() -> Result<E, String>>,
        carried: Option<carried::Hostless>,
    ) {
        let Begun {
            app,
            verifier,
            test_faults,
            dir,
            hosts,
            inbox,
            ending,
            tell,
        } = self;
        let app = app.as_deref();
        let board_config = (dir.join("board"), hosts.clone());
        let hosts = hosts::Running::new(hosts, &dir, app, Some(tell));
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
        let mut state = state::State::new(engine, make, app, name.unwrap_or_default());
        if test_faults.is_some() {
            state.enable_test_work();
        }
        state.board_config = Some(board_config);
        let closing = serve(state, (hosts, verifier), inbox, carried, test_faults);
        drop(ending);
        // A close leaves nothing of the session's: its hosts' directories went as each
        // closed, and the socket with `ending`. Anything else here is not the session's.
        if let Some((close, reply)) = closing {
            let _ = std::fs::remove_dir(&dir);
            close.answer(reply);
        }
    }
}

type Ready = mpsc::Sender<Result<(), String>>;

/// Claim the socket under `dir` and run `body` on the session's thread; it says when the
/// session can answer. Attaches instead when a session already answers there.
fn begin(
    app: Option<&Path>,
    dir: &Path,
    hosts: Hosts,
    body: impl FnOnce(Begun, Ready) + Send + 'static,
) -> Result<Started, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = socket(dir);
    if UnixStream::connect(&path).is_ok() {
        return Ok(Started::Attached);
    }
    let app = app
        .map(|path| {
            path.canonicalize().map_err(|e| {
                format!(
                    "Open app directory {}: {e}; pass an existing app directory",
                    path.display()
                )
            })
        })
        .transpose()?;
    let Some(listener) = claim(&path).map_err(|e| format!("{}: {e}", path.display()))? else {
        return Ok(Started::Attached);
    };
    let (calls, inbox) = mpsc::channel::<Msg>();
    let (ready, built) = mpsc::channel();
    let closed = Arc::new(AtomicBool::new(false));
    let paint = hosts
        .carries_in_place_style("web")
        .then(|| Arc::new(paint_requests::Ingress::new(app.as_deref())));
    let begun = Begun {
        app,
        verifier: None,
        test_faults: None,
        dir: dir.to_path_buf(),
        hosts,
        inbox,
        tell: calls.clone(),
        ending: Ending(closed.clone(), path.clone()),
    };
    let actor = std::thread::spawn(move || body(begun, ready));
    built
        .recv()
        .map_err(|_| "the engine panicked".to_string())??;
    let handle_inbox = calls.clone();
    let accept = std::thread::spawn(move || accept(listener, calls, closed, paint));
    Ok(Started::New(Handle {
        threads: vec![actor, accept],
        inbox: handle_inbox,
    }))
}

/// Bind under a name of this call's own, then link the socket's name to it. A link fails
/// when the name exists, so of two starts one serves and the other attaches. A name no
/// session answers is removed, if it is still the file that did not answer, and tried again.
fn claim(path: &Path) -> io::Result<Option<UnixListener>> {
    let nanos = (SystemTime::UNIX_EPOCH.elapsed()).map_or(0, |d| d.subsec_nanos());
    let own = path.with_extension(format!("{}.{nanos}", std::process::id()));
    let listener = UnixListener::bind(&own)?;
    let inode = || std::fs::symlink_metadata(path).map(|m| m.ino()).ok();
    let claimed = loop {
        match std::fs::hard_link(&own, path) {
            Ok(()) => break Ok(Some(listener)),
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => break Err(e),
            Err(_) if UnixStream::connect(path).is_ok() => break Ok(None),
            Err(_) => {
                let dead = inode();
                if UnixStream::connect(path).is_err() && dead.is_some() && inode() == dead {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    };
    let _ = std::fs::remove_file(&own);
    claimed
}

/// The actor's end, however it ends: the socket goes, so the next start begins a session
/// instead of attaching to a dead one, and the accept loop is woken to see it closed.
struct Ending(Arc<AtomicBool>, PathBuf);

impl Drop for Ending {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.1);
        let _ = std::fs::remove_file(&self.1);
    }
}

enum Msg {
    Opened(String, Box<hosts::Running>, api::OpenVerdict, Instant),
    /// A verify's handle, and its receipt as the handle's verdict.
    Verified(String, api::OpenVerdict, Instant),
    Call(u64, Result<Op, Refused>, mpsc::Sender<Reply>),
    Edit(
        u64,
        String,
        paint_requests::Edit,
        mpsc::Sender<Reply>,
        Arc<paint_requests::Permit>,
    ),
    Close(Closing),
    Attach(usize, UnixStream),
    Detach(usize),
    /// What the carrier of this generation said.
    Carried,
    /// The partition's writer queued an answer.
    Collected,
    /// A hosted carrier's mailbox is ready. The tag identifies this attachment.
    Hosted(Arc<str>, Arc<()>),
    CheckHostJournal(
        String,
        usize,
        String,
        mpsc::Sender<Result<(), &'static str>>,
    ),
}

fn accept(
    listener: UnixListener,
    calls: mpsc::Sender<Msg>,
    closed: Arc<AtomicBool>,
    paint: Option<Arc<paint_requests::Ingress>>,
) {
    for (id, stream) in listener.incoming().enumerate() {
        if closed.load(Ordering::SeqCst) {
            return;
        }
        let Ok(stream) = stream else { continue };
        let calls = calls.clone();
        let paint = paint.clone();
        std::thread::spawn(move || {
            connection(id, stream, &calls, paint.as_deref());
            let _ = calls.send(Msg::Detach(id));
        });
    }
}

const CLOSED: &str = "the session has closed";

fn refused(seq: u64, code: Code, message: &str) -> Reply {
    let (checkpoint, result) = (String::new(), Err(Refused::new(code, message)));
    Reply {
        seq,
        checkpoint,
        result,
    }
}

/// One client: each request in turn, refused unread when out of sequence.
fn connection(
    id: usize,
    stream: UnixStream,
    calls: &mpsc::Sender<Msg>,
    paint: Option<&paint_requests::Ingress>,
) {
    let (Ok(mut out), Ok(closer)) = (stream.try_clone(), stream.try_clone()) else {
        return;
    };
    if calls.send(Msg::Attach(id, closer)).is_err() {
        let _ = send(&mut out, &refused(0, Code::Closed, CLOSED));
        return;
    }
    let (mut lines, mut next) = (BufReader::new(stream), 1);
    loop {
        let mut line = String::new();
        match lines.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let (seq, op) = match serde_json::from_str::<Request>(&line) {
            Err(e) => (0, Err((Code::Malformed, format!("not a request: {e}")))),
            Ok(r) if r.seq != next => {
                let message = format!("request {} arrived where {next} was due", r.seq);
                (r.seq, Err((Code::OutOfOrder, message)))
            }
            Ok(Request { seq, op: Op::Close }) => {
                if let Some(paint) = paint {
                    paint.barrier();
                }
                return close_connection(seq, out, lines.into_inner(), calls);
            }
            Ok(r) => {
                next += 1;
                (r.seq, Ok(r.op))
            }
        };
        let op = op.map_err(|(code, message)| Refused { code, message });
        let (tell, told) = mpsc::channel();
        let call = Msg::Call(seq, op, tell);
        let sent = if let Some(paint) = paint {
            paint.send(calls, call)
        } else {
            calls.send(call)
        };
        let reply = match sent {
            Ok(()) => told.recv().ok(),
            Err(_) => None,
        };
        let reply = reply.unwrap_or_else(|| refused(seq, Code::Closed, CLOSED));
        if send(&mut out, &reply).is_err() {
            return;
        }
    }
}

const CLOSE_WRITE_BOUND: Duration = Duration::from_millis(250);

struct Closing {
    seq: u64,
    tell: mpsc::Sender<Reply>,
    written: mpsc::Receiver<()>,
    stream: UnixStream,
}

impl Closing {
    fn answer(self, reply: Reply) {
        if self.tell.send(reply).is_err() {
            return;
        }
        // Keep the resident alive until its final reply is flushed. A peer that stops
        // reading can block the writer, so end that write when the wait expires.
        let wait = |bound| self.written.recv_timeout(bound);
        #[cfg(test)]
        let result = close_tests::wait_for_write(CLOSE_WRITE_BOUND, wait);
        #[cfg(not(test))]
        let result = wait(CLOSE_WRITE_BOUND);
        if result == Err(Woke::Timeout) {
            let _ = self.stream.shutdown(std::net::Shutdown::Write);
        }
    }
}

fn close_connection(seq: u64, mut out: UnixStream, stream: UnixStream, calls: &mpsc::Sender<Msg>) {
    let (tell, told) = mpsc::channel();
    let (done, written) = mpsc::channel();
    let close = Closing {
        seq,
        tell,
        written,
        stream,
    };
    let reply = if calls.send(Msg::Close(close)).is_ok() {
        told.recv().ok()
    } else {
        None
    };
    let reply = reply.unwrap_or_else(|| refused(seq, Code::Closed, CLOSED));
    #[cfg(test)]
    if matches!(
        reply.result,
        Ok(api::Answer::Closed(_) | api::Answer::Unsaved { .. })
    ) {
        close_tests::before_write(&mut out);
    }
    if send(&mut out, &reply).is_ok() {
        #[cfg(test)]
        close_tests::flushed();
        let _ = done.send(());
    }
}

/// A wait not yet satisfied: woken by each turn, or each record to a host, and refused
/// when its bound passes.
struct Waiting {
    seq: u64,
    /// The host it reads; `None` for the engine.
    host: Option<String>,
    /// Checked once since it arrived.
    asked: bool,
    until: api::Until,
    by: Instant,
    tell: mpsc::Sender<Reply>,
}

/// How long a reply waits for the carrier to answer the calls its request released.
const HOLD: Duration = Duration::from_secs(30);

/// A reply on the engine held while the carrier answers calls, so that a client reads the
/// app with its calls settled; given when none is outstanding, or at its bound.
struct Held {
    seq: u64,
    result: Result<api::Answer, Refused>,
    by: Instant,
    tell: mpsc::Sender<Reply>,
}

/// The session's one thread that touches the engine.
/// Returns the reply to the request that closed it, to give once the socket is gone.
fn serve<E: Carries + Resolved + Provenance>(
    mut state: state::State<E>,
    (mut hosts, verifier): (hosts::Running, Option<Verifier>),
    inbox: mpsc::Receiver<Msg>,
    mut carried: Option<carried::Hostless>,
    test_faults: Option<test_faults::Faults>,
) -> Option<(Closing, Reply)> {
    let (mut waiting, mut streams, mut closing) = (Vec::<Waiting>::new(), BTreeMap::new(), None);
    let mut handles = handles::Handles::default();
    let mut held = Vec::<Held>::new();
    let mut carrier_key = 0;
    let reply = |checkpoint: String, seq, result| Reply {
        seq,
        checkpoint,
        result,
    };
    loop {
        let soonest = (waiting.iter().map(|w| w.by))
            .chain(held.iter().map(|h| h.by))
            .chain(handles.deadline())
            .min();
        let before = (state.turns(), hosts.sent);
        let msg = match soonest {
            Some(by) => inbox.recv_timeout(by.saturating_duration_since(Instant::now())),
            None => inbox.recv().map_err(|_| Woke::Disconnected),
        };
        match msg {
            Ok(Msg::Opened(handle, task, verdict, finished)) => {
                hosts.adopt(*task);
                handles.finish(&handle, verdict, finished)
            }
            Ok(Msg::Verified(handle, verdict, finished)) => {
                handles.finish(&handle, verdict, finished)
            }
            Ok(Msg::Call(
                seq,
                Ok(Op::StartVerify {
                    depth,
                    states,
                    merge,
                    sim_backend,
                }),
                tell,
            )) => {
                let app = state.app.as_deref();
                let verify = handles::Verify {
                    app,
                    dir: hosts.dir(),
                    depth,
                    states,
                    merge,
                    sim_backend,
                };
                let result = handles.verify(verifier.as_ref(), verify, hosts.owner());
                let _ = tell.send(reply(
                    state.checkpoint(),
                    seq,
                    result.map(api::Answer::Handle),
                ));
            }
            Ok(Msg::Call(seq, Ok(op), tell)) if handles.blocked(&op).is_some() => {
                let _ = tell.send(reply(
                    state.checkpoint(),
                    seq,
                    Err(handles.blocked(&op).expect("blocked")),
                ));
            }
            Ok(Msg::Call(seq, Ok(Op::StartOpen { host, url }), tell)) => {
                let owner = hosts.owner();
                let result = handles
                    .start(&mut hosts, host, url, owner)
                    .map(api::Answer::Handle);
                let _ = tell.send(reply(state.checkpoint(), seq, result));
            }
            Ok(Msg::Call(seq, Ok(Op::Handles), tell)) => {
                let _ = tell.send(reply(
                    state.checkpoint(),
                    seq,
                    handles.list().map(api::Answer::Handles),
                ));
            }
            Ok(Msg::Call(seq, Ok(Op::WaitHandle { handle, within_ms }), tell)) => {
                handles.wait(seq, handle, within_ms, tell, state.checkpoint())
            }
            Ok(Msg::Attach(id, stream)) => drop(streams.insert(id, stream)),
            Ok(Msg::Carried) => {
                if let Some(carried) = carried.as_mut() {
                    carried.begin_pump(true);
                    for ((epoch, ticket), reply) in carried.receive(Duration::ZERO) {
                        state.called(epoch, ticket, reply);
                    }
                    carried.arm(false);
                }
            }
            Ok(Msg::Collected) => state.collected(),
            Ok(Msg::Hosted(name, key)) => hosts.hear(&name, &key),
            Ok(Msg::CheckHostJournal(name, index, sample, tell)) => {
                let _ = tell.send(hosts.check_host_journal(&name, index, &sample));
            }
            Ok(Msg::Detach(id)) => drop(streams.remove(&id)),
            Ok(Msg::Close(close)) => {
                closing = Some(close);
                break;
            }
            Ok(Msg::Call(
                seq,
                Ok(Op::Wait {
                    mut until,
                    within_ms,
                    host,
                }),
                tell,
            )) => {
                let bound = Duration::from_millis(within_ms);
                let by =
                    (within_ms <= api::LONGEST_WAIT_MS).then(|| Instant::now().checked_add(bound));
                let unheld = match host.as_deref() {
                    Some(name) => hosts.admit_wait(name, &mut until).err(),
                    None => match &until {
                        api::Until::State { read, .. } => state
                            .check_state_schema(read)
                            .err()
                            .map(|e| Refused::new(Code::Busy, e)),
                        _ => None,
                    },
                };
                match by.flatten() {
                    _ if unheld.is_some() => {
                        let result = Err(unheld.expect("refused"));
                        let _ = tell.send(reply(state.checkpoint(), seq, result));
                    }
                    Some(by) => waiting.push(Waiting {
                        seq,
                        host,
                        asked: false,
                        until,
                        by,
                        tell,
                    }),
                    None => {
                        let longest = api::LONGEST_WAIT_MS;
                        let message = format!("a bound of {within_ms} ms is over {longest} ms");
                        let refused = Err(Refused::new(Code::Malformed, message));
                        let _ = tell.send(reply(state.checkpoint(), seq, refused));
                    }
                }
            }
            Ok(Msg::Edit(seq, host, record, tell, permit)) => {
                let blocked = origin::edit_admitted(&state.engine).err();
                let result = match blocked.or_else(|| handles.blocked_host(&host)) {
                    Some(why) => Err(why),
                    None => hosts.checked_edit(&host, record, &permit),
                };
                let _ = tell.send(reply(hosts.checkpoint(&host), seq, result));
            }
            Ok(Msg::Call(seq, op, tell)) => {
                let (result, host) = match op.and_then(|op| origin::admitted(&state.engine, op)) {
                    Ok(Op::Why(subject)) if subject.ends_with("/publication") => (
                        Ok(api::Answer::Why(hosts.why_build(&subject).map(Box::new))),
                        None,
                    ),
                    Ok(Op::Selection {
                        host: Some(host),
                        query,
                    }) => (hosts.selection(&host, query), Some(host)),
                    Ok(Op::EditStyle {
                        host: Some(host),
                        test_id,
                        property,
                        value,
                        expect,
                    }) => (
                        hosts.edit_style(&host, test_id, property, value, expect.as_deref(), None),
                        Some(host),
                    ),
                    Ok(Op::EditHostToken {
                        host,
                        name,
                        value,
                        range,
                    }) => (
                        hosts.edit_token(
                            &host,
                            exact_session_host::Record::SetToken { name, value, range },
                            None,
                        ),
                        Some(host),
                    ),
                    Ok(Op::UndoHost { host, expect }) => {
                        (hosts.undo(&host, expect.as_deref()), Some(host))
                    }
                    Ok(Op::Host { host, record }) => (hosts.record(&host, record), Some(host)),
                    Ok(Op::ReopenHost { host, checkpoint }) => {
                        (hosts.reopen(&host, &checkpoint), Some(host))
                    }
                    op => (op.and_then(|op| state.handle(op)), None),
                };
                ask(
                    &mut state,
                    &mut carried,
                    &mut carrier_key,
                    test_faults.as_ref(),
                );
                if host.is_none() && state.calling() {
                    let by = Instant::now() + HOLD;
                    held.push(Held {
                        seq,
                        result,
                        by,
                        tell,
                    });
                } else {
                    let checkpoint = (host.as_deref())
                        .map_or_else(|| state.checkpoint(), |h| hosts.checkpoint(h));
                    let _ = tell.send(reply(checkpoint, seq, result));
                }
            }
            Err(Woke::Timeout) => {}
            Err(Woke::Disconnected) => break,
        }
        ask(
            &mut state,
            &mut carried,
            &mut carrier_key,
            test_faults.as_ref(),
        );
        let quiet = !state.calling();
        let now = Instant::now();
        for h in held.extract_if(.., |h| quiet || h.by <= now) {
            let _ = h.tell.send(reply(state.checkpoint(), h.seq, h.result));
        }
        handles.wake(&state.checkpoint());
        // Reading one wait can deliver a carrier reply after another wait was checked.
        let mut observed = before;
        loop {
            let current = (state.turns(), hosts.sent);
            let moved = current != observed;
            let now = Instant::now();
            waiting.retain_mut(|w| {
                if let Some(host) = w.host.as_deref() {
                    if let Some(busy) = handles.blocked_host(host) {
                        if w.by > now {
                            return true;
                        }
                        let _ = w.tell.send(reply(hosts.checkpoint(host), w.seq, Err(busy)));
                        return false;
                    }
                }
                if w.asked && !moved && w.by > now {
                    return true;
                }
                w.asked = true;
                let held = match &w.host {
                    None => match state.holds(&w.until) {
                        Ok(seen) => hosts::Hold::Met(seen),
                        Err(last) => hosts::Hold::Pending(last),
                    },
                    Some(host) => hosts.holds(host, &w.until),
                };
                let answer = match held {
                    hosts::Hold::Met(seen) => Ok(api::Answer::Held(seen)),
                    hosts::Hold::Refused(refused) => Err(refused),
                    hosts::Hold::Pending(last) if w.by <= now => {
                        let message = format!("not within the bound; last seen: {last}");
                        Err(Refused::new(Code::Missed, message))
                    }
                    hosts::Hold::Pending(_) => return true,
                };
                let checkpoint =
                    (w.host.as_deref()).map_or_else(|| state.checkpoint(), |h| hosts.checkpoint(h));
                let _ = w.tell.send(reply(checkpoint, w.seq, answer));
                false
            });
            if hosts.sent == current.1 {
                break;
            }
            observed = current;
        }
    }
    handles.join();
    for msg in inbox.try_iter() {
        match msg {
            Msg::Opened(handle, task, verdict, finished) => {
                hosts.adopt(*task);
                handles.finish(&handle, verdict, finished);
            }
            Msg::Verified(handle, verdict, finished) => handles.finish(&handle, verdict, finished),
            _ => {}
        }
    }
    drop(state.board.take());
    if let Some((dir, _)) = &state.board_config {
        let _ = std::fs::remove_dir(dir);
    }
    let ended = hosts.close();
    for w in waiting {
        let _ = w.tell.send(refused(w.seq, Code::Closed, CLOSED));
    }
    for h in held {
        let _ = h.tell.send(reply(state.checkpoint(), h.seq, h.result));
    }
    drop(carried);
    // Each connection reads its end and stops; a reply already given is still written.
    for stream in streams.values() {
        let _ = stream.shutdown(std::net::Shutdown::Read);
    }
    // A request arriving from here on is refused at once, and a client waiting on a
    // handle is answered `Closed`, neither left to wait out the end.
    drop(inbox);
    drop(handles);
    let result = match state.engine.end() {
        left if left.unsaved > 0 || left.unstored_replies > 0 || left.store_close.is_some() => {
            api::Answer::Unsaved {
                hosts: ended,
                ended: left,
            }
        }
        _ => api::Answer::Closed(ended),
    };
    // The checkpoint after the end: the record's last turn, which the end's deliveries to
    // the engine do not extend.
    closing.map(|close| {
        let reply = reply(state.checkpoint(), close.seq, Ok(result));
        (close, reply)
    })
}

fn carry(starts: Result<Starts, String>, tell: mpsc::Sender<Msg>) -> carried::Hostless {
    let carrier = carried::Hostless::new(starts, CarrierStarts::default());
    carrier.set_wake(Some(Arc::new(move || {
        let _ = tell.send(Msg::Carried);
    })));
    carrier.arm(false);
    carrier
}

/// Hand the calls the engine released to the carrier, and deliver what fails at once, until
/// nothing more is released.
fn ask<E: Carries + Resolved + Provenance>(
    state: &mut state::State<E>,
    carried: &mut Option<carried::Hostless>,
    key: &mut u64,
    faults: Option<&test_faults::Faults>,
) {
    loop {
        let mut fetched = false;
        if let Some(faults) = faults {
            for work in state.take_test_work() {
                let ticket = work.capability.ticket;
                if !state.test_live(ticket) {
                    continue;
                }
                if faults
                    .lock()
                    .deliver(&work.url, false, |reply| state.test_delivery(ticket, reply))
                {
                    fetched = true;
                } else {
                    state.release_test_work(work);
                }
            }
        }
        let asked = state.take_asked();
        if asked.is_empty() && !fetched {
            return;
        }
        let replies: Vec<_> = asked
            .into_iter()
            .flat_map(|asked| {
                let capability = (asked.epoch, asked.ticket);
                if let Some(reply) = asked.saved {
                    return vec![(capability, reply)];
                }
                if let Some(faults) = faults {
                    if !state.test_live(asked.ticket) {
                        return vec![];
                    }
                    let mut table = faults.lock();
                    if table.deliver(&asked.source, true, |reply| {
                        state.test_delivery(asked.ticket, reply)
                    }) {
                        return vec![];
                    }
                    table.carrier_asks += usize::from(carried.is_some());
                }
                let Some(carrier) = carried.as_mut() else {
                    let why = "no app carrier is configured; start the session with the app's data carrier";
                    return vec![(capability, carried::failed(&asked.source, why))];
                };
                *key += 1;
                carrier.ask(*key, capability, asked.source, asked.args)
            })
            .collect();
        for ((epoch, ticket), reply) in replies {
            state.called(epoch, ticket, reply);
        }
    }
}

/// Ask a session to close, by its directory: what its end left unsaved of the edits the app
/// took for its origin collection, nothing for a clean close.
pub fn close(dir: &Path) -> Result<api::Ended, Refused> {
    let client =
        client::Client::connect(dir).map_err(|e| Refused::new(Code::Closed, e.to_string()));
    client?.call(Op::Close).map(|answer| match answer {
        api::Answer::Unsaved { ended, .. } => ended,
        _ => api::Ended::default(),
    })
}

/// What a run on a session gives once [`close`] ended it: the run's own failure first, then
/// the close's refusal, then one failure if the end left an edit unsaved, which gives the
/// count and says each way as `exact close` says it. Beside a value, what the end said that
/// loses nothing the person did (a served reply not known stored, a store that refused its
/// close), each sentence as `exact close` says it, for the run's output: it fails nothing.
pub fn after_close<T>(
    run: Result<T, String>,
    closed: Result<api::Ended, String>,
) -> Result<(T, Vec<String>), String> {
    let value = run?;
    let left = closed?;
    let (warnings, ways): (Vec<_>, Vec<_>) = cli::not_saved(&left)
        .into_iter()
        .partition(|d| d.severity == exact_diag::Severity::Warning);
    let said = |findings: Vec<exact_diag::Diagnostic>| -> Vec<String> {
        let each = |d: exact_diag::Diagnostic| match d.lost {
            Some(lost) => format!("{}: {lost}", d.message),
            None => d.message,
        };
        findings.into_iter().map(each).collect()
    };
    if left.unsaved == 0 {
        return Ok((value, said(warnings)));
    }
    let ways: Vec<_> = ways.into_iter().map(|d| d.message).collect();
    let edits = if left.unsaved == 1 { "edit" } else { "edits" };
    let count = format!("{} {edits}", left.unsaved);
    Err(format!(
        "the session closed with {count} unsaved: {}",
        ways.join("; ")
    ))
}

/// The engine for an app directory, as the session kept under `dir` builds it, once and at
/// each reopen. Every capability it mints carries an identity drawn when the session starts
/// and kept across its reopens, so no other session, of this app or another, accepts its
/// completions (LLP 1172.025 A7).
pub fn interim_for(app: &Path, dir: &Path) -> impl Fn() -> Result<Interim, String> + Send {
    interim_for_with(app, dir, None)
}

/// Mint a non-zero session identity for a host capture directory, kept across candidate
/// rebuilds of that host so old capabilities remain distinguishable as stale generations.
pub fn session_identity(dir: &Path) -> u64 {
    let dir = digest(0, dir.as_os_str().as_encoded_bytes());
    let now = format!("{:?}", (std::process::id(), SystemTime::now()));
    (digest(dir, now.as_bytes()) >> 1) | 1
}

/// An engine maker whose compile and checkpoint replay run on a private capture.
pub fn interim_for_capture(
    app: &Path,
    dir: &Path,
    host: &'static str,
) -> impl Fn() -> Result<Interim, String> + Send {
    interim_for_session(app, session_identity(dir), Some(host))
}

/// [`interim_for_capture`] reusing an existing capture's session identity across candidate
/// launches.
pub fn interim_for_capture_session(
    app: &Path,
    session: u64,
    host: &'static str,
) -> impl Fn() -> Result<Interim, String> + Send {
    interim_for_session(app, session, Some(host))
}

fn interim_for_with(
    app: &Path,
    dir: &Path,
    host: Option<&'static str>,
) -> impl Fn() -> Result<Interim, String> + Send {
    interim_for_session(app, session_identity(dir), host)
}

fn interim_for_session(
    app: &Path,
    session: u64,
    host: Option<&'static str>,
) -> impl Fn() -> Result<Interim, String> + Send {
    let app = app.join("app.contract");
    move || {
        let compiled = exact_engine_interim::Compiled::with_refusal(&app, |error| {
            if let Some(host) = host {
                let root = app.parent().expect("an app directory");
                edit::compile_refusal(error, root, Some(host))
                    .message()
                    .to_owned()
            } else {
                error.to_string()
            }
        })?;
        Interim::compiled(&compiled, session)
    }
}

/// The engine for an app directory, with an app-derived session identity and its own
/// reply generation.
pub fn interim(app: &Path) -> Result<Interim, String> {
    Interim::new(&app.join("app.contract"), identity(app))
}

/// [`interim`] for an app whose plan has an app source: the engine that issues its calls.
pub fn calling(app: &Path) -> Result<Calling<AppSources>, String> {
    Calling::from_app(&app.join("app.contract"), identity(app))
}

fn identity(app: &Path) -> u64 {
    (digest(0, app.as_os_str().as_encoded_bytes()) >> 1) | 1
}

//! A hostless Apple host for the account origin: the signed-in Notebook compiled as a device
//! build bakes it against a loopback identity provider, the Keychain store over the sign-in
//! unit's Security double with its lease in a directory of its own, the native store under an
//! app support directory, a sheet that picks a fixture account, and a carrier that counts,
//! holds and sends each request over loopback HTTP on a thread of its own.
#![allow(dead_code)]

#[path = "../../../auth/tests/support/mod.rs"]
pub mod keychain;

use exact_apple_account_origin::{write_record, Answer, Carrier, Launch, Prepared, Request};
use exact_apple_account_origin::{AccountOrigin, SendDone, SheetDone, Startup};
use exact_apple_auth::{KeychainBackend, SheetEnd};
use exact_auth_door::{AccountEngine, Phase};
use exact_auth_oauth::{AuthConfig, AuthError, AuthSessionController, LoopbackHttpTransport};
use exact_auth_test_idp::{IdpConfig, TestIdp};
use exact_engine_api::{Acknowledgement, Answered, Engine as _, Event, FailureKind, Metrics};
use exact_engine_api::{Question, Revision, Verdict, Viewport};
use exact_plan::Value;
use keychain::Double;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

pub const APP: &str = "com.exact.notebook";
pub const SERVICE: &str = "exact.secrets";
pub const SECRET: &str = "auth.access_token";
const BOUND: Duration = Duration::from_secs(60);

pub type Backend = KeychainBackend<Double>;
pub type Origin = AccountOrigin<Backend>;

/// The Notebook account fixture with an editor and Notebook's own order, its provider at
/// `port`; with `local`, its profile is never asked for, so a signed-in launch sends nothing.
pub fn source(port: u16, local: bool) -> String {
    let fixture = root().join("contract/tests/fixtures/account/app.contract");
    let source = std::fs::read_to_string(fixture).unwrap();
    let edits = [
        ("127.0.0.1:8787", format!("127.0.0.1:{port}")),
        ("  title: string,\n", "  title: string,\n  updatedAt: number,\n".into()),
        ("  order (id)\n", "  order (updatedAt desc)\n".into()),
        (
            "component Notebook:\n",
            "component Notebook:\n  state draft = \"\"\n  state stamp = 1\n".into(),
        ),
        (
            "  mutation signInAttempt",
            "  action typeTitle(v: string)\n    draft = v\n  action add\n    write notes.add(Note(title=draft, updatedAt=stamp))\n    stamp = stamp + 1\n  mutation signInAttempt".into(),
        ),
        (
            "button \"Sign in\" press=signIn",
            "input value=draft input=typeTitle aria-label=\"Title\" testId=\"draft\"\n      button \"Add\" press=add testId=\"add\"\n      button \"Sign in\" press=signIn testId=\"sign-in\"".into(),
        ),
        (
            "button \"Sign out\" press=signOut",
            "button \"Sign out\" press=signOut testId=\"sign-out\"".into(),
        ),
    ];
    let profile = (
        "whoAmI() when account.state == \"signed-in\"",
        "whoAmI() when account.state == \"never-asked\"".to_owned(),
    );
    let local = local.then_some(profile);
    edits
        .iter()
        .chain(&local)
        .fold(source, |source, (from, to)| {
            assert_eq!(source.matches(from).count(), 1, "{from}");
            source.replace(from, to)
        })
}

pub fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The fixture compiled as a device build bakes it, with its provider at `port`.
pub fn envelope(port: u16, local: bool) -> Vec<u8> {
    let dir = tempfile::tempdir().unwrap();
    let manifest = root().join("contract/tests/fixtures/account/app.json");
    let manifest = std::fs::read_to_string(manifest).unwrap();
    let manifest = manifest.replace("127.0.0.1:8787", &format!("127.0.0.1:{port}"));
    std::fs::write(dir.path().join("app.json"), manifest).unwrap();
    std::fs::write(dir.path().join("app.contract"), source(port, local)).unwrap();
    contract::compile_path_collection_mapped(&dir.path().join("app.contract"))
        .unwrap()
        .envelope
}

/// The fixture accounts a sheet picks.
pub const ACCOUNTS: [&str; 2] = ["acct-a", "acct-b"];

fn idp(port: u16, access_ttl: Option<Duration>) -> TestIdp {
    let config = IdpConfig {
        allowed_callback_schemes: vec!["com.exact.notebook".into()],
        accounts: ACCOUNTS.map(Into::into).to_vec(),
        access_ttl,
        ..IdpConfig::default()
    };
    TestIdp::listen(port, config).unwrap()
}

/// What a device keeps across launches: its Keychain, the lease directory beside it, the app's
/// support directory and the provider it signs in with.
pub struct World {
    pub port: u16,
    pub idp: RefCell<Option<TestIdp>>,
    pub keychain: Double,
    pub credentials: tempfile::TempDir,
    pub support: tempfile::TempDir,
    pub envelope: Vec<u8>,
}

impl World {
    pub fn new() -> Self {
        Self::compiled(false, None)
    }

    /// A device whose app never asks for its profile: a signed-in launch sends nothing.
    pub fn local() -> Self {
        Self::compiled(true, None)
    }

    /// A device whose provider's access tokens last a second.
    pub fn expiring() -> Self {
        Self::compiled(false, Some(Duration::from_secs(1)))
    }

    fn compiled(local: bool, access_ttl: Option<Duration>) -> Self {
        let first = idp(0, access_ttl);
        let port = first.issuer().rsplit(':').next().unwrap().parse().unwrap();
        Self {
            port,
            idp: RefCell::new(Some(first)),
            keychain: Double::default(),
            credentials: tempfile::tempdir().unwrap(),
            support: tempfile::tempdir().unwrap(),
            envelope: envelope(port, local),
        }
    }

    pub fn provider(&self) -> std::cell::Ref<'_, TestIdp> {
        std::cell::Ref::map(self.idp.borrow(), |idp| idp.as_ref().unwrap())
    }

    pub fn stop_idp(&self) {
        drop(self.idp.borrow_mut().take());
    }

    pub fn auth(&self) -> AuthConfig {
        let issuer = format!("http://127.0.0.1:{}", self.port);
        AuthConfig {
            authorization_endpoint: format!("{issuer}/oauth/authorize"),
            token_endpoint: format!("{issuer}/oauth/token"),
            issuer,
            client_id: "notebook-ios".into(),
            scopes: vec!["openid".into(), "profile".into()],
            callback_uri: "com.exact.notebook:/oauth".into(),
            access_secret: SECRET.into(),
        }
    }

    pub fn support(&self) -> PathBuf {
        self.support.path().canonicalize().unwrap()
    }

    /// A Keychain store handle over the device's Keychain, as one process opens it.
    pub fn backend(&self) -> Backend {
        let dir = self.credentials.path();
        KeychainBackend::in_directory(self.keychain.clone(), APP, SERVICE, dir).unwrap()
    }

    /// What the build hands the host: the envelope, the sign-in record and the support
    /// directory, read as the production entry reads them.
    pub fn launching(&self) -> Launch {
        launch(self.envelope.clone(), &self.auth(), self.support()).unwrap()
    }

    /// The app launched as the production entry begins it: the origin's start thread reads the
    /// envelope, opens the store and reads it, and wakes the host; nothing is pumped yet.
    pub fn begin(&self) -> Host {
        let signal = Arc::new(Signal::default());
        let carrier = Arc::new(Loopback::default());
        let wake = signal.clone();
        let wake = Arc::new(move || wake.ring());
        let (envelope, auth, support) = (self.envelope.clone(), self.auth(), self.support());
        let (keychain, dir) = (self.keychain.clone(), self.credentials.path().to_owned());
        let read = auth.clone();
        let prepare = move || {
            let backend = KeychainBackend::in_directory(keychain, APP, SERVICE, &dir);
            Ok(Prepared {
                envelope,
                backend: backend.map_err(|error| error.to_string())?,
                auth: read,
            })
        };
        let launch = move |envelope| launch(envelope, &auth, support);
        let origin = Origin::begin(carrier.clone(), wake, prepare, Box::new(launch));
        Host::new(origin, carrier, signal)
    }

    /// The app launched as the system launches it, `startup` saying whether it prewarms.
    pub fn launch(&self, startup: Startup) -> Host {
        let signal = Arc::new(Signal::default());
        let carrier = Arc::new(Loopback::default());
        let wake = signal.clone();
        let wake = Arc::new(move || wake.ring());
        let origin = Origin::new(
            self.backend(),
            self.launching(),
            carrier.clone(),
            wake,
            startup,
        );
        let mut host = Host::new(origin, carrier, signal);
        if startup == Startup::Active {
            host.settle();
        }
        host
    }

    /// Wait until every partition writer of a host that went has let go of its leases, as the
    /// process of an app the system relaunches has: a partition closes on its writer's thread.
    /// A writer leases its files and their directories, so each is locked once in turn.
    pub fn let_go(&self) {
        let deadline = Instant::now() + BOUND;
        let support = self.support();
        for path in entries(&support).into_iter().chain([support]) {
            let Ok(lease) = std::fs::File::open(&path) else {
                continue;
            };
            while lease.try_lock().is_err() {
                assert!(
                    Instant::now() < deadline,
                    "a writer kept {}",
                    path.display()
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// Wait until the kept access token has expired, as a session controller reads it.
    pub fn until_expired(&self) {
        let deadline = Instant::now() + BOUND;
        let store = exact_auth_door::SharedStore::new(self.backend());
        let mut probe =
            AuthSessionController::new(self.auth(), &store, LoopbackHttpTransport).unwrap();
        probe.load_initial().unwrap();
        while probe.try_read_secret_for_header(SECRET) != Err(AuthError::ExpiredToken) {
            assert!(Instant::now() < deadline, "the access token never expired");
            std::thread::sleep(Duration::from_millis(20));
            probe.load_initial().unwrap();
        }
    }

    /// The Keychain items kept now.
    pub fn items(&self) -> usize {
        self.keychain.items.lock().unwrap().len()
    }

    /// Another process's session over the device's Keychain, its login loaded: it signs out
    /// through its own handle.
    pub fn sign_out_elsewhere(&self) {
        let store = exact_auth_door::SharedStore::new(self.backend());
        let mut other =
            AuthSessionController::new(self.auth(), &store, LoopbackHttpTransport).unwrap();
        other.load_initial().unwrap();
        assert!(other.sign_out().unwrap().ok);
    }
}

/// The launch of `envelope` with the record of `auth`, its partitions under `support`.
fn launch(envelope: Vec<u8>, auth: &AuthConfig, support: PathBuf) -> Result<Launch, String> {
    let record = write_record(auth, &[]);
    let viewport = Viewport {
        width: 390.,
        height: 844.,
        font: 17.,
    };
    let mut launch = Launch::native(envelope, &record, support, viewport, measure)?;
    // The lifecycle fixture waits for real file I/O. The account-door tests hold a writer
    // silent to check its deadline.
    launch.config.silent = BOUND;
    Ok(launch)
}

unsafe extern "C" fn measure(_: *const u8, _: usize, size: f32, _: f32, out: *mut Metrics) {
    *out = Metrics {
        width: 40.,
        height: size,
        baseline: size,
    };
}

/// Every file and directory under `dir`.
pub fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(entries(&path));
        }
        out.push(path);
    }
    out.sort();
    out
}

/// One request the carrier took: its id, URL and headers.
#[derive(Clone, Debug)]
pub struct Sent {
    pub id: u64,
    pub url: String,
    pub headers: Vec<(String, String)>,
}

/// The system sheet and HTTP over loopback. The sheet picks `pick`, or the person closes it
/// when `pick` is empty. Every request is counted as it is handed over; while `hold` is set an
/// app's request is then kept unsent until released, and so is a token request while
/// `hold_tokens` is. A cancel of a held request answers it refused, as the host's carrier does.
#[derive(Default)]
pub struct Loopback {
    pub pick: Mutex<String>,
    pub hold: AtomicBool,
    pub hold_tokens: AtomicBool,
    /// Requests handed to the carrier, held ones included.
    pub handed: AtomicUsize,
    pub held: Mutex<Vec<(Request, SendDone)>>,
    pub sheets: AtomicUsize,
    pub sent: Mutex<Vec<Sent>>,
    /// Token requests (sign-in exchanges and refreshes) sent.
    pub tokens: AtomicUsize,
    /// The ids the origin cancelled, in order.
    pub cancelled: Mutex<Vec<u64>>,
}

impl Loopback {
    pub fn pick(&self, account: &str) {
        *self.pick.lock().unwrap() = account.into();
    }

    /// Send every held request now.
    pub fn release(&self) {
        self.hold.store(false, SeqCst);
        self.hold_tokens.store(false, SeqCst);
        let held = std::mem::take(&mut *self.held.lock().unwrap());
        for (request, done) in held {
            self.send(request, done);
        }
    }

    pub fn held(&self) -> usize {
        self.held.lock().unwrap().len()
    }

    /// The ids of the requests held now.
    pub fn held_ids(&self) -> Vec<u64> {
        self.held_where(|_| true)
    }

    /// The ids of the token requests held now.
    pub fn held_tokens(&self) -> Vec<u64> {
        self.held_where(|request| request.method == "POST")
    }

    fn held_where(&self, which: impl Fn(&Request) -> bool) -> Vec<u64> {
        let held = self.held.lock().unwrap();
        held.iter()
            .filter(|(r, _)| which(r))
            .map(|(r, _)| r.id)
            .collect()
    }

    pub fn cancels(&self) -> Vec<u64> {
        self.cancelled.lock().unwrap().clone()
    }

    /// Sheets shown.
    pub fn sheets(&self) -> usize {
        self.sheets.load(SeqCst)
    }

    /// Every request handed to the carrier, held or sent, sheets aside.
    pub fn handed(&self) -> usize {
        self.handed.load(SeqCst)
    }

    /// Every request sent, sheets aside.
    pub fn sends(&self) -> usize {
        self.sent.lock().unwrap().len()
    }

    /// The bearers sent, in order.
    pub fn bearers(&self) -> Vec<String> {
        let sent = self.sent.lock().unwrap();
        let bearer = |sent: &Sent| {
            let (_, value) = sent.headers.iter().find(|(n, _)| n == "Authorization")?;
            value.strip_prefix("Bearer ").map(str::to_owned)
        };
        sent.iter().filter_map(bearer).collect()
    }
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .build()
        .new_agent()
}

impl Carrier for Loopback {
    fn authorize(&self, url: &str, callback: &str, done: SheetDone) {
        assert_eq!(callback, "com.exact.notebook:/oauth");
        self.sheets.fetch_add(1, SeqCst);
        let pick = self.pick.lock().unwrap().clone();
        let url = format!("{url}&account={pick}");
        std::thread::spawn(move || {
            if pick.is_empty() {
                return done(SheetEnd::Cancelled, String::new());
            }
            let location = agent().get(&url).call().ok().and_then(|response| {
                let location = response.headers().get("Location")?;
                location.to_str().ok().map(str::to_owned)
            });
            match location {
                Some(location) => done(SheetEnd::Callback, location),
                None => done(SheetEnd::Failed, String::new()),
            }
        });
    }

    fn send(&self, request: Request, done: SendDone) {
        self.handed.fetch_add(1, SeqCst);
        let token = request.method == "POST";
        let hold = match token {
            true => &self.hold_tokens,
            false => &self.hold,
        };
        if hold.load(SeqCst) {
            return self.held.lock().unwrap().push((request, done));
        }
        assert!(request.headers.iter().all(|(_, v)| !v.contains('\u{1}')));
        if request.method == "POST" {
            self.tokens.fetch_add(1, SeqCst);
        }
        let sent = Sent {
            id: request.id,
            url: request.url.clone(),
            headers: request.headers.clone(),
        };
        self.sent.lock().unwrap().push(sent);
        std::thread::spawn(move || {
            let answer = match request.method.as_str() {
                "POST" => {
                    let mut post = agent().post(&request.url);
                    for (name, value) in &request.headers {
                        post = post.header(name, value);
                    }
                    post.send(&request.body[..])
                }
                _ => {
                    let mut get = agent().get(&request.url);
                    for (name, value) in &request.headers {
                        get = get.header(name, value);
                    }
                    get.call()
                }
            };
            done(match answer {
                Ok(mut response) => Answer::Response {
                    status: response.status().as_u16(),
                    headers: response
                        .headers()
                        .iter()
                        .filter_map(|(name, value)| {
                            Some((name.to_string(), value.to_str().ok()?.to_owned()))
                        })
                        .collect(),
                    body: response.body_mut().read_to_vec().unwrap_or_default(),
                },
                Err(error) => Answer::Failed {
                    kind: FailureKind::Network,
                    message: error.to_string(),
                },
            });
        });
    }

    fn cancel(&self, id: u64) {
        self.cancelled.lock().unwrap().push(id);
        let mut held = self.held.lock().unwrap();
        let Some(at) = held.iter().position(|(request, _)| request.id == id) else {
            return;
        };
        let (_, done) = held.remove(at);
        drop(held);
        done(Answer::Failed {
            kind: FailureKind::Refused,
            message: "cancelled".into(),
        });
    }
}

/// Wakes, counted.
#[derive(Default)]
pub struct Signal {
    rung: Mutex<u64>,
    changed: Condvar,
}

impl Signal {
    pub fn ring(&self) {
        *self.rung.lock().unwrap() += 1;
        self.changed.notify_all();
    }

    pub fn count(&self) -> u64 {
        *self.rung.lock().unwrap()
    }

    pub fn after(&self, seen: u64, until: Instant) {
        let rung = self.rung.lock().unwrap();
        let left = until.saturating_duration_since(Instant::now());
        let _ = self
            .changed
            .wait_timeout_while(rung, left, |n| *n <= seen)
            .unwrap();
    }
}

/// What the first revision a mount presented showed: the strings of its own text rows, and
/// the titles the engine's `notes` slot held as it was taken.
pub struct First {
    pub mount: u64,
    pub frame: Vec<String>,
    pub slot: Vec<String>,
}

/// The host controller: it pumps the origin after each wake, presents every revision of the
/// engine shown now, and posts a person's input to the mount it shows. It keeps, for each mount,
/// what the first revision it presented showed. With `blank`, a seed, it presents each first
/// revision with no rows.
pub struct Host {
    pub origin: Origin,
    pub carrier: Arc<Loopback>,
    pub signal: Arc<Signal>,
    pub first: Vec<First>,
    pub blank: bool,
    /// Whether the host presents now; a seed presents only once the origin has settled.
    pub presents: fn(&Origin) -> bool,
}

impl Host {
    fn new(origin: Origin, carrier: Arc<Loopback>, signal: Arc<Signal>) -> Self {
        Self {
            origin,
            carrier,
            signal,
            first: Vec::new(),
            blank: false,
            presents: |_| true,
        }
    }

    /// Wait for a wake after `seen` wakes, within the bound.
    pub fn wait_after(&self, seen: u64) {
        self.signal.after(seen, Instant::now() + BOUND);
        assert!(self.signal.count() > seen, "no wake came");
    }

    /// What the first revision of the first mount showed.
    pub fn first_presented(&self) -> Option<&First> {
        self.first.first()
    }

    /// Pump until nothing waits on a writer and every step and request the carrier took has
    /// answered, but those it holds.
    pub fn settle(&mut self) {
        let deadline = Instant::now() + BOUND;
        loop {
            let seen = self.signal.count();
            self.origin.pump();
            self.present();
            let waiting = self.origin.outstanding() > self.carrier.held();
            let door = self.origin.outstanding() == 0 && self.origin.settled();
            // A partition's engine is shown once its first read landed.
            let shown = self.origin.phase() != Some(Phase::Inside) || self.origin.mount() != 0;
            let held = self.carrier.held() > 0;
            if !waiting && shown && (door || held) && self.signal.count() == seen {
                return;
            }
            assert!(Instant::now() < deadline, "the origin never settled");
            // A token request reaches the carrier from a thread of its own, and holding it
            // wakes no one: look again soon while one is owed.
            let soon = waiting.then(|| Instant::now() + Duration::from_millis(5));
            let until = [self.origin.deadline(), soon]
                .into_iter()
                .flatten()
                .fold(deadline, Instant::min);
            self.signal
                .after(seen, until.max(Instant::now() + Duration::from_millis(1)));
        }
    }

    pub fn present(&mut self) {
        if !(self.presents)(&self.origin) {
            return;
        }
        let mount = self.origin.mount();
        let Ok(engine) = self.origin.engine_for(mount) else {
            return;
        };
        let presented = self.first.iter().any(|first| first.mount == mount);
        let mut first = None;
        while let Some(mut revision) = engine.take_revision().unwrap() {
            if !presented && first.is_none() {
                if self.blank {
                    revision = Revision {
                        header: revision.header,
                        ..Revision::default()
                    };
                }
                let (frame, slot) = (shown(&revision), titles(engine));
                first = Some(First { mount, frame, slot });
            }
            let h = revision.header;
            let shown = Acknowledgement::new(h.session, h.revision, h.generation);
            assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
        }
        self.first.extend(first);
    }

    /// The engine the shown mount presents.
    pub fn engine(&mut self) -> &mut AccountEngine {
        let mount = self.origin.mount();
        self.origin.engine_for(mount).expect("an engine is shown")
    }

    pub fn press(&mut self, id: &str) {
        post(self.engine(), id, None);
        self.settle();
    }

    pub fn type_draft(&mut self, text: &str) {
        post(self.engine(), "draft", Some(text));
        self.settle();
    }

    pub fn add(&mut self, title: &str) {
        assert_eq!(
            self.phase(),
            Some(Phase::Inside),
            "{:?}",
            self.origin.refusal()
        );
        self.type_draft(title);
        self.press("add");
    }

    pub fn sign_in(&mut self, account: &str) {
        self.carrier.pick(account);
        self.press("sign-in");
    }

    pub fn phase(&self) -> Option<Phase> {
        self.origin.phase()
    }

    /// The `Account` record's state and subject.
    pub fn account(&mut self) -> (String, String) {
        let Some(Value::Record(fields)) = self.engine().resource("account") else {
            panic!("the account is answered");
        };
        let text = |i: usize| fields[i].as_str().unwrap().to_owned();
        (text(0), text(1))
    }

    pub fn profile(&mut self) -> Option<String> {
        match self.engine().resource("profile") {
            Some(Value::Record(fields)) => fields[0].as_str().map(str::to_owned),
            _ => None,
        }
    }

    /// The draft the shown engine holds.
    pub fn draft(&mut self) -> String {
        match self.engine().slot("draft") {
            Some(value) => value.as_str().unwrap_or_default().to_owned(),
            None => String::new(),
        }
    }

    /// The titles the open window shows, sorted.
    pub fn notes(&mut self) -> Vec<String> {
        titles(self.engine())
    }
}

/// The strings a presented revision's own text rows show, sorted.
pub fn shown(revision: &Revision) -> Vec<String> {
    let mut shown: Vec<String> = revision
        .texts
        .iter()
        .map(|text| {
            let at = text.text_offset as usize;
            let bytes = &revision.utf8[at..at + text.text_count as usize];
            String::from_utf8(bytes.to_vec()).unwrap()
        })
        .collect();
    shown.sort();
    shown
}

/// The titles `engine`'s open window shows, sorted.
fn titles(engine: &mut AccountEngine) -> Vec<String> {
    let Some(Value::List(rows)) = engine.slot("notes") else {
        return Vec::new();
    };
    let mut titles: Vec<String> = rows
        .iter()
        .map(|row| match row {
            Value::Record(fields) => fields[1].as_str().unwrap().to_owned(),
            _ => panic!("a note is a record"),
        })
        .collect();
    titles.sort();
    titles
}

/// Show every revision the engine has.
pub fn acknowledge(engine: &mut AccountEngine) {
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
}

/// Post a press, or a text when `text` is given, to the control with test id `id`, and run it.
pub fn post(engine: &mut AccountEngine, id: &str, text: Option<&str>) {
    let question = Question::Find { test_id: id.into() };
    let Ok(Answered::Node(Some(node))) = engine.sync(question) else {
        panic!("the control {id} is missing");
    };
    let event = match text {
        Some(text) => Event::Text {
            node,
            text: text.into(),
        },
        None => Event::Press { node },
    };
    assert_eq!(engine.post(event), Verdict::Queued);
    assert_eq!(engine.run(), Verdict::Accepted);
    acknowledge(engine);
}

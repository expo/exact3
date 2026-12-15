//! The signed-in Notebook (`apps/notes/release/`) end to end on the iOS Simulator (LLP
//! 1172.026.006 §8; LLP 1172.009 E4, E5, E11, E15; LLP 1146 D2). The test builds the app for
//! the Simulator against a loopback provider of its own, installs the real bundle on a
//! Simulator it creates and deletes, cold-launches it with `simctl launch --console` and drives
//! it from a separate XCTest process that taps its buttons, types into its field and continues
//! past the system's prompt before the sign-in sheet, as a person would: no hook enters the
//! app, so the sheet, the Keychain, the URL session and the account directories are the real
//! ones. Each checkpoint records the labels the app shows, the account directories under its
//! `Application Support/Accounts` and the app's Keychain records, read when its step ends, and
//! the acceptance laws judge the whole journey: signed out with no account directory and no
//! login kept, a sign-in through the system's prompt that fetches the profile and keeps its
//! login under the app's access group, a 401 answered by one refresh and the request sent
//! again, in the provider's order, the kept note in the first signed-in frame XCTest sees of an
//! offline cold relaunch it launches itself, and each account's notes its own. The laws and
//! their seeds run in the blocking tier, with the build's selection of the app: Notebook signed
//! in is an account product, its link takes the account-origin archive alone, and Hello, Notes
//! and Notebook select none of it (P9).
#[path = "account_origin/link.rs"]
mod link;

use exact_apple_tool::build::{self, account_origin};
use exact_apple_tool::{root, simulator};
use exact_auth_test_idp::{IdpConfig, Served, TestIdp};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const SIGN_IN: &str = "Sign in";
const SIGN_OUT: &str = "Sign out";
const ALPHA: &str = "alpha-note";
const BETA: &str = "beta-note";
/// The app's own port in its source, replaced by the live provider's.
const AUTHORED: &str = "127.0.0.1:8787";

/// The Keychain services the app's store keeps its records under, after its identifier.
const CREDENTIALS: &str = "exact.secrets/credentials";
const SECRETS: &str = "exact.secrets";

/// What one checkpoint saw: the labels the app showed, read at once, the account directories
/// it kept, and its Keychain records, as `<service>/<account>`, the service after the app's
/// identifier.
#[derive(Clone, Debug, Default, PartialEq)]
struct Seen {
    labels: Vec<String>,
    accounts: Vec<String>,
    keychain: Vec<String>,
}

impl Seen {
    fn shows(&self, label: &str) -> bool {
        self.labels.iter().any(|shown| shown == label)
    }

    fn keeps(&self, record: &str) -> bool {
        self.keychain.iter().any(|kept| kept == record)
    }

    /// Whether a login is kept: its record and the token pair of one slot.
    fn logged_in(&self) -> bool {
        self.keeps(&format!("{CREDENTIALS}/auth.session"))
            && (0..2).any(|slot| slot_pair(slot).iter().all(|record| self.keeps(record)))
    }

    /// Whether any token is kept. A sign-out keeps the login's record, signed out with its
    /// revision, and none of its tokens.
    fn holds_tokens(&self) -> bool {
        let tokens = ["slot", "rslot"].map(|kind| format!("{CREDENTIALS}/auth.{kind}."));
        (self.keychain.iter()).any(|kept| tokens.iter().any(|token| kept.starts_with(token)))
    }
}

/// The records of a login's token pair in `slot`, named for the access token's secret.
fn slot_pair(slot: u8) -> [String; 2] {
    let binding = format!("{:x}", Sha256::digest("auth.access_token"));
    ["slot", "rslot"].map(|kind| format!("{CREDENTIALS}/auth.{kind}.{}.{slot}", &binding[..16]))
}

/// The requests the provider answered, as `(method, path, status)`.
type Asked<'a> = (&'a str, &'a str, u16);
const EXPIRED: Asked = ("GET", "/api/me", 401);
const REFRESH: Asked = ("POST", "/oauth/token", 200);
const PROFILE: Asked = ("GET", "/api/me", 200);

/// Whether the provider, from the relaunch on, answered the profile request 401, then one
/// refresh grant, then the profile request again: in that order, with no refresh before.
fn refreshed_after_401(served: &[Served], refreshes: u64) -> bool {
    let asked: Vec<Asked> = (served.iter())
        .filter(|served| ["/api/me", "/oauth/token"].contains(&served.path.as_str()))
        .map(|served| (served.method.as_str(), served.path.as_str(), served.status))
        .collect();
    let grants = asked
        .iter()
        .filter(|(_, path, _)| *path == REFRESH.1)
        .count();
    refreshes == 1 && grants == 1 && asked.starts_with(&[EXPIRED, REFRESH, PROFILE])
}

/// The journey the laws judge, checkpoint by checkpoint.
#[derive(Clone, Debug, Default)]
struct Journey {
    /// The cold launch with nothing kept.
    signed_out: Seen,
    /// `acct-a` signed in, its profile fetched and its note added.
    signed_in: Seen,
    /// The cold launch after every access token was expired, what the provider answered from
    /// then on, in order, and the refresh grants it was asked for.
    refreshed: Seen,
    served: Vec<Served>,
    refreshes: u64,
    /// Each distinct set of labels XCTest read once `app.launch()` returned idle with the
    /// provider unreachable, in order, until the signed-in frame settled, plus the storage
    /// sampled when that step ended.
    offline: Vec<Vec<String>>,
    offline_seen: Seen,
    /// After `acct-a` signed out.
    left: Seen,
    /// `acct-b`'s first frame, once it added its note, and after it signed out.
    other: Seen,
    other_added: Seen,
    other_left: Seen,
    /// `acct-a`'s first frame once it signed in again.
    returned: Seen,
}

fn signed_in_as(subject: &str) -> String {
    format!("Signed in as {subject}")
}

fn profile_of(subject: &str) -> String {
    format!("Profile {subject}")
}

/// Every acceptance law the journey breaks, by name.
fn laws(journey: &Journey) -> Vec<&'static str> {
    let Journey {
        signed_out,
        signed_in,
        refreshed,
        served,
        refreshes,
        offline,
        offline_seen,
        left,
        other,
        other_added,
        other_left,
        returned,
    } = journey;
    let (a, b) = (signed_in_as("acct-a"), signed_in_as("acct-b"));
    let first_signed_in = offline
        .iter()
        .find(|frame| frame.iter().any(|label| label.starts_with("Signed in as ")));
    [
        (
            signed_out.shows(SIGN_IN) && !signed_out.shows(SIGN_OUT),
            "the cold launch with nothing kept does not show Sign in alone",
        ),
        (
            signed_out.accounts.is_empty()
                && left.accounts == signed_in.accounts
                && other_left.accounts == other_added.accounts,
            "(d) an account directory was made while signed out",
        ),
        (
            signed_in.shows(&a)
                && signed_in.shows(&profile_of("acct-a"))
                && signed_in.shows(ALPHA)
                && signed_in.accounts.len() == 1,
            "acct-a's sign-in did not fetch its profile and keep its note in one partition",
        ),
        (
            !signed_out.keeps(&format!("{CREDENTIALS}/auth.session"))
                && !signed_out.holds_tokens()
                && signed_in.logged_in(),
            "acct-a's sign-in kept no login under the app's Keychain group",
        ),
        (
            [
                signed_out,
                signed_in,
                refreshed,
                offline_seen,
                left,
                other,
                other_added,
                other_left,
                returned,
            ]
            .iter()
            .all(|seen| !seen.keychain.iter().any(|kept| kept.starts_with("unknown"))),
            "the app's Keychain group holds a record the store does not write",
        ),
        (
            [refreshed, offline_seen, other, other_added, returned]
                .iter()
                .all(|seen| seen.logged_in()),
            "a signed-in checkpoint's Keychain lacks its login",
        ),
        (
            refreshed_after_401(served, *refreshes),
            "(c) the request answered 401 was not refreshed once and then sent again",
        ),
        (
            refreshed.shows(&profile_of("acct-a")) && refreshed.shows(ALPHA),
            "(c) the relaunch did not show the profile fetched with the refreshed token",
        ),
        (
            first_signed_in.is_some_and(|frame| {
                frame.contains(&a) && frame.iter().any(|label| label == ALPHA)
            }),
            "(a) the offline relaunch's first signed-in frame dropped the kept note",
        ),
        (
            left.shows(SIGN_IN)
                && !left.shows(ALPHA)
                && other_left.shows(SIGN_IN)
                && !other_left.shows(BETA),
            "sign-out left the account's notes shown",
        ),
        (
            left.keeps(&format!("{CREDENTIALS}/auth.session"))
                && !left.holds_tokens()
                && other_left.keeps(&format!("{CREDENTIALS}/auth.session"))
                && !other_left.holds_tokens(),
            "sign-out did not keep auth.session alone with all tokens removed",
        ),
        (
            other.shows(&b)
                && !other.shows(ALPHA)
                && other_added.shows(BETA)
                && !other_added.shows(ALPHA),
            "(b) acct-b saw acct-a's note",
        ),
        (
            returned.shows(&a)
                && returned.shows(ALPHA)
                && !returned.shows(BETA)
                && returned.accounts.len() == 2,
            "(b) acct-a's return lost its note or saw acct-b's",
        ),
    ]
    .into_iter()
    .filter_map(|(held, law)| (!held).then_some(law))
    .collect()
}

fn strings(texts: &[&str]) -> Vec<String> {
    texts.iter().map(|text| text.to_string()).collect()
}

fn served(asked: &[Asked]) -> Vec<Served> {
    let served = |&(method, path, status): &Asked| Served {
        method: method.into(),
        path: path.into(),
        status,
    };
    asked.iter().map(served).collect()
}

/// A journey every law passes.
fn kept() -> Journey {
    let mark = format!("{CREDENTIALS}/lease.mark");
    let session = format!("{CREDENTIALS}/auth.session");
    let login = |slot| {
        let mut records = vec![mark.clone(), session.clone()];
        records.extend(slot_pair(slot));
        records.push(format!("{CREDENTIALS}/auth.store"));
        records
    };
    let seen = |labels: &[&str], accounts: &[&str], keychain: Vec<String>| Seen {
        labels: strings(labels),
        accounts: strings(accounts),
        keychain,
    };
    let (a, b) = (signed_in_as("acct-a"), signed_in_as("acct-b"));
    let profile = profile_of("acct-a");
    let signed_in = [
        a.as_str(),
        &profile,
        SIGN_OUT,
        "New note",
        "Add note",
        ALPHA,
    ];
    Journey {
        signed_out: seen(&[SIGN_IN], &[], vec![mark.clone()]),
        signed_in: seen(&signed_in, &["ka"], login(0)),
        refreshed: seen(&signed_in, &["ka"], login(1)),
        served: served(&[EXPIRED, REFRESH, PROFILE]),
        refreshes: 1,
        offline: vec![
            vec![],
            strings(&[&a, SIGN_OUT, "New note", "Add note", ALPHA]),
        ],
        offline_seen: seen(&[&a, SIGN_OUT, ALPHA], &["ka"], login(1)),
        left: seen(&[SIGN_IN], &["ka"], vec![mark.clone(), session.clone()]),
        other: seen(
            &[&b, SIGN_OUT, "New note", "Add note"],
            &["ka", "kb"],
            login(0),
        ),
        other_added: seen(&[&b, SIGN_OUT, BETA], &["ka", "kb"], login(0)),
        other_left: seen(
            &[SIGN_IN],
            &["ka", "kb"],
            vec![mark.clone(), session.clone()],
        ),
        returned: seen(&[&a, SIGN_OUT, ALPHA], &["ka", "kb"], login(0)),
    }
}

#[test]
fn the_laws_pass_a_kept_journey_and_refuse_each_seed() {
    assert_eq!(laws(&kept()), Vec::<&str>::new());
    let hide = |seen: &mut Seen, label: &str| seen.labels.retain(|shown| shown != label);
    let forget =
        |seen: &mut Seen, record: &str| seen.keychain.retain(|kept| !kept.ends_with(record));
    let (a, b) = (signed_in_as("acct-a"), signed_in_as("acct-b"));
    let offline = "(a) the offline relaunch's first signed-in frame dropped the kept note";
    let refresh = "(c) the request answered 401 was not refreshed once and then sent again";
    let signed_in = "acct-a's sign-in kept no login under the app's Keychain group";
    let sign_out_kc = "sign-out did not keep auth.session alone with all tokens removed";
    let unknown_kc = "the app's Keychain group holds a record the store does not write";
    let sign_out_ui = "sign-out left the account's notes shown";
    let dir_law = "(d) an account directory was made while signed out";
    let seeds: [(&str, Box<dyn Fn(&mut Journey)>); 26] = [
        (
            // An empty signed-in frame before the one with the note.
            offline,
            Box::new(move |j| {
                let empty = strings(&[&a, SIGN_OUT, "New note", "Add note"]);
                j.offline.insert(1, empty);
            }),
        ),
        (
            // An earlier signed-in frame for a different account before acct-a's frame.
            offline,
            Box::new(move |j| {
                let wrong = strings(&[&b, SIGN_OUT, ALPHA]);
                j.offline.insert(1, wrong);
            }),
        ),
        (offline, Box::new(|j| j.offline = vec![strings(&[SIGN_IN])])),
        (
            "(b) acct-b saw acct-a's note",
            Box::new(|j| j.other.labels.push(ALPHA.into())),
        ),
        (
            "(b) acct-a's return lost its note or saw acct-b's",
            Box::new(|j| j.returned.labels.push(BETA.into())),
        ),
        // A refresh made before any 401, as a client refreshing ahead would.
        (
            refresh,
            Box::new(|j| j.served = served(&[REFRESH, PROFILE])),
        ),
        (
            refresh,
            Box::new(|j| j.served = served(&[EXPIRED, REFRESH])),
        ),
        (
            refresh,
            Box::new(|j| {
                j.served = served(&[EXPIRED, REFRESH, REFRESH, PROFILE]);
                j.refreshes = 2;
            }),
        ),
        (refresh, Box::new(|j| j.refreshes = 0)),
        (
            "(c) the relaunch did not show the profile fetched with the refreshed token",
            Box::new(move |j| hide(&mut j.refreshed, &profile_of("acct-a"))),
        ),
        (
            "(d) an account directory was made while signed out",
            Box::new(|j| j.signed_out.accounts.push("ka".into())),
        ),
        (
            signed_in,
            Box::new(move |j| forget(&mut j.signed_in, "/auth.session")),
        ),
        // A token pair split across the two slots is no login.
        (
            signed_in,
            Box::new(|j| {
                let [_, refresh] = slot_pair(0);
                j.signed_in.keychain.retain(|kept| *kept != refresh);
                j.signed_in.keychain.push(slot_pair(1)[1].clone());
            }),
        ),
        (
            signed_in,
            Box::new(|j| j.signed_out.keychain = j.signed_in.keychain.clone()),
        ),
        (
            "a signed-in checkpoint's Keychain lacks its login",
            Box::new(move |j| forget(&mut j.other, "/auth.session")),
        ),
        (
            // Offline signed-in checkpoint missing its login.
            "a signed-in checkpoint's Keychain lacks its login",
            Box::new(move |j| forget(&mut j.offline_seen, "/auth.session")),
        ),
        (
            // acct-b sign-out missing Sign in label.
            sign_out_ui,
            Box::new(move |j| hide(&mut j.other_left, SIGN_IN)),
        ),
        (
            // acct-b sign-out leaving beta-note visible.
            sign_out_ui,
            Box::new(|j| j.other_left.labels.push(BETA.into())),
        ),
        (
            sign_out_kc,
            Box::new(|j| j.left.keychain = j.signed_in.keychain.clone()),
        ),
        (
            // Empty Keychain at acct-a sign-out (auth.session vanished).
            sign_out_kc,
            Box::new(|j| j.left.keychain.clear()),
        ),
        (
            // Tokens left after acct-b sign-out.
            sign_out_kc,
            Box::new(|j| j.other_left.keychain = j.other_added.keychain.clone()),
        ),
        (
            // Empty Keychain at acct-b sign-out (auth.session vanished).
            sign_out_kc,
            Box::new(|j| j.other_left.keychain.clear()),
        ),
        (
            // Account directories changed at acct-b sign-out.
            dir_law,
            Box::new(|j| j.other_left.accounts.push("kc".into())),
        ),
        (
            unknown_kc,
            Box::new(|j| j.returned.keychain.push("unknown 00|00".into())),
        ),
        (
            // Unknown Keychain row at offline checkpoint.
            unknown_kc,
            Box::new(|j| j.offline_seen.keychain.push("unknown 11|22".into())),
        ),
        (
            // Unknown Keychain row at acct-b sign-out checkpoint.
            unknown_kc,
            Box::new(|j| j.other_left.keychain.push("unknown 33|44".into())),
        ),
    ];
    for (law, seed) in seeds {
        let mut journey = kept();
        seed(&mut journey);
        assert_eq!(laws(&journey), [law], "the seed of {law:?}");
    }
    // A misplaced token slot under exact.secrets (instead of exact.secrets/credentials)
    // must classify as unknown, not a known store record.
    let table = known_keychain_digests("org.exact.test");
    let token_name = &slot_pair(0)[0][CREDENTIALS.len() + 1..];
    let misplaced = (sha1(&format!("org.exact.test/{SECRETS}")), sha1(token_name));
    assert!(
        !table.contains_key(&misplaced),
        "a token slot under {SECRETS} must not be classified as known"
    );
    let expected = (
        sha1(&format!("org.exact.test/{CREDENTIALS}")),
        sha1(token_name),
    );
    assert!(
        table.contains_key(&expected),
        "a token slot under {CREDENTIALS} must be classified as known"
    );
    // A sign-out that makes a directory is refused by the same law as a cold launch's.
    let mut journey = kept();
    journey.left.accounts.push("kc".into());
    assert_eq!(
        laws(&journey),
        ["(d) an account directory was made while signed out"]
    );
}

/// The frames an XCTest run printed, by checkpoint, in order (a `see` prints one), or the step
/// it stopped at.
fn checkpoints(output: &str) -> Result<BTreeMap<String, Vec<Vec<String>>>, String> {
    if let Some(stopped) = output
        .lines()
        .find(|line| line.contains("ACCOUNT STOPPED "))
    {
        return Err(stopped.trim().to_owned());
    }
    let mut frames: BTreeMap<String, Vec<Vec<String>>> = BTreeMap::new();
    for line in output.lines() {
        let Some(seen) = ["ACCOUNT SEEN ", "ACCOUNT FRAME "]
            .iter()
            .find_map(|mark| Some(&line[line.find(mark)? + mark.len()..]))
        else {
            continue;
        };
        let (name, labels) = seen.split_once(' ').ok_or(seen)?;
        let labels = serde_json::from_str(labels).map_err(|e| format!("{seen}: {e}"))?;
        frames.entry(name.to_owned()).or_default().push(labels);
    }
    Ok(frames)
}

#[test]
fn the_runs_checkpoints_are_read_from_its_output_and_a_stop_is_refused() {
    let output = "Test Case started\n\
                  ACCOUNT STEP 0.1s activate\n\
                  ACCOUNT SEEN signed-out [\"Sign in\"]\n\
                  t = 2.00s ACCOUNT SEEN other [\"Signed in as acct-b\",\"beta-note\"]\n";
    let seen = checkpoints(output).unwrap();
    assert_eq!(seen["signed-out"], [["Sign in"]]);
    assert_eq!(seen["other"], [["Signed in as acct-b", BETA]]);
    let frames = format!(
        "{output}ACCOUNT FRAME offline []\n\
         ACCOUNT FRAME offline [\"Signed in as acct-a\"]\n\
         ACCOUNT FRAME offline [\"Signed in as acct-a\",\"alpha-note\"]\n"
    );
    let offline = &checkpoints(&frames).unwrap()["offline"];
    assert_eq!(offline.len(), 3);
    assert_eq!(offline[0], Vec::<String>::new());
    assert_eq!(offline[2], ["Signed in as acct-a", ALPHA]);
    let stopped = format!("{output}ACCOUNT STOPPED tap Sign in [\"Sign out\"]\n");
    assert_eq!(
        checkpoints(&stopped).unwrap_err(),
        "ACCOUNT STOPPED tap Sign in [\"Sign out\"]"
    );
    assert!(checkpoints("ACCOUNT SEEN broken [\n").is_err());
}

/// A copy of Notebook signed in, with `edit` made to its source.
fn notebook_auth(edit: impl Fn(&str) -> String) -> tempfile::TempDir {
    let app = tempfile::tempdir().unwrap();
    let source = root().join("apps/notes/release");
    for file in ["app.contract", "app.json"] {
        let text = std::fs::read_to_string(source.join(file)).unwrap();
        let text = if file == "app.contract" {
            edit(&text)
        } else {
            text
        };
        std::fs::write(app.path().join(file), text).unwrap();
    }
    app
}

#[test]
fn notebook_signed_in_is_an_account_product_and_hello_notes_and_notebook_are_not() {
    // The record carries the manifest's sign-in and its one kept secret, so the build
    // refused nothing Notebook signed in uses.
    let record = account_origin::selected(&root().join("apps/notes/release")).unwrap();
    let issuer = "http://127.0.0.1:8787";
    let expected = [
        issuer.to_owned(),
        format!("{issuer}/oauth/authorize"),
        format!("{issuer}/oauth/token"),
        "notebook-ios".into(),
        "com.exact.notebookauth:/oauth".into(),
        "auth.access_token".into(),
        "openid profile".into(),
        "auth.access_token".into(),
    ];
    assert_eq!(record, Some(expected.join("\n")));
    for app in ["hello", "notes", "notes/fixtures/local"] {
        let selected = account_origin::selected(&root().join("apps").join(app)).unwrap();
        assert_eq!(selected, None, "{app} selects the account origin");
    }
    // The seeds: the app without its sign-in, and with what the account archive lacks, are
    // refused at their declaration, so the check would see either.
    let unsigned = notebook_auth(str::to_owned);
    let manifest = std::fs::read_to_string(unsigned.path().join("app.json")).unwrap();
    let auth = manifest.find("  \"auth\"").unwrap();
    let host = manifest.find("  \"host\"").unwrap();
    let manifest = format!("{}{}", &manifest[..auth], &manifest[host..]);
    std::fs::write(unsigned.path().join("app.json"), manifest).unwrap();
    let why = account_origin::selected(unsigned.path()).unwrap_err();
    assert!(why.contains("`auth` block"), "{why}");
    let field = "input value=draft input=typeDraft";
    let submitted = notebook_auth(|text| {
        assert_eq!(text.matches(field).count(), 1);
        text.replace(field, &format!("{field} submit=add"))
    });
    let why = account_origin::selected(submitted.path()).unwrap_err();
    assert!(why.contains("a field's `submit` handler"), "{why}");
}

/// The loopback provider, on `port` (any when 0), signing in `account` without asking.
fn provider(port: u16, account: &str) -> TestIdp {
    TestIdp::listen(
        port,
        IdpConfig {
            accounts: vec!["acct-a".into(), "acct-b".into()],
            default_account: Some(account.into()),
            allowed_callback_schemes: vec!["com.exact.notebookauth".into()],
            ..IdpConfig::default()
        },
    )
    .unwrap_or_else(|e| panic!("the provider on port {port}: {e}"))
}

fn port(idp: &TestIdp) -> u16 {
    idp.issuer().rsplit(':').next().unwrap().parse().unwrap()
}

/// What the provider answered from request `from` on, a line.
fn answered(idp: &TestIdp, from: usize) -> String {
    let served = idp.served().into_iter().skip(from);
    let served =
        served.map(|served| format!("{} {} {}", served.method, served.path, served.status));
    served.collect::<Vec<_>>().join("; ")
}

const OPTIONS: build::Options = build::Options {
    simulator: true,
    development: false,
    reference: false,
};

/// Builds Notebook signed in for the Simulator against the provider on `port`.
fn product(port: u16) -> build::Product {
    let live = format!("127.0.0.1:{port}");
    let app = notebook_auth(|text| text.replace(AUTHORED, &live));
    let manifest = std::fs::read_to_string(app.path().join("app.json")).unwrap();
    std::fs::write(
        app.path().join("app.json"),
        manifest.replace(AUTHORED, &live),
    )
    .unwrap();
    build::build_app_from(OPTIONS, "notebook-auth", &app.path().join("app.contract"))
        .unwrap_or_else(|e| panic!("notebook-auth: {e}"))
}

/// What xcodebuild says when the Simulator refused to launch the XCTest runner.
const RUNNER_REFUSED: &str = "Failed to install or launch the test runner";

/// The XCTest bundle that drives the app, built once for the Simulator.
struct Driver {
    project: PathBuf,
    derived: PathBuf,
}

impl Driver {
    fn build() -> Driver {
        let out = build::product_directory("account-simulator-xctest");
        let project = out.join("Observe.xcodeproj");
        let scheme = "xcshareddata/xcschemes/Observe.xcscheme";
        let reference = root().join("apple/tool/tests/dialog_access/Observe.xcodeproj");
        std::fs::create_dir_all(project.join(scheme).parent().unwrap()).unwrap();
        for path in ["project.pbxproj", scheme] {
            std::fs::copy(reference.join(path), project.join(path)).unwrap();
        }
        let observe = include_str!("account_simulator/Observe.swift");
        std::fs::write(out.join("Observe.swift"), observe).unwrap();
        let driver = Driver {
            project,
            derived: out.join("build"),
        };
        let built = driver
            .xcodebuild("generic/platform=iOS Simulator")
            .args(["-quiet", "build-for-testing"])
            .output()
            .unwrap();
        assert!(built.status.success(), "{}", text(&built));
        driver
    }

    fn xcodebuild(&self, destination: &str) -> Command {
        let mut command = Command::new("xcodebuild");
        command.arg("-project").arg(&self.project);
        command.args(["-scheme", "Observe", "-derivedDataPath"]);
        command.arg(&self.derived);
        command.args(["-parallel-testing-enabled", "NO", "ARCHS=arm64"]);
        command.args(["CODE_SIGNING_ALLOWED=NO", "-destination", destination]);
        command.current_dir(root());
        command
    }

    /// Runs `script` against the app `id` on `device`: the checkpoints it saw, or the step it
    /// stopped at. Its steps are echoed to the transcript.
    fn drive(
        &self,
        device: &simulator::Simulator,
        id: &str,
        script: &[&str],
    ) -> BTreeMap<String, Vec<Vec<String>>> {
        let started = Instant::now();
        // SpringBoard can refuse the runner's launch just after the previous run's runner
        // went; nothing of the script has run then, so the run is asked again.
        let (ran, output) = (1..=3)
            .map(|attempt| {
                let ran = self
                    .xcodebuild(&format!("id={}", device.id))
                    .args([
                        "test-without-building",
                        "-only-testing:Observe/Observe/testScript",
                    ])
                    .env("TEST_RUNNER_ACCOUNT_APP", id)
                    .env("TEST_RUNNER_ACCOUNT_SCRIPT", script.join(";"))
                    .output()
                    .unwrap();
                let output = text(&ran);
                let refused = output.contains(RUNNER_REFUSED) && !output.contains("ACCOUNT ");
                if refused && attempt < 3 {
                    eprintln!("    the runner's launch was refused; asking again");
                    std::thread::sleep(Duration::from_secs(5));
                }
                (ran, output, refused)
            })
            .find(|(_, _, refused)| !refused)
            .map(|(ran, output, _)| (ran, output))
            .unwrap_or_else(|| panic!("the runner's launch was refused three times"));
        for line in output.lines().filter(|line| line.contains("ACCOUNT ")) {
            eprintln!("    {}", line.trim());
        }
        eprintln!("    xcodebuild {:.1}s", started.elapsed().as_secs_f64());
        let seen = checkpoints(&output).unwrap_or_else(|stopped| panic!("{stopped}\n{output}"));
        assert!(ran.status.success(), "{output}");
        seen
    }
}

fn text(output: &std::process::Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    text += &String::from_utf8_lossy(&output.stderr);
    text
}

/// One cold launch through `simctl launch --console`: the app's PID, and its console, read
/// until the app ends.
struct Launched {
    console: Child,
    pid: i32,
    lines: JoinHandle<Vec<String>>,
}

fn launch(device: &simulator::Simulator, id: &str) -> Launched {
    // Piped, simctl holds its first line back until the app ends; on a terminal of its own
    // (`script`) it prints the PID at once, with the app's console after it.
    let mut console = Command::new("script")
        .args(["-q", "/dev/null", "xcrun", "simctl", "launch", "--console"])
        .args(["--terminate-running-process", &device.id, id])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (stdout, stderr) = (
        console.stdout.take().unwrap(),
        console.stderr.take().unwrap(),
    );
    let (first, heard) = mpsc::channel();
    let errors = std::thread::spawn(move || {
        let lines = BufReader::new(stderr).lines().map_while(Result::ok);
        lines
            .map(|line| format!("stderr: {line}"))
            .collect::<Vec<_>>()
    });
    let named = format!("{id}: ");
    let lines = std::thread::spawn(move || {
        let mut lines: Vec<String> = Vec::new();
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let line = line.trim_matches(|c: char| c.is_control()).to_owned();
            if let Some(at) = line.find(&named) {
                let _ = first.send(line[at + named.len()..].trim().to_owned());
            }
            lines.push(line);
        }
        lines.extend(errors.join().unwrap_or_default());
        lines
    });
    let pid = heard
        .recv_timeout(Duration::from_secs(60))
        .expect("simctl launch printed no PID");
    let pid = pid
        .parse()
        .unwrap_or_else(|_| panic!("simctl printed {pid:?} for the PID"));
    eprintln!("    launched {id}: {pid}");
    Launched {
        console,
        pid,
        lines,
    }
}

impl Launched {
    /// Terminates the app and answers what its console printed.
    fn stop(mut self, device: &simulator::Simulator, id: &str) -> Vec<String> {
        simulator::simctl(&["terminate", &device.id, id]).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while self.console.try_wait().unwrap().is_none() {
            if Instant::now() > until {
                // The console is a process of this test's own.
                self.console.kill().unwrap();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let lines = self.lines.join().unwrap();
        eprintln!(
            "    stopped {} after {} console lines",
            self.pid,
            lines.len()
        );
        lines
    }
}

/// The account directories the app keeps under `Application Support/Accounts`, and its
/// Keychain records.
fn kept_on(device: &simulator::Simulator, id: &str) -> (Vec<String>, Vec<String>) {
    let container = simulator::simctl(&["get_app_container", &device.id, id, "data"]).unwrap();
    let container = PathBuf::from(container.trim());
    let accounts = container.join("Library/Application Support/Accounts");
    // The store keeps its own marks beside the account directories, as dot files.
    let mut keys: Vec<String> = match std::fs::read_dir(&accounts) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_type().unwrap().is_dir())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| !name.starts_with('.'))
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => panic!("{}: {e}", accounts.display()),
    };
    keys.sort();
    (keys, keychain_records(&container, id))
}

fn sha1(text: &str) -> String {
    let digest = ring::digest::digest(&ring::digest::SHA1_FOR_LEGACY_USE_ONLY, text.as_bytes());
    digest.as_ref().iter().map(|b| format!("{b:02X}")).collect()
}

/// Exact `(sha1(service), sha1(account))` digest lookup for records the store writes:
/// `CREDENTIALS` owns the lease mark, session/store metadata and token slots; `SECRETS` owns
/// only app-level secret keys (`auth.access_token`), never token slots.
fn known_keychain_digests(id: &str) -> BTreeMap<(String, String), String> {
    let mut cred_names: Vec<String> = vec![
        "lease.mark".into(),
        "auth.session".into(),
        "auth.store".into(),
    ];
    cred_names.extend(
        (0..2)
            .flat_map(slot_pair)
            .map(|record| record[CREDENTIALS.len() + 1..].to_owned()),
    );
    let secret_names = ["auth.access_token"];
    let mut known = BTreeMap::new();
    for name in &cred_names {
        known.insert(
            (sha1(&format!("{id}/{CREDENTIALS}")), sha1(name)),
            format!("{CREDENTIALS}/{name}"),
        );
    }
    for name in secret_names {
        known.insert(
            (sha1(&format!("{id}/{SECRETS}")), sha1(name)),
            format!("{SECRETS}/{name}"),
        );
    }
    known
}

/// The generic passwords in the Simulator's Keychain whose access group is the app's
/// identifier, each named `<service>/<account>` when it is one the store writes, the service
/// after the identifier. The database keeps a service and an account as the SHA-1 of each, so
/// each row is matched against the store's own names; one matching none reads `unknown`. The
/// device's data directory holds the app's container four levels down.
fn keychain_records(container: &Path, id: &str) -> Vec<String> {
    let data = container.ancestors().nth(4).unwrap();
    let database = data.join("Library/Keychains/keychain-2-debug.db");
    assert!(
        id.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-".contains(c)),
        "{id}"
    );
    let query = format!("select hex(svce), hex(acct) from genp where agrp = '{id}' and tomb = 0;");
    let rows = Command::new("sqlite3")
        .arg("-readonly")
        .arg(&database)
        .arg(query)
        .output()
        .unwrap();
    assert!(rows.status.success(), "{}", text(&rows));
    let known = known_keychain_digests(id);
    let mut records: Vec<String> = String::from_utf8_lossy(&rows.stdout)
        .lines()
        .map(|row| {
            let (service, account) = row.split_once('|').unwrap_or((row, ""));
            let digests = (service.to_owned(), account.to_owned());
            known
                .get(&digests)
                .cloned()
                .unwrap_or(format!("unknown {row}"))
        })
        .collect();
    records.sort();
    records
}

/// Drives `script`, whose last step and only checkpoint is `see <name>` or `frames <name>=…`,
/// and records what the app showed and what it keeps once that step ends.
fn checkpoint(
    driver: &Driver,
    device: &simulator::Simulator,
    id: &str,
    script: &[&str],
) -> (String, Seen, Vec<Vec<String>>) {
    let marks = script
        .iter()
        .filter(|step| step.starts_with("see ") || step.starts_with("frames "));
    let last = script.last().unwrap();
    assert!(marks.count() == 1 && (last.starts_with("see ") || last.starts_with("frames ")));
    let mut seen = driver.drive(device, id, script);
    let (accounts, keychain) = kept_on(device, id);
    eprintln!("    accounts {accounts:?}, keychain {keychain:?}");
    assert_eq!(seen.len(), 1, "{seen:?}");
    let (name, frames) = seen.pop_first().unwrap();
    let labels = frames.last().cloned().unwrap_or_default();
    let seen = Seen {
        labels,
        accounts,
        keychain,
    };
    (name, seen, frames)
}

#[test]
#[ignore = "drives Notebook signed in on a Simulator the test creates; the hourly unit runs it"]
fn notebook_signed_in_keeps_each_account_apart_on_the_simulator() {
    let started = Instant::now();
    let stage = |what: &str| eprintln!("[{:6.1}s] {what}", started.elapsed().as_secs_f64());
    let mut idp = provider(0, "acct-a");
    let port = port(&idp);
    stage(&format!("provider at {}", idp.issuer()));
    let app = product(port);
    stage(&format!("built {}", app.identifier));
    // P9: the account app's origin is the account-origin archive alone, and Hello has none.
    let held = link::account_link(&link::link_map(&app)).unwrap_or_else(|e| panic!("{e}"));
    assert!(held
        .iter()
        .any(|s| s.ends_with("exact_account_origin_begin")));
    let hello = build::build_app(OPTIONS, "hello").unwrap_or_else(|e| panic!("hello: {e}"));
    link::no_account_code(&link::link_map(&hello)).unwrap_or_else(|e| panic!("Hello: {e}"));
    stage("link maps: the account-origin archive alone; Hello holds none of it");
    let driver = Driver::build();
    stage("XCTest driver built");
    let device = simulator::Simulator::fresh_named("account-simulator").unwrap();
    device.install(&app).unwrap();
    stage(&format!("installed on {}", device.id));
    let id = app.identifier.as_str();
    let mut seen = BTreeMap::new();
    let mut frames = BTreeMap::new();
    let mut at = |script: &[&str]| {
        let (name, checkpoint, read) = checkpoint(&driver, &device, id, script);
        frames.insert(name.clone(), read);
        assert!(seen.insert(name, checkpoint).is_none());
    };
    let mut console = Vec::new();

    stage("1. cold launch, signed out");
    let running = launch(&device, id);
    at(&["activate", "wait Sign in", "see signed-out"]);

    stage("2. sign in as acct-a through the system's prompt, fetch the profile, add a note");
    at(&[
        "activate",
        "tap Sign in",
        "sheet required",
        "wait Signed in as acct-a",
        "wait Profile acct-a",
        "type New note=alpha-note",
        "tap Add note",
        "wait alpha-note",
        "see signed-in",
    ]);
    stage(&format!("provider answered {}", answered(&idp, 0)));
    console.extend(running.stop(&device, id));
    let (from, granted) = (idp.served().len(), idp.refreshes());
    idp.expire_access();
    stage("2. every access token expired; cold launch");
    let running = launch(&device, id);
    at(&[
        "activate",
        "wait Profile acct-a",
        "wait alpha-note",
        "see refreshed",
    ]);
    let served = idp.served().split_off(from);
    let refreshes = idp.refreshes() - granted;
    stage(&format!(
        "refresh grants {refreshes}; provider answered {}",
        answered(&idp, from)
    ));
    console.extend(running.stop(&device, id));

    stage("3. provider down; XCTest cold-launches the app and reads every frame");
    drop(idp);
    at(&["launch", "frames offline=Signed in as acct-a"]);
    // Nothing of the offline launch may reach the provider that comes back.
    simulator::simctl(&["terminate", &device.id, id])
        .expect("offline launch must terminate before restarting provider");
    stage("offline launch terminated");

    stage("4. still offline, cold launch and sign out; provider back for acct-b");
    let running = launch(&device, id);
    at(&["activate", "tap Sign out", "wait Sign in", "see left"]);
    idp = provider(port, "acct-b");
    at(&[
        "activate",
        "tap Sign in",
        "sheet",
        "wait Signed in as acct-b",
        "see other",
    ]);
    at(&[
        "activate",
        "type New note=beta-note",
        "tap Add note",
        "wait beta-note",
        "see other-added",
    ]);
    at(&["activate", "tap Sign out", "wait Sign in", "see other-left"]);
    stage(&format!("provider answered {}", answered(&idp, 0)));
    drop(idp);
    idp = provider(port, "acct-a");
    stage("4. provider for acct-a; sign in again");
    at(&[
        "activate",
        "tap Sign in",
        "sheet",
        "wait Signed in as acct-a",
        "see returned",
    ]);
    console.extend(running.stop(&device, id));
    stage(&format!("provider answered {}", answered(&idp, 0)));
    drop(idp);

    let mut take = |name: &str| {
        let taken = seen.remove(name);
        taken.unwrap_or_else(|| panic!("no checkpoint {name}"))
    };
    let journey = Journey {
        signed_out: take("signed-out"),
        signed_in: take("signed-in"),
        refreshed: take("refreshed"),
        served,
        refreshes,
        offline: frames.remove("offline").unwrap(),
        offline_seen: take("offline"),
        left: take("left"),
        other: take("other"),
        other_added: take("other-added"),
        other_left: take("other-left"),
        returned: take("returned"),
    };
    eprintln!("{journey:#?}");
    for line in &console {
        eprintln!("    console: {line}");
    }
    stage("done");
    assert_eq!(laws(&journey), Vec::<&str>::new());
}

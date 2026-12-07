//! A plan without an account partition links no account code (P9): no crate a host links for
//! one reaches the account link, the sign-in flow or the credential store through its normal
//! dependencies. The probe reads each manifest's path dependencies, the only way a workspace
//! crate links another.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const ACCOUNT: [&str; 4] = [
    "exact-apple-auth",
    "exact-auth-door",
    "exact-auth-oauth",
    "exact-secrets",
];

/// The crates every other plan's hosts link: the runner, the engines, the origin start, the
/// session and its hosts, the Apple session and its opt-in delivery unit among them.
const HOSTS: [&str; 12] = [
    "runner",
    "engine/calls",
    "engine/interim",
    "engine/interim/origin",
    "engine/origin-start",
    "session",
    "session/host",
    "session/web",
    "session/ios",
    "apple/origin",
    "apple",
    "apple/delivery",
];

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// A manifest's package name and the directories of its normal path dependencies.
fn manifest(dir: &Path) -> (String, Vec<PathBuf>) {
    let text = std::fs::read_to_string(dir.join("Cargo.toml")).unwrap();
    let (mut name, mut section, mut deps) = (None, String::new(), Vec::new());
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') {
            section = line.to_owned();
            continue;
        }
        if section == "[package]" && name.is_none() {
            if let Some(value) = line.strip_prefix("name = ") {
                name = Some(value.trim_matches('"').to_owned());
            }
        }
        let normal = section == "[dependencies]"
            || (section.starts_with("[target.") && section.ends_with(".dependencies]"));
        let path = line
            .split("path = \"")
            .nth(1)
            .and_then(|rest| rest.split('"').next());
        if let (true, Some(path)) = (normal, path) {
            deps.push(dir.join(path).canonicalize().unwrap());
        }
    }
    (name.expect("a package name"), deps)
}

/// Every package `dir` links, itself included.
fn closure(dir: &Path) -> BTreeSet<String> {
    let mut seen = BTreeMap::new();
    let mut next = vec![dir.canonicalize().unwrap()];
    while let Some(dir) = next.pop() {
        if seen.contains_key(&dir) {
            continue;
        }
        let (name, deps) = manifest(&dir);
        seen.insert(dir, name);
        next.extend(deps);
    }
    seen.into_values().collect()
}

fn account_code(dir: &Path) -> Vec<&'static str> {
    let linked = closure(dir);
    ACCOUNT
        .into_iter()
        .filter(|name| linked.contains(*name))
        .collect()
}

#[test]
fn hosts_of_a_plan_without_an_account_partition_link_no_account_code() {
    for host in HOSTS {
        let linked = account_code(&root().join(host));
        assert!(linked.is_empty(), "{host} links {linked:?}");
    }
}

#[test]
fn seeded_a_host_that_links_the_account_link_is_seen() {
    // The seed: the account engine's own crate, as if it linked the account link.
    let calls = root().join("engine/calls");
    let text = std::fs::read_to_string(calls.join("Cargo.toml")).unwrap();
    let door = root().join("auth/door");
    let text = text
        .replace("path = \"", &format!("path = \"{}/", calls.display()))
        .replace(
            "[dependencies]\n",
            &format!(
                "[dependencies]\nexact-auth-door = {{ path = \"{}\" }}\n",
                door.display()
            ),
        );
    let seeded = tempfile::tempdir().unwrap();
    std::fs::write(seeded.path().join("Cargo.toml"), text).unwrap();
    assert!(account_code(&calls).is_empty());
    assert_eq!(account_code(seeded.path()), ACCOUNT[1..]);
}

#[test]
fn seeded_an_apple_session_that_links_the_sign_in_unit_is_seen() {
    let session = root().join("apple");
    let text = std::fs::read_to_string(session.join("Cargo.toml")).unwrap();
    let unit = root().join("apple/auth");
    let text = text
        .replace("path = \"", &format!("path = \"{}/", session.display()))
        .replace(
            "[dependencies]\n",
            &format!(
                "[dependencies]\nexact-apple-auth = {{ path = \"{}\" }}\n",
                unit.display()
            ),
        );
    let seeded = tempfile::tempdir().unwrap();
    std::fs::write(seeded.path().join("Cargo.toml"), text).unwrap();
    assert!(account_code(&session).is_empty());
    let linked = account_code(seeded.path());
    assert_eq!(
        linked,
        ["exact-apple-auth", "exact-auth-oauth", "exact-secrets"]
    );
}

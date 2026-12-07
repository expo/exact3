use super::*;
use std::cell::RefCell;
use std::sync::MutexGuard;

// One visit per keyed read or mutation in storage, including a missing key.
// N unrelated records contribute no visits. Empty and settled sign-out restore
// visit one record. Signed-in restore visits four or five with refresh, and a
// header visits two. Initial login visits nine, or eight on metadata refusal.
// Replacement visits 11 without refresh or 12 with refresh. The seven visits
// for metadata checks and writes also incur reads of the previous access and
// optional refresh credentials, a pre-exchange revision read and two destination reads.
// Sign-out visits seven, or four to finish the
// pending cleanup after a refused first login. The secrets crate counts key
// comparisons inside the in-memory backend separately.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum CostCase {
    WithRefresh,
    WithoutRefresh,
    MetadataRefusal,
}

#[derive(Default)]
struct CostStore {
    memory: OAuthMemoryStore,
    counts: Mutex<Counts>,
}

#[derive(Default)]
struct Counts {
    visits: usize,
    calls: Vec<Call>,
    refuse_login_commit: bool,
}

impl TypedBackend for CostStore {
    fn read_typed(&self, _: &str) -> Result<Option<String>, SecretError> {
        panic!("credential operations must use the leased namespace")
    }

    fn write_typed(&self, _: &str, _: Option<&str>) -> Result<(), SecretError> {
        panic!("credential operations must use the leased namespace")
    }
}

impl LeasedBackend for CostStore {
    fn lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        Ok(CostLease {
            counts: RefCell::new(self.counts.lock().unwrap()),
            lease: self.memory.lease()?,
        })
    }

    fn try_lease(&self) -> Result<impl CredentialLease + '_, SecretError> {
        Ok(CostLease {
            counts: RefCell::new(self.counts.lock().unwrap()),
            lease: self.memory.try_lease()?,
        })
    }

    fn try_flight(&self, name: &str) -> Result<exact_secrets::Flight, SecretError> {
        self.memory.try_flight(name)
    }
}

struct CostLease<'a, L> {
    counts: RefCell<MutexGuard<'a, Counts>>,
    lease: L,
}

impl<L: CredentialLease> CredentialLease for CostLease<'_, L> {
    fn read_credential(&self, name: &str) -> Result<Option<String>, SecretError> {
        let mut counts = self.counts.borrow_mut();
        counts.calls.push(Call::Read(name.into()));
        counts.visits += 1;
        self.lease.read_credential(name)
    }

    fn write_credential(&self, name: &str, value: Option<&str>) -> Result<(), SecretError> {
        self.write_credential_if(name, value, &mut || true)
            .map(|_| ())
    }

    fn write_credential_if(
        &self,
        name: &str,
        value: Option<&str>,
        permit: &mut dyn FnMut() -> bool,
    ) -> Result<bool, SecretError> {
        let mut counts = self.counts.borrow_mut();
        counts.calls.push(match value {
            Some(_) => Call::Write(name.into()),
            None => Call::Delete(name.into()),
        });
        if counts.refuse_login_commit
            && name == SESSION
            && value.is_some_and(|raw| {
                serde_json::from_str::<Value>(raw)
                    .unwrap()
                    .get("subject")
                    .is_some()
            })
        {
            counts.refuse_login_commit = false;
            return Err(SecretError::Io("test login metadata write failure".into()));
        }
        self.lease.write_credential_if(name, value, &mut || {
            let install = permit();
            counts.visits += usize::from(install);
            install
        })
    }

    fn confirm_durability(&self) -> Result<(), SecretError> {
        self.lease.confirm_durability()
    }
}

impl CostStore {
    fn measured(&self) -> (Vec<Call>, usize) {
        let mut counts = self.counts.lock().unwrap();
        (
            std::mem::take(&mut counts.calls),
            std::mem::take(&mut counts.visits),
        )
    }
}

struct WithoutRefresh<'a>(&'a str);

impl TokenTransport for WithoutRefresh<'_> {
    fn exchange(&self, _: &Url, _: &str) -> Result<TokenResponse, AuthError> {
        TokenResponse::from_json(
            &serde_json::to_vec(&json!({
                "access_token": "fixture-access", "token_type": "Bearer",
                "subject": "alice", "issuer": self.0
            }))
            .unwrap(),
        )
    }
}

fn cost_case(keys: usize, case: CostCase) {
    let idp = fixture(FaultConfig::default());
    let store = CostStore::default();
    {
        let lease = store.memory.lease().unwrap();
        for key in 0..keys {
            lease
                .write_credential(&format!("other.{key}"), Some("retained"))
                .unwrap();
        }
    }
    let config = config(&idp);
    let real =
        || AuthSessionController::new(config.clone(), &store, LoopbackHttpTransport).unwrap();
    if case == CostCase::WithoutRefresh {
        let live =
            AuthSessionController::new(config.clone(), &store, WithoutRefresh(&config.issuer))
                .unwrap();
        cost_operations(live, &store, real(), keys, case);
        assert_eq!(log(&idp)["token_count"], 0);
    } else {
        cost_operations(real(), &store, real(), keys, case);
        assert_eq!(
            log(&idp)["token_count"],
            if case == CostCase::WithRefresh { 2 } else { 1 }
        );
    }
    let lease = store.memory.lease().unwrap();
    for key in 0..keys {
        assert_eq!(
            lease
                .read_credential(&format!("other.{key}"))
                .unwrap()
                .as_deref(),
            Some("retained")
        );
    }
}

fn cost_operations<T: TokenTransport>(
    mut live: AuthSessionController<'_, CostStore, T>,
    store: &CostStore,
    mut reopened: AuthSessionController<'_, CostStore, LoopbackHttpTransport>,
    keys: usize,
    case: CostCase,
) {
    let start = Instant::now();
    live.load_initial().unwrap();
    let (boot, boot_visits) = store.measured();
    let boot_time = start.elapsed();
    assert_eq!(boot, [Call::Read(SESSION.into())]);
    println!("N={keys} {case:?} cold boot {boot_visits} visits {boot_time:?}");
    assert_eq!(boot_visits, 1);
    if case == CostCase::MetadataRefusal {
        store.counts.lock().unwrap().refuse_login_commit = true;
    }
    let start = Instant::now();
    let pending = live.begin_sign_in().unwrap();
    let result = live.complete_callback(
        pending.nonce_generation,
        callback(&pending, "alice").as_str(),
    );
    let (sign_in, sign_in_visits) = store.measured();
    let sign_in_time = start.elapsed();
    assert_eq!(
        sign_in_visits,
        if case == CostCase::MetadataRefusal {
            8
        } else {
            9
        }
    );
    let snapshot = live.snapshot();
    if case == CostCase::MetadataRefusal {
        assert_eq!(result, Err(AuthError::Storage));
        assert_eq!(snapshot.state, AccountState::SignedOut);
        let lease = store.memory.lease().unwrap();
        assert_eq!(
            KEYS.map(|key| lease.read_credential(key).unwrap().is_some()),
            [true, true, true, false, false]
        );
    } else {
        assert!(result.unwrap().ok);
        assert_eq!(snapshot.subject, "alice");
        let start = Instant::now();
        assert_eq!(reopened.load_initial().unwrap(), snapshot);
        let mut restore = vec![Call::Read(SESSION.into()), Call::Read(ACCESS_0.into())];
        if case == CostCase::WithRefresh {
            restore.push(Call::Read(REFRESH_0.into()));
        }
        restore.extend([Call::Read(ACCESS_1.into()), Call::Read(REFRESH_1.into())]);
        let (calls, visits) = store.measured();
        println!(
            "N={keys} {case:?} signed-in restore {visits} visits {:?}",
            start.elapsed()
        );
        assert_eq!(visits, if case == CostCase::WithRefresh { 5 } else { 4 });
        assert_eq!(calls, restore);

        let start = Instant::now();
        assert!(reopened.read_secret_for_header(ACCESS).unwrap().is_some());
        let (calls, visits) = store.measured();
        println!(
            "N={keys} {case:?} header {visits} visits {:?}",
            start.elapsed()
        );
        assert_eq!(visits, 2);
        assert_eq!(
            calls,
            [Call::Read(SESSION.into()), Call::Read(ACCESS_0.into())]
        );

        let prior_generation = snapshot.generation;
        let start = Instant::now();
        let pending = live.begin_sign_in().unwrap();
        assert!(
            live.complete_callback(pending.nonce_generation, callback(&pending, "bob").as_str())
                .unwrap()
                .ok
        );
        assert_eq!(live.snapshot().generation, prior_generation + 1);
        let (calls, visits) = store.measured();
        println!(
            "N={keys} {case:?} replacement {visits} visits {:?}",
            start.elapsed()
        );
        let mut expected = vec![
            Call::Read(SESSION.into()),
            Call::Read(SESSION.into()),
            Call::Read(SESSION.into()),
            Call::Read(ACCESS_0.into()),
        ];
        if case == CostCase::WithRefresh {
            expected.push(Call::Read(REFRESH_0.into()));
        }
        expected.extend([
            Call::Read(ACCESS_1.into()),
            Call::Read(REFRESH_1.into()),
            Call::Write(ACCESS_1.into()),
            if case == CostCase::WithRefresh {
                Call::Write(REFRESH_1.into())
            } else {
                Call::Delete(REFRESH_1.into())
            },
            Call::Write(SESSION.into()),
            Call::Delete(ACCESS_0.into()),
            Call::Delete(REFRESH_0.into()),
        ]);
        assert_eq!(
            visits,
            if case == CostCase::WithRefresh {
                12
            } else {
                11
            }
        );
        assert_eq!(calls, expected);
    }

    let start = Instant::now();
    live.sign_out().unwrap();
    let (sign_out, sign_out_visits) = store.measured();
    let sign_out_time = start.elapsed();
    println!(
        "N={keys} {case:?} sign-in {sign_in_visits} visits {sign_in_time:?}, sign-out {sign_out_visits} visits {sign_out_time:?}"
    );
    assert_eq!(
        sign_out_visits,
        if case == CostCase::MetadataRefusal {
            4
        } else {
            7
        }
    );
    let mut expected = vec![
        Call::Read(SESSION.into()),
        Call::Read(SESSION.into()),
        Call::Read(SESSION.into()),
        Call::Read(ACCESS_0.into()),
        Call::Read(REFRESH_0.into()),
        Call::Write(SESSION.into()),
        Call::Write(ACCESS_0.into()),
    ];
    expected.push(if case == CostCase::WithoutRefresh {
        Call::Delete(REFRESH_0.into())
    } else {
        Call::Write(REFRESH_0.into())
    });
    expected.push(Call::Write(SESSION.into()));
    assert_eq!(sign_in, expected);
    if case == CostCase::MetadataRefusal {
        assert_eq!(
            sign_out,
            [
                Call::Read(SESSION.into()),
                Call::Delete(ACCESS_0.into()),
                Call::Delete(REFRESH_0.into()),
                Call::Write(SESSION.into()),
            ]
        );
    } else {
        assert_eq!(sign_out, sign_out_calls());
    }
    let start = Instant::now();
    assert_eq!(
        reopened.load_initial().unwrap().state,
        AccountState::SignedOut
    );
    let (tombstone_boot, visits) = store.measured();
    println!(
        "N={keys} {case:?} signed-out boot {visits} visits {:?}",
        start.elapsed()
    );
    assert_eq!(visits, 1);
    assert_eq!(tombstone_boot, [Call::Read(SESSION.into())]);
}

#[test]
fn credential_work_is_independent_of_unrelated_keys() {
    for retained in [8, 64] {
        for case in [
            CostCase::WithRefresh,
            CostCase::WithoutRefresh,
            CostCase::MetadataRefusal,
        ] {
            cost_case(retained, case);
        }
    }
}

pub(super) fn sign_out_calls() -> [Call; 7] {
    [
        Call::Read(SESSION.into()),
        Call::Write(SESSION.into()),
        Call::Delete(ACCESS_0.into()),
        Call::Delete(REFRESH_0.into()),
        Call::Delete(ACCESS_1.into()),
        Call::Delete(REFRESH_1.into()),
        Call::Write(SESSION.into()),
    ]
}

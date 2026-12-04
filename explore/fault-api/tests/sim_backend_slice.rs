//! End-to-end S3 vertical slice for LLP 1203 D5:
//! drives a mock external replicated backend through the JSON-lines `SimBackend`
//! wire protocol under `SimEvent` schedules, shrinks a multi-replica revocation
//! defect minimally, verifies `snapshot`/`restore`, and enforces fail-closed
//! `ExternalSimProvenance` receipts.
#![forbid(unsafe_code)]

use exact_explore_fault_api::{
    serve_jsonl_loop, BackendFaultKind, CanonicalTicket, ClockStepKind, DeliveryOutcome,
    EndpointId, ExternalSimProvenance, FaultPlan, JsonLinesSimBackend, ScheduleTrace, SimBackend,
    SimBackendError, SimEvent, SimHttpRequest, SimHttpResponse, SnapshotId,
};
use exact_session_verify_api::{
    ActorLanguage, ActorProvenance, Claim, CoverageOutcome, EffectTier, Evidence, ExecutionOutcome,
    ExternalSimProvenance as VerifyExternalSimProvenance, Fact, GeometryOracle, JsEngineKind,
    Merge, Provenance, Receipt, RustArtifactKind, RustTarget, StorageModelKind, UiEngineKind,
    Walked,
};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufReader, Cursor, Read, Write};
use std::sync::mpsc;
use std::thread;

#[derive(Clone, Default)]
struct BackendState {
    clock_ms: u64,
    generation: u64,
    revoked_scopes: BTreeSet<(String, String)>,
    committed_rows: Vec<(String, String, String)>, // (scope, subject, text)
}

/// Self-contained in-repo mock backend proving LLP 1203 D5 with zero external deps.
struct FixtureBackend {
    frozen_clock: bool,
    state: BackendState,
    snapshots: BTreeMap<SnapshotId, BackendState>,
    next_snap: u64,
}

impl FixtureBackend {
    fn new(frozen_clock: bool) -> Self {
        Self {
            frozen_clock,
            state: BackendState::default(),
            snapshots: BTreeMap::new(),
            next_snap: 1,
        }
    }
}

impl SimBackend for FixtureBackend {
    fn provenance(&self) -> Result<ExternalSimProvenance, SimBackendError> {
        Ok(ExternalSimProvenance {
            name: "fixture-replicated-backend".into(),
            version: "0.1.0".into(),
            capabilities: vec!["scope-tombstones".into(), "snapshot-restore".into()],
            frozen_clock: self.frozen_clock,
            assumed_protocols: vec!["sim-http-jsonl-v1".into()],
        })
    }

    fn reset(&mut self, _seed: u64, clock_ms: u64) -> Result<(), SimBackendError> {
        self.state = BackendState {
            clock_ms,
            generation: 1,
            ..BackendState::default()
        };
        self.snapshots.clear();
        self.next_snap = 1;
        Ok(())
    }

    fn set_clock(&mut self, clock_ms: u64) -> Result<(), SimBackendError> {
        self.state.clock_ms = clock_ms;
        Ok(())
    }

    fn handle_request(
        &mut self,
        _replica: EndpointId,
        request: SimHttpRequest,
    ) -> Result<SimHttpResponse, SimBackendError> {
        if request.path == "/m/send" {
            let mut parts = request.body.splitn(3, '|');
            let scope = parts.next().unwrap_or_default().to_string();
            let subject = parts.next().unwrap_or_default().to_string();
            let text = parts.next().unwrap_or_default().to_string();
            if self
                .state
                .revoked_scopes
                .contains(&(scope.clone(), subject.clone()))
            {
                return Ok(SimHttpResponse {
                    status: 403,
                    headers: BTreeMap::new(),
                    body: format!("E_AUTH|tombstone:{scope}:{subject}"),
                });
            }
            self.state.committed_rows.push((scope, subject, text));
            return Ok(SimHttpResponse {
                status: 200,
                headers: BTreeMap::new(),
                body: format!("OK|at:{}", self.state.clock_ms),
            });
        }
        Ok(SimHttpResponse {
            status: 404,
            headers: BTreeMap::new(),
            body: "E_ROUTE".into(),
        })
    }

    fn inject_fault(&mut self, fault: BackendFaultKind) -> Result<(), SimBackendError> {
        match fault {
            BackendFaultKind::RevokeScope { scope, subject } => {
                self.state.revoked_scopes.insert((scope, subject));
                Ok(())
            }
            BackendFaultKind::AdoptSchema { generation } => {
                self.state.generation = generation;
                Ok(())
            }
            BackendFaultKind::ServerCrashRestart => Ok(()),
            other => Err(SimBackendError::Unsupported {
                message: format!("unsupported fault: {other:?}"),
            }),
        }
    }

    fn snapshot(&mut self) -> Result<Option<SnapshotId>, SimBackendError> {
        let id = SnapshotId(self.next_snap);
        self.next_snap += 1;
        self.snapshots.insert(id, self.state.clone());
        Ok(Some(id))
    }

    fn restore(&mut self, id: SnapshotId) -> Result<(), SimBackendError> {
        let saved = self
            .snapshots
            .get(&id)
            .cloned()
            .ok_or_else(|| SimBackendError::Rejected {
                code: "E_SNAPSHOT".into(),
                message: format!("unknown snapshot {}", id.0),
            })?;
        self.state = saved;
        Ok(())
    }
}

/// Pipe adapter letting tests exercise the real `serve_jsonl_loop` + `JsonLinesSimBackend`
/// wire protocol over in-memory channels without spawning an external binary.
struct ChannelWriter(mpsc::Sender<Vec<u8>>);
impl Write for ChannelWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .send(buf.to_vec())
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::BrokenPipe, "closed"))?;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct ChannelReader {
    rx: mpsc::Receiver<Vec<u8>>,
    current: Cursor<Vec<u8>>,
}
impl Read for ChannelReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.current.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            match self.rx.recv() {
                Ok(chunk) => self.current = Cursor::new(chunk),
                Err(_) => return Ok(0),
            }
        }
    }
}

fn spawn_wire_fixture(
    frozen_clock: bool,
) -> (
    JsonLinesSimBackend<BufReader<ChannelReader>, ChannelWriter>,
    thread::JoinHandle<()>,
) {
    let (req_tx, req_rx) = mpsc::channel();
    let (rep_tx, rep_rx) = mpsc::channel();
    let server = thread::spawn(move || {
        let mut backend = FixtureBackend::new(frozen_clock);
        let reader = BufReader::new(ChannelReader {
            rx: req_rx,
            current: Cursor::new(Vec::new()),
        });
        let writer = ChannelWriter(rep_tx);
        serve_jsonl_loop(&mut backend, reader, writer).unwrap();
    });
    let client = JsonLinesSimBackend::new(
        BufReader::new(ChannelReader {
            rx: rep_rx,
            current: Cursor::new(Vec::new()),
        }),
        ChannelWriter(req_tx),
    );
    (client, server)
}

#[derive(Default)]
struct ReplicaUi {
    pending_outbox: Vec<(String, String, String)>, // (scope, subject, text)
    visible_rows: Vec<String>,
    revoked_scopes: BTreeSet<String>,
}

/// Runs a multi-replica UI + external-backend schedule over the JSON-lines wire protocol.
/// Returns `true` when the invariant `RevokedNeverShowsOptimisticRow` is violated.
fn run_multi_replica_schedule(events: &[SimEvent], buggy_keep_stale_on_revoke: bool) -> bool {
    let (mut client, server) = spawn_wire_fixture(true);
    client.reset(7, 1_000).unwrap();
    let mut clock = 1_000u64;
    let mut replicas: BTreeMap<EndpointId, ReplicaUi> = BTreeMap::new();
    replicas.insert(EndpointId(1), ReplicaUi::default());
    replicas.insert(EndpointId(2), ReplicaUi::default());

    for event in events {
        match event {
            SimEvent::ClockStep {
                step: ClockStepKind::FixedDeltaMs(ms),
            } => {
                clock += u64::from(*ms);
                client.set_clock(clock).unwrap();
            }
            SimEvent::UiInput { target, action } if target == "replica-1-send" => {
                let ui = replicas.get_mut(&EndpointId(1)).unwrap();
                ui.pending_outbox
                    .push(("room:42".into(), "user:a".into(), action.clone()));
                ui.visible_rows.push(action.clone());
            }
            SimEvent::UiInput { target, action } if target == "replica-2-send" => {
                let ui = replicas.get_mut(&EndpointId(2)).unwrap();
                ui.pending_outbox
                    .push(("room:42".into(), "user:b".into(), action.clone()));
                ui.visible_rows.push(action.clone());
            }
            SimEvent::BackendFault { action } => {
                client.inject_fault(action.clone()).unwrap();
            }
            SimEvent::Deliver {
                target,
                outcome: DeliveryOutcome::Ok,
                ..
            } => {
                if let Some(ui) = replicas.get_mut(target) {
                    let queued = std::mem::take(&mut ui.pending_outbox);
                    for (scope, subject, text) in queued {
                        let resp = client
                            .handle_request(
                                *target,
                                SimHttpRequest {
                                    method: "POST".into(),
                                    path: "/m/send".into(),
                                    headers: BTreeMap::new(),
                                    body: format!("{scope}|{subject}|{text}"),
                                },
                            )
                            .unwrap();
                        if resp.status == 403 {
                            ui.revoked_scopes.insert(scope);
                            if !buggy_keep_stale_on_revoke {
                                ui.visible_rows.retain(|row| row != &text);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    drop(client);
    server.join().unwrap();

    // Invariant: if replica 1 was revoked from room:42, it must show zero rows from room:42.
    let r1 = &replicas[&EndpointId(1)];
    r1.revoked_scopes.contains("room:42") && !r1.visible_rows.is_empty()
}

#[test]
fn seeded_stale_optimistic_row_after_revoke_shrinks_to_minimal_witness() {
    let send_a = SimEvent::UiInput {
        target: "replica-1-send".into(),
        action: "hello-offline".into(),
    };
    let send_b = SimEvent::UiInput {
        target: "replica-2-send".into(),
        action: "noise-peer".into(),
    };
    let revoke = SimEvent::BackendFault {
        action: BackendFaultKind::RevokeScope {
            scope: "room:42".into(),
            subject: "user:a".into(),
        },
    };
    let deliver_r1 = SimEvent::Deliver {
        target: EndpointId(1),
        ticket: CanonicalTicket(1),
        seq: Some(1),
        outcome: DeliveryOutcome::Ok,
    };
    let deliver_r2 = SimEvent::Deliver {
        target: EndpointId(2),
        ticket: CanonicalTicket(2),
        seq: Some(1),
        outcome: DeliveryOutcome::Ok,
    };
    let tick = SimEvent::ClockStep {
        step: ClockStepKind::FixedDeltaMs(25),
    };

    let noisy = vec![
        tick.clone(),
        send_b.clone(),
        send_a.clone(),
        deliver_r2.clone(),
        revoke.clone(),
        tick.clone(),
        deliver_r1.clone(),
        SimEvent::UiInput {
            target: "scroll".into(),
            action: "down".into(),
        },
    ];
    let plan = FaultPlan {
        seed: 7,
        max_steps: 16,
        max_reorder_window: 2,
        events: noisy.clone(),
    };
    assert_eq!(plan.validate(), Ok(()));

    // Clean UI satisfies invariant on the full noisy schedule.
    assert!(!run_multi_replica_schedule(&noisy, false));

    // Seeded buggy UI violates invariant and shrinks deterministically to 3 events.
    let trace = ScheduleTrace {
        seed: 7,
        events: noisy,
    };
    let shrunk = trace
        .shrink(|ev| run_multi_replica_schedule(ev, true))
        .unwrap();
    assert_eq!(shrunk.events, vec![send_a, revoke, deliver_r1]);

    // Single-deletion minimality.
    for i in 0..shrunk.events.len() {
        let mut shorter = shrunk.events.clone();
        shorter.remove(i);
        assert!(!run_multi_replica_schedule(&shorter, true));
    }
}

#[test]
fn snapshot_and_restore_rewinds_backend_state_over_jsonl_wire() {
    let (mut client, server) = spawn_wire_fixture(true);
    let prov = client.provenance_query().unwrap();
    assert!(prov.frozen_clock);
    assert_eq!(prov.name, "fixture-replicated-backend");

    client.reset(1, 500).unwrap();
    let snap = client.snapshot().unwrap().expect("snapshot supported");
    client
        .inject_fault(BackendFaultKind::RevokeScope {
            scope: "room:42".into(),
            subject: "user:a".into(),
        })
        .unwrap();
    let denied = client
        .handle_request(
            EndpointId(1),
            SimHttpRequest {
                method: "POST".into(),
                path: "/m/send".into(),
                headers: BTreeMap::new(),
                body: "room:42|user:a|blocked".into(),
            },
        )
        .unwrap();
    assert_eq!(denied.status, 403);

    // Restoring the pre-revocation snapshot allows the send again deterministically.
    client.restore(snap).unwrap();
    let ok = client
        .handle_request(
            EndpointId(1),
            SimHttpRequest {
                method: "POST".into(),
                path: "/m/send".into(),
                headers: BTreeMap::new(),
                body: "room:42|user:a|allowed".into(),
            },
        )
        .unwrap();
    assert_eq!(ok.status, 200);

    drop(client);
    server.join().unwrap();
}

#[test]
fn seeded_external_sim_provenance_enforces_frozen_clock_fail_closed() {
    let walked = Walked {
        roots: vec!["/".into()],
        depth: 3,
        budget: 32,
        states: 4,
        deepest: 3,
        events: 3,
        cut: 0,
        merge: Merge::Path,
        exact_degraded: vec![],
        varied: vec!["revoke-scope".into()],
        fixed: vec!["fixture-replicated-backend".into()],
        elapsed_ms: 1,
    };
    let claims: Vec<Claim> = Fact::ALL
        .into_iter()
        .map(|fact| {
            Claim::held(
                fact,
                Evidence::of(walked.clone()),
                "sim-backend".into(),
                vec![],
            )
        })
        .collect();

    let make_receipt = |frozen_clock: bool| {
        let (mut client, server) = spawn_wire_fixture(frozen_clock);
        let wire_prov = client.provenance_query().unwrap();
        drop(client);
        server.join().unwrap();

        let prov = Provenance {
            ui_engine: UiEngineKind::Core {
                version: "1".into(),
            },
            rust_verified_on: RustArtifactKind::NativeAudited,
            rust_shipped_targets: vec![RustTarget::Native],
            js_verified_on: JsEngineKind::None,
            js_shipped_targets: vec![],
            storage_model: StorageModelKind::DurabilityHonestDouble,
            geometry_oracle: GeometryOracle::InterimMonospace,
            actors: vec![ActorProvenance {
                name: "replicated-client".into(),
                tier: EffectTier::External,
                language: ActorLanguage::Rust,
                qualified_determinism: true,
                assumed_protocols: wire_prov.assumed_protocols.clone(),
            }],
            external_sim: Some(VerifyExternalSimProvenance {
                name: wire_prov.name,
                version: wire_prov.version,
                capabilities: wire_prov.capabilities,
                frozen_clock: wire_prov.frozen_clock,
                assumed_protocols: wire_prov.assumed_protocols,
            }),
            sampled_parity_held: false,
            all_paths_replayed_on_targets: false,
        };
        Receipt::with_provenance(
            "chat-sim".into(),
            vec!["hostless-sim-backend".into()],
            claims.clone(),
            vec![],
            prov,
        )
        .unwrap()
    };

    let complete = make_receipt(true);
    assert_eq!(complete.execution(), ExecutionOutcome::ZeroDefects);
    assert_eq!(complete.coverage(), CoverageOutcome::Complete);
    assert!(complete.exit_ok());

    let incomplete = make_receipt(false);
    assert_eq!(incomplete.coverage(), CoverageOutcome::Incomplete);
    assert!(!incomplete.exit_ok());
    assert!(incomplete
        .incomplete_reasons()
        .iter()
        .any(|r| r.contains("frozen virtual clock")));
}

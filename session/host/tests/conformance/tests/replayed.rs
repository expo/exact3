//! Hourly relaunch-and-replay comparisons and mutations of the replayed token-edit contract.
use exact_session::CoreSessionHost as Interim;
use exact_session_host::{Answer, Answered, Applied, Host, Record};
use exact_session_host_conformance::conform_with;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Seed {
    None,
    OldCapability,
    Draft,
    Request,
    Revisions,
}

struct Rebuilt {
    host: Interim,
    app: PathBuf,
    root: PathBuf,
    journal: Vec<Record>,
    launches: usize,
    seed: Seed,
    edited: bool,
}

impl Rebuilt {
    fn launch(&mut self, value: Option<&str>) {
        self.host.send(Record::Close).result.unwrap();
        self.launches += 1;
        let dir = self.root.join(self.launches.to_string());
        let app = dir.join("src");
        exact_session::copy_app(&self.app, &app).unwrap();
        if let Some(value) = value {
            let path = app.join("app.forma");
            let text = std::fs::read_to_string(&path).unwrap();
            std::fs::write(path, text.replace("#1d4ed8", value)).unwrap();
        }
        self.host = Interim::launch(&app, &dir.join("host")).unwrap();
    }

    fn rebuild(&mut self, value: &str) {
        self.launch(Some(value));
        let mut issued = vec![];
        for mut record in self.journal.clone() {
            if self.seed == Seed::Draft && matches!(record, Record::Type { .. }) {
                continue;
            }
            if let Record::Reply { capability, .. } = &mut record {
                if let Some(now) = issued
                    .iter()
                    .find(|c: &&exact_session_host::CapabilityInfo| c.ticket == capability.ticket)
                {
                    *capability = now.clone();
                }
            }
            self.host.send(record).result.unwrap();
            if let Ok(Answered::Requests(work)) = self.host.send(Record::Requests).result {
                for w in work {
                    if !issued.contains(&w.capability) {
                        issued.push(w.capability);
                    }
                }
            }
        }
    }
}

impl Host for Rebuilt {
    fn about(&self) -> &exact_session_host::About {
        self.host.about()
    }

    fn send(&mut self, mut record: Record) -> Answer {
        if let Record::SetToken { value, .. } = &record {
            let mut answer = self.host.send(record.clone());
            if answer.result.is_ok() {
                self.rebuild(value);
                self.edited = true;
                answer.at = self.host.send(Record::Revisions).at;
                answer.result = Ok(Answered::TokenSet(Applied::Replayed));
            }
            if self.seed == Seed::Revisions && self.edited && self.launches == 1 {
                answer.at.applied += 1;
                answer.at.presented += 1;
            }
            return answer;
        }
        if record == Record::Relaunch {
            self.launch(None);
            self.journal.clear();
            self.edited = false;
            let mut answer = self.host.send(Record::Revisions);
            answer.result = Ok(Answered::Relaunched);
            return answer;
        }
        if self.edited && self.seed == Seed::OldCapability {
            if let Record::Reply { capability, .. } = &mut record {
                if let Ok(Answered::Requests(work)) = self.host.send(Record::Requests).result {
                    if let Some(w) = work
                        .iter()
                        .find(|w| w.capability.ticket == capability.ticket)
                    {
                        *capability = w.capability.clone();
                    }
                }
            }
        }
        let mut answer = self.host.send(record.clone());
        if matches!(
            record,
            Record::Open(_)
                | Record::Press(_)
                | Record::Type { .. }
                | Record::Back
                | Record::Reply { .. }
                | Record::Cancelled
        ) && answer.result.is_ok()
        {
            self.journal.push(record);
        }
        if self.edited {
            if self.seed == Seed::Request {
                if let Ok(Answered::Requests(work)) = &mut answer.result {
                    work.clear();
                }
            }
            if self.seed == Seed::Revisions && self.launches == 1 {
                answer.at.applied += 1;
                answer.at.presented += 1;
            }
        }
        answer
    }
}

fn check(seed: Seed) -> exact_session_host_conformance::Report {
    let root = PathBuf::from(format!("/tmp/er-{seed:?}-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let app = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../../apps/notes")
        .canonicalize()
        .unwrap();
    let host = Interim::launch(&app, &root.join("0")).unwrap();
    let mut host = Rebuilt {
        host,
        app: app.clone(),
        root: root.clone(),
        journal: vec![],
        launches: 0,
        seed,
        edited: false,
    };
    let report = conform_with(&mut host, &app, &root, None).unwrap();
    std::fs::remove_dir_all(root).unwrap();
    report
}

#[test]
fn hourly_a_replayed_host_conforms() {
    assert_eq!(
        check(Seed::None),
        exact_session_host_conformance::Report {
            edits: vec![Applied::Replayed, Applied::Replayed],
            ..Default::default()
        }
    );
}

fn refuses(seed: Seed, what: &str) {
    let report = check(seed);
    assert_eq!(
        report.failures.first().map(|f| f.what),
        Some(what),
        "{report:?}"
    );
}

#[test]
fn hourly_seeded_replayed_host_honours_an_old_capability() {
    refuses(Seed::OldCapability, "old capability");
}

#[test]
fn hourly_seeded_replayed_host_loses_a_typed_draft() {
    refuses(Seed::Draft, "texts");
}

#[test]
fn hourly_seeded_replayed_host_drops_an_outstanding_request() {
    refuses(Seed::Request, "requests");
}

#[test]
fn hourly_seeded_replayed_host_has_different_revisions_from_relaunch_and_replay() {
    refuses(Seed::Revisions, "replayed revisions");
}

use super::*;
use exact_collection::Engine;
use exact_collection_api::{
    Advance, ApplyReply, Batch as Turn, Descriptor, Durability as CommitMode, Resume, Source,
    SourceState,
};

const SOURCE: u32 = 1;
const SCHEMA: Descriptor<'static> = Descriptor {
    sources: &[Source {
        id: SOURCE,
        collections: &[],
    }],
    collections: &[],
};

fn tokens(head: u64) -> Vec<u8> {
    if head == 0 {
        return vec![];
    }
    vec![head.try_into().unwrap(), 0, 255]
}

fn advance(engine: &mut Engine<'_, Handle>, seq: u64, durability: CommitMode) {
    let reply = engine.source_grant_for(SOURCE, 1).apply(&Turn {
        source: SOURCE,
        seq,
        state: SourceState::Advance(Advance {
            expected: tokens(seq - 1),
            next: tokens(seq),
        }),
        durability,
        deltas: Vec::new(),
    });
    assert!(matches!(reply, ApplyReply::Accepted(_)), "{reply:?}");
}

#[derive(Debug, Default)]
struct Readings {
    durable: usize,
    unknown: usize,
    cuts: usize,
    lost_unpromised: usize,
}

fn check(
    schedules: impl IntoIterator<Item = u8>,
    publish: fn(Resume) -> Resume,
) -> Result<Readings, String> {
    let mut readings = Readings::default();
    for schedule in schedules {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let host = plain_host().with_draws(101);
        let writer = host.create(path, 0, 1).unwrap();
        let mut engine = Engine::new(&SCHEMA, writer).unwrap();
        advance(&mut engine, 1, CommitMode::Strict);
        host.close(engine.into_store()).unwrap();
        changes(&host);
        let mut medium = Tree::take(path).model();
        let mut engine = Engine::new(&SCHEMA, host.open(path, 1).unwrap()).unwrap();
        let mut floor = 0;

        for head in 1..=5 {
            if head > 1 {
                let durability = if schedule & (1 << (head - 2)) != 0 {
                    CommitMode::Strict
                } else {
                    CommitMode::Relaxed
                };
                advance(&mut engine, head, durability);
            }
            let resume = publish(engine.source_read_grant(SOURCE, 1).resume().unwrap());
            assert_eq!((resume.head, &resume.tokens), (head, &tokens(head)));
            if resume.durable {
                readings.durable += 1;
                floor = resume.head;
            } else {
                readings.unknown += 1;
            }
            for op in changes(&host) {
                medium.step(&op);
            }
            let mut failure = None;
            medium.images(path, |image| {
                if failure.is_some() {
                    return;
                }
                readings.cuts += 1;
                let cut = materialize(&image);
                let next = plain_host().with_draws(103);
                let recovered = next
                    .open(cut.path(), 1)
                    .map_err(|error| error.to_string())
                    .and_then(|writer| {
                        let reopened =
                            Engine::new(&SCHEMA, writer).map_err(|error| error.to_string())?;
                        reopened
                            .resume(SOURCE)
                            .map_err(|error| error.remedy().to_owned())
                    });
                match recovered {
                    Ok(found)
                        if (floor..=head).contains(&found.head)
                            && found.tokens == tokens(found.head) =>
                    {
                        readings.lost_unpromised += usize::from(found.head < head);
                    }
                    found => {
                        failure = Some(format!(
                            "schedule {schedule:04b}, resume {resume:?}, durable floor {floor}, cut {:016x} reopened {found:?}",
                            digest(&image)
                        ));
                    }
                }
            });
            if let Some(failure) = failure {
                return Err(failure);
            }
        }
    }
    Ok(readings)
}

fn supports_durable_resume(schedules: impl IntoIterator<Item = u8>) {
    let started = Instant::now();
    let readings = check(schedules, |resume| resume).unwrap();
    assert!(readings.durable >= 3 && readings.unknown >= 2);
    assert!(readings.cuts > 5 && readings.lost_unpromised > 0);
    println!("{readings:?}, {:?}", started.elapsed());
}

#[test]
fn r4_native_collection_resume_survives_cuts() {
    supports_durable_resume([0b1010]);
}

#[test]
#[ignore = "reopens the native store for every cut in each strict and relaxed schedule"]
fn r4_native_collection_resume_survives_all_schedules() {
    supports_durable_resume(0..16);
}

#[test]
fn r4_native_collection_resume_rejects_a_sticky_answer() {
    let refusal = check([0b1010], |mut resume| {
        resume.durable = true;
        resume
    })
    .unwrap_err();
    assert!(refusal.contains("durable floor 2"), "{refusal}");
    assert!(
        refusal.contains("reopened Ok(Resume { head: 1,"),
        "{refusal}"
    );
    println!("{refusal}");
}

use std::{collections::BTreeSet, rc::Rc};

use exact_store_memory::Directories;
use exact_sync_api::{CallError, Edit, Handle, Intent, Port};
use exact_sync_device::Error;
use exact_sync_search::store::StoreFailure;

use crate::{
    changed::{Candidate, Change},
    support::{memory, open, server, CollectionOn, Model, Trace, INSTALLATION},
};

#[derive(Debug)]
pub enum Event {
    Certify,
    Act(Intent, Vec<Edit>),
    Install,
    Dismiss(u64, Vec<Edit>),
    Edit(Vec<Edit>),
    Reopen,
}

pub fn events(seed: u64, len: usize) -> impl Iterator<Item = Event> {
    let edit = |key: u8, value: Option<u8>| Edit {
        key: vec![key],
        value: value.map(|byte| vec![byte]),
    };
    let prelude = [
        Event::Certify,
        Event::Act(
            Intent::Add {
                key: b"first".to_vec(),
                title: b"first".to_vec(),
            },
            vec![edit(b'd', Some(b'1'))],
        ),
        Event::Install,
        Event::Act(
            Intent::Replace {
                key: b"missing".to_vec(),
                title: b"missing".to_vec(),
            },
            vec![],
        ),
        Event::Install,
        Event::Dismiss(2, vec![edit(b'd', None), edit(b'd', Some(b'2'))]),
    ];
    let mut state = seed;
    prelude.into_iter().chain((0..len).map(move |index| {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1);
        let byte = (state >> 32) as u8;
        let edits = vec![edit(b'd' + byte % 3, Some(byte)), edit(b'e', None)];
        match (state >> 40) % 8 {
            0 => Event::Certify,
            1 => Event::Act(
                Intent::Add {
                    key: format!("add-{index}").into_bytes(),
                    title: vec![b'a' + byte % 26],
                },
                edits,
            ),
            2 => Event::Act(
                Intent::Append {
                    key: b"missing".to_vec(),
                    text: b"x".to_vec(),
                },
                vec![],
            ),
            3 | 4 => Event::Install,
            5 => Event::Dismiss(2 + u64::from(byte % 13), edits),
            6 => Event::Edit(edits),
            _ => Event::Reopen,
        }
    }))
}

pub fn handle(number: u64) -> Handle {
    Handle {
        installation: INSTALLATION,
        number,
    }
}

fn same<T: std::fmt::Debug + PartialEq, R: std::fmt::Debug + PartialEq>(
    got: Result<T, CallError<Error, R>>,
    expected: Result<T, CallError<StoreFailure, R>>,
    at: &str,
) {
    let got = got.map_err(|error| match error {
        CallError::LostAuthority => CallError::LostAuthority,
        CallError::Uncertified => CallError::Uncertified,
        CallError::Unknown { number, key } => CallError::Unknown { number, key },
        CallError::Store(reason) => panic!("{at}: unexpected store failure {reason:?}"),
        CallError::Refused(reason) => CallError::Refused(reason),
        CallError::InvalidBatch(reason) => CallError::InvalidBatch(reason),
        CallError::TooLarge => CallError::TooLarge,
        CallError::Busy => CallError::Busy,
    });
    assert_eq!(got, expected, "{at}");
}

#[test]
pub(crate) fn owner_histories_equal_model_after_each_event() {
    check_owner_histories(None);
}

pub(crate) fn check_owner_histories(change: Option<Change>) {
    let mut totals = [0; 5];
    for seed in 0..16 {
        let dirs = Directories::default();
        let mut epoch = 1;
        let mut collection = CollectionOn::new(memory(&dirs, epoch));
        let trace = Rc::new(Trace::default());
        collection.trace = Some(trace.clone());
        let mut device = open(Candidate::new(collection, change));
        let mut model = open(Model::default());
        let mut server = server();
        let mut known = BTreeSet::new();
        let mut last_reply = None;
        for (step, event) in events(seed, 64).enumerate() {
            let at = format!("seed {seed}, step {step}, {event:?}");
            let mutations = match &event {
                Event::Act(_, edits) | Event::Dismiss(_, edits) | Event::Edit(edits) => {
                    edits.as_slice()
                }
                _ => &[],
            };
            known.extend(mutations.iter().map(|edit| edit.key.clone()));
            trace.refusal.set(false);
            match event {
                Event::Certify => same(device.certify(), model.certify(), &at),
                Event::Act(intent, edits) => {
                    let result = device.act(&intent, &edits);
                    totals[0] += usize::from(result.is_ok());
                    same(result, model.act(&intent, &edits), &at);
                }
                Event::Install => {
                    let request = device.request();
                    same(request.clone(), model.request(), &at);
                    if let Ok(request) = request {
                        let reply = server.request(&request);
                        let result = device.install(&reply);
                        totals[1] += usize::from(result.is_ok());
                        same(result, model.install(&reply), &at);
                        if let Some(old) = last_reply.replace(reply) {
                            same(device.install(&old), model.install(&old), &at);
                        }
                    }
                }
                Event::Dismiss(number, edits) => {
                    let result = device.dismiss(handle(number), &edits);
                    totals[2] += usize::from(result.is_ok());
                    same(result, model.dismiss(handle(number), &edits), &at);
                }
                Event::Edit(edits) => {
                    let result = device.edit(&edits);
                    totals[3] += usize::from(result.is_ok());
                    same(result, model.edit(&edits), &at);
                }
                Event::Reopen => {
                    drop(device);
                    epoch += 1;
                    let mut collection = CollectionOn::new(memory(&dirs, epoch));
                    collection.trace = Some(trace.clone());
                    device = open(Candidate::new(collection, change));
                    model = open(model.into_port());
                    totals[4] += 1;
                }
            }
            assert!(
                !trace.refusal.get(),
                "{at}: compact owner fixture exceeds store bound"
            );
            assert_eq!(device.identity(), model.identity(), "{at}");
            same(device.first_view(), model.first_view(), &at);
            same(device.window(), model.window(), &at);
            same(device.writes(), model.writes(), &at);
            let mut freshly_opened = crate::support::device(memory(&dirs, epoch));
            let mut oracle = model.fork().into_port();
            let form = oracle.load().unwrap();
            assert_eq!(freshly_opened.load().unwrap(), form, "{at}");
            assert_eq!(
                freshly_opened.into_inner().drafts(&known),
                oracle.port.contents().device_only,
                "owner draft rows at {at}"
            );
        }
    }
    println!("owner actions, installs, dismissals, edits, reopens: {totals:?}");
    assert!(totals.iter().all(|&count| count >= 16));
}

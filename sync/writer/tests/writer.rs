#![cfg(unix)]

mod support;

use exact_sync_api::{Availability, Intent, Written};
use exact_sync_writer::{Partition, Posted, Reply, Work, Writer};
use support::{native, partition, root};

#[test]
fn steps_run_oldest_once_and_return_the_matching_capability() {
    struct Capability(&'static str);

    let root = root();
    let mut writer = Writer::launch(native(), &root.path().join("notes"), partition(1)).unwrap();
    assert_eq!(writer.availability(), Availability::Opened);
    writer.post(Posted {
        capability: Capability("certify"),
        work: Work::Certify,
    });
    writer.post(Posted {
        capability: Capability("first write"),
        work: Work::Write {
            intent: Intent::Add {
                key: b"first".to_vec(),
                title: b"same intent".to_vec(),
            },
            edits: vec![],
        },
    });
    writer.post(Posted {
        capability: Capability("second write"),
        work: Work::Write {
            intent: Intent::Add {
                key: b"second".to_vec(),
                title: b"same intent".to_vec(),
            },
            edits: vec![],
        },
    });
    assert_eq!(writer.waiting(), None);
    let first = writer.step().unwrap();
    assert_eq!(first.capability.0, "certify");
    assert!(matches!(first.reply, Reply::Certified(Availability::Ready)));
    assert_eq!(writer.waiting(), Some(0));
    for (number, capability) in [(1, "first write"), (2, "second write")] {
        let answer = writer.step().expect("each of the three posts must answer");
        assert_eq!(answer.capability.0, capability);
        assert!(
            matches!(answer.reply, Reply::Written(Written::Saved { handle, .. }) if handle.number == number)
        );
        assert_eq!(writer.waiting(), Some(number));
    }
    assert!(writer.step().is_none());
    assert_eq!(writer.waiting(), Some(2));
}

use super::*;
use exact_core_engine::DEFAULT_VIEWPORT;
use exact_engine_api::{Measurement, Metrics};
use exact_origin_start::Progress;
use exact_store_api::StoreDirectory;
use std::{path::Path, sync::mpsc};

struct Styled;

impl StyledPlatform for Styled {
    fn measure(&self, _: &Measurement<'_>) -> Metrics {
        Metrics {
            width: 40.,
            height: 45.,
            baseline: 24.,
        }
    }
}

#[test]
fn a_stale_registry_refuses_before_leasing_the_notebook_partition() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notebook/app.contract");
    let app = contract::compile_path_collection_mapped(&source).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().canonicalize().unwrap().join("notebook");
    let (wake, wakes) = mpsc::channel();
    let start = |registry| {
        let wake = wake.clone();
        start_with_registry(
            app.envelope.clone(),
            path.clone(),
            1,
            Box::new(Styled),
            DEFAULT_VIEWPORT,
            Duration::from_secs(10),
            Box::new(move || {
                let _ = wake.send(());
            }),
            move || registry,
            #[cfg(feature = "startup-probe")]
            Default::default(),
        )
    };
    let refused = start(OriginRegistry::core())
        .err()
        .expect("refuse before launch");
    assert_eq!(refused.name, app.plan.declaration().name);
    assert!(matches!(refused.why, Why::Engine(reason) if reason.contains("lists")));
    assert!(!path.exists());

    let mut registry = OriginRegistry::core();
    registry.select_lists();
    let mut starting = start(registry).unwrap().joining();
    loop {
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        match starting.pump() {
            Progress::Waiting(next) => starting = next,
            Progress::Ready(live) => {
                drop(live);
                break;
            }
            Progress::Refused(why) => panic!("{}", why.message()),
        }
    }
    let partition = collection_partition(&app.plan.plan().app_id, &app.plan.declaration().name);
    let directory = NativeDirectory::new(partition, Default::default());
    let handle = directory
        .open(&path, 1)
        .expect("the first valid launch takes epoch one");
    directory.close(handle).unwrap();
}

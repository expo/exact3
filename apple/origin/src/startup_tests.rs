use super::*;
use exact_engine_api::{Measurement, Metrics};
use exact_engine_interim::DEFAULT_VIEWPORT;
use exact_origin_start::Progress;
use exact_store_api::StoreDirectory;
use std::{path::Path, sync::mpsc};

#[cfg(target_os = "linux")]
pub(super) fn draw_key(key: &mut [u8]) {
    use std::io::Read;
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(key))
        .expect("the secure source refused an origin key");
}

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
            move || OriginProduct::new(registry),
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

/// A request link that classifies no account resource refuses a plan with a
/// credentialed fetch before the writer starts: the partition's first epoch
/// is still the next launch's.
#[test]
fn an_unclassifying_request_link_refuses_a_credentialed_plan_before_leasing() {
    let notebook = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notebook");
    let source = std::fs::read_to_string(notebook.join("app.contract")).unwrap();
    let anchor = "component Notebook\n  state draft = \"\"\n";
    assert_eq!(source.matches(anchor).count(), 1);
    let profile = "shape Profile\n  subject: string\n\nsource whoAmI() as shape Profile\n  url \"https://example.test/me\"\n  header \"Authorization\" \"Bearer test\"\n\n";
    let resource = "  resource profile = whoAmI() as shape Profile else empty(subject=\"\")\n";
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let entry = root.join("app.contract");
    std::fs::write(
        &entry,
        source.replacen(anchor, &format!("{profile}{anchor}{resource}"), 1),
    )
    .unwrap();
    std::fs::copy(notebook.join("app.json"), root.join("app.json")).unwrap();
    let app = contract::compile_path_collection_mapped(&entry).unwrap();
    assert!(app.plan.plan().needs_account_classification());
    let path = root.join("notebook");
    let (wake, wakes) = mpsc::channel();
    let start = |account: bool| {
        let mut registry = OriginRegistry::core();
        registry.select_lists();
        if account {
            registry.select_account_requests();
        } else {
            registry.select_requests();
        }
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
            move || OriginProduct::new(registry),
            #[cfg(feature = "startup-probe")]
            Default::default(),
        )
    };
    let refused = start(false).err().expect("refuse before launch");
    assert!(
        matches!(&refused.why, Why::Engine(reason) if reason.contains("account resource classification")),
        "{refused}"
    );
    assert!(!path.exists());
    assert!(
        wakes.try_recv().is_err(),
        "the refused launch woke no writer"
    );

    // The account row's link launches the same plan, and that launch is the first.
    let mut starting = start(true).unwrap().joining();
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

#[test]
fn apple_admits_account_envelopes_with_the_generated_reader_and_order_links() {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../contract/tests/fixtures/account");
    let source = std::fs::read_to_string(fixture.join("app.contract")).unwrap();
    let manifest = std::fs::read(fixture.join("app.json")).unwrap();
    assert_eq!(source.matches("order (id)").count(), 1);
    for (order, projected) in [("order (id)", false), ("order (title desc)", true)] {
        let app = tempfile::tempdir().unwrap();
        let root = app.path().canonicalize().unwrap();
        let entry = root.join("app.contract");
        std::fs::write(&entry, source.replace("order (id)", order)).unwrap();
        std::fs::write(root.join("app.json"), &manifest).unwrap();
        let compiled = contract::compile_path_collection_mapped(&entry).unwrap();
        assert_eq!(
            compiled.plan.declaration().projected_order().is_some(),
            projected
        );
        let path = root.join("stores/notes");
        let product = || unsafe {
            let links = exact_origin_links_create();
            exact_origin_links_lists(links);
            exact_origin_links_requests(links);
            exact_origin_links_requests_account(links);
            if projected {
                exact_origin_links_projected(links);
                exact_origin_links_account_projected(links);
            } else {
                exact_origin_links_account(links);
            }
            OriginProduct::take(links)
        };
        let reason = start_with_registry(
            compiled.envelope,
            path.clone(),
            1,
            Box::new(Styled),
            DEFAULT_VIEWPORT,
            Duration::from_secs(10),
            Box::new(|| panic!("a refused launch must never start the writer")),
            product,
            #[cfg(feature = "startup-probe")]
            Default::default(),
        )
        .err()
        .expect("the installation directory cannot open an account");
        assert_eq!(reason.why, Why::AccountDirectory);
        assert!(
            reason.message().contains("account-capable directory"),
            "{reason}"
        );
        assert!(!path.parent().unwrap().exists());
    }
}

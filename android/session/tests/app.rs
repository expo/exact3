use exact_android_session::{app_create, app_destroy, App};
use exact_plan::builder::PlanBuilder;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

fn baked(schema: u64) -> Vec<u8> {
    PlanBuilder::new(schema, 0).finish().unwrap().encode()
}

fn apps_are_independent(create: impl Fn(&[u8], PathBuf, PathBuf) -> Result<Arc<App>, String>) {
    let first_plan = baked(7);
    let second_plan = baked(8);
    let first = create(&first_plan, "first/files".into(), "first/cache".into()).unwrap();
    let second = create(&second_plan, "other/files".into(), "other/cache".into()).unwrap();
    assert_eq!(first.plan().encode(), first_plan);
    assert!(
        second.plan().encode() == second_plan,
        "second application plan"
    );
    assert_eq!(first.files_dir(), Path::new("first/files"));
    assert_eq!(first.cache_dir(), Path::new("first/cache"));
    assert_eq!(second.files_dir(), Path::new("other/files"));
    assert_eq!(second.cache_dir(), Path::new("other/cache"));
    let released = Arc::downgrade(&first);
    app_destroy(first);
    assert!(released.upgrade().is_none());
    assert_eq!(second.plan().encode(), second_plan);
    app_destroy(second);
}

#[test]
fn app_handles_own_their_plans_and_roots() {
    apps_are_independent(app_create);
}

#[test]
#[should_panic(expected = "second application plan")]
fn seeded_sharing_one_app_handle_between_creates() {
    let shared = OnceLock::new();
    apps_are_independent(|bytes, files, cache| {
        Ok(Arc::clone(
            shared.get_or_init(|| app_create(bytes, files, cache).unwrap()),
        ))
    });
}

fn invalid_plan_is_refused(create: impl Fn(&[u8], PathBuf, PathBuf) -> Result<Arc<App>, String>) {
    let mut broken = baked(7);
    broken[0] ^= 0xff;
    let refused = create(&broken, "files".into(), "cache".into());
    let Err(reason) = refused else {
        panic!("a malformed plan acquired an app handle");
    };
    assert!(reason.contains("baked plan"), "{reason}");
}

#[test]
fn malformed_plan_creation_is_refused() {
    invalid_plan_is_refused(app_create);
}

#[test]
#[should_panic(expected = "a malformed plan acquired an app handle")]
fn seeded_creating_an_app_with_an_unverified_plan() {
    let good = baked(7);
    invalid_plan_is_refused(|_, files, cache| app_create(&good, files, cache));
}

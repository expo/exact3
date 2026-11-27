use exact_apple_images::*;
use exact_engine_interim::{Linked, Links};
use exact_scene_images as scene;
use std::ffi::c_void;

unsafe extern "C" fn measure(
    _: *const u8,
    _: usize,
    size: f32,
    _: f32,
    out: *mut exact_scene::Metrics,
) {
    *out = exact_scene::Metrics::new(size, size, size);
}
unsafe fn states(take: unsafe extern "C" fn(*mut c_void) -> *mut c_void) -> Vec<(bool, u32)> {
    let bytes = contract::compile_path(
        &exact_apple_tool::root().join("apple/tool/tests/images/accessibility.contract"),
    )
    .unwrap()
    .encode();
    let raw = exact_images_create_inputs(
        bytes.as_ptr(),
        bytes.len(),
        1,
        390.,
        844.,
        17.,
        Some(measure),
        exact_apple_session::links::Registry::<captured::both::Source>::new(Linked(
            Links::CORE,
            exact_apple_session::accessibility::ACCESSIBLE_WALK,
        ))
        .into_raw(),
    );
    let mut snapshot = scene::Snapshot::default();
    let mut result = vec![];
    for step in 0..2 {
        let revision = take(raw);
        if revision.is_null() && step > 0 {
            break;
        }
        if revision.is_null() {
            let mut n = 0;
            let error = captured::both::exact_session_error(raw, &mut n);
            panic!(
                "step {step}: {}",
                std::str::from_utf8(std::slice::from_raw_parts(error, n)).unwrap()
            );
        }
        let revision = &*revision.cast::<scene::Revision>();
        snapshot.apply(revision).unwrap();
        let tab = snapshot
            .reading_order()
            .into_iter()
            .find(|id| snapshot.role(*id) == Some(scene::Role::Tab))
            .unwrap();
        let progress = snapshot
            .reading_order()
            .into_iter()
            .find(|id| snapshot.role(*id) == Some(scene::Role::Progressbar))
            .unwrap();
        assert_eq!(
            snapshot
                .reading_order()
                .iter()
                .filter(|id| snapshot.row::<scene::ImageSource>(**id).is_some())
                .count(),
            1
        );
        let state = snapshot.row::<scene::Authored>(tab).unwrap().0.state;
        let value = snapshot
            .row::<scene::Authored>(progress)
            .map_or(0, |r| r.0.value);
        result.push((state & scene::state::SELECTED != 0, value));
        let ack = exact_engine_api::Acknowledgement {
            session: 1,
            revision: revision.header.revision,
            generation: 1,
        };
        assert!(exact_images_acknowledge(raw, &ack));
        let target = exact_scene::Target::new(
            revision.header.revision,
            tab,
            snapshot.item(tab).unwrap().node.generation,
        );
        let shown = exact_images_shown_identity(raw);
        let mut queued = false;
        assert!(exact_images_press(raw, &target, shown, &mut queued) && queued);
        captured::exact_shown_identity_release(shown);
        assert!(exact_images_run(raw));
        revision::exact_revision_release(revision as *const _ as *mut c_void);
    }
    exact_images_free(raw);
    result
}
#[test]
fn the_image_scene_carries_accessibility_state_and_value_through_a_turn() {
    unsafe {
        assert_eq!(
            states(exact_images_take_accessible),
            [(true, 400_000), (false, 800_000)]
        );
    }
}

#[test]
fn the_same_acceptance_refuses_an_image_publisher_without_the_state_reader() {
    unsafe {
        assert_ne!(
            states(exact_images_take),
            [(true, 400_000), (false, 800_000)]
        );
    }
}

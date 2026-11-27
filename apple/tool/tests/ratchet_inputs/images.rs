use exact_apple_images_shown::{exact_images_snapshot_source, revision, snapshot};
use exact_apple_session::Measure;
use exact_scene::Metrics;
use exact_scene_images as scene;
use std::ffi::c_void;

extern "C" {
    fn exact_images_clock_shown_create(
        bytes: *const u8,
        len: usize,
        id: u64,
        width: f32,
        height: f32,
        font: f32,
        measure: Option<Measure>,
        links: *mut c_void,
    ) -> *mut c_void;
    fn exact_images_clock_shown_take(raw: *mut c_void) -> *mut c_void;
    fn exact_images_clock_shown_free(raw: *mut c_void);
}

unsafe extern "C" fn measure(_: *const u8, _: usize, size: f32, _: f32, out: *mut Metrics) {
    *out = Metrics::new(size, size, size);
}
fn main() {
    let plan = std::fs::read(std::env::args().nth(1).expect("supply an image plan")).unwrap();
    unsafe {
        let raw =
            std::hint::black_box(exact_images_clock_shown_create)(
                plan.as_ptr(),
                plan.len(),
                7,
                390.,
                844.,
                17.,
                Some(measure),
                exact_apple_session::links::Registry::<
                    exact_apple_images_shown::captured::shown::Source,
                >::core()
                .into_raw(),
            );
        let revision = std::hint::black_box(exact_images_clock_shown_take)(raw);
        assert!(!revision.is_null());
        let held = snapshot::exact_snapshot_create();
        assert!(snapshot::exact_snapshot_apply(held, revision));
        let mut count = 0;
        let rows = revision::exact_revision_rows(revision, scene::Array::Images as u32, &mut count);
        assert!(count >= 1, "the image host must accept an image row");
        let row = *(rows.cast::<scene::ImageSource>());
        let mut len = 0;
        let source = std::hint::black_box(exact_images_snapshot_source)(held, row.node, &mut len);
        assert!(!source.is_null() && len > 0);
        println!("Accepted {count} image rows");
        snapshot::exact_snapshot_free(held);
        revision::exact_revision_release(revision);
        exact_images_clock_shown_free(raw);
    }
}

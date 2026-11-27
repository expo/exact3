use exact_apple_tool::{root, selection};
#[test]
fn image_fixture_selects_its_native_sources_and_styles() {
    let plan = contract::compile_path(&root().join("apps/apple-images/app.contract")).unwrap();
    assert!(selection::native(&plan, "Image"));
    assert!(
        selection::style_refusals(&plan).is_empty(),
        "{:?}",
        selection::style_refusals(&plan)
    );
    for app in ["hello", "notes"] {
        let plan =
            contract::compile_path(&root().join(format!("apps/{app}/app.contract"))).unwrap();
        assert!(!selection::native(&plan, "Image"));
    }
}

#[test]
fn image_catalogue_owns_refusals_and_a_successful_turn_clears_them() {
    use exact_apple_images::*;
    use exact_engine_interim::Interim;
    unsafe extern "C" fn measure(
        _: *const u8,
        _: usize,
        size: f32,
        _: f32,
        out: *mut exact_scene::Metrics,
    ) {
        *out = exact_scene::Metrics::new(size, size, size);
    }
    let plan =
        contract::compile_path(&root().join("apple/tool/tests/ratchet_inputs/images.contract"))
            .unwrap()
            .encode();
    assert!(!Interim::required_inputs(&plan).unwrap());
    type ErrorReader = unsafe extern "C" fn(*mut std::ffi::c_void, *mut usize) -> *const u8;
    let read_error: ErrorReader = captured::both::exact_session_error;
    assert!(
        !std::ptr::fn_addr_eq(
            read_error,
            exact_apple_session::exact_session_error as ErrorReader
        ),
        "the plain error reader cannot read the captured image session"
    );
    unsafe {
        let raw = exact_images_create(
            plan.as_ptr(),
            plan.len(),
            1,
            390.,
            844.,
            17.,
            Some(measure),
            exact_apple_session::links::Registry::<captured::both::Source>::core().into_raw(),
        );
        assert!(!raw.is_null());
        assert!(!exact_images_sizes(
            raw,
            std::ptr::null(),
            1,
            std::ptr::null(),
            0
        ));
        let mut count = 0;
        let error = read_error(raw, &mut count);
        assert!(
            std::str::from_utf8(std::slice::from_raw_parts(error, count))
                .unwrap()
                .contains("report the shown source")
        );
        assert!(exact_images_run(raw));
        read_error(raw, &mut count);
        assert_eq!(count, 0);
        exact_images_free(raw);
    }
}

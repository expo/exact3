use exact_sync_api::Handle;

#[test]
fn seeded_handle_identity_uses_both_fields() {
    let handle = Handle {
        installation: [1; 16],
        number: 1,
    };

    assert_ne!(
        handle,
        Handle {
            installation: [2; 16],
            ..handle
        }
    );
    assert_ne!(
        handle,
        Handle {
            number: 2,
            ..handle
        }
    );
}

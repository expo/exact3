use super::*;

#[test]
fn retained_fingerprint_distinguishes_commit_batch_failed_and_work() {
    let mut kernel = Kernel::with_monospace();
    kernel.begin_document_commit(0, 900, &[], None).unwrap();
    let empty = kernel.retained_fingerprint();
    kernel.document_commit = Some(Box::new(document::StagedCommit::new(
        901,
        0,
        kernel.epoch + 1,
    )));
    let batch = kernel.retained_fingerprint();
    assert_ne!(empty, batch, "only the active commit's batch changed");
    kernel
        .document_commit
        .as_mut()
        .unwrap()
        .staged()
        .commit
        .failed = true;
    let failed = kernel.retained_fingerprint();
    assert_ne!(batch, failed, "only the active commit's failure changed");
    kernel.document_commit = None;
    kernel
        .begin_document_commit(
            0,
            900,
            &[
                Op::CreateView {
                    id: 900,
                    node_type: NodeType::Text,
                },
                Op::DestroyView { id: 900 },
            ],
            None,
        )
        .unwrap();
    let retained = kernel.retained_fingerprint();
    // The arena, identity allocator and all other fields remain identical.
    kernel.document_commit = Some(Box::new(document::StagedCommit::new(
        900,
        0,
        kernel.epoch + 1,
    )));
    assert_ne!(
        retained,
        kernel.retained_fingerprint(),
        "only retained commit work was discarded"
    );
}

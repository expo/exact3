use super::*;
use std::fs;

#[test]
fn archive_retention_and_save_follow_unique_committed_descriptors() {
    use Command::*;
    let setup = exact_gpu_ring_fixture::case(1, 15, 0);
    let mut baked =
        exact_gpu_bake::rewrite_frames(&[setup], MetalTarget::MacOs, MetalMathMode::DefaultFast)
            .unwrap();
    let mut frame = baked.frames.pop().unwrap();
    let at = frame
        .commands
        .iter()
        .position(|c| matches!(c, CreateRenderPipeline(..)))
        .unwrap();
    let CreateRenderPipeline(_, mut desc) = frame.commands.remove(at) else {
        unreachable!()
    };
    let mut device = MetalDevice::new(Capabilities::default()).unwrap();
    device.register_shaders(baked.metal_variants).unwrap();
    device.install_binary_archive(None).unwrap();
    device.submit(SubmissionId(0), &frame);
    assert!(matches!(
        device.poll().as_slice(),
        [Reply {
            body: ReplyBody::Committed,
            ..
        }]
    ));
    let path = std::env::temp_dir().join(format!("exact-archive-reuse-{}", std::process::id()));
    let mut bytes = vec![0; 64];
    bytes.extend_from_slice(&frame.bytes);
    desc.vertex_entry.offset += 64;
    if let Some(entry) = &mut desc.fragment_entry {
        entry.offset += 64;
    }
    let mut snapshot = None;
    let start = std::time::Instant::now();
    for i in 1..=1000 {
        let handle = Handle::new(i, 1);
        let id = SubmissionId(u64::from(i));
        device.submit(
            id,
            &Frame {
                commands: vec![
                    CreateRenderPipeline(handle, desc.clone()),
                    Destroy(Kind::RenderPipeline, Handle::new(i, 1)),
                ],
                bytes: bytes.clone(),
            },
        );
        assert_eq!(
            device
                .poll()
                .into_iter()
                .map(|r| r.body)
                .collect::<Vec<_>>(),
            [ReplyBody::PipelineReady(handle), ReplyBody::Committed]
        );
        if [1, 8, 1000].contains(&i) {
            let Some(Archive::Collect(archive)) = &device.archive else {
                unreachable!()
            };
            assert_eq!(
                archive.keys.len(),
                1,
                "{i} creations retained duplicate descriptors"
            );
            assert_eq!(archive.descriptors.len(), 1);
            device.save_binary_archive(&path).unwrap();
            assert_eq!(archive.export.borrow().as_ref().unwrap().descriptors, 1);
            let file = fs::metadata(&path).unwrap();
            let current = (fs::read(&path).unwrap(), file.modified().unwrap());
            if let Some(previous) = &snapshot {
                assert!(
                    &current == previous,
                    "{i} creations rewrote or grew the saved archive"
                );
            } else {
                println!("archive {} bytes", current.0.len());
                snapshot = Some(current);
            }
        }
    }
    let (bytes, _) = snapshot.unwrap();
    fs::remove_file(&path).unwrap();
    device.save_binary_archive(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    println!(
        "1, 8, 1000 creations; one descriptor, one write to an existing destination: {:?}",
        start.elapsed()
    );
    fs::remove_file(&path).unwrap();
}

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
                archive.descriptor_count(),
                1,
                "{i} creations retained duplicate descriptors"
            );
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
    let directory = Scratch::create(&std::env::temp_dir()).unwrap();
    let refused = device.save_binary_archive(&directory.0).unwrap_err();
    assert!(refused.contains("publish Metal archive"));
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

#[test]
fn stale_library_archive_is_ignored_and_rebuilt() {
    let bake = |changed| {
        let mut frame = exact_gpu_ring_fixture::case(1, 15, 0);
        if changed {
            let needle = b"return input.color; ";
            let at = frame
                .bytes
                .windows(needle.len())
                .position(|w| w == needle)
                .unwrap();
            frame.bytes[at..at + needle.len()].copy_from_slice(b"return -input.color;");
        }
        exact_gpu_bake::rewrite_frames(&[frame], MetalTarget::MacOs, MetalMathMode::DefaultFast)
            .unwrap()
    };
    let a = bake(false);
    let b = bake(true);
    assert_ne!(
        sha256(&a.metal_variants[0].metallib),
        sha256(&b.metal_variants[0].metallib)
    );
    let path = std::env::temp_dir().join(format!("exact-archive-stale-{}", std::process::id()));
    let start = |recording: &exact_gpu_bake::RewrittenRecording, from| {
        let mut d = MetalDevice::new(Default::default()).unwrap();
        d.register_shaders(recording.metal_variants.clone())
            .unwrap();
        d.install_binary_archive(from).unwrap();
        d
    };
    let run = |d: &mut MetalDevice, recording: &exact_gpu_bake::RewrittenRecording| {
        d.submit(SubmissionId(1), &recording.frames[0]);
        let replies = d.poll();
        assert!(
            replies
                .iter()
                .any(|r| matches!(r.body, ReplyBody::PipelineReady(_)))
        );
        assert!(
            replies
                .iter()
                .any(|r| matches!(r.body, ReplyBody::Committed))
        );
    };
    let mut first = start(&a, None);
    run(&mut first, &a);
    first.save_binary_archive(&path).unwrap();
    let mut rebuilt = start(&b, Some(&path));
    assert!(
        matches!(rebuilt.archive, Some(Archive::Collect(_))),
        "stale archive was loaded"
    );
    run(&mut rebuilt, &b);
    rebuilt.save_binary_archive(&path).unwrap();
    let mut warm = start(&b, Some(&path));
    assert!(
        matches!(warm.archive, Some(Archive::Loaded(..))),
        "new archive did not load"
    );
    run(&mut warm, &b);
    fs::remove_file(path).unwrap();
}

#[test]
fn stale_archive_key_dimensions_and_payload_are_refused() {
    let make_key = |build: &[u8], gpu: &str, family, digest| {
        key_for(build, gpu, family, std::iter::once(digest))
    };
    let key = make_key(b"build-0", "gpu-0", 1, [1; 32]);
    let native = b"native bytes";
    let mut bytes = envelope(key, native.to_vec());
    assert_eq!(payload(&bytes, key), Some(native.as_slice()));
    for other in [
        make_key(b"build-1", "gpu-0", 1, [1; 32]),
        make_key(b"build-0", "gpu-1", 1, [1; 32]),
        make_key(b"build-0", "gpu-0", 2, [1; 32]),
        make_key(b"build-0", "gpu-0", 1, [2; 32]),
    ] {
        assert_eq!(payload(&bytes, other), None);
    }
    *bytes.last_mut().unwrap() ^= 1;
    assert_eq!(payload(&bytes, key), None);
}

#[test]
fn seeded_cached_archive_open_exception_is_a_miss() {
    let scratch = Scratch::create(&std::env::temp_dir()).unwrap();
    let path = scratch.0.join("archive");
    let recording = exact_gpu_bake::rewrite_frames(
        &[exact_gpu_ring_fixture::case(1, 15, 0)],
        MetalTarget::MacOs,
        MetalMathMode::DefaultFast,
    )
    .unwrap();
    let mut d = MetalDevice::new(Default::default()).unwrap();
    d.register_shaders(recording.metal_variants).unwrap();
    let key = d.archive_key().unwrap();
    fs::write(&path, envelope(key, b"cached archive".to_vec())).unwrap();
    let mut attempted = false;
    let loaded = d
        .install_archive(Some(&path), |_, staged| {
            assert_eq!(fs::read(staged).unwrap(), b"cached archive");
            attempted = true;
            objc2_quartz_core::CAMetalLayer::new().setMaximumDrawableCount(1);
            unreachable!("invalid drawable count must throw");
        })
        .unwrap();
    assert!(attempted && !loaded);
    d.submit(SubmissionId(1), &recording.frames[0]);
    assert!(
        d.poll()
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PipelineReady(_)))
    );
    d.save_binary_archive(&path).unwrap();
    assert!(d.install_binary_archive(Some(&path)).unwrap());
}

#[test]
fn seeded_mixed_archive_envelope_is_refused() {
    let current = [5; 32];
    let mut other = envelope([6; 32], b"other archive".to_vec());
    assert_eq!(payload(&other, [6; 32]), Some(b"other archive".as_slice()));
    other[MAGIC.len()..MAGIC.len() + current.len()].copy_from_slice(&current);
    assert!(payload(&other, current).is_none());
}

#[test]
fn replaced_variant_drops_its_collecting_descriptors_and_cached_export() {
    let setup = exact_gpu_ring_fixture::case(1, 15, 0);
    let mut other = setup.clone();
    let authored = b"return input.color; ";
    let mut replacements = other
        .bytes
        .windows(authored.len())
        .enumerate()
        .filter(|(_, bytes)| *bytes == authored);
    let offset = replacements.next().unwrap().0;
    assert!(replacements.next().is_none());
    other.bytes[offset..offset + authored.len()].copy_from_slice(b"return -input.color;");
    let bake = |frame| {
        exact_gpu_bake::rewrite_frames(&[frame], MetalTarget::MacOs, MetalMathMode::DefaultFast)
            .unwrap()
    };
    let mut first = bake(setup);
    let original = first.metal_variants.pop().unwrap();
    let changed = bake(other).metal_variants.pop().unwrap();
    assert_ne!(changed.metallib, original.metallib);
    let replacement = BakedMetalVariant::new(
        changed.vertex_layouts_hash,
        changed.abi,
        original.reflection.clone(),
        changed.stages,
        changed.metallib,
    );
    assert_eq!(
        (replacement.key, replacement.vertex_layouts_hash),
        (original.key, original.vertex_layouts_hash)
    );
    assert_ne!(replacement.manifest_sha256, original.manifest_sha256);

    let mut d = MetalDevice::new(Default::default()).unwrap();
    d.register_shaders(vec![original]).unwrap();
    assert!(!d.install_binary_archive(None).unwrap());
    let frame = &first.frames[0];
    d.submit(SubmissionId(1), frame);
    assert!(
        d.poll()
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PipelineReady(_)))
    );
    let scratch = Scratch::create(&std::env::temp_dir()).unwrap();
    let path = scratch.0.join("archive");
    d.save_binary_archive(&path).unwrap();

    d.register_shaders(vec![replacement.clone()]).unwrap();
    let Some(Archive::Collect(archive)) = &d.archive else {
        panic!("collector not installed")
    };
    assert!(
        archive.descriptors.is_empty(),
        "old variant's descriptor survived replacement"
    );
    assert!(
        archive.export.borrow().is_none(),
        "expired export survived replacement"
    );

    let mut new_pipeline = frame
        .commands
        .iter()
        .find(|c| matches!(c, Command::CreateRenderPipeline(..)))
        .unwrap()
        .clone();
    let Command::CreateRenderPipeline(handle, _) = &mut new_pipeline else {
        unreachable!()
    };
    *handle = Handle::new(1, 1);
    d.submit(
        SubmissionId(2),
        &Frame {
            commands: vec![new_pipeline],
            bytes: frame.bytes.clone(),
        },
    );
    assert!(
        d.poll()
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PipelineReady(_)))
    );
    d.save_binary_archive(&path).unwrap();
    let mut warm = MetalDevice::new(Default::default()).unwrap();
    warm.register_shaders(vec![replacement]).unwrap();
    assert!(warm.install_binary_archive(Some(&path)).unwrap());
    warm.submit(SubmissionId(1), frame);
    assert!(
        warm.poll()
            .iter()
            .any(|r| matches!(r.body, ReplyBody::PipelineReady(_)))
    );
}

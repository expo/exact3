use super::*;
#[test]
fn texture_creation_uses_dimensions_and_readback_uses_buffer_limit() {
    let device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    let texture = Handle::new(0, 1);
    let mut frame = Frame {
        commands: vec![Command::CreateTexture(
            texture,
            TextureDesc {
                size: Size {
                    width: 16,
                    height: 16,
                },
                format: Format::Rgba16Float,
                usage: TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        )],
        bytes: vec![],
    };
    let limits = wgpu::Limits {
        max_texture_dimension_2d: 32,
        max_buffer_size: 1024,
        ..Default::default()
    };
    assert!(device.check_limits(&frame, &limits).is_ok());
    frame
        .commands
        .push(Command::ReadTexture { texture, into: 0 });
    assert_eq!(
        device
            .check_limits(&frame, &limits)
            .unwrap_err()
            .command_index,
        1
    );
    frame.commands.pop();
    if let Command::CreateTexture(_, d) = &mut frame.commands[0] {
        d.size.width = 33;
    }
    assert_eq!(
        device
            .check_limits(&frame, &limits)
            .unwrap_err()
            .command_index,
        0
    );
}
#[cfg(debug_assertions)]
fn steady_uploads(replace_belt: bool) -> u64 {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    device.submit(
        SubmissionId(1),
        &Frame {
            commands: vec![Command::CreateBuffer(
                Handle::new(0, 1),
                BufferDesc {
                    size: 65536,
                    usage: BufferUsage::COPY_DST,
                },
            )],
            bytes: vec![],
        },
    );
    let frame = Frame {
        commands: vec![Command::WriteBuffer {
            buffer: Handle::new(0, 1),
            offset: 0,
            bytes: ByteRange {
                offset: 0,
                length: 65536,
            },
        }],
        bytes: vec![0; 65536],
    };
    let mut allocations = 0;
    for i in 0..101 {
        if replace_belt {
            device.uploads = UploadBelt::new();
        }
        let before = device.staging_allocations();
        device.submit(SubmissionId(i + 2), &frame);
        if i > 0 {
            allocations += device.staging_allocations() - before;
        }
        device
            .raw
            .poll(wgpu::PollType::wait_indefinitely())
            .unwrap();
        assert!(
            device
                .poll()
                .iter()
                .all(|r| !matches!(r.body, ReplyBody::Fault { .. } | ReplyBody::Refused(_)))
        );
    }
    eprintln!(
        "STAGING steady_frames=100 bytes_per_frame=65536 replace_belt={replace_belt} allocations={allocations}"
    );
    allocations
}
#[cfg(debug_assertions)]
#[test]
fn steady_uploads_allocate_zero_after_first_frame() {
    assert_eq!(steady_uploads(false), 0);
}
#[cfg(debug_assertions)]
#[test]
fn seeded_upload_replaces_belt_each_frame() {
    assert_ne!(steady_uploads(true), 0);
}
fn creation(source: &[u8]) -> Frame {
    Frame {
        commands: vec![
            Command::CreateBuffer(
                Handle::new(0, 1),
                BufferDesc {
                    size: 4,
                    usage: BufferUsage::COPY_DST,
                },
            ),
            Command::CreateShaderModule(
                Handle::new(0, 1),
                ByteRange {
                    offset: 0,
                    length: source.len() as u32,
                },
                Capabilities::default(),
            ),
        ],
        bytes: source.to_vec(),
    }
}
fn rollback_acceptance(leak: bool) -> bool {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    device.leak_refused = leak;
    device.submit(SubmissionId(1), &creation(b"oops"));
    let refused = device.poll();
    let dropped = device.resources.buffers.is_empty() && device.resources.shaders.is_empty();
    device.submit(SubmissionId(2), &creation(b"//ok"));
    let repaired = device.poll();
    dropped
        && refused
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Refused(_)))
        && repaired
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
}
#[test]
fn backend_objects_drop_on_refusal() {
    assert!(rollback_acceptance(false));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn seeded_shader_messages_keep_errors_without_inventing_coordinates() {
    use wgpu::CompilationMessageType::{Error, Warning};
    let at = wgpu::SourceLocation {
        line_number: 1,
        line_position: 1,
        offset: 0,
        length: 2,
    };
    let message = |message_type, message: &str, location| wgpu::CompilationMessage {
        message_type,
        message: message.to_owned(),
        location,
    };
    let explain = |messages| {
        execute::diagnostic(4, "é", wgpu::CompilationInfo { messages }, &|_| {
            Some(("rain", 1))
        })
    };
    let warning = message(Warning, "unused binding", Some(at));
    assert!(explain(vec![warning.clone(), message(Error, " ", None)]).is_none());
    for location in [
        None,
        Some(wgpu::SourceLocation {
            offset: 1,
            length: 0,
            ..at
        }),
        Some(wgpu::SourceLocation { length: 1, ..at }),
        Some(wgpu::SourceLocation {
            length: u32::MAX,
            ..at
        }),
        Some(wgpu::SourceLocation {
            line_number: 0,
            ..at
        }),
        Some(wgpu::SourceLocation {
            line_position: 2,
            ..at
        }),
    ] {
        let reason = explain(vec![warning.clone(), message(Error, "bad type", location)]).unwrap();
        assert!(reason.contains("rain: bad type"), "{reason}");
        assert!(!reason.contains('é'), "{reason}");
    }
    let generated = explain(vec![message(Error, "bad prelude", Some(at))]).unwrap();
    assert!(
        generated.contains("module 4:1:1: bad prelude"),
        "{generated}"
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn shader_excerpt_keeps_the_error_on_a_long_unicode_line() {
    let prefix = "水".repeat(200);
    let source = format!(
        "generated\r\n{prefix}let cast = true;\t// \x1b{}\r\nnext",
        "z".repeat(200)
    );
    let info = wgpu::CompilationInfo {
        messages: vec![wgpu::CompilationMessage {
            message_type: wgpu::CompilationMessageType::Error,
            message: "reserved name".into(),
            location: Some(wgpu::SourceLocation {
                offset: source.find("cast").unwrap() as u32,
                length: 4,
                line_number: 2,
                line_position: prefix.len() as u32 + 5,
            }),
        }],
    };
    let reason = execute::diagnostic(3, &source, info, &|_| Some(("ink", 1))).unwrap();
    assert!(reason.contains("ink:1:205: reserved name"), "{reason}");
    assert!(reason.contains(r"let cast = true;\t// \u{1b}"), "{reason}");
    assert_eq!(reason.matches('…').count(), 2);
    assert!(!reason.contains(['\n', '\r', '\x1b']));
    assert!(!reason.contains("generated") && !reason.contains("next"));
}

#[test]
fn seeded_refusal_commits_created_objects() {
    assert!(!rollback_acceptance(true));
}
#[test]
fn frames_behind_staged_creation_wait_in_submission_order() {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    device.defer_scopes = true;
    device.submit(SubmissionId(70), &creation(b"oops"));
    device.submit(SubmissionId(20), &creation(b"//ok"));
    device.submit(
        SubmissionId(99),
        &Frame {
            commands: vec![Command::WriteBuffer {
                buffer: Handle::new(0, 1),
                offset: 0,
                bytes: ByteRange {
                    offset: 0,
                    length: 4,
                },
            }],
            bytes: vec![0; 4],
        },
    );
    assert!(device.poll().is_empty());
    #[cfg(debug_assertions)]
    assert_eq!(device.uploaded_bytes(), 0);
    device.defer_scopes = false;
    let replies = device.poll();
    assert_eq!(
        replies.iter().map(|r| r.submission).collect::<Vec<_>>(),
        [SubmissionId(70), SubmissionId(20), SubmissionId(99)]
    );
    assert!(matches!(replies[0].body, ReplyBody::Refused(_)));
    assert!(matches!(replies[1].body, ReplyBody::Committed));
    assert!(matches!(replies[2].body, ReplyBody::Committed));
    #[cfg(debug_assertions)]
    assert_eq!(device.uploaded_bytes(), 4);
}
fn identity_acceptance(wrong_identity: bool) -> bool {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    device.wrong_identity = wrong_identity;
    let empty = Frame {
        commands: vec![],
        bytes: vec![],
    };
    device.submit(SubmissionId(44), &empty);
    device.submit(SubmissionId(12), &empty);
    let replies = device.poll();
    replies.len() == 2
        && replies
            .iter()
            .all(|r| r.generation == 1 && matches!(r.body, ReplyBody::Committed))
        && replies.iter().map(|r| r.submission).collect::<Vec<_>>()
            == [SubmissionId(44), SubmissionId(12)]
}
#[test]
fn commit_replies_keep_submission_order_and_identity() {
    assert!(identity_acceptance(false));
}
#[test]
fn seeded_reply_loses_submission_identity() {
    assert!(!identity_acceptance(true));
}
fn generation_acceptance(reuse: bool) -> bool {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    device.reuse_generation = reuse;
    device.simulate_loss();
    device.recover().unwrap();
    device.poll();
    device.submit(SubmissionId(1), &creation(b"//ok"));
    device
        .poll()
        .iter()
        .any(|r| matches!(&r.body,ReplyBody::Refused(e) if e.reason.contains("stale generation")))
}
#[test]
fn old_handles_are_refused_after_recovery() {
    assert!(generation_acceptance(false));
}
#[test]
fn seeded_device_reuses_ended_generation() {
    assert!(!generation_acceptance(true));
}
#[test]
fn seeded_creation_uses_readback_limit() {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    let frame = Frame {
        commands: vec![Command::CreateTexture(
            Handle::new(0, 1),
            TextureDesc {
                size: Size {
                    width: 16,
                    height: 16,
                },
                format: Format::Rgba16Float,
                usage: TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            },
        )],
        bytes: vec![],
    };
    let limits = wgpu::Limits {
        max_texture_dimension_2d: 32,
        max_buffer_size: 1024,
        ..Default::default()
    };
    assert!(device.check_limits(&frame, &limits).is_ok());
    device.limit_create_by_readback = true;
    assert!(!device.check_limits(&frame, &limits).is_ok());
}
#[test]
fn timestamp_conversion_handles_period_order_and_invalid_inputs() {
    type Convert = fn(u64, u64, f32) -> Option<u64>;
    let check = |f: Convert| -> Result<(), String> {
        if f(100, 100, 1.0) != Some(0) {
            return Err("equal ticks must yield 0 ns".into());
        }
        if f(0, u64::MAX, 1.0) != Some(u64::MAX) {
            return Err(format!(
                "unit period u64::MAX gave {:?}",
                f(0, u64::MAX, 1.0)
            ));
        }
        if f(100, 200, 41.666_668) != Some(4_167) {
            return Err(format!("scaled ticks gave {:?}", f(100, 200, 41.666_668)));
        }
        if f(200, 100, 1.0).is_some() {
            return Err("inverted ticks must yield None".into());
        }
        if f(0, 1 << 63, 2.0).is_some() || f(0, u64::MAX, 2.0).is_some() {
            return Err("overflowing ticks must yield None".into());
        }
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            if f(10, 20, bad).is_some() {
                return Err(format!("invalid period {bad} must yield None"));
            }
        }
        Ok(())
    };
    check(execute::ticks_to_nanos).unwrap();
    let seeded_saturating: Convert = |start, end, period| {
        if !period.is_finite() || period <= 0.0 {
            return None;
        }
        if period == 1.0 {
            return Some(end.saturating_sub(start));
        }
        let rounded = ((end.saturating_sub(start) as f64) * f64::from(period)).round();
        (rounded.is_finite() && rounded < 18_446_744_073_709_551_616.0).then_some(rounded as u64)
    };
    assert!(
        check(seeded_saturating)
            .expect_err("inverted tick seed not refused")
            .contains("inverted ticks")
    );
    let seeded_overflow_le: Convert = |start, end, period| {
        if !period.is_finite() || period <= 0.0 {
            return None;
        }
        let delta = end.checked_sub(start)?;
        if period == 1.0 {
            return Some(delta);
        }
        let nanos = (delta as f64) * f64::from(period);
        (nanos.is_finite() && nanos <= u64::MAX as f64).then_some(nanos.round() as u64)
    };
    assert!(
        check(seeded_overflow_le)
            .expect_err("2^64 overflow seed not refused")
            .contains("overflowing ticks")
    );
    let seeded_unscaled: Convert = |start, end, _| end.checked_sub(start);
    assert!(
        check(seeded_unscaled)
            .expect_err("unscaled tick seed not refused")
            .contains("scaled ticks")
    );
}
#[test]
fn seeded_capability_gate_grants_unsupported_work() {
    for cap in [
        Capability::MultiDrawIndirect,
        Capability::FramebufferFetch,
        Capability::TimestampQueries,
        Capability::IndirectFirstInstance,
        Capability::MultiDrawIndirectCount,
        Capability::ShaderF16,
        Capability::TextureCompressionAstc,
        Capability::TextureCompressionBc,
        Capability::TextureCompressionEtc2,
    ] {
        let requested = Capabilities(1 << cap as u32);
        let accepts = |r: Result<wgpu::Features, String>| matches!(r,Err(reason) if reason.contains(&format!("{cap:?}")));
        assert!(accepts(convert::features_inner(
            requested,
            wgpu::Features::empty(),
            false
        )));
        assert!(!accepts(convert::features_inner(
            requested,
            wgpu::Features::empty(),
            true
        )));
    }
    assert_eq!(
        convert::features_inner(
            Capabilities::BASE_INSTANCE | Capabilities::TRANSIENT_ATTACHMENTS,
            wgpu::Features::empty(),
            false
        ),
        Ok(wgpu::Features::empty())
    );
    assert!(
        convert::features_inner(
            Capabilities::SAMPLE_COUNT_TWO,
            wgpu::Features::empty(),
            false
        )
        .is_err()
    );
}
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn window_present_requires_texture_binding_before_commit() {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    let offscreen = SurfaceId(0);
    let windowed = SurfaceId(1);
    let size = Size {
        width: 256,
        height: 256,
    };
    device.attach(offscreen, Handle::new(0, 1), size).unwrap();
    device.attach(windowed, Handle::new(0, 1), size).unwrap();
    device.test_windows.insert(windowed);

    // The acceptance fixture omits TEXTURE_BINDING: shared validate accepts it,
    // while windowed check_limits must refuse before commit or fault.
    let fixture = exact_gpu_web_fixture::scene_at(1, windowed, size, 0);
    assert!(validate(&fixture, &device.table).is_ok());
    let present_index = (fixture.commands.len() - 1) as u32;
    let err = device
        .check_limits(&fixture, &device.raw.limits())
        .unwrap_err();
    assert_eq!(err.command_index, present_index);
    assert!(err.reason.contains("TEXTURE_BINDING"), "{err:?}");
    assert!(err.reason.contains("fix:"), "{err:?}");

    device.submit(SubmissionId(1), &fixture);
    let replies = device.poll();
    assert_eq!(replies.len(), 1);
    assert!(matches!(
        &replies[0].body,
        ReplyBody::Refused(r)
            if r.command_index == present_index && r.reason.contains("TEXTURE_BINDING")
    ));
    assert_eq!(device.presented(), None);
    assert!(device.resources.textures.is_empty());

    // Offscreen surface without a window still accepts RENDER_ATTACHMENT-only textures.
    let no_binding = Handle::new(0, 1);
    let offscreen_frame = Frame {
        commands: vec![
            Command::CreateTexture(
                no_binding,
                TextureDesc {
                    size,
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::Present {
                target: PresentTarget::Surface {
                    surface: offscreen,
                    texture: no_binding,
                },
            },
        ],
        bytes: vec![],
    };
    device.submit(SubmissionId(2), &offscreen_frame);
    let replies = device.poll();
    assert!(
        replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
    assert!(
        replies
            .iter()
            .all(|r| !matches!(r.body, ReplyBody::Refused(_) | ReplyBody::Fault { .. }))
    );

    // Presenting that previously-committed RENDER_ATTACHMENT-only texture to a windowed
    // surface must also be refused before commit.
    let present_existing = Frame {
        commands: vec![Command::Present {
            target: PresentTarget::Surface {
                surface: windowed,
                texture: no_binding,
            },
        }],
        bytes: vec![],
    };
    device.submit(SubmissionId(3), &present_existing);
    let replies = device.poll();
    assert_eq!(replies.len(), 1);
    assert!(matches!(
        &replies[0].body,
        ReplyBody::Refused(r)
            if r.command_index == 0 && r.reason.contains("TEXTURE_BINDING")
    ));

    // A texture declaring TEXTURE_BINDING is accepted on a windowed surface.
    let with_binding = Handle::new(1, 1);
    let window_ok = Frame {
        commands: vec![
            Command::CreateTexture(
                with_binding,
                TextureDesc {
                    size,
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::Present {
                target: PresentTarget::Surface {
                    surface: windowed,
                    texture: with_binding,
                },
            },
        ],
        bytes: vec![],
    };
    device.submit(SubmissionId(4), &window_ok);
    let replies = device.poll();
    assert!(
        replies
            .iter()
            .any(|r| matches!(r.body, ReplyBody::Committed))
    );
    assert!(
        replies
            .iter()
            .all(|r| !matches!(r.body, ReplyBody::Refused(_) | ReplyBody::Fault { .. }))
    );
}
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn zero_size_buffer_binding_is_refused_before_commit() {
    let mut device = pollster::block_on(WgpuDevice::new(Capabilities::default())).unwrap();
    let buffer = Handle::new(0, 1);
    let layout = Handle::new(0, 1);
    let group = Handle::new(0, 1);
    for (submission, offset) in [(1, 0), (2, 1024)] {
        let frame = Frame {
            commands: vec![
                Command::CreateBuffer(
                    buffer,
                    BufferDesc {
                        size: 1024,
                        usage: BufferUsage::UNIFORM | BufferUsage::STORAGE,
                    },
                ),
                Command::CreateBindGroupLayout(
                    layout,
                    vec![BindingLayout {
                        binding: 0,
                        visibility: Stages::Fragment,
                        kind: BindingKind::Uniform,
                    }],
                ),
                Command::CreateBindGroup(
                    group,
                    layout,
                    vec![Binding {
                        binding: 0,
                        resource: BindingResource::Buffer(buffer, offset, 0),
                    }],
                ),
            ],
            bytes: vec![],
        };
        device.submit(SubmissionId(submission), &frame);
        let replies = device.poll();
        assert_eq!(replies.len(), 1);
        assert!(matches!(
            &replies[0].body,
            ReplyBody::Refused(r)
                if r.command_index == 2 && r.reason.contains("empty binding")
        ));
        assert!(device.resources.buffers.is_empty());
    }
}

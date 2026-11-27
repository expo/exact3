use super::*;

fn check(
    frame: &Frame,
    table: &ResourceTable,
    reflection: Option<&ShaderReflection>,
    skip_bounds: bool,
) -> Result<ResourceChanges, Refusal> {
    let empty = Map::new();
    let mut checks = Checks::new(frame, &empty, |key| reflection.filter(|r| r.key == key));
    checks.skip_bounds = skip_bounds;
    if table
        .capabilities
        .contains(Capabilities::TRANSIENT_ATTACHMENTS)
    {
        for (i, command) in frame.commands.iter().enumerate() {
            match command {
                Command::CreateTexture(_, d) => texture_descriptor(d, 1),
                Command::CreateMipTexture(_, d, n) => texture_descriptor(d, *n),
                _ => Ok(()),
            }
            .map_err(|reason| Refusal {
                command_index: i as u32,
                reason,
            })?;
        }
    }
    validate_native(frame, table, |command, view| checks.command(command, view))
}

fn refusal(frame: &Frame, table: &ResourceTable, index: u32, reason: &str) {
    refusal_with(frame, table, None, index, reason);
}

fn refusal_with(
    frame: &Frame,
    table: &ResourceTable,
    reflection: Option<&ShaderReflection>,
    index: u32,
    reason: &str,
) {
    let error = check(frame, table, reflection, false).unwrap_err();
    assert_eq!(error.command_index, index, "{error:?}");
    assert!(error.reason.starts_with(reason), "{error:?}");
}

fn color_texture(usage: TextureUsage) -> TextureDesc {
    TextureDesc {
        size: Size {
            width: 4,
            height: 4,
        },
        format: Format::Rgba8Unorm,
        usage,
        samples: SampleCount::One,
        layers: 0,
    }
}

fn color_pass() -> PassDesc {
    PassDesc {
        pass: 0,
        colors: vec![ColorAttachment {
            view: Handle::new(0, 1),
            resolve: None,
            load: ColorLoad::Clear([Scalar(0); 4]),
            store: Store::Discard,
        }],
        depth: None,
        reads: vec![],
    }
}

fn pipeline_desc() -> PipelineDesc {
    PipelineDesc {
        layout: Handle::new(0, 1),
        shader: Handle::new(0, 1),
        vertex_entry: ByteRange {
            offset: 0,
            length: 2,
        },
        fragment_entry: Some(ByteRange {
            offset: 2,
            length: 2,
        }),
        vertices: vec![],
        targets: vec![ColorTarget {
            format: Format::Rgba8Unorm,
            blend: None,
            write_mask: 15,
        }],
        depth: None,
        topology: Topology::TriangleList,
        strip_index: None,
        samples: SampleCount::One,
        cull: Cull::None,
        front: FrontFace::Ccw,
    }
}

#[cfg(debug_assertions)]
#[test]
fn stable_draw_state_checks_once_per_pass() {
    check_draw_work(false);
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "repeated draw work")]
fn seeded_uncached_draw_validation_exceeds_bound() {
    check_draw_work(true);
}

#[cfg(debug_assertions)]
fn check_draw_work(recheck: bool) {
    for draws in [4, 32, 2000] {
        let mut frame = exact_gpu_ring_fixture::case(1, 15, 0);
        frame
            .commands
            .extend(exact_gpu_ring_fixture::case(1, 16, draws).commands);
        let table = ResourceTable::new(1, Capabilities::default());
        let objects = Map::new();
        let mut checks = Checks::new(&frame, &objects, |_| None);
        let start = std::time::Instant::now();
        validate_native(&frame, &table, |c, view| {
            if recheck && matches!(c, Command::Draw(..)) {
                checks.draw_state_checked = false;
                checks.draw_bounds_checked = None;
            }
            checks.command(c, view)
        })
        .unwrap();
        eprintln!(
            "{draws} draws: {:?}, {:?}",
            checks.draw_checks,
            start.elapsed()
        );
        assert_eq!(checks.draw_checks, [1, 1], "repeated draw work");
    }
}

#[test]
fn seeded_transient_texture_descriptor_and_pass_uses() {
    use Command::*;
    let usage = TextureUsage::RENDER_ATTACHMENT | TextureUsage::TRANSIENT;
    let transient = color_texture(usage);
    let create = |d| CreateTexture(Handle::new(0, 1), d);
    let mut frame = Frame {
        commands: vec![create(transient.clone())],
        bytes: vec![],
    };
    let table = ResourceTable::new(1, Capabilities::TRANSIENT_ATTACHMENTS);
    refusal(
        &frame,
        &ResourceTable::new(1, Capabilities(0)),
        0,
        "ungranted TransientAttachments",
    );
    for extra in [
        TextureUsage::COPY_SRC,
        TextureUsage::COPY_DST,
        TextureUsage::TEXTURE_BINDING,
    ] {
        frame.commands[0] = create(color_texture(usage | extra));
        refusal(&frame, &table, 0, "transient texture descriptor");
    }
    frame.commands[0] = create(color_texture(TextureUsage::TRANSIENT));
    refusal(&frame, &table, 0, "transient texture descriptor");
    frame.commands[0] = create(TextureDesc {
        layers: 1,
        ..transient.clone()
    });
    refusal(&frame, &table, 0, "transient texture descriptor");
    frame.commands[0] = CreateMipTexture(Handle::new(0, 1), transient.clone(), 2);
    refusal(&frame, &table, 0, "transient texture descriptor");
    frame.commands[0] = create(transient.clone());
    frame.commands.extend([
        CreateTextureView(Handle::new(0, 1), Handle::new(0, 1)),
        BeginRenderPass(color_pass()),
        EndRenderPass,
    ]);
    assert!(check(&frame, &table, None, false).is_ok());
    let mut table = table;
    table.attach(SurfaceId(0));
    frame.commands.push(Present {
        target: PresentTarget::Surface {
            surface: SurfaceId(0),
            texture: Handle::new(0, 1),
        },
    });
    refusal(&frame, &table, 4, "transient present texture");
    frame.commands.pop();
    for (load, store) in [
        (ColorLoad::Load, Store::Discard),
        (ColorLoad::Clear([Scalar(0); 4]), Store::Store),
    ] {
        let mut pass = color_pass();
        pass.colors[0].load = load;
        pass.colors[0].store = store;
        frame.commands[2] = BeginRenderPass(pass);
        refusal(&frame, &table, 2, "transient color attachment");
    }

    frame.commands[0] = create(TextureDesc {
        format: Format::Depth32Float,
        ..transient
    });
    let mut pass = color_pass();
    pass.colors.clear();
    pass.depth = Some(DepthAttachment {
        view: Handle::new(0, 1),
        load: DepthLoad::Clear(Scalar(0)),
        store: Store::Discard,
    });
    frame.commands[2] = BeginRenderPass(pass.clone());
    assert!(check(&frame, &table, None, false).is_ok());
    for (load, store) in [
        (DepthLoad::Load, Store::Discard),
        (DepthLoad::Clear(Scalar(0)), Store::Store),
    ] {
        let depth = pass.depth.as_mut().unwrap();
        depth.load = load;
        depth.store = store;
        frame.commands[2] = BeginRenderPass(pass.clone());
        refusal(&frame, &table, 2, "transient depth attachment");
    }
}

#[test]
fn seeded_transient_resolve_target() {
    use Command::*;
    let attachment = TextureUsage::RENDER_ATTACHMENT;
    let transient = attachment | TextureUsage::TRANSIENT;
    let source = TextureDesc {
        samples: SampleCount::Four,
        ..color_texture(transient)
    };
    let mut pass = color_pass();
    pass.colors[0].resolve = Some(Handle::new(1, 1));
    let mut frame = Frame {
        commands: vec![
            CreateTexture(Handle::new(0, 1), source),
            CreateTextureView(Handle::new(0, 1), Handle::new(0, 1)),
            CreateTexture(Handle::new(1, 1), color_texture(attachment)),
            CreateTextureView(Handle::new(1, 1), Handle::new(1, 1)),
            BeginRenderPass(pass),
            EndRenderPass,
        ],
        bytes: vec![],
    };
    let table = ResourceTable::new(1, Capabilities::TRANSIENT_ATTACHMENTS);
    assert!(check(&frame, &table, None, false).is_ok());
    frame.commands[2] = CreateTexture(Handle::new(1, 1), color_texture(transient));
    refusal(&frame, &table, 4, "transient resolve target");
}

#[test]
fn seeded_direct_draw_ranges_exceed_bound_slices() {
    use Command::*;
    let mut desc = pipeline_desc();
    for step in [VertexStep::Vertex, VertexStep::Instance] {
        desc.vertices.push(VertexLayout {
            stride: 16,
            step,
            attributes: vec![VertexAttribute {
                format: VertexFormat::Float32x2,
                offset: 4,
                location: desc.vertices.len() as u32,
            }],
        });
    }
    let mut frame = Frame {
        commands: vec![
            CreateShaderModule(desc.shader, desc.vertex_entry, Capabilities(0)),
            CreatePipelineLayout(desc.layout, vec![]),
            CreateRenderPipeline(Handle::new(0, 1), desc),
            CreateTexture(
                Handle::new(0, 1),
                color_texture(TextureUsage::RENDER_ATTACHMENT),
            ),
            CreateTextureView(Handle::new(0, 1), Handle::new(0, 1)),
            CreateBuffer(
                Handle::new(0, 1),
                BufferDesc {
                    size: 64,
                    usage: BufferUsage::VERTEX | BufferUsage::INDEX,
                },
            ),
            BeginRenderPass(color_pass()),
            SetPipeline(Handle::new(0, 1)),
            SetVertexBuffer(0, Handle::new(0, 1), 0, 28),
            SetVertexBuffer(1, Handle::new(0, 1), 4, 28),
            SetIndexBuffer(Handle::new(0, 1), IndexFormat::Uint16, 8, 4),
            Draw(Span { start: 0, end: 2 }, Span { start: 0, end: 2 }),
            EndRenderPass,
        ],
        bytes: b"vsfs".to_vec(),
    };
    let table = ResourceTable::new(1, Capabilities(0));
    assert!(check(&frame, &table, None, false).is_ok());
    let CreateRenderPipeline(_, desc) = &mut frame.commands[2] else {
        unreachable!()
    };
    desc.targets[0].format = Format::Bgra8Unorm;
    refusal(&frame, &table, 11, "pipeline attachment mismatch");
    let CreateRenderPipeline(_, desc) = &mut frame.commands[2] else {
        unreachable!()
    };
    desc.targets[0].format = Format::Rgba8Unorm;
    for (indexed, vertices, instances, reason) in [
        (false, 3, 2, "draw vertex buffer bounds"),
        (false, 2, 3, "draw instance buffer bounds"),
        (true, u32::MAX, 2, "draw index buffer bounds"),
        (true, 2, 3, "draw instance buffer bounds"),
    ] {
        let a = Span {
            start: 0,
            end: vertices,
        };
        let b = Span {
            start: 0,
            end: instances,
        };
        frame.commands[11] = if indexed {
            DrawIndexed(a, 0, b)
        } else {
            Draw(a, b)
        };
        refusal(&frame, &table, 11, reason);
        assert!(check(&frame, &table, None, true).is_ok());
    }
    frame.commands[11] = DrawIndexed(Span { start: 0, end: 2 }, -1, Span { start: 0, end: 2 });
    assert!(check(&frame, &table, None, false).is_ok());
    frame.commands[11] = Draw(
        Span {
            start: u32::MAX,
            end: u32::MAX,
        },
        Span {
            start: 0,
            end: u32::MAX,
        },
    );
    assert!(check(&frame, &table, None, false).is_ok());

    let CreateRenderPipeline(_, desc) = &mut frame.commands[2] else {
        unreachable!()
    };
    desc.vertices[0].stride = u64::MAX;
    frame.commands[11] = Draw(Span { start: 0, end: 2 }, Span { start: 0, end: 1 });
    refusal(&frame, &table, 11, "draw vertex buffer bounds");
    let CreateRenderPipeline(_, desc) = &mut frame.commands[2] else {
        unreachable!()
    };
    desc.vertices[0].stride = 0;
    assert!(check(&frame, &table, None, false).is_ok());
    frame.commands[8] = SetVertexBuffer(0, Handle::new(0, 1), 0, 8);
    refusal(&frame, &table, 11, "draw vertex buffer bounds");
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn seeded_baked_shader_registration_and_pipeline_reflection() {
    use Command::*;
    let key = ShaderKey([0x5a; 32]);
    let mut desc = pipeline_desc();
    desc.vertices.push(VertexLayout {
        stride: 4,
        step: VertexStep::Vertex,
        attributes: vec![VertexAttribute {
            format: VertexFormat::Float32,
            offset: 0,
            location: 0,
        }],
    });
    let group = Handle::new(0, 1);
    let module = CreateBakedShaderModule(desc.shader, key, Capabilities::FRAMEBUFFER_FETCH);
    let mut frame = Frame {
        commands: vec![module],
        bytes: b"vsfs".to_vec(),
    };
    let table = ResourceTable::new(1, Capabilities::FRAMEBUFFER_FETCH);
    refusal(
        &frame,
        &table,
        0,
        "unknown baked shader key; fix: register_shaders before creating module",
    );
    let reflection = ShaderReflection {
        key,
        entries: vec![
            ShaderEntryReflection {
                name: "vs".into(),
                stage: Stages::Vertex,
                bindings: vec![ShaderBindingReflection {
                    group: 0,
                    binding: 1,
                    visibility: Stages::Vertex,
                    kind: BindingKind::Uniform,
                    min_binding_size: 16,
                }],
                vertex_inputs: vec![0],
            },
            ShaderEntryReflection {
                name: "fs".into(),
                stage: Stages::VertexFragment,
                bindings: vec![],
                vertex_inputs: vec![],
            },
        ],
    };
    assert!(check(&frame, &table, Some(&reflection), false).is_ok());
    let denied = ResourceTable::new(1, Capabilities(0));
    refusal_with(
        &frame,
        &denied,
        Some(&reflection),
        0,
        "ungranted shader capability",
    );

    let binding = BindingLayout {
        binding: 1,
        visibility: Stages::VertexFragment,
        kind: BindingKind::Uniform,
    };
    let pipeline = Handle::new(0, 1);
    frame.commands.extend([
        CreateBindGroupLayout(group, vec![binding.clone()]),
        CreatePipelineLayout(desc.layout, vec![group]),
        CreateRenderPipeline(pipeline, desc.clone()),
    ]);
    for bad in [
        BindingLayout {
            binding: 2,
            ..binding.clone()
        },
        BindingLayout {
            visibility: Stages::Fragment,
            ..binding.clone()
        },
        BindingLayout {
            kind: BindingKind::StorageRead,
            ..binding.clone()
        },
    ] {
        frame.commands[1] = CreateBindGroupLayout(group, vec![bad]);
        refusal_with(&frame, &table, Some(&reflection), 3, "baked shader binding");
    }
    frame.commands[1] = CreateBindGroupLayout(group, vec![binding]);
    let mut bad = desc.clone();
    bad.vertices.clear();
    frame.commands[3] = CreateRenderPipeline(pipeline, bad);
    refusal_with(
        &frame,
        &table,
        Some(&reflection),
        3,
        "baked shader vertex input",
    );
    let mut bad = desc.clone();
    bad.vertex_entry = ByteRange {
        offset: 0,
        length: 4,
    };
    frame.commands[3] = CreateRenderPipeline(pipeline, bad);
    refusal_with(
        &frame,
        &table,
        Some(&reflection),
        3,
        "baked shader vertex entry",
    );
    let mut bad = desc.clone();
    bad.fragment_entry = Some(desc.vertex_entry);
    frame.commands[3] = CreateRenderPipeline(pipeline, bad);
    refusal_with(
        &frame,
        &table,
        Some(&reflection),
        3,
        "baked shader fragment entry",
    );

    frame.commands[3] = CreateRenderPipeline(pipeline, desc.clone());
    assert!(check(&frame, &table, Some(&reflection), false).is_ok());
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn seeded_two_sample_texture_and_pipeline_require_grant() {
    use Command::*;
    let usage = TextureUsage::RENDER_ATTACHMENT;
    let texture = Handle::new(0, 1);
    let source = TextureDesc {
        samples: SampleCount::Two,
        ..color_texture(usage)
    };
    let mut pass = color_pass();
    pass.colors[0].resolve = Some(Handle::new(1, 1));
    let no_grant = ResourceTable::new(1, Capabilities(0));
    let grant = ResourceTable::new(1, Capabilities::SAMPLE_COUNT_TWO);
    for create in [
        CreateTexture(texture, source.clone()),
        CreateMipTexture(texture, source, 1),
    ] {
        let frame = Frame {
            commands: vec![
                create,
                CreateTextureView(Handle::new(0, 1), texture),
                CreateTexture(Handle::new(1, 1), color_texture(usage)),
                CreateTextureView(Handle::new(1, 1), Handle::new(1, 1)),
                BeginRenderPass(pass.clone()),
                EndRenderPass,
            ],
            bytes: vec![],
        };
        refusal(&frame, &no_grant, 0, "ungranted SampleCountTwo");
        assert!(check(&frame, &grant, None, false).is_ok());
    }
    let desc = PipelineDesc {
        samples: SampleCount::Two,
        ..pipeline_desc()
    };
    let frame = Frame {
        commands: vec![
            CreateShaderModule(desc.shader, desc.vertex_entry, Capabilities(0)),
            CreatePipelineLayout(desc.layout, vec![]),
            CreateRenderPipeline(Handle::new(0, 1), desc),
        ],
        bytes: b"vsfs".to_vec(),
    };
    refusal(&frame, &no_grant, 2, "ungranted SampleCountTwo");
    assert!(check(&frame, &grant, None, false).is_ok());
}

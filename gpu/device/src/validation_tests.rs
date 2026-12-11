use super::*;

#[test]
#[cfg(debug_assertions)]
fn mip_levels_and_each_write_are_bounded() {
    let texture = Handle::new(0, 1);
    let mut frame = Frame {
        commands: vec![
            Command::CreateMipTexture(
                texture,
                TextureDesc {
                    size: Size {
                        width: 8,
                        height: 8,
                    },
                    format: Format::Rgba8UnormSrgb,
                    usage: TextureUsage::COPY_DST | TextureUsage::TEXTURE_BINDING,
                    samples: SampleCount::One,
                    layers: 2,
                },
                4,
            ),
            Command::WriteTextureMip(
                texture,
                Rect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                },
                ByteRange {
                    offset: 0,
                    length: 16,
                },
                8,
                1,
                2,
            ),
        ],
        bytes: vec![128; 16],
    };
    let table = ResourceTable::new(1, Capabilities::default());
    assert!(validate(&frame, &table).is_ok());
    for (mip, width, layer) in [(4, 1, 0), (2, 3, 0), (2, 2, 2)] {
        frame.commands[1] = Command::WriteTextureMip(
            texture,
            Rect {
                x: 0,
                y: 0,
                width,
                height: 1,
            },
            ByteRange {
                offset: 0,
                length: 16,
            },
            16,
            layer,
            mip,
        );
        assert!(validate(&frame, &table).is_err());
    }
}
fn retained(n: u32) -> ResourceTable {
    let mut table = ResourceTable::new(1, Capabilities::default());
    let frame = Frame {
        commands: (0..n)
            .map(|i| {
                Command::CreateBuffer(
                    Handle::new(i, 1),
                    BufferDesc {
                        size: 4,
                        usage: BufferUsage::COPY_DST,
                    },
                )
            })
            .collect(),
        bytes: vec![],
    };
    table.commit(validate(&frame, &table).unwrap());
    table
}
/// Work is counted in development builds only.
#[cfg(debug_assertions)]
fn work(clone_retained: bool) -> bool {
    let mut accepted = true;
    for n in [100, 6400] {
        let mut table = retained(n);
        for retired in [false, true] {
            if retired {
                let frame = Frame {
                    commands: (1..n)
                        .map(|i| Command::Destroy(Kind::Buffer, Handle::new(i, 1)))
                        .collect(),
                    bytes: vec![],
                };
                table.commit(validate(&frame, &table).unwrap());
            }
            for write in [false, true] {
                let frame = Frame {
                    commands: if write {
                        vec![Command::WriteBuffer {
                            buffer: Handle::new(0, 1),
                            offset: 0,
                            bytes: ByteRange {
                                offset: 0,
                                length: 4,
                            },
                        }]
                    } else {
                        vec![]
                    },
                    bytes: vec![0; 4],
                };
                let start = std::time::Instant::now();
                let delta = validate_inner(&frame, &table, clone_retained, false).unwrap();
                let count = delta.entries_visited();
                let bound = u64::from(write);
                eprintln!(
                    "TABLE n={n} retired={retired} write={write} visited={count} bound={bound} elapsed={:?}",
                    start.elapsed()
                );
                accepted &= count <= bound;
                table.commit(delta);
            }
        }
    }
    accepted
}
#[cfg(debug_assertions)]
#[test]
fn validation_work_follows_commands() {
    assert!(work(false));
}
#[cfg(debug_assertions)]
#[test]
fn seeded_validator_clones_retained_table() {
    assert!(!work(true));
}
#[test]
fn seeded_validator_skips_buffer_bounds() {
    let table = retained(1);
    let frame = Frame {
        commands: vec![Command::WriteBuffer {
            buffer: Handle::new(0, 1),
            offset: 4,
            bytes: ByteRange {
                offset: 0,
                length: 4,
            },
        }],
        bytes: vec![0; 4],
    };
    let accepts = |result: Result<ResourceChanges, Refusal>| matches!(result, Err(e) if e.command_index==0 && e.reason.contains("bounds"));
    assert!(accepts(validate_inner(&frame, &table, false, false)));
    assert!(!accepts(validate_inner(&frame, &table, false, true)));
}
/// A frame with a two-layer 4 by 4 array and a plain texture, then `rest`.
fn layered(rest: Vec<Command>) -> Frame {
    let desc = |layers| TextureDesc {
        size: Size {
            width: 4,
            height: 4,
        },
        format: Format::Rgba8Unorm,
        usage: TextureUsage::COPY_DST | TextureUsage::TEXTURE_BINDING,
        samples: SampleCount::One,
        layers,
    };
    let mut commands = vec![
        Command::CreateTexture(Handle::new(0, 1), desc(2)),
        Command::CreateTexture(Handle::new(1, 1), desc(0)),
        Command::CreateTextureView(Handle::new(0, 1), Handle::new(0, 1)),
        Command::CreateTextureView(Handle::new(1, 1), Handle::new(1, 1)),
    ];
    commands.extend(rest);
    Frame {
        commands,
        bytes: vec![0; 64],
    }
}
fn write(texture: u32, x: u32, width: u32, layer: u32) -> Command {
    let region = Rect {
        x,
        y: 0,
        width,
        height: 1,
    };
    let bytes = ByteRange {
        offset: 0,
        length: width * 4,
    };
    Command::WriteTexture(Handle::new(texture, 1), region, bytes, width * 4, layer)
}
fn bound(view: u32, kind: BindingKind) -> Vec<Command> {
    let entry = BindingLayout {
        binding: 0,
        visibility: Stages::Fragment,
        kind,
    };
    let binding = Binding {
        binding: 0,
        resource: BindingResource::Texture(Handle::new(view, 1)),
    };
    vec![
        Command::CreateBindGroupLayout(Handle::new(0, 1), vec![entry]),
        Command::CreateBindGroup(Handle::new(0, 1), Handle::new(0, 1), vec![binding]),
    ]
}
/// Each hostile layer command, its refusal's command index and code; `None` where it is accepted.
pub(crate) fn layer_cases() -> Vec<(Frame, Option<(u32, &'static str)>)> {
    let array = |layers, usage| {
        let desc = TextureDesc {
            size: Size {
                width: 4,
                height: 4,
            },
            format: Format::Rgba8Unorm,
            usage,
            samples: SampleCount::One,
            layers,
        };
        layered(vec![Command::CreateTexture(Handle::new(2, 1), desc)])
    };
    let sampled = TextureUsage::TEXTURE_BINDING;
    vec![
        (layered(vec![write(0, 0, 4, 1)]), None),
        (
            layered(vec![write(0, 0, 4, 2)]),
            Some((4, "texture write layer")),
        ),
        (
            layered(vec![write(1, 0, 4, 1)]),
            Some((4, "texture write layer")),
        ),
        (
            layered(vec![write(0, 1, 4, 1)]),
            Some((4, "texture write bounds")),
        ),
        (layered(bound(0, BindingKind::TextureArray)), None),
        (
            layered(bound(0, BindingKind::Texture)),
            Some((5, "texture dimension")),
        ),
        (
            layered(bound(1, BindingKind::TextureArray)),
            Some((5, "texture dimension")),
        ),
        (
            array(1, sampled | TextureUsage::RENDER_ATTACHMENT),
            Some((4, "array texture")),
        ),
        (array(1, sampled), None),
    ]
}
fn layers_refused(skip: bool) -> Result<(), String> {
    for (i, (frame, expected)) in layer_cases().into_iter().enumerate() {
        let table = ResourceTable::new(1, Capabilities::default());
        let found = validate_inner(&frame, &table, false, skip)
            .err()
            .map(|r| (r.command_index, r.reason));
        let same = match (&found, expected) {
            (None, None) => true,
            (Some((at, reason)), Some((index, code))) => *at == index && reason.starts_with(code),
            _ => false,
        };
        if !same {
            return Err(format!("case {i}: {found:?}, expected {expected:?}"));
        }
    }
    Ok(())
}
#[test]
fn hostile_layer_commands_are_refused_with_their_codes() {
    layers_refused(false).unwrap();
}
#[test]
fn seeded_validator_skips_layer_bounds() {
    assert!(
        layers_refused(true)
            .unwrap_err()
            .contains("texture write layer")
    );
}

fn refusal(frame: &Frame, table: &ResourceTable, index: u32, reason: &str) {
    let error = validate(frame, table).unwrap_err();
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

#[cfg(debug_assertions)]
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

#[test]
fn portable_texture_write_keeps_the_row_diagnostic() {
    let region = Rect {
        x: 0,
        y: 0,
        width: u32::MAX,
        height: u32::MAX,
    };
    let bytes = ByteRange {
        offset: 0,
        length: 0,
    };
    let texture = Handle::new(0, 1);
    let mut frame = Frame {
        commands: vec![
            Command::CreateTexture(
                texture,
                TextureDesc {
                    size: Size {
                        width: region.width,
                        height: region.height,
                    },
                    format: Format::Rgba16Float,
                    ..color_texture(TextureUsage::COPY_DST)
                },
            ),
            Command::WriteTexture(texture, region.clone(), bytes, u32::MAX, 0),
        ],
        bytes: vec![],
    };
    let table = ResourceTable::new(1, Capabilities(0));
    refusal(
        &frame,
        &table,
        1,
        "texture byte layout; fix: supply complete rows",
    );
    frame.commands[1] = Command::WriteTextureMip(texture, region, bytes, u32::MAX, 0, 0);
    refusal(
        &frame,
        &table,
        1,
        "texture byte layout; fix: supply complete rows",
    );
}

#[test]
fn portable_resolve_keeps_the_four_sample_diagnostic() {
    use Command::*;
    let mut pass = color_pass();
    pass.colors[0].resolve = Some(Handle::new(1, 1));
    let frame = Frame {
        commands: vec![
            CreateTexture(
                Handle::new(0, 1),
                color_texture(TextureUsage::RENDER_ATTACHMENT),
            ),
            CreateTexture(
                Handle::new(1, 1),
                color_texture(TextureUsage::RENDER_ATTACHMENT),
            ),
            CreateTextureView(Handle::new(0, 1), Handle::new(0, 1)),
            CreateTextureView(Handle::new(1, 1), Handle::new(1, 1)),
            BeginRenderPass(pass),
            EndRenderPass,
        ],
        bytes: vec![],
    };
    let error = validate(&frame, &ResourceTable::new(1, Capabilities(0))).unwrap_err();
    assert_eq!(error.command_index, 4);
    assert_eq!(
        error.reason,
        "resolve format, size or samples; fix: resolve four samples into a matching single-sample attachment"
    );
}

#[cfg(debug_assertions)]
#[test]
fn portable_draw_visits_the_same_entries_with_large_retained_tables() {
    use Command::*;
    let desc = PipelineDesc {
        vertices: vec![VertexLayout {
            stride: 4,
            step: VertexStep::Vertex,
            attributes: vec![],
        }],
        ..pipeline_desc()
    };
    for n in [100, 6400] {
        let mut table = retained(n);
        let buffer = Handle::new(n, 1);
        let color = Handle::new(0, 1);
        let pipeline = Handle::new(0, 1);
        let group = Handle::new(0, 1);
        let layout = Handle::new(0, 1);
        let setup = Frame {
            commands: vec![
                CreateBuffer(
                    buffer,
                    BufferDesc {
                        size: 16,
                        usage: BufferUsage::UNIFORM | BufferUsage::VERTEX,
                    },
                ),
                CreateBindGroupLayout(
                    layout,
                    vec![BindingLayout {
                        binding: 0,
                        kind: BindingKind::Uniform,
                        visibility: Stages::Vertex,
                    }],
                ),
                CreateBindGroup(
                    group,
                    layout,
                    vec![Binding {
                        binding: 0,
                        resource: BindingResource::Buffer(buffer, 0, 16),
                    }],
                ),
                CreateShaderModule(desc.shader, desc.vertex_entry, Capabilities(0)),
                CreatePipelineLayout(desc.layout, vec![layout]),
                CreateRenderPipeline(pipeline, desc.clone()),
                CreateTexture(color, color_texture(TextureUsage::RENDER_ATTACHMENT)),
                CreateTextureView(Handle::new(0, 1), color),
            ],
            bytes: b"vsfs".to_vec(),
        };
        table.commit(validate(&setup, &table).unwrap());
        let mut frame = Frame {
            commands: vec![
                BeginRenderPass(color_pass()),
                SetPipeline(pipeline),
                SetBindGroup(0, group),
                SetVertexBuffer(0, buffer, 0, 16),
                EndRenderPass,
            ],
            bytes: vec![],
        };
        let start = std::time::Instant::now();
        let setup_visits = validate(&frame, &table).unwrap().entries_visited();
        frame.commands.insert(
            4,
            Draw(Span { start: 0, end: 1 }, Span { start: 0, end: 1 }),
        );
        let total = validate(&frame, &table).unwrap().entries_visited();
        eprintln!(
            "DRAW retained={n} setup_visits={setup_visits} draw_visits={} elapsed={:?}",
            total - setup_visits,
            start.elapsed()
        );
        let within_law = |count| (setup_visits, count) == (6, 12);
        assert!(within_law(total));
        let copied = validate_inner(&frame, &table, true, false)
            .unwrap()
            .entries_visited();
        assert!(!within_law(copied) && copied >= total + u64::from(n));
        eprintln!("DRAW retained={n} seeded_total={copied} bound={total}");
    }
}

#[test]
fn malformed_blend_constants_are_refused_by_name() {
    let constant = |v: f32| {
        Command::SetBlendConstant(BlendConstant {
            red: Scalar::new(0.5),
            green: Scalar::new(v),
            blue: Scalar::new(0.),
            alpha: Scalar::new(1.),
        })
    };
    let frame = |rest: Vec<Command>| Frame {
        commands: [
            vec![
                Command::CreateTexture(
                    Handle::new(0, 1),
                    color_texture(TextureUsage::RENDER_ATTACHMENT),
                ),
                Command::CreateTextureView(Handle::new(0, 1), Handle::new(0, 1)),
            ],
            rest,
        ]
        .concat(),
        bytes: vec![],
    };
    let table = ResourceTable::new(1, Capabilities::default());
    let pass = |c| {
        vec![
            Command::BeginRenderPass(color_pass()),
            c,
            Command::EndRenderPass,
        ]
    };
    validate(&frame(pass(constant(0.25))), &table).unwrap();
    validate(&frame(pass(constant(1.))), &table).unwrap();
    for bad in [f32::NAN, f32::INFINITY, -0.25, 1.5] {
        refusal(
            &frame(pass(constant(bad))),
            &table,
            3,
            "invalid blend constant",
        );
    }
    refusal(&frame(vec![constant(0.25)]), &table, 2, "pass ordering");
}

#[cfg(debug_assertions)]
#[test]
fn a_draw_reading_an_unset_blend_constant_is_refused() {
    use Command::*;
    let mut desc = pipeline_desc();
    let reads = BlendComponent {
        src: BlendFactor::Constant,
        dst: BlendFactor::OneMinusConstant,
        operation: BlendOp::Add,
    };
    desc.targets[0].blend = Some(BlendState {
        color: reads.clone(),
        alpha: reads,
    });
    let set = SetBlendConstant(BlendConstant {
        red: Scalar::new(0.5),
        green: Scalar::new(0.5),
        blue: Scalar::new(0.5),
        alpha: Scalar::new(0.5),
    });
    let frame = |passes: Vec<Vec<Command>>| Frame {
        commands: [
            vec![
                CreateShaderModule(desc.shader, desc.vertex_entry, Capabilities(0)),
                CreatePipelineLayout(desc.layout, vec![]),
                CreateRenderPipeline(Handle::new(0, 1), desc.clone()),
                CreateTexture(
                    Handle::new(0, 1),
                    color_texture(TextureUsage::RENDER_ATTACHMENT),
                ),
                CreateTextureView(Handle::new(0, 1), Handle::new(0, 1)),
            ],
            passes
                .into_iter()
                .flat_map(|body| {
                    [
                        vec![BeginRenderPass(color_pass())],
                        body,
                        vec![EndRenderPass],
                    ]
                    .concat()
                })
                .collect(),
        ]
        .concat(),
        bytes: b"vsfs".to_vec(),
    };
    let draw = || {
        vec![
            SetPipeline(Handle::new(0, 1)),
            Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
        ]
    };
    let table = ResourceTable::new(1, Capabilities::default());
    validate(&frame(vec![[vec![set.clone()], draw()].concat()]), &table).unwrap();
    refusal(&frame(vec![draw()]), &table, 7, "blend constant unset");
    // A constant set in one pass is not the next pass's.
    let both = vec![[vec![set], draw()].concat(), draw()];
    refusal(&frame(both), &table, 12, "blend constant unset");
}

#[test]
fn malformed_texture_copies_are_refused_by_name() {
    use Command::*;
    let texture = |usage| TextureDesc {
        usage,
        ..color_texture(TextureUsage(0))
    };
    let both = TextureUsage::COPY_SRC | TextureUsage::COPY_DST;
    let region = |x, width| Rect {
        x,
        y: 0,
        width,
        height: 2,
    };
    let copy = |source, region, target, x| CopyTexture {
        source: Handle::new(source, 1),
        region,
        target: Handle::new(target, 1),
        x,
        y: 1,
    };
    let frame = |second: TextureDesc, c: Command| Frame {
        commands: vec![
            CreateTexture(Handle::new(0, 1), texture(both)),
            CreateTexture(Handle::new(1, 1), second),
            c,
        ],
        bytes: vec![],
    };
    let table = ResourceTable::new(1, Capabilities::default());
    validate(&frame(texture(both), copy(0, region(1, 3), 1, 0)), &table).unwrap();
    let refused = |second, c, reason| refusal(&frame(second, c), &table, 2, reason);
    refused(
        texture(TextureUsage::COPY_SRC),
        copy(0, region(0, 2), 1, 0),
        "copy usage",
    );
    refused(
        TextureDesc {
            layers: 2,
            ..texture(both)
        },
        copy(0, region(0, 2), 1, 0),
        "copy usage",
    );
    refused(
        TextureDesc {
            format: Format::Bgra8Unorm,
            ..texture(both)
        },
        copy(0, region(0, 2), 1, 0),
        "copy textures",
    );
    refused(texture(both), copy(0, region(0, 2), 0, 2), "copy textures");
    refused(texture(both), copy(0, region(2, 3), 1, 0), "copy region");
    refused(texture(both), copy(0, region(0, 2), 1, 3), "copy region");
    refused(texture(both), copy(0, region(0, 0), 1, 0), "copy region");
    refused(
        texture(both),
        copy(0, region(0, u32::MAX), 1, 0),
        "copy region",
    );
    // A depth texture copies whole or not at all, after a write that must
    // not run.
    let depth = TextureDesc {
        format: Format::Depth32Float,
        ..texture(both)
    };
    let frame = |c: Command| Frame {
        commands: vec![
            CreateBuffer(
                Handle::new(0, 1),
                BufferDesc {
                    size: 4,
                    usage: BufferUsage::COPY_DST,
                },
            ),
            WriteBuffer {
                buffer: Handle::new(0, 1),
                offset: 0,
                bytes: ByteRange {
                    offset: 0,
                    length: 4,
                },
            },
            CreateTexture(Handle::new(0, 1), depth.clone()),
            CreateTexture(Handle::new(1, 1), depth.clone()),
            c,
        ],
        bytes: vec![7; 4],
    };
    let whole = Rect {
        x: 0,
        y: 0,
        width: 4,
        height: 4,
    };
    let mut entire = copy(0, whole, 1, 0);
    if let CopyTexture { y, .. } = &mut entire {
        *y = 0;
    }
    validate(&frame(entire), &table).unwrap();
    for partial in [copy(0, region(0, 1), 1, 0), copy(0, region(1, 2), 1, 0)] {
        refusal(&frame(partial), &table, 4, "depth copy region");
    }
}
#[test]
fn zero_size_buffer_binding_is_refused() {
    let table = ResourceTable::new(1, Capabilities::default());
    let buffer = Handle::new(0, 1);
    let layout = Handle::new(0, 1);
    let group = Handle::new(0, 1);
    for kind in [BindingKind::Uniform, BindingKind::StorageRead] {
        let make = |offset, size| Frame {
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
                        kind,
                    }],
                ),
                Command::CreateBindGroup(
                    group,
                    layout,
                    vec![Binding {
                        binding: 0,
                        resource: BindingResource::Buffer(buffer, offset, size),
                    }],
                ),
            ],
            bytes: vec![],
        };
        for offset in [0, 1024] {
            let err = validate(&make(offset, 0), &table).unwrap_err();
            assert_eq!(err.command_index, 2);
            assert!(err.reason.contains("empty binding"), "{err:?}");
            assert!(err.reason.contains("fix:"), "{err:?}");
        }
        assert!(validate(&make(0, 16), &table).is_ok());
        assert!(validate(&make(1008, 16), &table).is_ok());
    }
}
#[test]
fn indexed_bind_group_layout_and_pass_reads_validate_large_inputs() {
    let mut table = ResourceTable::new(1, Capabilities::default());
    let n = 4_000u32;
    let buffer = Handle::new(0, 1);
    let layout = Handle::new(0, 1);
    let group = Handle::new(0, 1);
    let layout_entries: Vec<_> = (0..n)
        .map(|binding| BindingLayout {
            binding,
            visibility: Stages::Fragment,
            kind: BindingKind::Uniform,
        })
        .collect();
    let group_entries: Vec<_> = (0..n)
        .rev()
        .map(|binding| Binding {
            binding,
            resource: BindingResource::Buffer(buffer, 0, 16),
        })
        .collect();
    let bind_frame = Frame {
        commands: vec![
            Command::CreateBuffer(
                buffer,
                BufferDesc {
                    size: 64,
                    usage: BufferUsage::UNIFORM,
                },
            ),
            Command::CreateBindGroupLayout(layout, layout_entries),
            Command::CreateBindGroup(group, layout, group_entries),
        ],
        bytes: vec![],
    };
    let changes = validate(&bind_frame, &table).unwrap();
    table.commit(changes);
    let Some(Live::Layout(indexed, _)) = table.live.get(&(Kind::BindGroupLayout as u32, 0)) else {
        panic!("expected indexed layout entry");
    };
    let indexed: &BTreeMap<u32, BindingKind> = indexed;
    assert_eq!(indexed.len(), n as usize);
    assert_eq!(indexed.get(&(n - 1)), Some(&BindingKind::Uniform));

    let mut bad_layout = Frame {
        commands: vec![Command::CreateBindGroupLayout(
            Handle::new(1, 1),
            vec![
                BindingLayout {
                    binding: 3,
                    visibility: Stages::Fragment,
                    kind: BindingKind::Uniform,
                },
                BindingLayout {
                    binding: 3,
                    visibility: Stages::Fragment,
                    kind: BindingKind::Uniform,
                },
            ],
        )],
        bytes: vec![],
    };
    let err = validate(&bad_layout, &table).unwrap_err();
    assert!(err.reason.contains("duplicate binding"), "{err:?}");
    bad_layout.commands = vec![Command::CreateBindGroup(
        Handle::new(1, 1),
        layout,
        (0..n)
            .map(|i| Binding {
                binding: if i == 0 { n } else { i },
                resource: BindingResource::Buffer(buffer, 0, 16),
            })
            .collect(),
    )];
    let err = validate(&bad_layout, &table).unwrap_err();
    assert!(err.reason.contains("unknown binding"), "{err:?}");

    let target = Handle::new(0, 1);
    let sampled = Handle::new(1, 1);
    let filler = Handle::new(2, 1);
    let target_view = Handle::new(0, 1);
    let sampled_view = Handle::new(1, 1);
    let tex_layout = Handle::new(2, 1);
    let tex_group = Handle::new(2, 1);
    let pipe_layout = Handle::new(0, 1);
    let shader = Handle::new(0, 1);
    let pipeline = Handle::new(0, 1);
    let make_tex = |usage| TextureDesc {
        size: Size {
            width: 4,
            height: 4,
        },
        format: Format::Rgba8Unorm,
        usage,
        samples: SampleCount::One,
        layers: 0,
    };
    let mut reads = vec![filler; (n - 1) as usize];
    reads.push(sampled);
    let color = ColorAttachment {
        view: target_view,
        resolve: None,
        load: ColorLoad::Clear([Scalar::new(0.); 4]),
        store: Store::Store,
    };
    let mut commands = vec![
        Command::CreateTexture(target, make_tex(TextureUsage::RENDER_ATTACHMENT)),
        Command::CreateTexture(sampled, make_tex(TextureUsage::TEXTURE_BINDING)),
        Command::CreateTexture(filler, make_tex(TextureUsage::TEXTURE_BINDING)),
        Command::CreateTextureView(target_view, target),
        Command::CreateTextureView(sampled_view, sampled),
        Command::CreateBindGroupLayout(
            tex_layout,
            vec![BindingLayout {
                binding: 0,
                visibility: Stages::Fragment,
                kind: BindingKind::Texture,
            }],
        ),
        Command::CreateBindGroup(
            tex_group,
            tex_layout,
            vec![Binding {
                binding: 0,
                resource: BindingResource::Texture(sampled_view),
            }],
        ),
        Command::CreatePipelineLayout(pipe_layout, vec![tex_layout]),
        Command::CreateShaderModule(
            shader,
            ByteRange {
                offset: 0,
                length: 2,
            },
            Capabilities::default(),
        ),
        Command::CreateRenderPipeline(
            pipeline,
            PipelineDesc {
                layout: pipe_layout,
                shader,
                vertex_entry: ByteRange {
                    offset: 0,
                    length: 2,
                },
                fragment_entry: Some(ByteRange {
                    offset: 0,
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
            },
        ),
        Command::BeginRenderPass(PassDesc {
            colors: vec![color.clone()],
            depth: None,
            reads,
            pass: 0,
        }),
        Command::SetPipeline(pipeline),
        Command::SetBindGroup(0, tex_group),
    ];
    for _ in 0..n {
        commands.push(Command::Draw(
            Span { start: 0, end: 3 },
            Span { start: 0, end: 1 },
        ));
    }
    commands.push(Command::EndRenderPass);
    let mut draw_frame = Frame {
        commands,
        bytes: b"ok".to_vec(),
    };
    assert!(validate(&draw_frame, &table).is_ok());

    // A second pass omitting `sampled` from `reads` must refuse the draw, confirming
    // `pass_reads` is cleared on `EndRenderPass`.
    let bad_draw_index = draw_frame.commands.len() as u32 + 3;
    draw_frame.commands.extend([
        Command::BeginRenderPass(PassDesc {
            colors: vec![color],
            depth: None,
            reads: vec![],
            pass: 1,
        }),
        Command::SetPipeline(pipeline),
        Command::SetBindGroup(0, tex_group),
        Command::Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
        Command::EndRenderPass,
    ]);
    let err = validate(&draw_frame, &table).unwrap_err();
    assert_eq!(err.command_index, bad_draw_index);
    assert!(err.reason.contains("undeclared sampled texture"), "{err:?}");

    // Verify `Validator::draw` consults the indexed `BTreeSet` (`pass_reads`)
    // rather than scanning `pass.reads`.
    let mut table_for_draw = table.clone();
    let setup_only = Frame {
        commands: draw_frame.commands[..10].to_vec(),
        bytes: b"ok".to_vec(),
    };
    table_for_draw.commit(validate(&setup_only, &table_for_draw).unwrap());
    let empty_frame = Frame {
        commands: vec![],
        bytes: vec![],
    };
    let Live::Pipeline(pipe_desc) = table_for_draw
        .live
        .get(&(Kind::RenderPipeline as u32, pipeline.index))
        .unwrap()
        .clone()
    else {
        unreachable!()
    };
    let pass = PassDesc {
        colors: vec![ColorAttachment {
            view: target_view,
            resolve: None,
            load: ColorLoad::Clear([Scalar::new(0.); 4]),
            store: Store::Store,
        }],
        depth: None,
        reads: vec![sampled],
        pass: 0,
    };
    let mut v = Validator {
        table: TableView {
            base: &table_for_draw,
            changes: ResourceChanges {
                generation: 1,
                entries: BTreeMap::new(),
                #[cfg(debug_assertions)]
                visited: std::cell::Cell::new(0),
                #[cfg(debug_assertions)]
                kept: std::cell::Cell::new(0),
            },
            skip_bounds: false,
        },
        frame: &empty_frame,
        pass: Some(&pass),
        pass_extent: None,
        pass_reads: BTreeSet::new(),
        pipeline: Some((pipeline, pipe_desc)),
        groups: BTreeMap::from([(0, tex_group)]),
        vertices: BTreeSet::new(),
        indexed: None,
        constant: false,
        run: [None; 2],
        compute_pass: None,
        compute_reads: BTreeSet::new(),
        compute_writes: BTreeSet::new(),
        compute_pipeline: None,
        compute_groups: BTreeMap::new(),
        stale: None,
    };
    assert!(
        v.draw(false)
            .unwrap_err()
            .contains("undeclared sampled texture")
    );
    v.pass_reads.insert(sampled);
    assert!(v.draw(false).is_ok());
}

#[test]
fn sampler_anisotropy_validation_enforces_range_and_linear_filters() {
    type Check = fn(&SamplerDesc, u8) -> Result<(), String>;
    let verify = |check: Check| -> Result<(), String> {
        let valid_iso = SamplerDesc {
            address: AddressMode::ClampToEdge,
            mag: Filter::Nearest,
            min: Filter::Nearest,
            mipmap: Filter::Nearest,
            compare: None,
        };
        check(&valid_iso, 1)?;
        let valid_aniso = SamplerDesc {
            address: AddressMode::Repeat,
            mag: Filter::Linear,
            min: Filter::Linear,
            mipmap: Filter::Linear,
            compare: None,
        };
        check(&valid_aniso, 2)?;
        check(&valid_aniso, 8)?;
        check(&valid_aniso, 16)?;
        check(
            &SamplerDesc {
                compare: Some(Compare::GreaterEqual),
                ..valid_aniso.clone()
            },
            8,
        )?;
        for bad_aniso in [0u8, 17u8, 255u8] {
            match check(&valid_aniso, bad_aniso) {
                Err(e) if e.contains("sampler anisotropy") => {}
                other => return Err(format!("anisotropy {bad_aniso} gave {other:?}")),
            }
        }
        for bad_filter in [
            SamplerDesc {
                min: Filter::Nearest,
                ..valid_aniso.clone()
            },
            SamplerDesc {
                mag: Filter::Nearest,
                ..valid_aniso.clone()
            },
            SamplerDesc {
                mipmap: Filter::Nearest,
                ..valid_aniso.clone()
            },
            SamplerDesc {
                min: Filter::Nearest,
                compare: Some(Compare::GreaterEqual),
                ..valid_aniso.clone()
            },
        ] {
            for aniso in [2u8, 8u8] {
                match check(&bad_filter, aniso) {
                    Err(e) if e.contains("anisotropic filter") => {}
                    other => return Err(format!("non-linear anisotropic({aniso}) gave {other:?}")),
                }
            }
        }
        Ok(())
    };
    verify(crate::validate::check_sampler).unwrap();

    let linear = SamplerDesc {
        address: AddressMode::Repeat,
        mag: Filter::Linear,
        min: Filter::Linear,
        mipmap: Filter::Linear,
        compare: None,
    };
    let nearest = SamplerDesc {
        address: AddressMode::ClampToEdge,
        mag: Filter::Nearest,
        min: Filter::Nearest,
        mipmap: Filter::Nearest,
        compare: None,
    };
    let table = ResourceTable::new(1, Capabilities::default());

    // Frame-level acceptance: anisotropy == 1 with Nearest, anisotropy == 16 with Linear,
    // comparison + linear anisotropy, plus bind-group & destroy lifecycle.
    let ok_frame = Frame {
        commands: vec![
            Command::CreateAnisotropicSampler(Handle::new(0, 1), linear.clone(), 16),
            Command::CreateAnisotropicSampler(Handle::new(1, 1), nearest.clone(), 1),
            Command::CreateAnisotropicSampler(
                Handle::new(2, 1),
                SamplerDesc {
                    compare: Some(Compare::GreaterEqual),
                    ..linear.clone()
                },
                8,
            ),
            Command::CreateBindGroupLayout(
                Handle::new(0, 1),
                vec![BindingLayout {
                    binding: 0,
                    visibility: Stages::Fragment,
                    kind: BindingKind::Sampler,
                }],
            ),
            Command::CreateBindGroup(
                Handle::new(0, 1),
                Handle::new(0, 1),
                vec![Binding {
                    binding: 0,
                    resource: BindingResource::Sampler(Handle::new(0, 1)),
                }],
            ),
            Command::Destroy(Kind::BindGroup, Handle::new(0, 1)),
            Command::Destroy(Kind::BindGroupLayout, Handle::new(0, 1)),
            Command::Destroy(Kind::Sampler, Handle::new(0, 1)),
            Command::Destroy(Kind::Sampler, Handle::new(1, 1)),
            Command::Destroy(Kind::Sampler, Handle::new(2, 1)),
        ],
        bytes: vec![],
    };
    assert!(validate(&ok_frame, &table).is_ok());

    // Duplicate sampler handle collision between CreateSampler and CreateAnisotropicSampler.
    let dup_frame = Frame {
        commands: vec![
            Command::CreateSampler(Handle::new(0, 1), linear.clone()),
            Command::CreateAnisotropicSampler(Handle::new(0, 1), linear.clone(), 4),
        ],
        bytes: vec![],
    };
    let dup_err = validate(&dup_frame, &table).unwrap_err();
    assert_eq!(dup_err.command_index, 1, "{dup_err:?}");

    // Refused CreateAnisotropicSampler leaves the ResourceTable unchanged (transactionality).
    let bad_frame = Frame {
        commands: vec![Command::CreateAnisotropicSampler(
            Handle::new(0, 1),
            SamplerDesc {
                min: Filter::Nearest,
                ..linear.clone()
            },
            8,
        )],
        bytes: vec![],
    };
    let err = validate(&bad_frame, &table).unwrap_err();
    assert!(err.reason.contains("anisotropic filter"), "{err:?}");
    assert!(validate(&ok_frame, &table).is_ok());

    let seeded_skip_filter: Check = |_, anisotropy| {
        if (1..=16).contains(&anisotropy) {
            Ok(())
        } else {
            Err("sampler anisotropy".into())
        }
    };
    assert!(
        verify(seeded_skip_filter)
            .expect_err("seeded skip-filter must fail")
            .contains("non-linear anisotropic")
    );

    let seeded_skip_bounds: Check = |d, anisotropy| {
        if anisotropy == 1
            || (d.min == Filter::Linear && d.mag == Filter::Linear && d.mipmap == Filter::Linear)
        {
            Ok(())
        } else {
            Err("anisotropic filter".into())
        }
    };
    assert!(
        verify(seeded_skip_bounds)
            .expect_err("seeded skip-bounds must fail")
            .contains("anisotropy 0")
    );
}

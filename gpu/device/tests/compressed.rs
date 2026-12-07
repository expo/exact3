use exact_gpu_device::*;

fn handle<T>(index: u32) -> Handle<T> {
    Handle::new(index, 1)
}

fn check(caps: Capabilities, commands: Vec<Command>, bytes: Vec<u8>) -> Result<(), Refusal> {
    let table = ResourceTable::new(1, caps);
    let frame = Frame { commands, bytes };
    validate(&frame, &table).map(|_| ())
}

fn compressed_desc(format: Format, width: u32, height: u32) -> TextureDesc {
    TextureDesc {
        size: Size { width, height },
        format,
        usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        samples: SampleCount::One,
        layers: 0,
    }
}

#[test]
fn compressed_format_metrics_and_capabilities() {
    for (fmt, block, cap) in [
        (
            Format::Astc4x4Unorm,
            (4, 4),
            Some(Capability::TextureCompressionAstc),
        ),
        (
            Format::Astc4x4UnormSrgb,
            (4, 4),
            Some(Capability::TextureCompressionAstc),
        ),
        (
            Format::Astc8x8Unorm,
            (8, 8),
            Some(Capability::TextureCompressionAstc),
        ),
        (
            Format::Astc8x8UnormSrgb,
            (8, 8),
            Some(Capability::TextureCompressionAstc),
        ),
        (
            Format::Bc7RgbaUnorm,
            (4, 4),
            Some(Capability::TextureCompressionBc),
        ),
        (
            Format::Bc7RgbaUnormSrgb,
            (4, 4),
            Some(Capability::TextureCompressionBc),
        ),
    ] {
        assert!(fmt.is_compressed());
        assert_eq!(fmt.block_size(), block);
        assert_eq!(fmt.bytes_per_block(), 16);
        assert_eq!(fmt.required_capability(), cap);
        assert_eq!(fmt.row_bytes(1), 16);
        assert_eq!(fmt.row_bytes(block.0), 16);
        assert_eq!(fmt.row_bytes(block.0 + 1), 32);
        assert_eq!(fmt.block_rows(1), 1);
        assert_eq!(fmt.block_rows(block.1), 1);
        assert_eq!(fmt.block_rows(block.1 + 1), 2);
    }
    assert!(!Format::Rgba8Unorm.is_compressed());
    assert_eq!(Format::Rgba8Unorm.required_capability(), None);
}

#[test]
fn seeded_compressed_textures_require_matching_capability_and_valid_descriptors() {
    let astc_tex = compressed_desc(Format::Astc4x4UnormSrgb, 16, 16);
    let bc7_tex = compressed_desc(Format::Bc7RgbaUnorm, 16, 16);

    let err = check(
        Capabilities::default(),
        vec![Command::CreateTexture(handle(1), astc_tex.clone())],
        Vec::new(),
    )
    .unwrap_err();
    assert!(
        err.reason
            .contains("ungranted compressed texture capability")
    );

    let err = check(
        Capabilities::TEXTURE_COMPRESSION_ASTC,
        vec![Command::CreateTexture(handle(1), bc7_tex.clone())],
        Vec::new(),
    )
    .unwrap_err();
    assert!(
        err.reason
            .contains("ungranted compressed texture capability")
    );

    check(
        Capabilities::TEXTURE_COMPRESSION_ASTC,
        vec![Command::CreateMipTexture(handle(1), astc_tex.clone(), 5)],
        Vec::new(),
    )
    .unwrap();
    check(
        Capabilities::TEXTURE_COMPRESSION_BC,
        vec![Command::CreateMipTexture(handle(1), bc7_tex.clone(), 5)],
        Vec::new(),
    )
    .unwrap();

    for (fmt, size, caps) in [
        (
            Format::Astc4x4Unorm,
            (6, 4),
            Capabilities::TEXTURE_COMPRESSION_ASTC,
        ),
        (
            Format::Astc8x8Unorm,
            (4, 8),
            Capabilities::TEXTURE_COMPRESSION_ASTC,
        ),
        (
            Format::Bc7RgbaUnorm,
            (8, 6),
            Capabilities::TEXTURE_COMPRESSION_BC,
        ),
    ] {
        let err = check(
            caps,
            vec![Command::CreateTexture(
                handle(1),
                compressed_desc(fmt, size.0, size.1),
            )],
            Vec::new(),
        )
        .unwrap_err();
        assert!(err.reason.contains("compressed texture descriptor"));
    }

    for bad in [
        TextureDesc {
            usage: TextureUsage::RENDER_ATTACHMENT,
            ..astc_tex.clone()
        },
        TextureDesc {
            usage: TextureUsage::TRANSIENT | TextureUsage::TEXTURE_BINDING,
            ..astc_tex.clone()
        },
        TextureDesc {
            samples: SampleCount::Four,
            ..astc_tex.clone()
        },
    ] {
        let err = check(
            Capabilities::TEXTURE_COMPRESSION_ASTC | Capabilities::TRANSIENT_ATTACHMENTS,
            vec![Command::CreateTexture(handle(1), bad)],
            Vec::new(),
        )
        .unwrap_err();
        assert!(
            err.reason.contains("compressed texture descriptor"),
            "unexpected reason: {}",
            err.reason
        );
    }

    let err = check(
        Capabilities::TEXTURE_COMPRESSION_ASTC,
        vec![Command::CreateTexture(
            handle(1),
            TextureDesc {
                usage: TextureUsage::STORAGE_BINDING,
                ..astc_tex
            },
        )],
        Vec::new(),
    )
    .unwrap_err();
    assert!(
        err.reason.contains("storage texture")
            || err.reason.contains("compressed texture descriptor"),
        "unexpected reason: {}",
        err.reason
    );
}

#[test]
fn seeded_compressed_writes_copies_and_disallowed_operations() {
    let caps = Capabilities::TEXTURE_COMPRESSION_ASTC;
    let desc = TextureDesc {
        usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST | TextureUsage::COPY_SRC,
        ..compressed_desc(Format::Astc4x4UnormSrgb, 16, 16)
    };

    let mut bytes = vec![0u8; 256];
    let mip0 = ByteRange {
        offset: 0,
        length: 256,
    };
    bytes.extend_from_slice(&[0u8; 16]);
    let mip3 = ByteRange {
        offset: 256,
        length: 16,
    };
    check(
        caps,
        vec![
            Command::CreateMipTexture(handle(1), desc.clone(), 5),
            Command::WriteTexture(
                handle(1),
                Rect {
                    x: 0,
                    y: 0,
                    width: 16,
                    height: 16,
                },
                mip0,
                64,
                0,
            ),
            Command::WriteTextureMip(
                handle(1),
                Rect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2,
                },
                mip3,
                16,
                0,
                3,
            ),
        ],
        bytes,
    )
    .unwrap();

    let err = check(
        caps,
        vec![
            Command::CreateTexture(handle(1), desc.clone()),
            Command::WriteTexture(
                handle(1),
                Rect {
                    x: 2,
                    y: 0,
                    width: 4,
                    height: 4,
                },
                ByteRange {
                    offset: 0,
                    length: 16,
                },
                16,
                0,
            ),
        ],
        vec![0u8; 16],
    )
    .unwrap_err();
    assert!(err.reason.contains("compressed texture write alignment"));

    check(
        caps,
        vec![
            Command::CreateTexture(handle(1), desc.clone()),
            Command::CreateTexture(handle(2), desc.clone()),
            Command::CopyTexture {
                source: handle(1),
                region: Rect {
                    x: 4,
                    y: 4,
                    width: 8,
                    height: 8,
                },
                target: handle(2),
                x: 0,
                y: 0,
            },
        ],
        Vec::new(),
    )
    .unwrap();

    let err = check(
        caps,
        vec![
            Command::CreateTexture(handle(1), desc.clone()),
            Command::CreateTexture(handle(2), desc.clone()),
            Command::CopyTexture {
                source: handle(1),
                region: Rect {
                    x: 2,
                    y: 0,
                    width: 4,
                    height: 4,
                },
                target: handle(2),
                x: 0,
                y: 0,
            },
        ],
        Vec::new(),
    )
    .unwrap_err();
    assert!(err.reason.contains("compressed copy alignment"));

    let err = check(
        caps,
        vec![
            Command::CreateTexture(handle(1), desc.clone()),
            Command::ReadTexture {
                texture: handle(1),
                into: 1,
            },
        ],
        Vec::new(),
    )
    .unwrap_err();
    assert!(err.reason.contains("readback usage"));

    // Unaligned interior extent write (width=2 on a 16x16 mip 0) refused.
    let err = check(
        caps,
        vec![
            Command::CreateTexture(handle(1), desc.clone()),
            Command::WriteTexture(
                handle(1),
                Rect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 4,
                },
                ByteRange {
                    offset: 0,
                    length: 16,
                },
                16,
                0,
            ),
        ],
        vec![0u8; 16],
    )
    .unwrap_err();
    assert!(err.reason.contains("compressed texture write alignment"));

    // Non-block-aligned edge mip (24x24 ASTC 4x4 mip 2 = 6x6 -> 2x2 blocks = 64 bytes, pitch 32) accepted.
    check(
        caps,
        vec![
            Command::CreateMipTexture(handle(3), compressed_desc(Format::Astc4x4Unorm, 24, 24), 5),
            Command::WriteTextureMip(
                handle(3),
                Rect {
                    x: 0,
                    y: 0,
                    width: 6,
                    height: 6,
                },
                ByteRange {
                    offset: 0,
                    length: 64,
                },
                32,
                0,
                2,
            ),
        ],
        vec![0u8; 64],
    )
    .unwrap();

    // CreateRenderPipeline with compressed color target format refused.
    let mut rp_bytes = Vec::new();
    let wgsl = {
        let s = b"@vertex fn v() -> @builtin(position) vec4f { return vec4f(0.0); } @fragment fn f() -> @location(0) vec4f { return vec4f(1.0); }";
        let offset = rp_bytes.len() as u32;
        rp_bytes.extend_from_slice(s);
        ByteRange {
            offset,
            length: s.len() as u32,
        }
    };
    let ve = {
        let offset = rp_bytes.len() as u32;
        rp_bytes.extend_from_slice(b"v");
        ByteRange { offset, length: 1 }
    };
    let fe = {
        let offset = rp_bytes.len() as u32;
        rp_bytes.extend_from_slice(b"f");
        ByteRange { offset, length: 1 }
    };
    let err = check(
        caps,
        vec![
            Command::CreateShaderModule(handle(10), wgsl, Capabilities::default()),
            Command::CreatePipelineLayout(handle(11), Vec::new()),
            Command::CreateRenderPipeline(
                handle(12),
                PipelineDesc {
                    layout: handle(11),
                    shader: handle(10),
                    vertex_entry: ve,
                    fragment_entry: Some(fe),
                    vertices: Vec::new(),
                    topology: Topology::TriangleList,
                    strip_index: None,
                    cull: Cull::None,
                    front: FrontFace::Ccw,
                    targets: vec![ColorTarget {
                        format: Format::Astc4x4UnormSrgb,
                        blend: None,
                        write_mask: 15,
                    }],
                    depth: None,
                    samples: SampleCount::One,
                },
            ),
        ],
        rp_bytes,
    )
    .unwrap_err();
    assert!(err.reason.contains("invalid color format or mask"));

    let err = check(
        caps,
        vec![
            Command::CreateTexture(handle(1), desc),
            Command::Present {
                target: PresentTarget::SharedTexture(handle(1)),
            },
        ],
        Vec::new(),
    )
    .unwrap_err();
    assert!(err.reason.contains("present format"));
}

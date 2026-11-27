#![cfg(target_os = "macos")]
#[path = "../../wgpu/tests/fixtures/arrays.rs"]
mod arrays;
#[path = "../../wgpu/tests/fixtures/render_modes.rs"]
mod modes;
#[path = "support/present_order.rs"]
mod present_order;
mod support;
use exact_gpu_device::*;
use exact_gpu_web_fixture::scene;
use support::*;
#[test]
fn parity_acceptance_100_instanced_quads() {
    let p = &assert_byte_equal_with_wgpu(&[scene(1)])[0];
    assert_eq!(p.len(), 256 * 256 * 4);
    for (color, count) in [
        ([0, 0, 0, 255], 52736),
        ([255, 0, 0, 255], 9600),
        ([0, 255, 0, 255], 3200),
    ] {
        assert_eq!(p.chunks_exact(4).filter(|x| *x == color).count(), count);
    }
}
#[test]
#[should_panic(expected = "differing bytes for")]
fn seeded_dropped_draw_fails_the_pixel_oracle() {
    parity_with_native_change(&[scene(1)], Capabilities::default(), |frames| {
        let count = frames[0].commands.len();
        frames[0]
            .commands
            .retain(|c| !matches!(c, Command::Draw(..)));
        assert_eq!(count - frames[0].commands.len(), 1, "quad fixture draw");
    });
}

fn repeat_pipeline(frame: &mut Frame) {
    let pipe = frame
        .commands
        .iter()
        .find_map(|c| match c {
            Command::SetPipeline(h) => Some(*h),
            _ => None,
        })
        .unwrap();
    let mut seen = false;
    frame.commands = std::mem::take(&mut frame.commands)
        .into_iter()
        .flat_map(|c| {
            let repeat = matches!(c, Command::Draw(..)) && std::mem::replace(&mut seen, true);
            repeat
                .then_some(Command::SetPipeline(pipe))
                .into_iter()
                .chain([c])
        })
        .collect();
}

fn rebind_scene() -> Frame {
    use Command::*;
    let mut frame = scene(1);
    let (layout, entries) = frame
        .commands
        .iter()
        .find_map(|c| match c {
            CreateBindGroup(_, layout, entries) => Some((*layout, entries.clone())),
            _ => None,
        })
        .unwrap();
    let buffer = Handle::new(90, 1);
    let inactive = Handle::new(90, 1);
    let active = Handle::new(0, 1);
    let mut binding = entries[0].clone();
    binding.resource = BindingResource::Buffer(buffer, 0, 16);
    let begin = frame
        .commands
        .iter()
        .position(|c| matches!(c, BeginRenderPass(_)))
        .unwrap();
    frame.commands.splice(
        begin..begin,
        [
            CreateBuffer(
                buffer,
                BufferDesc {
                    size: 16,
                    usage: BufferUsage::UNIFORM,
                },
            ),
            CreateBindGroup(inactive, layout, vec![binding]),
        ],
    );
    let draw = frame
        .commands
        .iter()
        .position(|c| matches!(c, Draw(..)))
        .unwrap();
    let paint = frame.commands[draw].clone();
    frame.commands.splice(
        draw..draw,
        [
            SetBindGroup(0, inactive),
            paint.clone(),
            SetBindGroup(0, inactive),
            paint,
            SetBindGroup(0, active),
        ],
    );
    repeat_pipeline(&mut frame);
    frame
}

#[test]
fn parity_repeated_bind_then_changed_bind() {
    let pixels = assert_byte_equal_with_wgpu(&[rebind_scene()]);
    assert_eq!(
        pixels[0]
            .chunks_exact(4)
            .filter(|x| *x == [0, 255, 0, 255])
            .count(),
        3200
    );
}

#[test]
#[should_panic(expected = "differing bytes for")]
fn seeded_elided_changed_bind_fails_pixel_oracle() {
    parity_with_native_change(&[rebind_scene()], Capabilities::default(), |frames| {
        let c = frames[0]
            .commands
            .iter_mut()
            .rfind(|c| matches!(c, Command::SetBindGroup(..)))
            .unwrap();
        assert_eq!(*c, Command::SetBindGroup(0, Handle::new(0, 1)));
        *c = Command::SetBindGroup(0, Handle::new(90, 1));
    });
}

fn rebind_slot_scene() -> Frame {
    let mut frame = rebind_scene();
    let at = frame
        .bytes
        .windows(b"@group(0)".len())
        .position(|p| p == b"@group(0)")
        .unwrap();
    frame.bytes[at + b"@group(".len()] = b'1';
    for c in &mut frame.commands {
        match c {
            Command::CreatePipelineLayout(_, groups) => groups.push(groups[0]),
            Command::SetBindGroup(slot, _) => *slot = 1,
            _ => {}
        }
    }
    let final_bind = frame
        .commands
        .iter()
        .rposition(|c| matches!(c, Command::SetBindGroup(..)))
        .unwrap();
    let active = Handle::new(0, 1);
    frame
        .commands
        .insert(final_bind, Command::SetBindGroup(0, active));
    let begin = frame
        .commands
        .iter()
        .position(|c| matches!(c, Command::BeginRenderPass(_)))
        .unwrap();
    frame
        .commands
        .insert(begin + 1, Command::SetBindGroup(0, active));
    frame
}

#[test]
fn parity_rebind_same_handle_in_different_slot() {
    let pixels = assert_byte_equal_with_wgpu(&[rebind_slot_scene()]);
    assert_eq!(
        pixels[0]
            .chunks_exact(4)
            .filter(|p| *p == [0, 255, 0, 255])
            .count(),
        3200
    );
}

#[test]
#[should_panic(expected = "differing bytes for")]
fn seeded_elided_changed_slot_fails_pixel_oracle() {
    parity_with_native_change(&[rebind_slot_scene()], Capabilities::default(), |frames| {
        let c = frames[0]
            .commands
            .iter_mut()
            .rfind(|c| matches!(c, Command::SetBindGroup(..)))
            .unwrap();
        assert_eq!(*c, Command::SetBindGroup(1, Handle::new(0, 1)));
        *c = Command::SetBindGroup(1, Handle::new(90, 1));
    });
}

fn pipeline_change_scene() -> Frame {
    let mut frame = scene(1);
    let begin = frame
        .commands
        .iter()
        .position(|c| matches!(c, Command::BeginRenderPass(_)))
        .unwrap();
    let Command::CreateRenderPipeline(active, mut silent) = frame.commands[begin - 1].clone()
    else {
        unreachable!()
    };
    silent.targets[0].write_mask = 0;
    let silent_id = Handle::new(90, 1);
    frame
        .commands
        .insert(begin, Command::CreateRenderPipeline(silent_id, silent));
    frame.commands[begin + 2] = Command::SetPipeline(silent_id);
    let draw = frame
        .commands
        .iter()
        .position(|c| matches!(c, Command::Draw(..)))
        .unwrap();
    let paint = frame.commands[draw].clone();
    frame.commands.splice(
        draw..draw,
        [
            paint.clone(),
            Command::SetPipeline(silent_id),
            paint,
            Command::SetPipeline(active),
        ],
    );
    frame
}

#[test]
fn parity_repeated_pipeline_then_changed_pipeline() {
    let pixels = assert_byte_equal_with_wgpu(&[pipeline_change_scene()]);
    assert_eq!(
        pixels[0]
            .chunks_exact(4)
            .filter(|p| *p == [0, 255, 0, 255])
            .count(),
        3200
    );
}

#[test]
#[should_panic(expected = "differing bytes for")]
fn seeded_elided_changed_pipeline_fails_pixel_oracle() {
    parity_with_native_change(
        &[pipeline_change_scene()],
        Capabilities::default(),
        |frames| {
            let c = frames[0]
                .commands
                .iter_mut()
                .rfind(|c| matches!(c, Command::SetPipeline(..)))
                .unwrap();
            assert_eq!(*c, Command::SetPipeline(Handle::new(0, 1)));
            *c = Command::SetPipeline(Handle::new(90, 1));
        },
    );
}

#[cfg(debug_assertions)]
#[test]
fn repeated_native_binds_cost_one_pass_state_change() {
    use exact_gpu_metal::MetalDevice;
    use exact_gpu_ring_fixture::case;
    let recording = bake(&[case(1, 15, 0)]);
    let (binds, size_uploads) =
        recording.metal_variants[0]
            .stages
            .iter()
            .fold((0, 0), |(binds, sizes), s| {
                (
                    binds + (s.bindings.len() + s.vertex_buffer_slots.len()) as u64,
                    sizes + u64::from(s.sizes_buffer_slot.is_some()),
                )
            });
    assert!(binds > 0 && size_uploads > 0);
    let mut device = MetalDevice::new(Default::default()).unwrap();
    device.register_shaders(recording.metal_variants).unwrap();
    replay(&mut device, &recording.frames);
    for draws in [4, 32, 2000] {
        device.reset_counters();
        let start = std::time::Instant::now();
        let mut frame = case(1, 16, draws);
        repeat_pipeline(&mut frame);
        replay(&mut device, &[frame]);
        let c = device.frame_record().calls;
        eprintln!(
            "{draws} draws: {} group lookups, {} native binds, {} size uploads, {:?}",
            c.bind_group_lookups,
            c.resource_binds,
            c.size_uploads,
            start.elapsed()
        );
        assert_eq!(c.draws, u64::from(draws));
        assert_eq!(c.bind_group_lookups, 1);
        assert_eq!(c.pipeline_sets, 1, "repeated pipeline setter");
        assert_eq!((c.resource_binds, c.size_uploads), (binds, size_uploads));
    }
}
#[test]
fn parity_four_sample_msaa_resolve() {
    assert_byte_equal_with_wgpu(&[modes::frame(SampleCount::Four, false, false)]);
}
#[test]
fn parity_depth_only_and_depth_bias() {
    for f in [
        modes::frame(SampleCount::One, true, false),
        modes::biased(0, 1.),
        modes::biased(16777216, 0.),
    ] {
        assert_byte_equal_with_wgpu(&[f]);
    }
}
#[test]
fn parity_texture_arrays_mips_and_samplers() {
    let mut linear = arrays::mip_frame(0);
    let at = linear.bytes.windows(4).position(|w| w == b"2.25").unwrap();
    linear.bytes[at..at + 4].copy_from_slice(b"2.50");
    for c in &mut linear.commands {
        if let Command::CreateSampler(_, d) = c {
            d.mag = Filter::Linear;
            d.min = Filter::Linear;
            d.mipmap = Filter::Linear;
        }
    }
    for f in [arrays::frame(3, 2, arrays::SHADER), arrays::mip_frame(0)] {
        assert_byte_equal_with_wgpu(&[f]);
    }
    let images = assert_byte_equal_with_wgpu(&[linear]);
    assert_eq!(images[0], [128, 128, 0, 255].repeat(16));
}
#[test]
fn parity_indexed_and_strip_draws() {
    assert_byte_equal_with_wgpu(&[modes::frame(SampleCount::One, false, true)]);
    let mut f = modes::frame(SampleCount::One, false, true);
    let offset = f.bytes.len() as u32;
    f.bytes.extend(
        [99u32, 99, 1, 2, 3, 4]
            .into_iter()
            .flat_map(u32::to_le_bytes),
    );
    for c in &mut f.commands {
        match c {
            Command::CreateBuffer(_, d) => d.size = 24,
            Command::WriteBuffer { bytes, .. } => *bytes = ByteRange { offset, length: 24 },
            Command::CreateRenderPipeline(_, d) => d.strip_index = Some(IndexFormat::Uint32),
            Command::SetIndexBuffer(_, fmt, off, size) => {
                *fmt = IndexFormat::Uint32;
                *off = 4;
                *size = 20;
            }
            Command::DrawIndexed(span, base, _) => {
                *span = Span { start: 1, end: 5 };
                *base = -1;
            }
            _ => {}
        }
    }
    let pixels = assert_byte_equal_with_wgpu(&[f]);
    assert_eq!(pixels[0], [255, 0, 0, 255].repeat(64));
}
#[path = "../../wgpu/tests/fixtures/packed_upload.rs"]
mod packed;
#[test]
fn parity_packed_buffer_uploads_and_steady_belt() {
    use packed::*;
    let mut expected = base_bytes(RECORDS);
    let h = Handle::new(0, 1);
    let upload = Frame {
        commands: vec![Command::WriteBuffer {
            buffer: h,
            offset: 0,
            bytes: ByteRange {
                offset: 0,
                length: BUF_BYTES as u32,
            },
        }],
        bytes: expected.clone(),
    };
    let writes = half_dirty_frame(h, RECORDS, 2, &[0, 100, 100, 63_998], &mut expected);
    let pixels = assert_byte_equal_with_wgpu(&[
        setup(1, RECORDS),
        upload,
        writes,
        draw(1, Handle::new(0, 1), 1),
    ]);
    assert_eq!(pixels[0], expected);
    #[cfg(debug_assertions)]
    steady_belt();
}
#[cfg(debug_assertions)]
fn steady_belt() {
    use exact_gpu_metal::MetalDevice;
    let mut d = MetalDevice::new(Capabilities::default()).unwrap();
    let buf = Handle::new(0, 1);
    let create = Command::CreateBuffer(
        buf,
        BufferDesc {
            size: 65536,
            usage: BufferUsage::COPY_DST,
        },
    );
    replay(
        &mut d,
        &[Frame {
            commands: vec![create],
            bytes: vec![],
        }],
    );
    let upload = Frame {
        commands: vec![Command::WriteBuffer {
            buffer: buf,
            offset: 0,
            bytes: ByteRange {
                offset: 0,
                length: 65536,
            },
        }],
        bytes: vec![3; 65536],
    };
    d.hold_completion_at(Some(0));
    for _ in 0..3 {
        replay(&mut d, std::slice::from_ref(&upload));
    }
    d.hold_completion_at(None);
    let before = d.counters();
    for _ in 0..100 {
        replay(&mut d, std::slice::from_ref(&upload));
    }
    let after = d.counters();
    assert_eq!(
        after.upload_bytes_logical - before.upload_bytes_logical,
        100 * 65536
    );
    assert_eq!(after.staging_allocations, before.staging_allocations);
    assert_eq!(
        after.command_buffers_created - before.command_buffers_created,
        100
    );
    assert_eq!(
        after.command_buffers_committed - before.command_buffers_committed,
        100
    );
    assert_eq!(after.events_signaled - before.events_signaled, 100);
}
#[test]
fn parity_all_color_formats_and_row_padding() {
    for format in [
        Format::Rgba8Unorm,
        Format::Rgba8UnormSrgb,
        Format::Bgra8Unorm,
        Format::Bgra8UnormSrgb,
        Format::R8Unorm,
        Format::Rgba16Float,
    ] {
        let row = 3 * format.bytes_per_pixel();
        let pitch = row + 3;
        let bytes: Vec<_> = (0..pitch + row).map(|v| v as u8).collect();
        let h = Handle::new(0, 1);
        let frame = Frame {
            commands: vec![
                Command::CreateTexture(
                    h,
                    TextureDesc {
                        size: Size {
                            width: 3,
                            height: 2,
                        },
                        format,
                        usage: TextureUsage::COPY_SRC | TextureUsage::COPY_DST,
                        samples: SampleCount::One,
                        layers: 0,
                    },
                ),
                Command::WriteTexture(
                    h,
                    Rect {
                        x: 0,
                        y: 0,
                        width: 3,
                        height: 2,
                    },
                    ByteRange {
                        offset: 0,
                        length: bytes.len() as u32,
                    },
                    pitch,
                    0,
                ),
                Command::ReadTexture {
                    texture: h,
                    into: 0,
                },
            ],
            bytes: bytes.clone(),
        };
        let read = assert_byte_equal_with_wgpu(&[frame]);
        assert_eq!(
            read[0],
            [&bytes[..row as usize], &bytes[pitch as usize..]].concat()
        );
    }
}
#[test]
fn parity_blending_viewports_scissors_culling() {
    for (src, dst, cull) in [
        (BlendFactor::One, BlendFactor::OneMinusSrcAlpha, Cull::Back),
        (BlendFactor::Zero, BlendFactor::OneMinusSrcAlpha, Cull::None),
        (BlendFactor::One, BlendFactor::One, Cull::None),
        (BlendFactor::One, BlendFactor::Zero, Cull::Front),
    ] {
        let mut f = modes::frame(SampleCount::One, false, false);
        let at = std::str::from_utf8(&f.bytes)
            .unwrap()
            .find("vec4f(1,0,0,1)")
            .unwrap();
        f.bytes
            .splice(at..at + 14, b"vec4f(.5,0,0,.5)".iter().copied());
        for c in &mut f.commands {
            if let Command::CreateShaderModule(_, range, _) = c {
                range.length += 2;
            }
            if let Command::CreateRenderPipeline(_, d) = c {
                d.vertex_entry.offset += 2;
                d.fragment_entry.as_mut().unwrap().offset += 2;
                d.cull = cull;
                let comp = BlendComponent {
                    src,
                    dst,
                    operation: BlendOp::Add,
                };
                d.targets[0].blend = Some(BlendState {
                    color: comp.clone(),
                    alpha: comp,
                });
            }
        }
        let i = f
            .commands
            .iter()
            .position(|c| matches!(c, Command::Draw(..)))
            .unwrap();
        f.commands.splice(
            i..i,
            [
                Command::SetViewport(Viewport {
                    x: Scalar::new(1.),
                    y: Scalar::new(1.),
                    width: Scalar::new(6.),
                    height: Scalar::new(6.),
                    min_depth: Scalar::new(0.),
                    max_depth: Scalar::new(1.),
                }),
                Command::SetScissor(Rect {
                    x: 2,
                    y: 2,
                    width: 4,
                    height: 4,
                }),
            ],
        );
        assert_byte_equal_with_wgpu(&[f]);
    }
}

#[test]
fn parity_indirect_and_nonzero_first_instance() {
    let mut f = scene(1);
    let h = Handle::new(7, 1);
    let offset = f.bytes.len() as u32;
    f.bytes
        .extend([6u32, 50, 0, 50].into_iter().flat_map(u32::to_le_bytes));
    f.commands.splice(
        0..0,
        [
            Command::CreateBuffer(
                h,
                BufferDesc {
                    size: 16,
                    usage: BufferUsage::COPY_DST | BufferUsage::INDIRECT,
                },
            ),
            Command::WriteBuffer {
                buffer: h,
                offset: 0,
                bytes: ByteRange { offset, length: 16 },
            },
        ],
    );
    let draw = f
        .commands
        .iter()
        .position(|c| matches!(c, Command::Draw(..)))
        .unwrap();
    f.commands[draw] = Command::DrawIndirect(h, 0);
    let indirect = parity_with_caps(&[f.clone()], Capabilities::INDIRECT_FIRST_INSTANCE);
    f.commands[draw] = Command::Draw(
        Span { start: 0, end: 6 },
        Span {
            start: 50,
            end: 100,
        },
    );
    assert_eq!(
        indirect,
        parity_with_caps(&[f], Capabilities::BASE_INSTANCE)
    );
}

#[test]
fn every_unwritten_array_layer_and_mip_samples_zero() {
    for layer in 0..2 {
        for mip in 0..3 {
            let shader = arrays::SHADER.replace("LAYER, 0.0", &format!("LAYER, {mip}.0"));
            let mut f = arrays::frame(2, layer, &shader);
            if let Command::CreateTexture(h, d) = &f.commands[0] {
                f.commands[0] = Command::CreateMipTexture(*h, d.clone(), 3);
            }
            f.commands
                .retain(|c| !matches!(c, Command::WriteTexture(..)));
            let image = &assert_byte_equal_with_wgpu(&[f])[0];
            assert_eq!(image, &vec![0; 64]);
        }
    }
}
#[test]
fn transient_four_sample_resolve_has_the_expected_pixels() {
    use exact_gpu_metal::MetalDevice;
    let mut f = modes::frame(SampleCount::Four, false, false);
    for c in &mut f.commands {
        match c {
            Command::CreateTexture(_, d) if d.samples == SampleCount::Four => {
                d.usage = TextureUsage::TRANSIENT | TextureUsage::RENDER_ATTACHMENT
            }
            Command::BeginRenderPass(p) => p.colors[0].store = Store::Discard,
            _ => {}
        }
    }
    let rec = bake(&[f]);
    let mut d = MetalDevice::new(Capabilities::TRANSIENT_ATTACHMENTS).unwrap();
    d.register_shaders(rec.metal_variants).unwrap();
    let replies = replay(&mut d, &rec.frames);
    assert!(replies.iter().any(
        |r| matches!(&r.body,ReplyBody::Readback{bytes,..} if *bytes==[255,0,0,255].repeat(64))
    ));
    #[cfg(debug_assertions)]
    {
        let c = d.counters();
        assert_eq!(
            (
                c.command_buffers_created,
                c.command_buffers_committed,
                c.events_signaled,
                c.draws
            ),
            (1, 1, 1, 1)
        );
    }
}

#[test]
fn switching_to_disabled_depth_clears_the_encoder_state() {
    let mut f = modes::frame(SampleCount::One, true, false);
    let disabled = Handle::new(2, 1);
    let (i, mut p) = f
        .commands
        .iter()
        .enumerate()
        .find_map(|(i, c)| match c {
            Command::CreateRenderPipeline(_, p) => Some((i, p.clone())),
            _ => None,
        })
        .unwrap();
    let depth = p.depth.as_mut().unwrap();
    depth.compare = Compare::Always;
    depth.write = false;
    f.commands
        .insert(i + 1, Command::CreateRenderPipeline(disabled, p));
    // The first pass stored 0.75. The depth-writing pipeline rejects 0.25.
    // Only the second draw in the color pass can turn the blue target red.
    let i = f
        .commands
        .iter()
        .rposition(|c| matches!(c, Command::Draw(..)))
        .unwrap();
    f.commands.splice(
        i + 1..i + 1,
        [Command::SetPipeline(disabled), f.commands[i].clone()],
    );
    assert_eq!(
        assert_byte_equal_with_wgpu(&[f])[0],
        [255, 0, 0, 255].repeat(64)
    );
}

#[test]
fn texture_upload_spans_two_staging_runs_with_padding() {
    let width = 1023;
    let height = 520;
    let pitch = 4096;
    let mut bytes = vec![0xA5; (pitch * height) as usize];
    for (y, row) in bytes.chunks_exact_mut(pitch as usize).enumerate() {
        for (x, pixel) in row[..(width * 4) as usize].chunks_exact_mut(4).enumerate() {
            pixel.copy_from_slice(&[x as u8, y as u8, (y >> 8) as u8, 255]);
        }
    }
    let texture = Handle::new(0, 1);
    let length = bytes.len() as u32;
    let pixels = assert_byte_equal_with_wgpu(&[Frame {
        bytes,
        commands: vec![
            Command::CreateTexture(
                texture,
                TextureDesc {
                    size: Size {
                        width: width + 1,
                        height: height + 1,
                    },
                    format: Format::Rgba8Unorm,
                    usage: TextureUsage::COPY_SRC | TextureUsage::COPY_DST,
                    samples: SampleCount::One,
                    layers: 0,
                },
            ),
            Command::WriteTexture(
                texture,
                Rect {
                    x: 1,
                    y: 1,
                    width,
                    height,
                },
                ByteRange { offset: 0, length },
                pitch,
                0,
            ),
            Command::ReadTexture { texture, into: 0 },
        ],
    }]);
    let row = pitch as usize;
    let last = pixels[0].chunks_exact(row).last().unwrap();
    assert_eq!(&last[..8], &[0, 0, 0, 0, 0, (height - 1) as u8, 2, 255]);
}

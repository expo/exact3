use super::*;
use Command::*;

#[derive(Clone, Copy, Debug)]
enum Case {
    VertexSize,
    IndexSize,
    IndexFormat,
    PipelineStride,
    PipelineDepth,
    GroupHandle,
    GroupSlot,
    NextPass,
}

fn h<T>(index: u32) -> Handle<T> {
    Handle::new(index, 1)
}

fn scene(case: Case) -> (Frame, Frame, usize, &'static str) {
    let mut f = exact_gpu_web_fixture::scene(1);
    let begin = f
        .commands
        .iter()
        .position(|c| matches!(c, BeginRenderPass(_)))
        .unwrap();
    let (change, reason) = match case {
        Case::VertexSize => (
            vec![SetVertexBuffer(0, h(0), 0, 40)],
            "draw vertex buffer bounds",
        ),
        Case::IndexSize | Case::IndexFormat => {
            f.commands.insert(
                begin,
                CreateBuffer(
                    h(90),
                    BufferDesc {
                        size: 12,
                        usage: BufferUsage::INDEX,
                    },
                ),
            );
            let draw = f
                .commands
                .iter()
                .position(|c| matches!(c, Draw(..)))
                .unwrap();
            let Draw(a, b) = f.commands[draw].clone() else {
                unreachable!()
            };
            f.commands[draw] = DrawIndexed(a, 0, b);
            f.commands
                .insert(draw, SetIndexBuffer(h(90), IndexFormat::Uint16, 0, 12));
            let cmd = match case {
                Case::IndexSize => SetIndexBuffer(h(90), IndexFormat::Uint16, 0, 10),
                _ => SetIndexBuffer(h(90), IndexFormat::Uint32, 0, 12),
            };
            (vec![cmd], "draw index buffer bounds")
        }
        Case::PipelineStride => {
            let mut p = f
                .commands
                .iter()
                .find_map(|c| match c {
                    CreateRenderPipeline(_, p) => Some(p.clone()),
                    _ => None,
                })
                .unwrap();
            p.vertices[0].stride *= 2;
            f.commands.insert(begin, CreateRenderPipeline(h(90), p));
            (vec![SetPipeline(h(90))], "draw vertex buffer bounds")
        }
        Case::PipelineDepth | Case::NextPass => {
            let BeginRenderPass(pass) = &mut f.commands[begin] else {
                unreachable!()
            };
            pass.colors.clear();
            let mut next = pass.clone();
            next.pass += 1;
            next.depth.as_mut().unwrap().view = h(90);
            let CreateRenderPipeline(_, desc) = &mut f.commands[begin - 1] else {
                unreachable!()
            };
            desc.targets.clear();
            desc.fragment_entry = None;
            let mut other = desc.clone();
            other.samples = SampleCount::Four;
            if matches!(case, Case::PipelineDepth) {
                f.commands.insert(begin, CreateRenderPipeline(h(90), other));
                (
                    vec![SetPipeline(h(90))],
                    "pipeline depth attachment mismatch",
                )
            } else {
                let mut depth = f
                    .commands
                    .iter()
                    .find_map(|c| match c {
                        CreateTexture(_, d) if d.format == Format::Depth32Float => Some(d.clone()),
                        _ => None,
                    })
                    .unwrap();
                depth.samples = SampleCount::Four;
                let bindings = f.commands[begin + 1..]
                    .iter()
                    .take_while(|c| !matches!(c, Draw(..)))
                    .cloned()
                    .collect::<Vec<_>>();
                f.commands.splice(
                    begin..begin,
                    [CreateTexture(h(90), depth), CreateTextureView(h(90), h(90))],
                );
                let mut commands = vec![EndRenderPass, BeginRenderPass(next)];
                commands.extend(bindings);
                (commands, "pipeline depth attachment mismatch")
            }
        }
        Case::GroupHandle | Case::GroupSlot => {
            f.commands.insert(
                begin,
                CreateBindGroup(
                    h(90),
                    h(0),
                    vec![Binding {
                        binding: 0,
                        resource: BindingResource::Buffer(h(2), 0, 4),
                    }],
                ),
            );
            let slot = u32::from(matches!(case, Case::GroupSlot));
            if slot == 1 {
                let shader = f
                    .bytes
                    .windows(b"@group(0)".len())
                    .position(|p| p == b"@group(0)")
                    .unwrap();
                f.bytes[shader + b"@group(".len()] = b'1';
                for command in &mut f.commands {
                    match command {
                        CreatePipelineLayout(_, groups) => groups.push(h(0)),
                        SetBindGroup(i, _) => *i = 1,
                        _ => {}
                    }
                }
                let draw = f
                    .commands
                    .iter()
                    .position(|c| matches!(c, Draw(..)))
                    .unwrap();
                f.commands.insert(draw, SetBindGroup(0, h(90)));
            }
            (vec![SetBindGroup(slot, h(90))], "shader binding too small")
        }
    };
    let mut good = f;
    let draw = good
        .commands
        .iter()
        .position(|c| matches!(c, Draw(..) | DrawIndexed(..)))
        .unwrap();
    good.commands.truncate(draw + 2);
    assert!(matches!(good.commands.last(), Some(EndRenderPass)));
    let mut bad = good.clone();
    let changed_draw = draw + 1 + change.len();
    bad.commands.splice(
        draw + 1..draw + 1,
        change.into_iter().chain([good.commands[draw].clone()]),
    );
    (good, bad, changed_draw, reason)
}

const CASES: [Case; 8] = [
    Case::VertexSize,
    Case::IndexSize,
    Case::IndexFormat,
    Case::PipelineStride,
    Case::PipelineDepth,
    Case::GroupHandle,
    Case::GroupSlot,
    Case::NextPass,
];

#[test]
fn changed_draw_state_refuses_before_publication() {
    for case in CASES {
        let (good, bad, index, reason) = scene(case);
        let recording = exact_gpu_bake::rewrite_frames(
            &[good, bad],
            exact_gpu_manifest::MetalTarget::MacOs,
            exact_gpu_manifest::MetalMathMode::DefaultFast,
        )
        .unwrap();
        let mut device = MetalDevice::new(Capabilities::default()).unwrap();
        device.register_shaders(recording.metal_variants).unwrap();
        let bad = &recording.frames[1];
        // Catch a missed refusal before it can reach native encoding.
        let Err(error) = device.check(bad) else {
            panic!("{case:?}: invalid draw passed preflight");
        };
        assert_eq!(error.command_index, index as u32, "{case:?}: {error:?}");
        assert!(error.reason.starts_with(reason), "{case:?}: {error:?}");
        device.submit(SubmissionId(1), bad);
        let replies = device.poll();
        let [
            Reply {
                body: ReplyBody::Refused(error),
                ..
            },
        ] = replies.as_slice()
        else {
            panic!("{case:?}: expected only refusal, got {replies:?}");
        };
        assert_eq!(error.command_index, index as u32, "{case:?}: {error:?}");
        assert!(error.reason.starts_with(reason), "{case:?}: {error:?}");
        // Every handle from the refused frame remains available.
        device.submit(SubmissionId(2), &recording.frames[0]);
        let replies = device.poll();
        assert!(
            replies
                .iter()
                .any(|r| matches!(r.body, ReplyBody::Committed)),
            "{case:?}: {replies:?}"
        );
        assert!(
            !replies
                .iter()
                .any(|r| matches!(r.body, ReplyBody::Refused(_) | ReplyBody::Fault { .. })),
            "{case:?}: {replies:?}"
        );
    }
}

#[test]
fn seeded_stale_draw_cache_accepts_each_invalid_draw() {
    for case in CASES {
        let (_, frame, at, _) = scene(case);
        let recording = exact_gpu_bake::rewrite_frames(
            &[frame],
            exact_gpu_manifest::MetalTarget::MacOs,
            exact_gpu_manifest::MetalMathMode::DefaultFast,
        )
        .unwrap();
        let frame = &recording.frames[0];
        let table = ResourceTable::new(1, Capabilities::default());
        let objects = Map::new();
        let mut checks = Checks::new(frame, &objects, |key| {
            recording
                .metal_variants
                .iter()
                .find(|variant| variant.reflection.key == key)
                .map(|variant| &variant.reflection)
        });
        let mut hit = 0;
        let mut offset = 0;
        let changes = validate_native(frame, &table, |command, view| {
            let old_state = checks.draw_state_checked;
            let old_bounds = checks.draw_bounds_checked;
            checks.command(command, view)?;
            let matches_change = match case {
                Case::NextPass => matches!(command, BeginRenderPass(p) if p.pass == 1),
                _ => offset == at - 1,
            };
            if matches_change {
                hit += 1;
                match case {
                    Case::VertexSize
                    | Case::IndexSize
                    | Case::IndexFormat
                    | Case::PipelineStride => {
                        assert!(old_bounds.is_some(), "{case:?}");
                        checks.draw_bounds_checked = old_bounds;
                    }
                    _ => {
                        assert!(old_state, "{case:?}");
                        checks.draw_state_checked = old_state;
                    }
                }
            }
            offset += 1;
            Ok(())
        });
        assert_eq!(hit, 1, "{case:?}");
        assert!(changes.is_ok(), "{case:?}: {changes:?}");
    }
}

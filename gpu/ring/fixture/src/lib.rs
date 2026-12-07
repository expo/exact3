//! Plain encoding exports; development also exports the shared frame validator.
use exact_gpu_device::*;
use exact_gpu_web_fixture as frames;

/// Opaque session. Callers keep its pointer live and never alias mutable exports.
pub struct Session {
    #[cfg(debug_assertions)]
    table: ResourceTable,
    #[cfg(debug_assertions)]
    changes: Option<ResourceChanges>,
    #[cfg(debug_assertions)]
    input: Vec<u8>,
    output: Vec<u8>,
    arena_len: u32,
    staged: bool,
}
/// Allocates one generation; the caller releases it with session_free.
#[unsafe(no_mangle)]
pub extern "C" fn session_new(_g: u32) -> *mut Session {
    Box::into_raw(Box::new(Session {
        #[cfg(debug_assertions)]
        table: ResourceTable::new(_g, Capabilities::default()),
        #[cfg(debug_assertions)]
        changes: None,
        #[cfg(debug_assertions)]
        input: vec![],
        output: vec![],
        arena_len: 0,
        staged: false,
    }))
}
/// Releases a session; subsequent use is invalid.
/// # Safety
/// `s` must be the live pointer from session_new, released exactly once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn session_free(s: *mut Session) {
    // The caller exclusively owns the live Box allocated by session_new.
    drop(unsafe { Box::from_raw(s) });
}
/// Reserves input memory; the caller must fill exactly n bytes before prepare.
#[cfg(debug_assertions)]
#[unsafe(no_mangle)]
pub extern "C" fn input(s: &mut Session, n: u32) -> *mut u8 {
    s.input.resize(n as usize, 0);
    s.input.as_mut_ptr()
}
/// Validates before JavaScript execution; refusal bytes retain the submission identity.
#[cfg(debug_assertions)]
#[unsafe(no_mangle)]
pub extern "C" fn prepare(s: &mut Session, id: u64) -> u32 {
    let result = decode(&s.input)
        .map_err(|e| Refusal {
            command_index: 0,
            reason: format!("{}; fix: send a complete frame", e.0),
        })
        .and_then(|f| validate(&f, &s.table));
    match result {
        Ok(changes) => {
            s.changes = Some(changes);
            1
        }
        Err(refusal) => {
            s.changes = None;
            s.output = encode_replies(&[Reply {
                submission: SubmissionId(id),
                generation: s.table.generation,
                body: ReplyBody::Refused(refusal),
            }]);
            0
        }
    }
}
/// Commits only after the browser creation scopes accept, or drops all metadata changes.
#[cfg(debug_assertions)]
#[unsafe(no_mangle)]
pub extern "C" fn finish(s: &mut Session, commit: u32) {
    if let Some(changes) = s.changes.take().filter(|_| commit != 0) {
        s.table.commit(changes);
    }
}
/// Mirrors the host's successful surface operation into shared validation.
#[cfg(debug_assertions)]
#[unsafe(no_mangle)]
pub extern "C" fn surface(s: &mut Session, id: u32, attached: u32) {
    if attached != 0 {
        s.table.attach(SurfaceId(id));
    } else {
        s.table.detach(SurfaceId(id));
    }
}
/// Output remains live until the next export that changes output or frees the session.
#[unsafe(no_mangle)]
pub extern "C" fn output(s: &Session) -> *const u8 {
    s.output.as_ptr()
}
/// Length of the current output; requires a live session.
#[unsafe(no_mangle)]
pub extern "C" fn output_len(s: &Session) -> u32 {
    s.output.len() as u32
}
/// Encodes renderer commands; development calls prepare before JavaScript executes them.
#[unsafe(no_mangle)]
pub extern "C" fn fixture(s: &mut Session, g: u32, kind: u32, k: u32) {
    encoded(s, case(g, kind, k));
}
/// Encodes a surface fixture; the executor refuses unattached surface identities.
#[unsafe(no_mangle)]
pub extern "C" fn fixture_surface(s: &mut Session, g: u32, id: u32, side: u32, slot: u32) {
    let size = Size {
        width: side,
        height: side,
    };
    encoded(s, frames::scene_at(g, SurfaceId(id), size, slot));
}
/// Arena size comes from the encoder's frame, never from imported bytes.
#[unsafe(no_mangle)]
pub extern "C" fn output_arena_len(s: &Session) -> u32 {
    s.arena_len
}
/// Creations require a browser scope barrier before any execution.
#[unsafe(no_mangle)]
pub extern "C" fn output_staged(s: &Session) -> u32 {
    u32::from(s.staged)
}
fn encoded(s: &mut Session, frame: Frame) {
    use Command::*;
    s.arena_len = frame.bytes.len() as u32;
    s.staged = frame.commands.iter().any(|c| {
        matches!(
            c,
            CreateBuffer(..)
                | CreateTexture(..)
                | CreateTextureView { .. }
                | CreateSampler(..)
                | CreateAnisotropicSampler(..)
                | CreateShaderModule(..)
                | CreateBindGroupLayout(..)
                | CreateBindGroup { .. }
                | CreatePipelineLayout(..)
                | CreateRenderPipeline(..)
        )
    });
    s.output = encode(&frame);
}
fn range(bytes: &mut Vec<u8>, data: &[u8]) -> ByteRange {
    let r = ByteRange {
        offset: bytes.len() as u32,
        length: data.len() as u32,
    };
    bytes.extend(data);
    r
}
/// Additional acceptance shapes transform the shared scene's descriptors.
pub fn case(g: u32, kind: u32, k: u32) -> Frame {
    use Command::*;
    if kind < 10 {
        return frames::case(g, kind, k);
    }
    assert!(kind <= 17, "unknown fixture; fix: use a declared case");
    if kind == 10 || kind == 11 {
        let mut f = frames::case(g, 2, 0);
        f.commands.extend(frames::case(g, 3, 4).commands);
        f.bytes = if kind == 10 { b"oops" } else { b"//ok" }.to_vec();
        f.commands.push(CreateShaderModule(
            Handle::new(0, g),
            ByteRange {
                offset: 0,
                length: 4,
            },
            Capabilities::default(),
        ));
        return f;
    }
    let mut f = frames::scene(g);
    let begin = f
        .commands
        .iter()
        .position(|c| matches!(c, BeginRenderPass(_)))
        .unwrap();
    if kind == 15 {
        f.commands.truncate(begin);
        f.commands.extend(frames::case(g, 2, 0).commands);
    } else if kind >= 16 {
        f.commands.drain(..begin);
        f.commands.retain(|c| {
            !matches!(
                c,
                Draw(..) | EndRenderPass | SetBindGroup(..) | ReadTexture { .. } | Present { .. }
            )
        });
        for _ in 0..k {
            f.commands.extend([
                SetBindGroup(0, Handle::new(0, g)),
                Draw(Span { start: 0, end: 6 }, Span { start: 0, end: 1 }),
            ]);
        }
        f.commands.push(EndRenderPass);
        f.bytes.clear();
        if kind == 17 {
            let write = frames::case(g, 3, 4096);
            f.bytes = write.bytes;
            f.commands.splice(0..0, write.commands);
        }
    } else {
        let src = range(
            &mut f.bytes,
            br#"
@vertex fn vs(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
 let p=array(vec2f(-1,-1),vec2f(1,-1),vec2f(-1,1),vec2f(1,1));return vec4f(p[i],0.25,1);
}
@vertex fn near(@builtin(vertex_index) i:u32)->@builtin(position) vec4f {
 let p=array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3));return vec4f(p[i],0.75,1);
}
@fragment fn fs()->@location(0) vec4f {return vec4f(1,0,0,1);}
"#,
        );
        let near = range(&mut f.bytes, b"near");
        while !f.bytes.len().is_multiple_of(4) {
            f.bytes.push(0);
        }
        let indices = range(&mut f.bytes, &[0, 0, 1, 0, 2, 0, 3, 0]);
        let mut extra = vec![];
        for c in &mut f.commands {
            match c {
                CreateTexture(h, d) => {
                    d.size = Size {
                        width: 8,
                        height: 8,
                    };
                    if kind == 13 {
                        if h.index == 0 {
                            extra.extend([
                                CreateTexture(Handle::new(2, g), d.clone()),
                                CreateTextureView(Handle::new(2, g), Handle::new(2, g)),
                            ]);
                        }
                        d.samples = SampleCount::Four;
                        d.usage = TextureUsage::RENDER_ATTACHMENT;
                    }
                }
                CreateShaderModule(_, source, _) => *source = src,
                CreateBuffer(h, d) if h.index == 0 => {
                    d.size = 8;
                    d.usage = BufferUsage::INDEX | BufferUsage::COPY_DST;
                }
                WriteBuffer { buffer, bytes, .. } if buffer.index == 0 => *bytes = indices,
                CreateRenderPipeline(_, d) => {
                    d.vertices.clear();
                    d.topology = Topology::TriangleStrip;
                    d.strip_index = Some(IndexFormat::Uint16);
                    if kind == 13 {
                        d.samples = SampleCount::Four;
                    }
                    if kind == 14 {
                        let mut p = d.clone();
                        p.vertex_entry = near;
                        p.targets.clear();
                        p.fragment_entry = None;
                        p.topology = Topology::TriangleList;
                        p.strip_index = None;
                        extra.push(CreateRenderPipeline(Handle::new(1, g), p));
                    }
                }
                BeginRenderPass(p) => {
                    p.colors[0].load = ColorLoad::Clear([0., 0., 1., 1.].map(Scalar::new));
                    if kind == 13 {
                        p.colors[0].resolve = Some(Handle::new(2, g));
                    }
                    if kind == 14 {
                        let mut depth = p.clone();
                        depth.colors.clear();
                        extra.extend([
                            BeginRenderPass(depth),
                            SetPipeline(Handle::new(1, g)),
                            SetBindGroup(0, Handle::new(0, g)),
                            Draw(Span { start: 0, end: 3 }, Span { start: 0, end: 1 }),
                            EndRenderPass,
                        ]);
                        p.depth.as_mut().unwrap().load = DepthLoad::Load;
                    }
                }
                SetVertexBuffer(..) => {
                    *c = SetIndexBuffer(Handle::new(0, g), IndexFormat::Uint16, 0, 8)
                }
                Draw(_, i) => *c = DrawIndexed(Span { start: 0, end: 4 }, 0, i.clone()),
                ReadTexture { texture, .. } if kind == 13 => *texture = Handle::new(2, g),
                _ => {}
            }
        }
        f.commands.splice(begin..begin, extra);
        f.commands.retain(|c| !matches!(c, Present { .. }));
    }
    f
}

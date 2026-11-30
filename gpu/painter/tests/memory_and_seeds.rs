use exact_gpu_painter::*;
#[path = "support/area.rs"]
mod area;
#[cfg(target_os = "macos")]
#[path = "support/build.rs"]
mod build;
fn winding_case() -> (Path, SparseStripMask) {
    let p = area::star(32.);
    let m = rasterize(&p, FillRule::EvenOdd, Transform::identity(), 32, 32);
    (p, m)
}
#[test]
fn seeded_flipped_winding_rule_fails_oracle() {
    let (p, m) = winding_case();
    assert!(area::check(&p, Transform::identity(), FillRule::EvenOdd, &m, 32).is_ok());
    let wrong = rasterize(&p, FillRule::NonZero, Transform::identity(), 32, 32);
    let error = area::check(&p, Transform::identity(), FillRule::EvenOdd, &wrong, 32).unwrap_err();
    eprintln!("wrong winding refused: {error}");
}
#[test]
fn seeded_strip_off_by_one_row_fails_oracle() {
    let (p, mut m) = winding_case();
    for s in &mut m.spans {
        if s.y / 4 == 2 {
            s.y += 1
        }
    }
    assert!(area::check(&p, Transform::identity(), FillRule::EvenOdd, &m, 32).is_err())
}
#[test]
fn seeded_whole_area_coverage_fails_cost_law() {
    let cost = |n: u32, whole: bool| {
        let mut mask = rasterize(
            &Path::rect(0., 0., n as f32, n as f32),
            FillRule::NonZero,
            Transform::identity(),
            n,
            n,
        );
        if whole {
            for s in &mut mask.spans {
                assert!(s.bytes.is_empty());
                s.bytes.resize(s.width as usize, 255);
            }
        }
        mask
    };
    assert!(area::cost_law(&cost(64, false), &cost(512, false), true));
    let (small, large) = (cost(64, true), cost(512, true));
    assert!(!area::cost_law(&small, &large, true));
    let bytes: usize = large.spans.iter().map(|span| span.bytes.len()).sum();
    assert_eq!(bytes, 512 * 512);
    eprintln!("dense output refused: {bytes} coverage bytes instead of zero");
}
#[cfg(target_os = "macos")]
const WHITE: Color = Color {
    r: 255,
    g: 255,
    b: 255,
    a: 255,
};
fn clips(restore: bool, ignore: bool) -> SparseStripMask {
    let p = Path::rect(0., 0., 9., 9.);
    let id = Transform::identity();
    let shape = rasterize(&p, FillRule::NonZero, id, 9, 9);
    let mut clips = ClipStack::new(9, 9);
    clips.save();
    if !ignore {
        clips.clip(&Path::rect(2.5, 0., 6., 9.), FillRule::NonZero, id);
        clips.clip(&Path::rect(0., 2.5, 9., 4.), FillRule::NonZero, id)
    }
    if restore {
        clips.restore()
    }
    clips.apply(shape)
}
#[test]
fn seeded_clip_ignored_fails_oracle() {
    let correct =
        |m: SparseStripMask| (m.coverage(2, 2), m.coverage(0, 0), m.coverage(3, 3)) == (64, 0, 255);
    assert!(correct(clips(false, false)));
    assert!(!correct(clips(false, true)))
}
#[test]
fn seeded_clip_not_restored_after_two_clips_fails_oracle() {
    let restored = |m: SparseStripMask| (0..9).all(|y| (0..9).all(|x| m.coverage(x, y) == 255));
    assert!(restored(clips(true, false)));
    assert!(!restored(clips(false, false)))
}

#[cfg(target_os = "macos")]
#[path = "support/device.rs"]
mod device;
#[cfg(target_os = "macos")]
mod gpu {
    use super::{build::Build, device::*, *};
    use exact_gpu_device::*;
    const BASE: u32 = 16;
    fn painter() -> Painter {
        Painter::new(shader().key, BASE, SubmissionId(100))
    }
    fn copy_scene(pad: bool) -> PaintList {
        let mut list = PaintList::default();
        let blue = Color {
            r: 0,
            g: 0,
            b: 255,
            a: 255,
        };
        for _ in 0..if pad { 225 } else { 1 } {
            list.fill_rect(0., 0., 64., 64., blue)
        }
        list.fill(
            Path::rect(2.25, 0.125, 58.5, 63.75),
            FillRule::NonZero,
            Transform::identity(),
            WHITE,
            0.75,
            CompositeOp::Copy,
        );
        list
    }
    fn recording(list: &PaintList) -> (Vec<Frame>, Vec<u8>) {
        let mut d = Recording {
            device: native(),
            frames: vec![],
        };
        run(&mut d, SubmissionId(1), &canvas(1, 64, 64));
        let mut p = painter();
        p.replay(&mut d, Handle::new(1, 1), Handle::new(1, 1), 64, 64, list)
            .unwrap();
        let pixels = run(&mut d, SubmissionId(2), &read(1));
        let frames = d
            .frames
            .into_iter()
            .map(|(_, f)| {
                baseline(&f).unwrap();
                f
            })
            .collect();
        (frames, pixels)
    }
    fn bytes(frames: &[Frame]) -> Vec<u8> {
        let mut d = oracle();
        let mut result = vec![];
        for (i, f) in frames.iter().enumerate() {
            result = run(&mut d, SubmissionId(i as u64 + 1), f)
        }
        result
    }
    #[test]
    fn seeded_copy_without_clip_erase_fails_oracle() {
        let (mut frames, expected) = recording(&copy_scene(false));
        assert_eq!(expected[..4], [0; 4]);
        assert_eq!(bytes(&frames), expected);
        let mut erased = false;
        for f in &mut frames {
            let mut erase = false;
            f.commands.retain(|c| {
                if let Command::SetPipeline(p) = c {
                    erase = p.index == BASE + 1
                }
                if erase && matches!(c, Command::Draw(..)) {
                    erased = true;
                    false
                } else {
                    true
                }
            })
        }
        assert!(erased);
        assert_ne!(bytes(&frames), expected);
    }
    #[test]
    fn seeded_copy_erasing_per_chunk_fails_oracle() {
        let (_, single) = recording(&copy_scene(false));
        let (mut split, actual) = recording(&copy_scene(true));
        assert_eq!(actual, single);
        assert_eq!(bytes(&split), single);
        let contains_add = |f: &Frame| {
            f.commands
                .iter()
                .any(|c| matches!(c,Command::SetPipeline(h) if h.index==BASE+2))
        };
        let ix: Vec<_> = split
            .iter()
            .enumerate()
            .filter(|(_, f)| contains_add(f))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(ix.len(), 2);
        // Replay the first chunk's entire clip erase before the continuation, with its original instance range.
        let first = &split[ix[0]].commands;
        let start = first
            .iter()
            .position(|c| matches!(c,Command::SetPipeline(h) if h.index==BASE+1))
            .unwrap();
        let end = start
            + first[start..]
                .iter()
                .position(|c| matches!(c, Command::Draw(..)))
                .unwrap()
            + 1;
        let erase = first[start..end].to_vec();
        // The original slot may already be reused. Restore the original records at its old offset
        // in a separate device frame before the continuation, leaving its upload undisturbed.
        let mut duplicate = split[ix[0]].clone();
        duplicate.commands.retain(|c| {
            matches!(
                c,
                Command::WriteBuffer { .. }
                    | Command::WriteTexture(..)
                    | Command::BeginRenderPass(_)
                    | Command::SetBindGroup(..)
                    | Command::EndRenderPass
            )
        });
        let at = duplicate.commands.len() - 1;
        duplicate.commands.splice(at..at, erase);
        split.insert(ix[1], duplicate);
        assert_ne!(bytes(&split), single);
    }
    struct Held {
        inner: Recording<exact_gpu_metal::MetalDevice>,
        hold: bool,
        held: Vec<Reply>,
        observed: Vec<Reply>,
        refuse_second: bool,
    }
    impl Held {
        fn committed_pair(&self) -> Result<[SubmissionId; 2], String> {
            let [(first, _), (second, _)] = &self.inner.frames[..] else {
                return Err("two pending replay submissions required".into());
            };
            assert_ne!(first, second);
            for reply in &self.observed {
                match &reply.body {
                    ReplyBody::Refused(r) => {
                        return Err(format!("{:?} refused: {}", reply.submission, r.reason));
                    }
                    ReplyBody::Fault { reason, .. } => {
                        return Err(format!("{:?} faulted: {reason}", reply.submission));
                    }
                    ReplyBody::DeviceLost { .. } => {
                        return Err("device lost while holding painter completions".into());
                    }
                    _ => {}
                }
            }
            for id in [first, second] {
                let commits = self
                    .observed
                    .iter()
                    .filter(|r| {
                        r.submission == *id
                            && r.generation == self.generation()
                            && r.body == ReplyBody::Committed
                    })
                    .count();
                if commits != 1 {
                    return Err(format!(
                        "{id:?}: expected one commit acknowledgement, got {commits}"
                    ));
                }
            }
            Ok([*first, *second])
        }
    }
    impl Device for Held {
        fn compiles_source(&self) -> bool {
            self.inner.compiles_source()
        }
        fn capabilities(&self) -> Capabilities {
            self.inner.capabilities()
        }
        fn generation(&self) -> u32 {
            self.inner.generation()
        }
        fn submit(&mut self, id: SubmissionId, f: &Frame) {
            if self.refuse_second && self.hold && self.inner.frames.len() == 1 {
                let mut refused = f.clone();
                let write = refused
                    .commands
                    .iter_mut()
                    .find_map(|c| match c {
                        Command::WriteBuffer { offset, .. } => Some(offset),
                        _ => None,
                    })
                    .expect("the second replay has a buffer upload");
                *write = 1 << 30;
                self.inner.submit(id, &refused);
            } else {
                self.inner.submit(id, f);
            }
        }
        fn poll(&mut self) -> Vec<Reply> {
            let mut out = self.inner.poll();
            if self.hold {
                self.observed.extend(
                    out.iter()
                        .filter(|r| {
                            matches!(
                                r.body,
                                ReplyBody::Committed
                                    | ReplyBody::Refused(_)
                                    | ReplyBody::Fault { .. }
                                    | ReplyBody::DeviceLost { .. }
                            )
                        })
                        .cloned(),
                );
                let (done, other) = out
                    .into_iter()
                    .partition(|r| matches!(r.body, ReplyBody::Readback { .. }));
                self.held.extend(done);
                out = other
            } else {
                out.append(&mut self.held)
            }
            out
        }
    }
    fn stripes() -> PaintList {
        let mut p = PaintList::default();
        p.fill_rect(0., 0., 2048., 1024., WHITE);
        let mut path = Path::new();
        for y in 0..1024 {
            let top = y as f32 + 0.25;
            let bot = top + 0.5;
            path.move_to(0., top)
                .line_to(2048., top)
                .line_to(2048., bot)
                .line_to(0., bot)
                .close();
        }
        p.fill(
            path,
            FillRule::NonZero,
            Transform::identity(),
            WHITE,
            1.,
            CompositeOp::Copy,
        );
        p
    }
    fn budget(frames: &[(SubmissionId, Frame)], slots: u64) -> bool {
        let mut fixed = 0;
        for (_, f) in frames {
            let mut staging = 0;
            for c in &f.commands {
                match c {
                    Command::CreateTexture(_, d) => {
                        fixed += u64::from(d.size.width)
                            * u64::from(d.size.height)
                            * u64::from(d.format.bytes_per_pixel())
                    }
                    Command::CreateBuffer(_, d) => fixed += d.size,
                    Command::WriteTexture(_, r, ..) => {
                        staging += u64::from(r.width.next_multiple_of(256)) * u64::from(r.height)
                    }
                    Command::WriteBuffer { bytes, .. } => staging += u64::from(bytes.length),
                    _ => {}
                }
            }
            if staging > 1 << 20 {
                return false;
            }
        }
        fixed + slots * SUBMISSION_STAGING_BYTES <= PAINTER_MEMORY_CAP_BYTES
    }
    #[test]
    fn seeded_atlas_growth_on_overflow_fails_memory_cap() {
        let (frames, _) = recording(&copy_scene(false));
        let mut owned: Vec<_> = frames
            .into_iter()
            .skip(1)
            .map(|f| (SubmissionId(0), f))
            .collect();
        assert!(budget(&owned, 2));
        let atlas = owned[0]
            .1
            .commands
            .iter_mut()
            .find_map(|c| match c {
                Command::CreateTexture(_, d) if d.size.width == 2048 => Some(d),
                _ => None,
            })
            .unwrap();
        atlas.size.height *= 2;
        assert!(!budget(&owned, 2))
    }
    #[test]
    fn refused_draw_can_trim_and_rebuild() {
        let mut d = native();
        run(&mut d, SubmissionId(1), &canvas(1, 64, 64));
        let mut p = painter();
        let list = copy_scene(false);
        let draw = |p: &mut Painter, d: &mut _, view| {
            p.replay(d, Handle::new(1, 1), Handle::new(view, 1), 64, 64, &list)
        };
        assert!(draw(&mut p, &mut d, 9).is_err());
        assert_eq!(p.charged_bytes(), 0);
        p.trim(&mut d).unwrap();
        draw(&mut p, &mut d, 1).unwrap();
        assert!(draw(&mut p, &mut d, 9).is_err());
        assert!(p.charged_bytes() > 0);
        p.trim(&mut d).unwrap();
        assert_eq!(p.charged_bytes(), 0);
        draw(&mut p, &mut d, 1).unwrap();
    }
    fn separate_writes(a: &Frame, b: &Frame) -> bool {
        for first in &a.commands {
            for second in &b.commands {
                match (first, second) {
                    (
                        Command::WriteBuffer {
                            buffer: a,
                            offset: x,
                            bytes: p,
                        },
                        Command::WriteBuffer {
                            buffer: b,
                            offset: y,
                            bytes: q,
                        },
                    ) if a == b
                        && *x < *y + u64::from(q.length)
                        && *y < *x + u64::from(p.length) =>
                    {
                        return false;
                    }
                    (Command::WriteTexture(a, p, ..), Command::WriteTexture(b, q, ..))
                        if a == b
                            && p.y < q.y + q.height
                            && q.y < p.y + p.height
                            && p.x < q.x + q.width
                            && q.x < p.x + p.width =>
                    {
                        return false;
                    }
                    _ => {}
                }
            }
        }
        true
    }
    fn held_pair(refuse_second: bool) -> Held {
        let mut d = Held {
            inner: Recording {
                device: native(),
                frames: vec![],
            },
            hold: false,
            held: vec![],
            observed: vec![],
            refuse_second,
        };
        for i in [1, 2] {
            run(&mut d, SubmissionId(u64::from(i)), &canvas(i, 64, 64));
        }
        // A real readback drains both earlier canvas initializations before the hold.
        run(&mut d, SubmissionId(3), &read(2));
        d.inner.frames.clear();
        d.hold = true;
        #[cfg(debug_assertions)]
        d.inner.device.hold_completion_at(Some(0));
        let mut painter = painter();
        let list = copy_scene(false);
        for i in [1, 2] {
            let mut job = Replay::new(Handle::new(i, 1), Handle::new(i, 1), 64, 64, &list);
            assert_eq!(painter.step(&mut d, &mut job).unwrap(), Progress::Submitted);
        }
        d.poll();
        d
    }

    #[test]
    fn seeded_disjoint_refusal_does_not_count_as_a_held_replay() {
        let d = held_pair(true);
        let [(first, a), (second, b)] = &d.inner.frames[..] else {
            panic!("two captured submissions required");
        };
        assert!(
            separate_writes(a, b),
            "the old overlap oracle accepted this case"
        );
        assert!(
            d.observed
                .iter()
                .any(|reply| reply.submission == *first && reply.body == ReplyBody::Committed)
        );
        assert!(d.observed.iter().any(|reply| reply.submission == *second &&
             matches!(&reply.body, ReplyBody::Refused(r) if r.reason.contains("buffer usage or bounds"))));
        let reason = d.committed_pair().unwrap_err();
        assert!(
            reason.starts_with(&format!("{second:?} refused: buffer usage or bounds")),
            "{reason}"
        );
        eprintln!("{reason}");
    }

    #[test]
    fn seeded_staging_reused_before_completion_fails_oracle() {
        let d = held_pair(false);
        let ids = d.committed_pair().unwrap();
        let [(_, first), (_, second)] = &d.inner.frames[..] else {
            unreachable!("two acknowledged replays");
        };
        eprintln!("both replay submissions acknowledged while completions are held: {ids:?}");
        assert!(
            separate_writes(first, second),
            "concurrent painter frames overlap before completion"
        );

        // Keep the second frame and its own upload data, but give it the first
        // frame's staging destinations. Check both address spaces independently.
        for atlas in [false, true] {
            let mut reused = second.clone();
            let mut changed = 0;
            for c in &mut reused.commands {
                match c {
                    Command::WriteTexture(texture, rect, ..) if atlas => {
                        let y = first
                            .commands
                            .iter()
                            .find_map(|c| match c {
                                Command::WriteTexture(t, first, ..) if t == texture => {
                                    Some(first.y)
                                }
                                _ => None,
                            })
                            .unwrap();
                        changed += usize::from(rect.y != y);
                        rect.y = y;
                    }
                    Command::WriteBuffer { buffer, offset, .. } if !atlas => {
                        let bound = first
                            .commands
                            .iter()
                            .find_map(|c| match c {
                                Command::WriteBuffer {
                                    buffer: b, offset, ..
                                } if b == buffer => Some(*offset),
                                _ => None,
                            })
                            .unwrap();
                        changed += usize::from(*offset != bound);
                        *offset = bound;
                    }
                    _ => {}
                }
            }
            assert!(
                changed > 0,
                "seed must change the second frame's destinations"
            );
            assert!(
                !separate_writes(first, &reused),
                "overlap in {changed} seeded destinations escaped (atlas: {atlas})"
            );
            eprintln!(
                "held completion refuses {changed} reused {} destinations",
                if atlas { "atlas" } else { "buffer" }
            );
        }
    }
    #[test]
    fn held_completion_bounds_memory_and_trim() {
        let mut d = Held {
            inner: Recording {
                device: native(),
                frames: vec![],
            },
            hold: false,
            held: vec![],
            observed: vec![],
            refuse_second: false,
        };
        let list = stripes();
        let mut painter = painter();
        for i in [1, 2] {
            run(&mut d, SubmissionId(i as u64), &canvas(i, 2048, 1024));
        }
        run(&mut d, SubmissionId(4), &read(2));
        d.inner.frames.clear();
        d.hold = true;
        #[cfg(debug_assertions)]
        d.inner.device.hold_completion_at(Some(0));
        let job = |i| Replay::new(Handle::new(i, 1), Handle::new(i, 1), 2048, 1024, &list);
        let (mut a, mut b) = (job(1), job(2));
        assert_eq!(painter.step(&mut d, &mut a).unwrap(), Progress::Submitted);
        assert_eq!(painter.step(&mut d, &mut b).unwrap(), Progress::Submitted);
        for _ in 0..4 {
            assert_eq!(painter.step(&mut d, &mut a).unwrap(), Progress::Pending)
        }
        assert_eq!(d.inner.frames.len(), 2);
        assert!(d.committed_pair().is_ok());
        assert!(budget(&d.inner.frames, 2));
        assert!(separate_writes(&d.inner.frames[0].1, &d.inner.frames[1].1));
        assert_eq!(painter.charged_bytes(), PAINTER_MEMORY_CAP_BYTES);
        assert_eq!(painter.trim_step(&mut d).unwrap(), Progress::Pending);
        assert_eq!(d.inner.frames.len(), 2);
        #[cfg(debug_assertions)]
        d.inner.device.hold_completion_at(None);
        d.hold = false;
        painter.trim(&mut d).unwrap();
        assert_eq!(painter.charged_bytes(), 0);
        assert_eq!(painter.peak_charged_bytes(), PAINTER_MEMORY_CAP_BYTES);
        for job in [&mut a, &mut b] {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
            while painter.step(&mut d, job).unwrap() != Progress::Complete {
                assert!(std::time::Instant::now() < deadline)
            }
        }
        // A one-row replay fits one chunk. Every stripe in the stress shape is a vertical translation of it.
        run(&mut d, SubmissionId(5), &canvas(3, 2048, 1));
        painter
            .replay(&mut d, Handle::new(3, 1), Handle::new(3, 1), 2048, 1, &list)
            .unwrap();
        let row = run(&mut d, SubmissionId(6), &read(3));
        for i in [1, 2] {
            let actual = run(&mut d, SubmissionId(3), &read(i));
            assert!(actual.iter().all(|&v| v == 128));
            assert!(actual.chunks_exact(row.len()).all(|band| band == row));
        }
        painter.trim(&mut d).unwrap();
        assert_eq!(painter.charged_bytes(), 0);
    }
}

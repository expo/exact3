use exact_game_audio::{
    Audio, AudioCommand, AudioKind, Batch, BusId, Envelope, Gain, Mixer, Oscillator, Pitch, Play,
    Rendered, SoundId, Source, Wave, PLAY,
};
use exact_game_core::{CueKey, Tick};
use exact_game_music::{
    decode_exm1_block, encode_exm1, mix_pre_clamp, parse_exm1_header, tick_frame_count, BlockError,
    MusicCommand, MusicScheduler, StreamQueue, TrackMeta, Transition, BLOCK_FRAMES,
    MAX_BUFFERED_BLOCKS,
};

fn sine_stereo_track(frames: usize, hz_l: f32, hz_r: f32, rate: u32) -> Vec<f32> {
    let mut out = Vec::with_capacity(frames * 2);
    for i in 0..frames {
        let t = (i as f32) / (rate as f32);
        let l = exact_game_core::math::sin(t * hz_l * std::f32::consts::TAU) * 0.5;
        let r = exact_game_core::math::sin(t * hz_r * std::f32::consts::TAU) * 0.5;
        out.push(l);
        out.push(r);
    }
    out
}

#[test]
fn exm1_encode_decode_stereo_and_non_aligned_loop() {
    // 3000 frames with non-block-aligned loop [768..2500] (neither divides BLOCK_FRAMES = 1024).
    let raw = sine_stereo_track(3000, 220.0, 440.0, 48_000);
    let meta = TrackMeta {
        channels: 2,
        sample_rate: 48_000,
        loop_start_frame: 768,
        loop_end_frame: 2500,
        frames_per_bar: 1200,
    };
    let blob = encode_exm1(&raw, meta).expect("encode EXM1");
    let hdr = parse_exm1_header(&blob).expect("parse EXM1");
    assert_eq!(hdr.total_frames, 3000);
    assert_eq!(hdr.block_count, 3);
    assert_eq!(hdr.valid_frames(2), 3000 - 2048);

    // Verify L and R stay independent (no channel bleed or swap).
    let mut block0 = vec![0.0; BLOCK_FRAMES * 2];
    let n = decode_exm1_block(&hdr, 0, hdr.block_slice(&blob, 0).unwrap(), &mut block0).unwrap();
    assert_eq!(n, BLOCK_FRAMES);
    let mut max_err_l = 0.0_f32;
    let mut max_err_r = 0.0_f32;
    for i in 0..BLOCK_FRAMES {
        max_err_l = max_err_l.max((block0[i * 2] - raw[i * 2]).abs());
        max_err_r = max_err_r.max((block0[i * 2 + 1] - raw[i * 2 + 1]).abs());
    }
    assert!(
        max_err_l < 0.04 && max_err_r < 0.04,
        "L={max_err_l} R={max_err_r}"
    );

    // Stream past loop_end_frame=2500 and confirm exact wrap to loop_start_frame=768.
    let mut q = StreamQueue::new(hdr, 8);
    q.feed_from_blob(&blob).unwrap();
    let mut out = vec![0.0; 2600 * 2];
    q.render_add(2600, 1.0, &mut out);
    // 2500 wraps to 768, plus 100 more frames = frame 868.
    assert_eq!(q.cursor_frame(), 868);
    assert_eq!(q.underrun_frames(), 0);
}

#[test]
fn scheduler_bar_transitions_interrupted_fade_and_bounded_queue() {
    // 30 s vs 240 s track headers must both stay strictly bounded at MAX_BUFFERED_BLOCKS.
    let short_hdr = parse_exm1_header(
        &encode_exm1(
            &vec![0.1; 4096 * 2],
            TrackMeta {
                channels: 2,
                sample_rate: 48_000,
                loop_start_frame: 0,
                loop_end_frame: 4096,
                frames_per_bar: 1600,
            },
        )
        .unwrap(),
    )
    .unwrap();
    let q_big_req = StreamQueue::new(short_hdr, 500);
    assert_eq!(q_big_req.capacity_blocks(), MAX_BUFFERED_BLOCKS);

    let blob_a = encode_exm1(
        &sine_stereo_track(4800, 220.0, 220.0, 48_000),
        TrackMeta {
            channels: 2,
            sample_rate: 48_000,
            loop_start_frame: 0,
            loop_end_frame: 4800,
            frames_per_bar: 1600, // exactly 2 ticks at 48 kHz / 60 Hz (800 frames/tick)
        },
    )
    .unwrap();
    let blob_b = encode_exm1(
        &sine_stereo_track(4800, 330.0, 330.0, 48_000),
        TrackMeta {
            channels: 2,
            sample_rate: 48_000,
            loop_start_frame: 0,
            loop_end_frame: 4800,
            frames_per_bar: 1600,
        },
    )
    .unwrap();
    let hdr_a = parse_exm1_header(&blob_a).unwrap();
    let hdr_b = parse_exm1_header(&blob_b).unwrap();

    let mut sched = MusicScheduler::new(48_000, 60);
    let make_q = |track: usize| -> StreamQueue {
        let mut q = StreamQueue::new(if track == 0 { hdr_a } else { hdr_b }, 8);
        q.feed_from_blob(if track == 0 { &blob_a } else { &blob_b })
            .unwrap();
        q
    };

    sched.schedule(
        MusicCommand::Play {
            track: 0,
            transition: Transition::Now,
            fade_ticks: 0,
            gain: 0.8,
        },
        make_q,
    );
    let mut pcm = Vec::new();
    // Render tick 0 (800 frames), then schedule track 1 on NextBar (fires at frame 1600 = end of tick 1).
    assert_eq!(sched.render_tick(Tick(0), &mut pcm, make_q), 800);
    sched.schedule(
        MusicCommand::Play {
            track: 1,
            transition: Transition::NextBar,
            fade_ticks: 4,
            gain: 0.8,
        },
        make_q,
    );
    assert_eq!(sched.transitions_fired(), 1);
    sched.render_tick(Tick(1), &mut pcm, make_q);
    // At tick 2 start (frame 1600), NextBar fires!
    sched.render_tick(Tick(2), &mut pcm, make_q);
    assert_eq!(sched.transitions_fired(), 2);
    assert_eq!(sched.active_layers(), 2);

    // Interrupt mid-crossfade with another transition -> 3 layers fade smoothly without panicking.
    sched.schedule(
        MusicCommand::Play {
            track: 0,
            transition: Transition::Now,
            fade_ticks: 2,
            gain: 0.6,
        },
        make_q,
    );
    assert_eq!(sched.active_layers(), 3);
    for t in 3..10u64 {
        sched.feed_with(|tr| if tr == 0 { &blob_a } else { &blob_b });
        sched.render_tick(Tick(t), &mut pcm, make_q);
    }
    assert_eq!(sched.active_layers(), 1);

    // Verify exact rational floor tick lengths for non-dividing 44.1 kHz / 120 Hz.
    let sum_120: usize = (0..120)
        .map(|t| tick_frame_count(Tick(t), 44_100, 120))
        .sum();
    assert_eq!(sum_120, 44_100);
}

#[test]
fn seeded_post_clamp_corrupt_step_unbounded_and_stale_generation_refused() {
    // 1. Pre-clamp mix via Mixer::render_unclamped vs seeded post-clamp mix.
    let bank = Audio::new().sound(
        "loud",
        Source::Oscillator(Oscillator {
            wave: Wave::Sine,
            hz: 440.0,
            seconds: 0.05,
            envelope: Envelope::default(),
        }),
    );
    let mut mixer = Mixer::new(48_000, &bank);
    mixer
        .push(&Batch {
            history: 1,
            first: 0,
            hz: 60,
            rate: 48_000,
            commands: vec![
                AudioCommand::at(Tick(0), AudioKind::History),
                AudioCommand::at(
                    Tick(0),
                    AudioKind::Play {
                        key: CueKey {
                            tick: Tick(0),
                            kind: PLAY.id,
                            source: None,
                            n: 0,
                        },
                        play: Play {
                            sound: SoundId::named("loud"),
                            bus: BusId::MASTER,
                            gain: Gain::new(1.5), // intentionally exceeds 1.0 pre-clamp
                            pitch: Pitch::UNITY,
                            place: None,
                        },
                    },
                ),
            ],
        })
        .unwrap();
    let mut unclamped = Rendered::default();
    mixer
        .render_unclamped(Tick(0)..Tick(2), 60, &mut unclamped)
        .unwrap();
    assert!(
        unclamped.samples.iter().any(|s| s.abs() > 1.0),
        "render_unclamped must preserve pre-clamp headroom"
    );
    // Adding negative music cancels pre-clamp overshoot ONLY when mixed pre-clamp!
    let music = vec![-0.6_f32; unclamped.samples.len()];
    let mut pre_out = Vec::new();
    let _ = mix_pre_clamp(&unclamped.samples, &music, 1.0, 1.0, &mut pre_out);
    let post_clamped: Vec<f32> = unclamped
        .samples
        .iter()
        .zip(&music)
        .map(|(s, m)| (s.clamp(-1.0, 1.0) + m).clamp(-1.0, 1.0))
        .collect();
    assert_ne!(
        pre_out, post_clamped,
        "pre-clamp mixing must differ from seeded post-clamp addition"
    );

    // 2. Corrupt step_index (> 88) rejected.
    let blob = encode_exm1(
        &vec![0.0; 1024],
        TrackMeta {
            channels: 1,
            sample_rate: 48_000,
            loop_start_frame: 0,
            loop_end_frame: 1024,
            frames_per_bar: 512,
        },
    )
    .unwrap();
    let hdr = parse_exm1_header(&blob).unwrap();
    let mut corrupt = hdr.block_slice(&blob, 0).unwrap().to_vec();
    corrupt[2] = 99;
    let mut out = vec![0.0; BLOCK_FRAMES * 2];
    assert_eq!(
        decode_exm1_block(&hdr, 0, &corrupt, &mut out),
        Err(BlockError::CorruptStepIndex(99))
    );

    // 3. Stale generation ignored cleanly (and unbounded push refused).
    let mut q = StreamQueue::new(hdr, 1);
    let old_gen = q.generation();
    q.seek(512);
    let valid_block = hdr.block_slice(&blob, 0).unwrap();
    assert_eq!(q.push_block(old_gen, 0, valid_block), Ok(false));
    assert_eq!(q.buffered_blocks(), 0);
    assert_eq!(q.push_block(q.generation(), 0, valid_block), Ok(true));
    assert_eq!(
        q.push_block(q.generation(), 0, valid_block),
        Err(BlockError::BufferTooSmall)
    );
}

#[test]
fn underrun_preserves_future_blocks_loop_start_keeps_queue_and_header_rejects_u32_overflow() {
    // 4 blocks (4096 frames), constant non-zero audio so we can tell decoded frames from silence.
    let raw = vec![0.5_f32; 4096 * 2];
    let meta = TrackMeta {
        channels: 2,
        sample_rate: 48_000,
        loop_start_frame: 0,
        loop_end_frame: 4096,
        frames_per_bar: 1024,
    };
    let blob = encode_exm1(&raw, meta).unwrap();
    let hdr = parse_exm1_header(&blob).unwrap();
    assert_eq!(hdr.block_count, 4);

    // 1. Future block eviction on underrun at block boundary: cursor at frame 2047 (block 1 missing),
    //    queue holds [block 2, block 3]. Frame 0 underruns, frame 1 (frame 2048) MUST play block 2!
    let mut q = StreamQueue::new(hdr, 8);
    q.seek(2047);
    let gen = q.generation();
    q.push_block(gen, 2, hdr.block_slice(&blob, 2).unwrap())
        .unwrap();
    q.push_block(gen, 3, hdr.block_slice(&blob, 3).unwrap())
        .unwrap();
    let mut out = vec![0.0_f32; 4];
    q.render_add(2, 1.0, &mut out);
    assert_eq!(
        q.underrun_frames(),
        1,
        "only missing frame 2047 should underrun"
    );
    assert_eq!(
        q.buffered_blocks(),
        2,
        "block 2 must remain buffered at head"
    );
    assert_eq!(out[0], 0.0);
    assert_eq!(out[1], 0.0);
    assert!(
        out[2].abs() > 0.25 && out[3].abs() > 0.25,
        "frame 2048 must play decoded block 2, got {:?}",
        &out[2..4]
    );

    // Also verify loop-end wrap with missing final block does not pop buffered loop_start_block.
    let mut q_wrap = StreamQueue::new(hdr, 8);
    q_wrap.seek(4095);
    let g_wrap = q_wrap.generation();
    q_wrap
        .push_block(g_wrap, 0, hdr.block_slice(&blob, 0).unwrap())
        .unwrap();
    let mut out_wrap = vec![0.0_f32; 4];
    q_wrap.render_add(2, 1.0, &mut out_wrap);
    assert_eq!(q_wrap.underrun_frames(), 1);
    assert_eq!(q_wrap.buffered_blocks(), 1);
    assert!(out_wrap[2].abs() > 0.25 && out_wrap[3].abs() > 0.25);

    // 2. At cursor_frame = 0 (wanted_block == loop_start_block == 0) with [block 1, block 2] queued,
    //    future blocks must NOT be wiped.
    let mut q2 = StreamQueue::new(hdr, 8);
    let g2 = q2.generation();
    q2.push_block(g2, 1, hdr.block_slice(&blob, 1).unwrap())
        .unwrap();
    q2.push_block(g2, 2, hdr.block_slice(&blob, 2).unwrap())
        .unwrap();
    let mut out2 = vec![0.0_f32; 4];
    q2.render_add(2, 1.0, &mut out2);
    assert_eq!(
        q2.buffered_blocks(),
        2,
        "future blocks [1, 2] must not be wiped at loop_start_block"
    );
    assert_eq!(q2.underrun_frames(), 2);

    // Whereas stale pre-wrap block [block 3, block 0] at cursor 0 DOES advance past block 3 to play block 0.
    let mut q3 = StreamQueue::new(hdr, 8);
    let g3 = q3.generation();
    q3.push_block(g3, 3, hdr.block_slice(&blob, 3).unwrap())
        .unwrap();
    q3.push_block(g3, 0, hdr.block_slice(&blob, 0).unwrap())
        .unwrap();
    let mut out3 = vec![0.0_f32; 4];
    q3.render_add(2, 1.0, &mut out3);
    assert_eq!(q3.underrun_frames(), 0);
    assert_eq!(q3.buffered_blocks(), 1);
    assert!(out3[0].abs() > 0.25 && out3[2].abs() > 0.25);

    // 3. EXM1 header rejects total_frames whose block_count overflows u32 (1u64 << 42 -> 2^32 blocks -> 0 as u32).
    let huge_frames = 1u64 << 42;
    let mut bad_hdr = blob[..40].to_vec();
    bad_hdr[12..20].copy_from_slice(&huge_frames.to_le_bytes());
    bad_hdr[20..28].copy_from_slice(&0u64.to_le_bytes());
    bad_hdr[28..36].copy_from_slice(&huge_frames.to_le_bytes());
    assert!(matches!(
        parse_exm1_header(&bad_hdr),
        Err(BlockError::InvalidLoop { .. })
    ));

    // Checked arithmetic in block_slice refuses extreme index without arithmetic panic.
    let huge_index_hdr = exact_game_music::Exm1Header {
        channels: 2,
        sample_rate: 48_000,
        total_frames: u64::from(u32::MAX) * (BLOCK_FRAMES as u64),
        loop_start_frame: 0,
        loop_end_frame: u64::from(u32::MAX) * (BLOCK_FRAMES as u64),
        frames_per_bar: 1024,
        block_count: u32::MAX,
    };
    assert_eq!(
        huge_index_hdr.block_slice(&blob, u32::MAX - 1),
        Err(BlockError::Truncated)
    );
}
